//! Static x86_64 single-module Variant II staging, not a page mapper.
//! Only support a zero first-byte skew and a block already padded by the linker
//! to both p_align and pointer alignment. Other geometries are not silently
//! reinterpreted: a different TP changes every linker-generated TLS reference.
//! Source bytes come exclusively from the covering LOAD. No signed-image
//! admission, page allocation, address-space reservation or FS installation here.

use crate::{elf_head_x86_user_strict, rd_u16, rd_u32, rd_u64, LoadError, SegHead, TlsSeg};

/// 目标单页容量（字节；与 [`crate::PAGE_SIZE`] 同值的 usize 形态）。
pub const PAGE: usize = crate::PAGE_SIZE as usize;

/// Variant II TLS 初始化计划（纯几何 + 已绑定的模板借用；**零目标写**，
/// 由 [`plan`] 构造，全字段只读消费）。
#[derive(Debug, PartialEq, Clone, Copy)]
pub struct TlsPlan<'a> {
    /// `PT_TLS` 四元组（严格解析单源提取：vaddr / filesz / memsz / align）。
    seg: TlsSeg,
    /// `.tdata` 模板字节（`filesz == 0` BSS-only = 空切片）——**来自绑定
    /// LOAD 的文件字节**（`elf[load.file_off + delta .. +filesz]`），不是
    /// `PT_TLS` 自带 `p_offset` 的独立指针（错配 = 拒，见模块头）。
    template: &'a [u8],
}

/// 解析静态单模块 x86_64 ELF，出 Variant II TLS 初始化计划。
///
/// 校验全部在此完成（见模块头拒面清单）；本函数零目标写、零副作用。
/// BSS-only（`filesz == 0`）与 tdata/tbss 骑缝 LOAD 文件支撑区边界的
/// 形态均收（真实 rust-lld 输出形状）。
pub fn plan(elf: &[u8]) -> Result<TlsPlan<'_>, LoadError> {
    // 严格门先行：ET_EXEC/静态/无动态 phdr/W^X 页不重叠/入口可执行——
    // PT_TLS 几何（filesz ≤ memsz、vaddr+memsz ≤ USER_TOP）亦在此验。
    let head = elf_head_x86_user_strict(elf, elf.len() as u64)?;
    let seg = head.tls.ok_or(LoadError::BadField)?; // 缺失：单模块须恰一段
    if seg.memsz == 0 {
        return Err(LoadError::BadField); // 空 TLS：与缺失同面
    }
    // 未支持的对齐：0 / 非 2 幂 / > 单页（页对齐块首无法满足 >4KiB 对齐）。
    if seg.align == 0 || !seg.align.is_power_of_two() || seg.align > PAGE as u64 {
        return Err(LoadError::NotSupported);
    }
    if seg.memsz > PAGE as u64 - 8 {
        return Err(LoadError::BadSegment);
    }
    if seg.vaddr % seg.align != 0 || seg.memsz % seg.align.max(8) != 0 {
        return Err(LoadError::NotSupported);
    }
    // 重复：严格解析「首 PT_TLS 胜」静默，此处自己数——静态单模块须恰一。
    //（phoff/phnum/phentsize==56 及 phdr 界内已由严格解析验证。）
    let phoff = rd_u64(elf, 32) as usize;
    let phnum = rd_u16(elf, 56) as usize;
    let mut tls_count = 0u32;
    let mut p_offset = 0u64;
    for i in 0..phnum {
        let p = &elf[phoff + i * 56..phoff + (i + 1) * 56];
        if rd_u32(p, 0) == 7 {
            tls_count += 1;
            if tls_count == 1 {
                p_offset = rd_u64(p, 8);
            }
        }
    }
    if tls_count != 1 {
        return Err(LoadError::BadField);
    }
    // 虚拟范围错配：唯一覆盖 [vaddr, vaddr+memsz) 的 LOAD（W^X 页不重叠
    // 下至多一段可覆盖；空匹配 = 出界/骑墙，双匹配 = 防御性拒）。
    let tls_end = seg
        .vaddr
        .checked_add(seg.memsz)
        .ok_or(LoadError::BadSegment)?;
    let mut bound: Option<&SegHead> = None;
    for load in head.segments() {
        let load_end = load
            .vaddr
            .checked_add(load.memsz)
            .ok_or(LoadError::BadSegment)?;
        if load.vaddr <= seg.vaddr && tls_end <= load_end {
            if bound.is_some() {
                return Err(LoadError::BadSegment);
            }
            bound = Some(load);
        }
    }
    let load = bound.ok_or(LoadError::BadSegment)?;
    // 源绑定：filesz > 0 时模板首字节偏移由 LOAD 推导，phdr 自带 p_offset
    // 须与之一致（重定向模板拒）；文件侧须落在 LOAD 文件支撑区内。
    // filesz == 0（BSS-only）：无文件字节，p_offset 不读不绑定。
    let template: &[u8] = if seg.filesz == 0 {
        &[]
    } else {
        let tdata_end = seg
            .vaddr
            .checked_add(seg.filesz)
            .ok_or(LoadError::BadSegment)?;
        let file_backed_end = load
            .vaddr
            .checked_add(load.filesz)
            .ok_or(LoadError::BadSegment)?;
        if tdata_end > file_backed_end {
            return Err(LoadError::BadSegment); // 模板越出 LOAD 文件支撑区
        }
        let delta = seg.vaddr - load.vaddr; // 覆盖检查已保 load.vaddr ≤ seg.vaddr
        let derived = load
            .file_off
            .checked_add(delta)
            .ok_or(LoadError::BadSegment)?;
        if p_offset != derived || derived % seg.align != 0 {
            return Err(LoadError::BadSegment); // 首字节偏移错配：拒重定向
        }
        let start = usize::try_from(derived).map_err(|_| LoadError::BadSegment)?;
        let len = usize::try_from(seg.filesz).map_err(|_| LoadError::BadSegment)?;
        // 防御性切片（严格解析已保 derived+filesz ≤ file_off+load.filesz
        // ≤ elf.len()；.get() 兜住任何手改 phdr 的漏网形）。
        elf.get(start..start.checked_add(len).ok_or(LoadError::BadSegment)?)
            .ok_or(LoadError::Truncated)?
    };
    Ok(TlsPlan { seg, template })
}

/// 按计划初始化目标单页（Variant II：整页清零 + 模板拷页首 + FS:0 自指针）。
///
/// - `page` = 目标页字节（调用方所有，恰 [`PAGE`] 字节）；
/// - `page_va` = 目标页**页对齐**虚拟地址（对齐不满足 = `BadField`）；
/// - 返回 FS 基址 `TP = page_va + memsz`——**本函数不安装 FS**（安装
///   = 消费端 `IA32_FS_BASE`/`wrfsbase` 义务）。
///
/// 页内布局：模板 `[0, filesz)`、`.tbss` 零 `[filesz, memsz)`、自指针
/// `[memsz, memsz+8)`、其余零。计划侧已验的容量/长度不变量在写前**再验
/// 一次**（手搭 [`TlsPlan`] 的防御面）；任何失败先于首个字节写——
/// **目标页保持原样**。
pub fn init(plan: &TlsPlan<'_>, page: &mut [u8; PAGE], page_va: u64) -> Result<u64, LoadError> {
    if page_va == 0 || page_va > crate::USER_TOP - PAGE as u64 || page_va % PAGE as u64 != 0 {
        return Err(LoadError::BadField); // 给定虚拟地址非页对齐
    }
    let seg = &plan.seg;
    if plan.template.len() as u64 != seg.filesz || seg.filesz > seg.memsz || seg.memsz == 0 {
        return Err(LoadError::BadField); // 计划自洽防御（手搭面）
    }
    let slot = seg.memsz.checked_add(8).ok_or(LoadError::BadSegment)?;
    if slot > PAGE as u64 {
        return Err(LoadError::BadSegment); // 过大（手搭面）
    }
    let tp = page_va
        .checked_add(seg.memsz)
        .ok_or(LoadError::BadSegment)?;
    // —— 校验全通过：此后只剩页内定长拷贝，无失败面 ——
    page.fill(0); // 整页清零（.tbss / 自指针槽区 / 页尾全零）
    page[..plan.template.len()].copy_from_slice(plan.template);
    page[seg.memsz as usize..slot as usize].copy_from_slice(&tp.to_le_bytes());
    Ok(tp)
}

#[cfg(test)]
mod tests {
    use super::*;

    // —— fixture：RX + RW 两段 + 一段 PT_TLS 绑 RW LOAD（bsh 真身形状
    //    浓缩：filesz=0x20 / memsz=0x50 / align=8；模板 0x20B 区分度字节）——

    const RX_VA: u64 = 0x200000;
    const RW_VA: u64 = 0x201000;
    const RW_FILESZ: u64 = 0x100;
    const RW_MEMSZ: u64 = 0x200;
    const FILE_LEN: usize = 0x1100;

    /// 64B ehdr + phdr 串（x86_64 ET_EXEC 严格面字段全填）。
    fn ehdr_x86(phdrs: &[[u8; 56]]) -> Vec<u8> {
        let mut f = vec![0u8; 64];
        f[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        f[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
        f[18..20].copy_from_slice(&62u16.to_le_bytes()); // EM_X86_64
        f[20..24].copy_from_slice(&1u32.to_le_bytes()); // e_version
        f[24..32].copy_from_slice(&RX_VA.to_le_bytes()); // e_entry（RX 段首）
        f[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
        f[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
        f[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
        f[56..58].copy_from_slice(&(phdrs.len() as u16).to_le_bytes());
        for p in phdrs {
            f.extend_from_slice(p);
        }
        f.resize(FILE_LEN, 0);
        f
    }

    /// PT_LOAD phdr（p_align 不写 = 0，严格面对 align ≤ 1 跳过同现有测试）。
    fn load(flags: u32, offset: u64, vaddr: u64, filesz: u64, memsz: u64) -> [u8; 56] {
        let mut p = [0u8; 56];
        p[0..4].copy_from_slice(&1u32.to_le_bytes());
        p[4..8].copy_from_slice(&flags.to_le_bytes());
        p[8..16].copy_from_slice(&offset.to_le_bytes());
        p[16..24].copy_from_slice(&vaddr.to_le_bytes());
        p[32..40].copy_from_slice(&filesz.to_le_bytes());
        p[40..48].copy_from_slice(&memsz.to_le_bytes());
        p
    }

    /// PT_TLS phdr（p_offset 对齐绑定默认值 = LOAD 推导偏移）。
    fn tls(offset: u64, vaddr: u64, filesz: u64, memsz: u64, align: u64) -> [u8; 56] {
        let mut p = [0u8; 56];
        p[0..4].copy_from_slice(&7u32.to_le_bytes());
        p[8..16].copy_from_slice(&offset.to_le_bytes());
        p[16..24].copy_from_slice(&vaddr.to_le_bytes());
        p[32..40].copy_from_slice(&filesz.to_le_bytes());
        p[40..48].copy_from_slice(&memsz.to_le_bytes());
        p[48..56].copy_from_slice(&align.to_le_bytes());
        p
    }

    /// 基准镜像：RX@0x200000（0x1000 全文件字节）+ RW@0x201000（filesz
    /// 0x100 / memsz 0x200）+ PT_TLS 绑 RW 段内 0x40 处（bsh 形状 32/80/8）。
    fn fixture() -> Vec<u8> {
        let mut f = ehdr_x86(&[
            load(5, 0, RX_VA, 0x1000, 0x1000),
            load(6, 0x1000, RW_VA, RW_FILESZ, RW_MEMSZ),
            tls(0x1040, RW_VA + 0x40, 0x20, 0x50, 8),
        ]);
        for (i, b) in f[0x1040..0x1060].iter_mut().enumerate() {
            *b = 0x40 + i as u8; // 模板区分度字节
        }
        f
    }

    // ---- 正例 ----

    #[test]
    fn plan_binds_template_to_the_covering_load() {
        let f = fixture();
        let p = plan(&f).unwrap();
        assert_eq!(
            p.seg,
            TlsSeg {
                vaddr: RW_VA + 0x40,
                filesz: 0x20,
                memsz: 0x50,
                align: 8
            }
        );
        assert_eq!(p.template, &f[0x1040..0x1060]); // LOAD 文件字节，非 phdr 指针
    }

    #[test]
    fn init_zeroes_page_copies_template_and_writes_self() {
        let f = fixture();
        let p = plan(&f).unwrap();
        let mut page = [0xa5u8; PAGE]; // 填脏页
        const VA: u64 = 0x300_0000;
        let tp = init(&p, &mut page, VA).unwrap();
        assert_eq!(tp, VA + 0x50); // FS 基址 = 页基 + memsz
        assert_eq!(&page[..0x20], &f[0x1040..0x1060]); // .tdata 模板
        assert!(page[0x20..0x50].iter().all(|&b| b == 0)); // .tbss 清零
        assert_eq!(&page[0x50..0x58], &(VA + 0x50).to_le_bytes()); // FS:0 self
        assert!(page[0x58..].iter().all(|&b| b == 0)); // 页尾零（覆盖 0xa5 脏值）
    }

    #[test]
    fn init_matches_fixed_probe_shape_8_16_8() {
        // arch/x86_64 固定探针形状（filesz=8/memsz=16/align=8）数值口径
        // 对拍：模板页首 8B、洞 8B、自指针 @0x10——与 efi_user_tls::init 同布局。
        let mut f = ehdr_x86(&[
            load(5, 0, RX_VA, 0x1000, 0x1000),
            load(6, 0x1000, RW_VA, RW_FILESZ, RW_MEMSZ),
            tls(0x1040, RW_VA + 0x40, 8, 16, 8),
        ]);
        f[0x1040..0x1048].copy_from_slice(b"ABCDEFGH");
        let p = plan(&f).unwrap();
        let mut page = [0u8; PAGE];
        let tp = init(&p, &mut page, 0x202000).unwrap();
        assert_eq!(tp, 0x202010);
        assert_eq!(&page[..8], b"ABCDEFGH");
        assert_eq!(&page[8..16], &[0; 8]);
        assert_eq!(&page[16..24], &0x202010u64.to_le_bytes());
        assert!(page[24..].iter().all(|&b| b == 0));
    }

    #[test]
    fn bss_only_tls_has_empty_template_and_zero_block() {
        // BSS-only：filesz=0、vaddr 落 RW LOAD 的 .bss 区（越过文件支撑端）。
        let f = ehdr_x86(&[
            load(5, 0, RX_VA, 0x1000, 0x1000),
            load(6, 0x1000, RW_VA, RW_FILESZ, RW_MEMSZ),
            tls(0x999, RW_VA + RW_FILESZ, 0, 0x18, 8), // p_offset 野值：不读
        ]);
        let p = plan(&f).unwrap();
        assert_eq!(p.template, &[]);
        assert_eq!(p.seg.memsz, 0x18);
        let mut page = [0xffu8; PAGE];
        let tp = init(&p, &mut page, 0x500000).unwrap();
        assert_eq!(tp, 0x500000 + 0x18);
        assert!(page[..0x18].iter().all(|&b| b == 0)); // 全零块（.tbss）
        assert_eq!(&page[0x18..0x20], &tp.to_le_bytes());
    }

    #[test]
    fn tdata_edge_and_tbss_tail_into_load_bss() {
        // tdata 尾恰贴 LOAD 文件支撑端（0x201100）、tbss 尾伸入 .bss 区。
        let mut f = ehdr_x86(&[
            load(5, 0, RX_VA, 0x1000, 0x1000),
            load(6, 0x1000, RW_VA, RW_FILESZ, RW_MEMSZ),
            tls(0x10e0, RW_VA + 0xe0, 0x20, 0x50, 8),
        ]);
        for (i, b) in f[0x10e0..0x1100].iter_mut().enumerate() {
            *b = 0x60 + i as u8;
        }
        let p = plan(&f).unwrap();
        assert_eq!(p.template, &f[0x10e0..0x1100]);
        let mut page = [0xa5u8; PAGE];
        init(&p, &mut page, 0x700000).unwrap();
        assert_eq!(&page[..0x20], &f[0x10e0..0x1100]); // .tdata 尾贴文件支撑端
        assert!(page[0x20..0x50].iter().all(|&b| b == 0)); // .tbss 伸入 .bss 区
        assert_eq!(&page[0x50..0x58], &(0x700050u64).to_le_bytes());
        assert!(page[0x58..].iter().all(|&b| b == 0));
    }

    #[test]
    fn capacity_edge_memsz_plus_self_exactly_fits_page() {
        // memsz = 0xff8：块 + 8B 自指针槽 = 恰 4KiB 贴帽沿（放行）。
        let f = ehdr_x86(&[
            load(5, 0, RX_VA, 0x1000, 0x1000),
            load(6, 0x1000, RW_VA, RW_FILESZ, 0x2000),
            tls(0x1040, RW_VA + 0x40, 0x20, 0xff8, 8),
        ]);
        let p = plan(&f).unwrap();
        let mut page = [0xa5u8; PAGE];
        let tp = init(&p, &mut page, 0x900000).unwrap();
        assert_eq!(tp, 0x900000 + 0xff8);
        assert_eq!(&page[0xff8..], &(0x900ff8u64).to_le_bytes()); // 槽贴页尾
    }

    #[test]
    fn reject_nonzero_skew_or_unpadded_tp() {
        for (vaddr, size, align) in [
            (0x40, 80, 4096),
            (0x41, 80, 8),
            (0x40, 79, 8),
            (0x40, 72, 16),
            (0, 80, 4096),
        ] {
            let f = ehdr_x86(&[
                load(5, 0, RX_VA, 0x1000, 0x1000),
                load(6, 0x1000, RW_VA, RW_FILESZ, RW_MEMSZ),
                tls(0x1000 + vaddr, RW_VA + vaddr, 0x20, size, align),
            ]);
            assert_eq!(plan(&f), Err(LoadError::NotSupported));
        }
    }

    #[test]
    fn page_must_be_in_userspace() {
        let f = fixture();
        let p = plan(&f).unwrap();
        let mut page = [0xa5; PAGE];
        for va in [0, crate::USER_TOP, u64::MAX & !4095] {
            assert!(init(&p, &mut page, va).is_err());
            assert_eq!(page, [0xa5; PAGE]);
        }
        assert!(init(&p, &mut page, crate::USER_TOP - PAGE as u64).is_ok());
    }

    #[test]
    fn missing_ptls_is_rejected() {
        let f = ehdr_x86(&[
            load(5, 0, RX_VA, 0x1000, 0x1000),
            load(6, 0x1000, RW_VA, RW_FILESZ, RW_MEMSZ),
        ]);
        assert_eq!(plan(&f), Err(LoadError::BadField));
    }

    #[test]
    fn empty_ptls_memsz_zero_is_rejected() {
        let f = ehdr_x86(&[
            load(5, 0, RX_VA, 0x1000, 0x1000),
            load(6, 0x1000, RW_VA, RW_FILESZ, RW_MEMSZ),
            tls(0x1040, RW_VA + 0x40, 0, 0, 8),
        ]);
        assert_eq!(plan(&f), Err(LoadError::BadField));
    }

    #[test]
    fn duplicate_ptls_is_rejected() {
        // 严格解析「首段胜」静默——本面自己数：两段 = BadField。
        let f = ehdr_x86(&[
            load(5, 0, RX_VA, 0x1000, 0x1000),
            load(6, 0x1000, RW_VA, RW_FILESZ, RW_MEMSZ),
            tls(0x1040, RW_VA + 0x40, 0x20, 0x50, 8),
            tls(0x1040, RW_VA + 0x40, 0x20, 0x50, 8),
        ]);
        assert_eq!(plan(&f), Err(LoadError::BadField));
    }

    #[test]
    fn dynamic_forms_are_rejected_by_the_strict_gate() {
        // PT_DYNAMIC / PT_INTERP / ET_DYN：严格解析前置拒（NotSupported）。
        for ptype in [2u32, 3] {
            let mut dyn_ph = [0u8; 56];
            dyn_ph[0..4].copy_from_slice(&ptype.to_le_bytes());
            let ph = [
                load(5, 0, RX_VA, 0x1000, 0x1000),
                load(6, 0x1000, RW_VA, RW_FILESZ, RW_MEMSZ),
                dyn_ph,
                tls(0x1040, RW_VA + 0x40, 0x20, 0x50, 8),
            ];
            let f = ehdr_x86(&ph);
            assert_eq!(plan(&f), Err(LoadError::NotSupported), "ptype {ptype}");
        }
        let mut f = fixture();
        f[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
        assert_eq!(plan(&f), Err(LoadError::NotSupported));
    }

    // ---- 负例：虚拟范围错配 ----

    #[test]
    fn virtual_range_outside_any_load_is_rejected() {
        let f = ehdr_x86(&[
            load(5, 0, RX_VA, 0x1000, 0x1000),
            load(6, 0x1000, RW_VA, RW_FILESZ, RW_MEMSZ),
            tls(0x1040, 0x500000, 0x20, 0x50, 8), // 出所有段外
        ]);
        assert_eq!(plan(&f), Err(LoadError::BadSegment));
    }

    #[test]
    fn virtual_range_straddling_two_loads_is_rejected() {
        // [0x200ff0, 0x2010f0)：RX 段盖不住头、RW 段盖不住尾——骑墙拒。
        let f = ehdr_x86(&[
            load(5, 0, RX_VA, 0x1000, 0x1000),
            load(6, 0x1000, RW_VA, RW_FILESZ, RW_MEMSZ),
            tls(0x0ff0, RX_VA + 0xff0, 0x20, 0x100, 8),
        ]);
        assert_eq!(plan(&f), Err(LoadError::BadSegment));
    }

    #[test]
    fn bss_only_range_beyond_load_memsz_is_rejected() {
        // BSS-only 但尾越 RW LOAD 的 memsz 端：虚拟范围错配。
        let f = ehdr_x86(&[
            load(5, 0, RX_VA, 0x1000, 0x1000),
            load(6, 0x1000, RW_VA, RW_FILESZ, RW_MEMSZ),
            tls(0x999, RW_VA + 0x1f8, 0, 0x18, 8), // end = 0x201210 > 0x201200
        ]);
        assert_eq!(plan(&f), Err(LoadError::BadSegment));
    }

    // ---- 负例：偏移 / 文件支撑错配 ----

    #[test]
    fn redirected_template_offset_is_rejected() {
        // p_offset 指向别处存在的字节（0x1080）：字节在场也拒——绝不跟随。
        let mut f = fixture();
        f[64 + 2 * 56 + 8..64 + 2 * 56 + 16].copy_from_slice(&0x1080u64.to_le_bytes());
        f[0x1080..0x10a0].copy_from_slice(&[0xee; 0x20]);
        assert_eq!(plan(&f), Err(LoadError::BadSegment));
    }

    #[test]
    fn tdata_beyond_load_file_backed_range_is_rejected() {
        // tdata 尾 0x201120 越 RW LOAD 文件支撑端 0x201100。
        let f = ehdr_x86(&[
            load(5, 0, RX_VA, 0x1000, 0x1000),
            load(6, 0x1000, RW_VA, RW_FILESZ, RW_MEMSZ),
            tls(0x10e0, RW_VA + 0xe0, 0x40, 0x50, 8),
        ]);
        assert_eq!(plan(&f), Err(LoadError::BadSegment));
    }

    // ---- 负例：过大 / 未支持对齐 / 溢出 ----

    #[test]
    fn tls_larger_than_one_page_is_rejected() {
        // memsz=0x1000：块+自指针槽 = 0x1008 > 4KiB（过大）。
        let f = ehdr_x86(&[
            load(5, 0, RX_VA, 0x1000, 0x1000),
            load(6, 0x1000, RW_VA, RW_FILESZ, 0x2000),
            tls(0x1040, RW_VA + 0x40, 0, 0x1000, 8),
        ]);
        assert_eq!(plan(&f), Err(LoadError::BadSegment));
        // 贴沿 +1：0xff9 也越（0xff8 恰合在别处钉）。
        let f = ehdr_x86(&[
            load(5, 0, RX_VA, 0x1000, 0x1000),
            load(6, 0x1000, RW_VA, RW_FILESZ, 0x2000),
            tls(0x1040, RW_VA + 0x40, 0, 0xff9, 8),
        ]);
        assert_eq!(plan(&f), Err(LoadError::BadSegment));
    }

    #[test]
    fn unsupported_alignments_are_rejected() {
        for align in [0u64, 3, 24, 0x2000, u64::MAX] {
            let f = ehdr_x86(&[
                load(5, 0, RX_VA, 0x1000, 0x1000),
                load(6, 0x1000, RW_VA, RW_FILESZ, RW_MEMSZ),
                tls(0x1040, RW_VA + 0x40, 0x20, 0x50, align),
            ]);
            assert_eq!(plan(&f), Err(LoadError::NotSupported), "align {align}");
        }
    }

    #[test]
    fn hostile_geometry_is_rejected_without_panic() {
        // 恶意巨值：严格解析几何门拦（vaddr+memsz 越 USER_TOP / filesz>
        // memsz）——本面只须不 panic、诚实 Err。
        for (vaddr, filesz, memsz) in [
            (0x1000u64, 0x20u64, u64::MAX - 0x800),
            (u64::MAX - 0x100, 0x20, 0x50),
            (RW_VA + 0x40, u64::MAX, 0x50),
        ] {
            let f = ehdr_x86(&[
                load(5, 0, RX_VA, 0x1000, 0x1000),
                load(6, 0x1000, RW_VA, RW_FILESZ, RW_MEMSZ),
                tls(0x1040, vaddr, filesz, memsz, 8),
            ]);
            assert!(plan(&f).is_err(), "vaddr {vaddr:#x}");
        }
    }

    // ---- 负例：init 失败不修改目标 ----

    #[test]
    fn init_failure_leaves_the_target_page_untouched() {
        let f = fixture();
        let p = plan(&f).unwrap();
        // 未对齐 page_va：BadField，脏页原样。
        let mut dirty = [0xa5u8; PAGE];
        assert_eq!(init(&p, &mut dirty, 0x300_0008), Err(LoadError::BadField));
        assert!(dirty.iter().all(|&b| b == 0xa5));
        // 手搭错计划（模板长 ≠ filesz / memsz 过大）：拒且不改。
        let bad_len = TlsPlan {
            seg: TlsSeg {
                vaddr: 0,
                filesz: 0x20,
                memsz: 0x50,
                align: 8,
            },
            template: &[0; 0x10],
        };
        assert_eq!(
            init(&bad_len, &mut dirty, 0x300_0000),
            Err(LoadError::BadField)
        );
        let bad_cap = TlsPlan {
            seg: TlsSeg {
                vaddr: 0,
                filesz: 0x20,
                memsz: 0x2000,
                align: 8,
            },
            template: &[0; 0x20],
        };
        assert_eq!(
            init(&bad_cap, &mut dirty, 0x300_0000),
            Err(LoadError::BadSegment)
        );
        let bad_order = TlsPlan {
            seg: TlsSeg {
                vaddr: 0,
                filesz: 0x50,
                memsz: 0x20,
                align: 8,
            },
            template: &[0; 0x50],
        };
        assert_eq!(
            init(&bad_order, &mut dirty, 0x300_0000),
            Err(LoadError::BadField)
        );
        assert!(dirty.iter().all(|&b| b == 0xa5));
    }
}
