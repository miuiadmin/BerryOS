//! `berry-loader`——rootfs 解析纯函数库（G-eco-c，草案 D5「解析器即产品」）。
//!
//! 解析器三对，零分配、零 unsafe、零依赖，输入只借用：
//! - 整档面（G-eco-c）：[`cpio_walk`]（cpio newc 流式迭代，`TRAILER!!!`
//!   自终止）+ [`elf_parse`]（ELF64 LE / ET_EXEC / AArch64 静态镜像解析，
//!   逐 PT_LOAD 出段，v1 段帽 [`MAX_SEGMENTS`] 越过诚实拒）；
//! - 流式面（G-eco-d d-1b）：[`cpio_step`]（单条目步进——头+名进窗、
//!   数据按偏移算术跳过，std 镜像 ~283KB 归档永不整档驻留）+
//!   [`elf_head`]（首窗解析装载几何——**跨度按 p_memsz**（.bss 计入，
//!   stdhello RW 段 memsz=0x41241 实测）+ [`ElfHead::file_len_min`] 文件
//!   侧下界，段文件字节由消费端分块泵送）；
//! - 引导面（V-0b 刀 2）：[`boot_parse`]（**p_paddr 口径**装载几何——
//!   BerryBoot EFI 引导应用消费 KERNEL.ELF：QEMU/引导链按 p_paddr 落
//!   物理内存，DRAM 窗由调用方传入；[`elf_parse`] 的用户几何检查零改动、
//!   两视图并存不串）。
//!
//! 消费端 = svcmgr（rootfs VMO → 本库解析 → process_create/vmar_map/
//! process_start 拉起）+ BerryBoot 引导链（V-0b 起整档读入 → 引导视图
//! 解析 → 段拷贝跳入口）。错误面（截断/坏魔数/野值）全部 host 单测盖——
//! 「AI 测试友好化」在生态关的落点：解析正确性不依赖 QEMU 就能验证。
//!
//! v1 明确不收（返回 [`LoadError::NotSupported`]，不 panic 不猜）：ET_DYN、
//! 32 位 / 大端、非 AArch64、`e_phentsize != 56`、PT_LOAD 数超帽、非 UTF-8
//! 文件名。注意 **p_vaddr 不要求页对齐**——真实 ld（rust-lld）会把 RO 段
//! 放在 0x10c0 这类段内偏移（off ≡ vaddr mod p_align 即合法，且与 text 段
//! 共享页）；页对齐是**消费端**约束，svcmgr 以「页铺平单 VMO」消化（同
//! tools/elf2flat.py 语义）。filesz ≤ memsz 纪律保留（.bss = memsz 尾部
//! 由 VMO 零初始化页免费覆盖）。
//!
//! x86_64 静态单模块面（VM 里程碑 x86 TLS 刀）：[`x86_tls`]（Variant II
//! TLS 模板装载计划 + 单页初始化——复用 [`elf_head_x86_user_strict`]
//! 严格门，模板源绑定唯一覆盖 LOAD；**非实靴**：不装 FS 不建映射，
//! 详见该模块头）。

#![cfg_attr(not(test), no_std)]
#![deny(static_mut_refs)]

pub mod x86_efi_note;
pub mod x86_image;
pub mod x86_tls;

/// 页大小（vmar_map 映射基址/长度粒度，与内核 PAGE_SIZE 同值）。
pub const PAGE_SIZE: u64 = 4096;
/// 用户地址空间上界（copy_from/to_user 界检 `[0x1000, 2^39)` 同源）。
pub const USER_TOP: u64 = 1 << 39;
/// v1 单镜像 PT_LOAD 段帽（固定数组零分配；越过 = NotSupported 诚实拒）。
pub const MAX_SEGMENTS: usize = 8;

/// 解析错误。语义分层：长度问题（Truncated）/ 魔数问题（BadMagic）/
/// 字段野值（BadField）/ v1 不支持的面（NotSupported）/ 段几何非法（BadSegment）。
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum LoadError {
    /// 声称的长度越出输入（截断的 cpio 头 / ELF 段越过文件尾）。
    Truncated,
    /// 魔数不对（非 `070701`/`070702`；非 `\x7fELF`）。
    BadMagic,
    /// 字段野值（hex 位非十六进制 / 名字尾非 NUL / 名字非 UTF-8）。
    BadField,
    /// v1 明确不收：见模块头清单。
    NotSupported,
    /// PT_LOAD 几何非法：filesz > memsz / vaddr+memsz 越 USER_TOP。
    BadSegment,
}

// ==================== cpio newc ====================

/// POSIX cpio `c_mode` 类型掩码（`S_IFMT`）。
pub const CPIO_MODE_TYPE_MASK: u32 = 0o170000;
/// POSIX 普通文件类型位（`S_IFREG`）。
pub const CPIO_MODE_REG: u32 = 0o100000;
/// POSIX 符号链接类型位（`S_IFLNK`）。
pub const CPIO_MODE_LNK: u32 = 0o120000;
/// 符号链接目标路径字节上限（与消费端 `berry-exec` 追随窗同口径）。
pub const CPIO_SYMLINK_MAX: usize = 256;

/// cpio 条目（名字不含 NUL；data 为字节切片借用；mode 为 POSIX `c_mode`）。
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct CpioEntry<'a> {
    pub name: &'a str,
    pub mode: u32,
    pub data: &'a [u8],
}

impl CpioEntry<'_> {
    /// 是否为 POSIX 符号链接条目（`S_IFLNK`）。
    #[inline]
    pub const fn is_symlink(&self) -> bool {
        (self.mode & CPIO_MODE_TYPE_MASK) == CPIO_MODE_LNK
    }
}

/// `TRAILER!!!` 条目名（归档终止符；walk 到此返回 `None`）。
pub const CPIO_TRAILER: &str = "TRAILER!!!";

/// newc 头长：6 字节魔数 + 13 × 8 hex 字段。
const CPIO_HDR: usize = 110;

/// cpio newc 迭代器。空输入 / 全零尾（页对齐容量垫的零）= 干净结束；
/// trailer 后的内容（含归档垫零）不再看。
pub struct CpioIter<'a> {
    buf: &'a [u8],
    pos: usize,
    done: bool,
}

/// 流式遍历 cpio newc 归档。逐条 `Ok(entry)`；`Ok(None)` 终止；`Err` 即停
/// （首个坏条目上抛——消费端整体降级，不半途装载）。
pub fn cpio_walk(buf: &[u8]) -> CpioIter<'_> {
    CpioIter { buf, pos: 0, done: false }
}

impl<'a> Iterator for CpioIter<'a> {
    type Item = Result<CpioEntry<'a>, LoadError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let buf = self.buf;
        // 尾部不足一个头：全零 = 页垫尾（干净结束），非零 = 截断。
        if self.pos + CPIO_HDR > buf.len() {
            self.done = true;
            return if buf[self.pos..].iter().all(|&b| b == 0) {
                None
            } else {
                Some(Err(LoadError::Truncated))
            };
        }
        let h = &buf[self.pos..self.pos + CPIO_HDR];
        if &h[..4] != b"0707" || h[4] != b'0' || (h[5] != b'1' && h[5] != b'2') {
            self.done = true;
            return Some(Err(LoadError::BadMagic));
        }
        // 13 字段：ino mode uid gid nlink mtime filesize devmaj devmin
        //          rdevmaj rdevmin namesize check（check v1 不校验）。
        let field = |i: usize| -> Result<u64, LoadError> {
            let s = &h[6 + i * 8..6 + i * 8 + 8];
            let mut v: u64 = 0;
            for &c in s {
                let d = match c {
                    b'0'..=b'9' => c - b'0',
                    b'a'..=b'f' => c - b'a' + 10,
                    b'A'..=b'F' => c - b'A' + 10,
                    _ => return Err(LoadError::BadField),
                };
                v = v * 16 + d as u64;
            }
            Ok(v)
        };
        let (mode, filesize, namesize) = match (field(1), field(6), field(11)) {
            (Ok(m), Ok(f), Ok(n)) => (m as u32, f, n), // u64 全程算，恶意巨值 checked 兜住
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
                self.done = true;
                return Some(Err(e));
            }
        };
        if namesize == 0 {
            self.done = true;
            return Some(Err(LoadError::BadField));
        }
        // 全 u64 checked 几何：header → 名（垫页）→ 数据（垫页）→ 下条。
        // X-3c：垫 4096 = data_off 恒页对齐（0x23 pager_supply_mapped 的
        // delta 页对齐门在产链侧兑现）——与 tools/mkcpio.py entry()、
        // mkapp._cpio_entries + kernel bootparams 同口径五点一动（单
        // 编码器纪律伴生义务）。
        let name_off = (self.pos + CPIO_HDR) as u64;
        let data_off = name_off
            .checked_add(namesize)
            .and_then(|v| v.checked_add(PAGE_SIZE - 1))
            .map(|v| v & !(PAGE_SIZE - 1));
        let data_end = data_off.and_then(|d| d.checked_add(filesize));
        let next = data_end
            .and_then(|e| e.checked_add(PAGE_SIZE - 1))
            .map(|v| v & !(PAGE_SIZE - 1));
        let (data_off, next) = match (data_off, next) {
            (Some(d), Some(n)) => (d, n),
            _ => {
                self.done = true;
                return Some(Err(LoadError::Truncated)); // 声称长度溢出 = 越界
            }
        };
        if next > buf.len() as u64 {
            self.done = true;
            return Some(Err(LoadError::Truncated));
        }
        let (name_off, namesize, filesize, data_off) =
            (name_off as usize, namesize as usize, filesize as usize, data_off as usize);
        let name_bytes = &buf[name_off..name_off + namesize];
        if name_bytes[namesize - 1] != 0 {
            self.done = true;
            return Some(Err(LoadError::BadField));
        }
        let name = match core::str::from_utf8(&name_bytes[..namesize - 1]) {
            Ok(s) => s,
            Err(_) => {
                self.done = true;
                return Some(Err(LoadError::BadField));
            }
        };
        let data = &buf[data_off..data_off + filesize];
        self.pos = next as usize;
        if name == CPIO_TRAILER {
            self.done = true;
            return None;
        }
        Some(Ok(CpioEntry { name, mode, data }))
    }
}

// ==================== ELF64 ====================

/// 一个 PT_LOAD 段：映射基址 `vaddr`、映射长 `memsz`（页粒度由消费端取整）、
/// `data` = 文件字节（len == filesz；filesz < memsz 的尾部 = .bss，VMO 零页覆盖）。
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Segment<'a> {
    pub vaddr: u64,
    pub memsz: u64,
    pub data: &'a [u8],
}

/// 解析出的可加载镜像：入口 + PT_LOAD 段（固定帽数组，[`ElfImage::segments`]
/// 切片视图）。
#[derive(Debug, PartialEq)]
pub struct ElfImage<'a> {
    pub entry: u64,
    segs: [Segment<'a>; MAX_SEGMENTS],
    count: usize,
}

impl<'a> ElfImage<'a> {
    pub fn segments(&self) -> &[Segment<'a>] {
        &self.segs[..self.count]
    }
}

fn rd_u16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn rd_u64(b: &[u8], o: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[o..o + 8]);
    u64::from_le_bytes(a)
}

/// 解析 ELF64 LE / ET_EXEC / AArch64 静态镜像。校验面见模块头；只挑
/// PT_LOAD（其余 phdr 类型跳过——PT_NOTE 等对装载无语义）。
pub fn elf_parse(elf: &[u8]) -> Result<ElfImage<'_>, LoadError> {
    if elf.len() < 64 {
        return Err(LoadError::Truncated);
    }
    if &elf[..4] != b"\x7fELF" {
        return Err(LoadError::BadMagic);
    }
    if elf[4] != 2 || elf[5] != 1 || elf[6] != 1 {
        return Err(LoadError::NotSupported); // 非 64 位 / 非小端 / 版本
    }
    let e_type = rd_u16(elf, 16);
    let e_machine = rd_u16(elf, 18);
    if e_type != 2 {
        return Err(LoadError::NotSupported); // v1 只收 ET_EXEC（固定基址）
    }
    if e_machine != 183 {
        return Err(LoadError::NotSupported); // EM_AARCH64
    }
    let entry = rd_u64(elf, 24);
    let phoff = rd_u64(elf, 32) as usize;
    let phentsize = rd_u16(elf, 54) as usize;
    let phnum = rd_u16(elf, 56) as usize;
    if entry == 0 || entry >= USER_TOP || phoff == 0 || phentsize != 56 {
        return Err(LoadError::NotSupported);
    }
    let phend = phoff.checked_add(phnum.checked_mul(56).ok_or(LoadError::NotSupported)?)
        .ok_or(LoadError::NotSupported)?;
    if phend > elf.len() {
        return Err(LoadError::Truncated);
    }
    let mut segs = [Segment { vaddr: 0, memsz: 0, data: &[] }; MAX_SEGMENTS];
    let mut count = 0usize;
    for i in 0..phnum {
        let p = &elf[phoff + i * 56..phoff + (i + 1) * 56];
        if rd_u32(p, 0) != 1 {
            continue; // 非 PT_LOAD
        }
        let offset = rd_u64(p, 8);
        let vaddr = rd_u64(p, 16);
        let filesz = rd_u64(p, 32);
        let memsz = rd_u64(p, 40);
        if memsz == 0 {
            continue; // 空段（padding LOAD）容忍跳过
        }
        if count == MAX_SEGMENTS {
            return Err(LoadError::NotSupported); // 段帽：诚实拒
        }
        if filesz > memsz
            || vaddr.checked_add(memsz).map_or(true, |e| e > USER_TOP)
        {
            return Err(LoadError::BadSegment);
        }
        let off = offset as usize;
        let fsz = filesz as usize;
        if off.checked_add(fsz).map_or(true, |e| e > elf.len()) {
            return Err(LoadError::Truncated);
        }
        segs[count] = Segment { vaddr, memsz, data: &elf[off..off + fsz] };
        count += 1;
    }
    if count == 0 {
        return Err(LoadError::NotSupported); // 无 PT_LOAD = 无可装载内容
    }
    Ok(ElfImage { entry, segs, count })
}

fn rd_u32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

// ==================== cpio 步进（流式消费面，G-eco-d d-1b） ====================
//
// std 程序 ELF ~283KB，rootfs VMO 远超 svcmgr 的 16KiB 静态窗——但 cpio
// 遍历只需要每条目的「头 + 名」（数据按偏移算术跳过，永不进窗）。本节
// 把 [`cpio_walk`] 的几何拆成单步纯函数：消费端（svcmgr）自管
// `vmo_read` 开窗，逐步推进。

/// 一步遍历的结果：条目（数据**不在窗内**，只给归档内偏移）或干净终止。
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum StepOutcome<'a> {
    /// 命中一个条目（trailer 折叠进 [`StepOutcome::End`]——消费端本来就要停）。
    Entry(CpioStep<'a>),
    /// 干净终止：`TRAILER!!!` 或全零尾（页垫零）。
    End,
}

/// cpio 单条目几何：`data_off`/`data_len` 是**归档内**的文件数据窗口，
/// `next_off` 是下一条目头位置，`mode` 是 POSIX `c_mode`。消费端按
/// data_off 分块泵送，永不需要整档驻留。
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct CpioStep<'a> {
    pub name: &'a str,
    pub mode: u32,
    pub data_off: u64,
    pub data_len: u64,
    pub next_off: u64,
}

impl CpioStep<'_> {
    /// 是否为 POSIX 符号链接条目（`S_IFLNK`）。
    #[inline]
    pub const fn is_symlink(&self) -> bool {
        (self.mode & CPIO_MODE_TYPE_MASK) == CPIO_MODE_LNK
    }
}

/// 解析 `window`（= 归档内 `pos` 处开窗读到的字节，约定
/// `window.len() == min(消费端窗宽, archive_len - pos)`）里的一条 cpio 头。
///
/// 契约：窗宽须盖住「头 110B + 名字」——mkcpio 名字 ≤ 56B，512B 窗绰绰
/// 有余；盖不住按 [`LoadError::Truncated`] 诚实拒（名字撒谎同理）。
/// 文件数据范围只对 `archive_len` 校验（数据无需在窗内）。
pub fn cpio_step(window: &[u8], pos: u64, archive_len: u64) -> Result<StepOutcome<'_>, LoadError> {
    let tail = match archive_len.checked_sub(pos) {
        Some(t) if t > 0 => t, // 契约：pos < archive_len（调用方循环条件）
        _ => return Err(LoadError::Truncated),
    };
    if window.is_empty() || window.len() as u64 > tail {
        return Err(LoadError::Truncated); // 开窗契约违约（读越过归档尾）
    }
    if tail < CPIO_HDR as u64 {
        // 尾部不足一个头：全零 = 页垫尾（干净结束），非零 = 截断。
        return if window.iter().all(|&b| b == 0) {
            Ok(StepOutcome::End)
        } else {
            Err(LoadError::Truncated)
        };
    }
    if window.len() < CPIO_HDR {
        return Err(LoadError::Truncated); // 窗盖不住头（消费端窗太窄）
    }
    let h = &window[..CPIO_HDR];
    if &h[..4] != b"0707" || h[4] != b'0' || (h[5] != b'1' && h[5] != b'2') {
        return Err(LoadError::BadMagic);
    }
    let field = |i: usize| -> Result<u64, LoadError> {
        let s = &h[6 + i * 8..6 + i * 8 + 8];
        let mut v: u64 = 0;
        for &c in s {
            let d = match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                b'A'..=b'F' => c - b'A' + 10,
                _ => return Err(LoadError::BadField),
            };
            v = v * 16 + d as u64;
        }
        Ok(v)
    };
    let (mode, filesize, namesize) = match (field(1), field(6), field(11)) {
        (Ok(m), Ok(f), Ok(n)) => (m as u32, f, n),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => return Err(e),
    };
    if namesize == 0 {
        return Err(LoadError::BadField);
    }
    let name_off = pos.checked_add(CPIO_HDR as u64).ok_or(LoadError::Truncated)?;
    // 垫页几何（X-3c，与 cpio_walk/mkcpio/mkapp/bootparams 五点同口径）：
    // data_off 恒页对齐——demand 装载 delta 门的产链兑现面。
    let data_off = name_off
        .checked_add(namesize)
        .and_then(|v| v.checked_add(PAGE_SIZE - 1))
        .map(|v| v & !(PAGE_SIZE - 1));
    let data_end = data_off.and_then(|d| d.checked_add(filesize));
    let next = data_end
        .and_then(|e| e.checked_add(PAGE_SIZE - 1))
        .map(|v| v & !(PAGE_SIZE - 1));
    let (data_off, next) = match (data_off, next) {
        (Some(d), Some(n)) => (d, n),
        _ => return Err(LoadError::Truncated), // 恶意巨值溢出
    };
    if next > archive_len {
        return Err(LoadError::Truncated);
    }
    // 名字须在窗内（数据不必）。
    let name_rel_end = CPIO_HDR as u64 + namesize;
    if name_rel_end > window.len() as u64 {
        return Err(LoadError::Truncated);
    }
    let name_bytes = &window[CPIO_HDR..CPIO_HDR + namesize as usize];
    if name_bytes[namesize as usize - 1] != 0 {
        return Err(LoadError::BadField);
    }
    let name = match core::str::from_utf8(&name_bytes[..namesize as usize - 1]) {
        Ok(s) => s,
        Err(_) => return Err(LoadError::BadField),
    };
    if name == CPIO_TRAILER {
        return Ok(StepOutcome::End);
    }
    Ok(StepOutcome::Entry(CpioStep {
        name,
        mode,
        data_off,
        data_len: filesize,
        next_off: next,
    }))
}

// ==================== 符号链接（cpio 归档内的别名条目）====================
//
// 多入口程序（uubox：一份 ELF 顶二十几个命令）靠符号链接条目把每个命令名指到同
// 一份 ELF——条目 `mode` 带 `S_IFLNK`、数据 = 目标路径（不带 NUL）。本节只放
// **判定核**（宿主可测）：目标路径的词法解析、跟随链的状态机（跳数帽 = 环与悬
// 空链的出口）。查档与读链接内容的 IO 臂由消费方经 [`LinkStore`] 注入
// （berry-exec 的 VMO 实现、这里的测试内存实现）。

/// 链接跟随的跳数帽：超过即判找不到（POSIX `ELOOP` 语义）。
pub const SYMLINK_HOP_MAX: usize = 8;
/// 一条归档名的路径段数帽（词法解析的栈深；归档名 ≤ [`CPIO_SYMLINK_MAX`] 字节，
/// 单字符段最多 128 段，256 绰绰有余）。
const COMPONENT_MAX: usize = 256;

/// 是否为符号链接类型位（`S_IFLNK`）。
#[inline]
pub const fn mode_is_symlink(mode: u32) -> bool {
    (mode & CPIO_MODE_TYPE_MASK) == CPIO_MODE_LNK
}

/// 路径的非空段迭代：起止偏移（相对入参）。`a//b/` 与 `a/b` 同段。
fn components<'a>(path: &'a [u8]) -> impl Iterator<Item = (usize, usize)> + 'a {
    let mut rest = path;
    let mut base = 0usize;
    core::iter::from_fn(move || {
        while let Some(pos) = rest.iter().position(|&c| c == b'/') {
            if pos > 0 {
                let s = base;
                base += pos + 1;
                rest = &rest[pos + 1..];
                return Some((s, s + pos));
            }
            base += 1;
            rest = &rest[1..];
        }
        if rest.is_empty() {
            None
        } else {
            let s = base;
            let e = base + rest.len();
            rest = &[];
            Some((s, e))
        }
    })
}

/// 词法解析一跳：`link` 是链接自己的归档名（`bin/ls`），`target` 是链接内容
/// （`uubox`、`../bin/uubox`、`/bin/uubox`），解析出的归档名写进 `out`、回长度。
/// 绝对目标从归档根起算（队首 `/` 剥掉——归档名不带队首斜杠）；相对目标从链接
/// 所在目录起算；`.` 跳过、`..` 抵掉一段。目标空、含 NUL、`..` 回到根之上、解到
/// 根本身、名超出 `out`、段数超 [`COMPONENT_MAX`]——一律 `None`（坏链按找不到处
/// 理，零 panic）。纯词法：不查档、不看中间目录是否真是目录。
pub fn symlink_resolve(link: &[u8], target: &[u8], out: &mut [u8]) -> Option<usize> {
    if target.is_empty() || target.contains(&0) || link.contains(&0) {
        return None;
    }
    let mut stack = [(false, 0usize, 0usize); COMPONENT_MAX]; // (来自 target, 起, 止)
    let mut depth = 0usize;
    if target[0] != b'/' {
        // 链接所在目录 = link 去掉末段。
        let dir_end = link.iter().rposition(|&c| c == b'/').unwrap_or(0);
        for (s, e) in components(&link[..dir_end]) {
            if depth == COMPONENT_MAX {
                return None;
            }
            stack[depth] = (false, s, e);
            depth += 1;
        }
    }
    for (s, e) in components(target) {
        match &target[s..e] {
            b"." => {}
            b".." => {
                depth = depth.checked_sub(1)?;
            }
            _ => {
                if depth == COMPONENT_MAX {
                    return None;
                }
                stack[depth] = (true, s, e);
                depth += 1;
            }
        }
    }
    if depth == 0 {
        return None; // 解到根本身：根不是可拉起的条目
    }
    let mut w = 0usize;
    for (from_target, s, e) in &stack[..depth] {
        if w > 0 {
            if w >= out.len() {
                return None;
            }
            out[w] = b'/';
            w += 1;
        }
        let seg: &[u8] = if *from_target { &target[*s..*e] } else { &link[*s..*e] };
        if w + seg.len() > out.len() {
            return None;
        }
        out[w..w + seg.len()].copy_from_slice(seg);
        w += seg.len();
    }
    Some(w)
}

/// 一个归档条目的数据窗（跟随链上每一步的命中）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpioHit {
    pub mode: u32,
    pub data_off: u64,
    pub data_len: u64,
}

/// 跟随链的 IO 臂（消费方注入——判定核不碰 VMO）。
pub trait LinkStore {
    /// 按归档名查条目；无此名回 `None`。
    fn lookup(&mut self, name: &[u8]) -> Option<CpioHit>;
    /// 把符号链接条目的内容（目标路径）读进 `buf`，回字节长；读不出回 `None`。
    fn read_link(&mut self, hit: &CpioHit, buf: &mut [u8]) -> Option<usize>;
}

/// 跟随符号链接直到非链接条目，回终点的数据窗（归档内偏移与长度）。
/// `name` 是调用方要的名（`bin/ls`）；中途任一步查不到、读不出、目标坏、跳数
/// 超 [`SYMLINK_HOP_MAX`]（成环）——回 `None`。`work` 是三页暂存（两个名交替
/// 写、一个放链接内容），每格 ≥ [`CPIO_SYMLINK_MAX`] 字节。
pub fn resolve_link<S: LinkStore>(store: &mut S, name: &[u8], work: &mut [[u8; CPIO_SYMLINK_MAX]; 3]) -> Option<CpioHit> {
    let (names, link_tail) = work.split_at_mut(2);
    let (head, tail) = names.split_at_mut(1);
    let (even, odd): (&mut [u8], &mut [u8]) = (&mut head[0], &mut tail[0]);
    let linkbuf: &mut [u8] = &mut link_tail[0];
    enum Cur {
        Orig,
        Even(usize),
        Odd(usize),
    }
    let mut cur = Cur::Orig;
    for _ in 0..=SYMLINK_HOP_MAX {
        let hit = match cur {
            Cur::Orig => store.lookup(name)?,
            Cur::Even(n) => store.lookup(&even[..n])?,
            Cur::Odd(n) => store.lookup(&odd[..n])?,
        };
        if !mode_is_symlink(hit.mode) {
            return Some(hit);
        }
        if hit.data_len == 0 || hit.data_len as usize > linkbuf.len() {
            return None;
        }
        let n = store.read_link(&hit, linkbuf)?;
        if n == 0 || n > linkbuf.len() {
            return None;
        }
        cur = match cur {
            Cur::Orig => Cur::Even(symlink_resolve(name, &linkbuf[..n], even)?),
            Cur::Even(l) => Cur::Odd(symlink_resolve(&even[..l], &linkbuf[..n], odd)?),
            Cur::Odd(l) => Cur::Even(symlink_resolve(&odd[..l], &linkbuf[..n], even)?),
        };
    }
    None // 跳数到帽仍是链接：成环或链太深
}

// ==================== ELF64 头面（流式装载几何，G-eco-d d-1b） ====================
//
// std 镜像的装载跨度由 **p_memsz** 决定（RW 段 memsz = 文件字节 + 256KiB
// .bss 堆——实测 stdhello 0x41241），文件字节只占其中前端。本节从
// 「首页字节 + 声称的文件长」解析装载几何，段文件字节由消费端分块泵送。

/// ELF `p_flags` 权限位（ELF64 标准定义）。
pub const PF_X: u32 = 1 << 0;
pub const PF_W: u32 = 1 << 1;
pub const PF_R: u32 = 1 << 2;
pub const PT_DYNAMIC: u32 = 2;
pub const PT_INTERP: u32 = 3;

/// 一个 PT_LOAD 段的装载几何（文件字节位置 + 映射位置/长度 + ELF 权限位）。
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct SegHead {
    pub file_off: u64,
    pub vaddr: u64,
    pub filesz: u64,
    pub memsz: u64,
    /// ELF64 `p_flags`（`PF_R` / `PF_W` / `PF_X`，Wave 0 W0-6b 分段 W^X 依据）。
    pub flags: u32,
}

impl SegHead {
    #[inline]
    pub const fn is_exec(&self) -> bool {
        (self.flags & PF_X) != 0
    }

    #[inline]
    pub const fn is_write(&self) -> bool {
        (self.flags & PF_W) != 0
    }
}

/// 流式装载几何：入口 + 段表 + 三个推导量（全 checked，host 单测盖）。
#[derive(Debug, PartialEq)]
pub struct ElfHead {
    pub entry: u64,
    segs: [SegHead; MAX_SEGMENTS],
    count: usize,
    /// 映像最低 vaddr（vmar_map 基址 = `page_floor(image_min)`）。
    pub image_min: u64,
    /// 装载跨度 = max(vaddr + memsz) − image_min（**memsz 口径**：.bss
    /// 计入；页数 = `page_ceil(image_span)`）。
    pub image_span: u64,
    /// 文件侧下界 = max(file_off + filesz)：cpio 条目 data_len 须 ≥ 此值
    /// （泵送前一次性验明，不给截断留到半程）。
    pub file_len_min: u64,
    /// 首 PT_TLS 四元组（appspawn TLS 寄存器协议刀 2026-11-22）：装载侧
    /// 单源提取——`spawn_rootfs_elf` 经 `process_start` x6 描述符递内核、
    /// 子入口 x2..x5 落值，crt0 直读装配（`__ehdr_start` 自走查退役——
    /// X-4e 失败类灭绝）。`None` = 无 PT_TLS（等价哨兵缺席）。
    pub tls: Option<TlsSeg>,
}

/// PT_TLS 模板四元组（字段序 = 描述符序 = 入口 x2..x5 序）。
#[derive(Debug, PartialEq, Clone, Copy)]
pub struct TlsSeg {
    pub vaddr: u64,
    pub filesz: u64,
    pub memsz: u64,
    pub align: u64,
}

impl ElfHead {
    pub fn segments(&self) -> &[SegHead] {
        &self.segs[..self.count]
    }

    /// Wave 0 W0-6b：判断全部 PT_LOAD 段是否满足页不重叠且无单段同时 W+X，
    /// 满足时装载器可按段独立以严格 W^X（RX/RO/RW）映射，避免单 VMO 铺平混权。
    pub fn wx_segments_page_disjoint(&self) -> bool {
        let segs = self.segments();
        if segs.is_empty() {
            return false;
        }
        for i in 0..segs.len() {
            let a = &segs[i];
            if a.is_write() && a.is_exec() {
                return false;
            }
            let a_lo = page_floor(a.vaddr);
            let a_hi = page_ceil(a.vaddr.saturating_add(a.memsz));
            if a_hi <= a_lo {
                return false;
            }
            for b in &segs[i + 1..] {
                let b_lo = page_floor(b.vaddr);
                let b_hi = page_ceil(b.vaddr.saturating_add(b.memsz));
                if a_lo < b_hi && b_lo < a_hi {
                    return false;
                }
            }
        }
        true
    }

    /// 校验入口点 `e_entry` 必须落入至少一个具备 `PF_X` 执行权限的 `PT_LOAD` 段内。
    pub fn entry_in_exec_segment(&self) -> bool {
        self.segments().iter().any(|s| {
            s.is_exec()
                && self.entry >= s.vaddr
                && s.vaddr.checked_add(s.memsz).is_some_and(|end| self.entry < end)
        })
    }
}

const EM_AARCH64: u16 = 183;
const EM_X86_64: u16 = 62;

/// 设备侧严格 ELF64 防旁路门控（对账 `tools/mkapp/src/elf.rs`）：
/// 除 `elf_head` 几何检查外，强制拒收 `PT_DYNAMIC`/`PT_INTERP`、违 `W^X` 段或重叠页权限、
/// 以及 `e_entry` 落入非可执行段。
pub fn elf_head_strict(head: &[u8], file_len: u64) -> Result<ElfHead, LoadError> {
    elf_head_checked(head, file_len, EM_AARCH64)
}

/// Strict static x86-64 userspace ELF geometry. This is the virtual-address
/// view, not the EFI kernel loader: p_paddr and the EFI entry note are ignored.
/// This validates a plan, not process mappings, TLS setup or application rights.
pub fn elf_head_x86_user_strict(head: &[u8], file_len: u64) -> Result<ElfHead, LoadError> {
    elf_head_checked(head, file_len, EM_X86_64)
}

fn elf_head_checked(head: &[u8], file_len: u64, machine: u16) -> Result<ElfHead, LoadError> {
    let h = elf_head_for_machine(head, file_len, machine)?;
    let phoff = rd_u64(head, 32) as usize;
    let phnum = rd_u16(head, 56) as usize;
    for i in 0..phnum {
        let p = &head[phoff + i * 56..phoff + (i + 1) * 56];
        let p_type = rd_u32(p, 0);
        if p_type == PT_DYNAMIC || p_type == PT_INTERP {
            return Err(LoadError::NotSupported);
        }
        if machine == EM_X86_64 && p_type == 1 {
            let (offset, vaddr, align) = (rd_u64(p, 8), rd_u64(p, 16), rd_u64(p, 48));
            if align > 1 && (!align.is_power_of_two() || offset % align != vaddr % align) {
                return Err(LoadError::BadSegment);
            }
        }
    }
    if !h.wx_segments_page_disjoint() {
        return Err(LoadError::BadSegment);
    }
    let entry_valid = if machine == EM_X86_64 {
        h.segments().iter().any(|s| {
            s.is_exec() && h.entry.checked_sub(s.vaddr).is_some_and(|rel| rel < s.filesz)
        })
    } else {
        h.entry_in_exec_segment()
    };
    if !entry_valid {
        return Err(LoadError::BadField);
    }
    Ok(h)
}

/// 页底对齐（vmar_map 基址粒度）。
pub fn page_floor(v: u64) -> u64 {
    v & !(PAGE_SIZE - 1)
}

/// 页顶对齐（映射长度粒度）。
pub fn page_ceil(v: u64) -> u64 {
    v.checked_add(PAGE_SIZE - 1).map(|x| x & !(PAGE_SIZE - 1)).unwrap_or(u64::MAX)
}

/// 从镜像**首窗字节**（ehdr + 全部 phdr；首页 4KB 对真实 lld 产物绰绰
/// 有余——stdhello phnum=9）+ 声称的文件总长解析装载几何。
///
/// 与 [`elf_parse`] 的校验差异：段文件范围对 `file_len`（声称值）而非
/// 缓冲长度校验；另收两条装载端诚实面——`image_min ≥ 0x1000`（EL0 界，
/// [`USER_TOP`] 同源）与入口落在映像跨度内（跳飞 = 子进程自陷死，
/// 装载端拦下比运行期死诚实）。
pub fn elf_head(head: &[u8], file_len: u64) -> Result<ElfHead, LoadError> {
    elf_head_for_machine(head, file_len, EM_AARCH64)
}

fn elf_head_for_machine(head: &[u8], file_len: u64, machine: u16) -> Result<ElfHead, LoadError> {
    if head.len() < 64 {
        return Err(LoadError::Truncated);
    }
    if &head[..4] != b"\x7fELF" {
        return Err(LoadError::BadMagic);
    }
    if head[4] != 2 || head[5] != 1 || head[6] != 1 {
        return Err(LoadError::NotSupported);
    }
    if rd_u16(head, 16) != 2 {
        return Err(LoadError::NotSupported); // v1 只收 ET_EXEC
    }
    if rd_u16(head, 18) != machine {
        return Err(LoadError::NotSupported);
    }
    if machine == EM_X86_64 && (rd_u32(head, 20) != 1 || rd_u16(head, 52) != 64
        || rd_u64(head, 32) < 64 || !(1..=64).contains(&rd_u16(head, 56)))
    {
        return Err(LoadError::BadField);
    }
    let entry = rd_u64(head, 24);
    let phoff = rd_u64(head, 32) as usize;
    let phentsize = rd_u16(head, 54) as usize;
    let phnum = rd_u16(head, 56) as usize;
    if entry == 0 || phoff == 0 || phentsize != 56 {
        return Err(LoadError::NotSupported);
    }
    let phend = phoff.checked_add(phnum.checked_mul(56).ok_or(LoadError::NotSupported)?)
        .ok_or(LoadError::NotSupported)?;
    if phend > head.len() || (machine == EM_X86_64 && phend as u64 > file_len) {
        return Err(LoadError::Truncated); // phdr 越出首窗
    }
    let mut segs = [SegHead { file_off: 0, vaddr: 0, filesz: 0, memsz: 0, flags: 0 }; MAX_SEGMENTS];
    let mut count = 0usize;
    let mut image_min = u64::MAX;
    let mut image_max_end = 0u64;
    let mut file_len_min = 0u64;
    let mut tls: Option<TlsSeg> = None; // 首 PT_TLS 胜（appspawn TLS 寄存器协议刀）
    for i in 0..phnum {
        let p = &head[phoff + i * 56..phoff + (i + 1) * 56];
        if rd_u32(p, 0) == 7 && tls.is_none() {
            // PT_TLS（同 ELF64 phdr 布局：vaddr@16/filesz@32/memsz@40/align@48）。
            // 界检镜像 PT_LOAD 口径（vaddr 顶界 + filesz ≤ memsz + 溢出拒）——
            // 描述符把 crt0 模板拷贝引向野地址的面在装载端拦下。
            let v = rd_u64(p, 16);
            let fsz = rd_u64(p, 32);
            let msz = rd_u64(p, 40);
            let al = rd_u64(p, 48);
            let vend = v.checked_add(msz).ok_or(LoadError::BadSegment)?;
            if (fsz > msz) || vend > USER_TOP {
                return Err(LoadError::BadSegment);
            }
            tls = Some(TlsSeg { vaddr: v, filesz: fsz, memsz: msz, align: al });
            continue;
        }
        if rd_u32(p, 0) != 1 {
            continue; // 非 PT_LOAD
        }
        let flags = rd_u32(p, 4);
        let file_off = rd_u64(p, 8);
        let vaddr = rd_u64(p, 16);
        let filesz = rd_u64(p, 32);
        let memsz = rd_u64(p, 40);
        if memsz == 0 {
            continue; // 空 padding 段容忍
        }
        if count == MAX_SEGMENTS {
            return Err(LoadError::NotSupported);
        }
        let vend = vaddr.checked_add(memsz).ok_or(LoadError::BadSegment)?;
        let fend = file_off.checked_add(filesz).ok_or(LoadError::BadSegment)?;
        if filesz > memsz || vend > USER_TOP || vaddr < PAGE_SIZE {
            return Err(LoadError::BadSegment); // 含 EL0 下界检
        }
        if fend > file_len {
            return Err(LoadError::Truncated); // 声称的文件长盖不住段
        }
        segs[count] = SegHead { file_off, vaddr, filesz, memsz, flags };
        count += 1;
        image_min = image_min.min(vaddr);
        image_max_end = image_max_end.max(vend);
        file_len_min = file_len_min.max(fend);
    }
    if count == 0 {
        return Err(LoadError::NotSupported);
    }
    let image_span = image_max_end - image_min; // count>0 且各段已过界检，不溢出
    if entry < image_min || entry >= image_max_end {
        return Err(LoadError::BadField); // 入口在映像外 = 跳飞死，装载端拦
    }
    Ok(ElfHead { entry, segs, count, image_min, image_span, file_len_min, tls })
}

// ==================== ELF64 引导视图（V-0b 刀 2：BerryBoot 装载几何） ====================
//
// BerryBoot（EFI 引导应用）消费 KERNEL.ELF 的视角与用户态 spawn 完全不同：
// 引导链/QEMU `-kernel` 按 **p_paddr** 落物理内存（G-eco 四层实证），段
// VMA 高半（0xffffff80…）只是链接视图。本节出引导视图几何：逐 PT_LOAD
// 出 `paddr/filesz/memsz`（filesz < memsz 尾部 = .bss，装载端清零覆盖）+
// 入口——[`elf_parse`]/[`elf_head`] 的用户几何检查零改动，两视图并存。

/// 一个 PT_LOAD 段的引导装载几何：文件字节位置 + **物理**装载位置/长度。
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct BootSeg {
    pub file_off: u64,
    pub paddr: u64,
    pub filesz: u64,
    pub memsz: u64,
}

/// 引导视图镜像：入口（物理口径）+ PT_LOAD 段（paddr 几何）。
#[derive(Debug, PartialEq)]
pub struct BootElf {
    pub entry: u64,
    segs: [BootSeg; MAX_SEGMENTS],
    count: usize,
}

impl BootElf {
    pub fn segments(&self) -> &[BootSeg] {
        &self.segs[..self.count]
    }

    /// 段集合的物理覆盖窗 `[base, top)`（V-0b 刀 3）：base = 最小 paddr，
    /// top = max(paddr+memsz) **页对齐上取整**——装载端一次 `AllocatePages`
    /// 认领整窗（段间缝隙一并拿下：段可共享页/有缝，逐段认领会撞页冲突；
    /// 缝隙随后统一清零，与 QEMU `-kernel` 直加载的「零 RAM 起步」对齐）。
    /// 空（count==0）/ 溢出恒 None（敌意位不 panic——同 crate 契约；引导
    /// 镜像必有段，装载端把 None 当解析失败面处理）。
    pub fn span(&self) -> Option<(u64, u64)> {
        let segs = self.segments();
        let base = segs.iter().map(|s| s.paddr).min()?;
        let mut end: u64 = base;
        for s in segs {
            end = end.max(s.paddr.checked_add(s.memsz)?);
        }
        Some((base, end.checked_add(0xFFF)? & !0xFFF))
    }
}

/// 解析 ELF64 LE / ET_EXEC / AArch64 镜像的**引导装载几何**（p_paddr 口径，
/// V-0b 刀 2）。
///
/// 与 [`elf_parse`] 的校验差异：界检从用户半（`vaddr+memsz ≤ USER_TOP`）换
/// 成物理 DRAM 窗——调用方传入平台窗 `[phys_base, phys_top)`（BerryBoot =
/// QEMU virt `-m 128M` ⇒ `[0x4000_0000, 0x4800_0000)`），段 paddr 出窗 =
/// [`LoadError::BadSegment`] 诚实拒；入口须落在某段 `[paddr, paddr+memsz)`
/// 内（跳飞 = 引导链死，装载端拦比运行期死诚实——[`elf_head`] 入口检同族）。
/// 文件范围对**缓冲长度**校验（整档已在内存，与 `elf_parse` 同形；区别于
/// `elf_head` 的「对声称长度校验」流式面）。
pub fn boot_parse(elf: &[u8], phys_base: u64, phys_top: u64) -> Result<BootElf, LoadError> {
    boot_parse_inner(elf, phys_base, phys_top, None)
}

/// Plan a static x86-64 boot image with a separately supplied EFI entry.
/// The caller must obtain `efi_entry` from the trusted boot contract, never
/// from the legacy 32-bit PVH entry. This validates geometry, not CPU mode,
/// firmware memory ownership, code authenticity or readiness to jump.
/// The physical window has page-aligned ends; round the returned span start
/// down to a page boundary before attempting a firmware allocation.
pub fn boot_parse_x86_efi(
    elf: &[u8], phys_base: u64, phys_top: u64, efi_entry: u64,
) -> Result<BootElf, LoadError> {
    boot_parse_inner(elf, phys_base, phys_top, Some(efi_entry))
}

/// Reparse the same ELF source and stage its load window into caller-owned RAM.
/// `base` must be the page floor of the smallest load address and `output`
/// must cover exactly the page-rounded span. The caller owns allocation and
/// must pass memory it can safely write. Errors leave `output` unchanged.
/// Returns the validated plan; it does not invoke firmware or transfer control.
pub fn boot_stage_x86_efi(
    elf: &[u8], base: u64, output: &mut [core::mem::MaybeUninit<u8>], efi_entry: u64,
) -> Result<BootElf, LoadError> {
    let top = base.checked_add(output.len() as u64).ok_or(LoadError::BadSegment)?;
    let plan = boot_parse_x86_efi(elf, base, top, efi_entry)?;
    let (first, end) = plan.span().ok_or(LoadError::BadSegment)?;
    if first & !0xfff != base || end != top {
        return Err(LoadError::BadSegment);
    }

    // Before the first write: parsing validated all source ranges, all
    // destination memory ranges, and the absence of overlapping segments.
    // Therefore the usize conversions fit the lengths of the two slices.
    output.fill(core::mem::MaybeUninit::new(0));
    for seg in plan.segments() {
        let src = seg.file_off as usize;
        let dst = (seg.paddr - base) as usize;
        let len = seg.filesz as usize;
        for (slot, byte) in output[dst..dst + len].iter_mut().zip(&elf[src..src + len]) {
            slot.write(*byte);
        }
    }
    Ok(plan)
}

fn boot_parse_inner(
    elf: &[u8], phys_base: u64, phys_top: u64, efi_entry: Option<u64>,
) -> Result<BootElf, LoadError> {
    let x86_efi = efi_entry.is_some();
    if x86_efi && (elf.len() > 32 * 1024 * 1024 || phys_base >= phys_top
        || (phys_base | phys_top) & 0xfff != 0)
    {
        return Err(LoadError::BadField);
    }
    if elf.len() < 64 {
        return Err(LoadError::Truncated);
    }
    if &elf[..4] != b"\x7fELF" {
        return Err(LoadError::BadMagic);
    }
    if elf[4] != 2 || elf[5] != 1 || elf[6] != 1 {
        return Err(LoadError::NotSupported);
    }
    if rd_u16(elf, 16) != 2 {
        return Err(LoadError::NotSupported); // v1 只收 ET_EXEC
    }
    if rd_u16(elf, 18) != if x86_efi { 62 } else { 183 } {
        return Err(LoadError::NotSupported);
    }
    let legacy_entry = rd_u64(elf, 24);
    let entry = efi_entry.unwrap_or(legacy_entry);
    if x86_efi && entry == legacy_entry {
        return Err(LoadError::BadField);
    }
    let phoff = rd_u64(elf, 32) as usize;
    let phentsize = rd_u16(elf, 54) as usize;
    let phnum = rd_u16(elf, 56) as usize;
    if entry == 0 || phoff == 0 || phentsize != 56
        || (x86_efi && (phoff < 64 || phnum > 64 || rd_u32(elf, 20) != 1 || rd_u16(elf, 52) != 64))
    {
        return Err(LoadError::NotSupported);
    }
    let phend = phoff.checked_add(phnum.checked_mul(56).ok_or(LoadError::NotSupported)?)
        .ok_or(LoadError::NotSupported)?;
    if phend > elf.len() {
        return Err(LoadError::Truncated);
    }
    let mut segs = [BootSeg { file_off: 0, paddr: 0, filesz: 0, memsz: 0 }; MAX_SEGMENTS];
    let mut count = 0usize;
    let mut executable_entry = false;
    for i in 0..phnum {
        let p = &elf[phoff + i * 56..phoff + (i + 1) * 56];
        let kind = rd_u32(p, 0);
        if x86_efi && matches!(kind, 2 | 3) { // PT_DYNAMIC / PT_INTERP
            return Err(LoadError::NotSupported);
        }
        if kind != 1 {
            continue; // 非 PT_LOAD（GNU_STACK/PT_NOTE 等对装载无语义）
        }
        let file_off = rd_u64(p, 8);
        let paddr = rd_u64(p, 24); // p_paddr：引导装载口径（VMA 是链接视图）
        let filesz = rd_u64(p, 32);
        let memsz = rd_u64(p, 40);
        if x86_efi && filesz > memsz {
            return Err(LoadError::BadSegment);
        }
        if memsz == 0 {
            continue; // 空 padding 段容忍
        }
        if count == MAX_SEGMENTS {
            return Err(LoadError::NotSupported); // 段帽：诚实拒
        }
        let pend = paddr.checked_add(memsz).ok_or(LoadError::BadSegment)?;
        let fend = file_off.checked_add(filesz).ok_or(LoadError::BadSegment)?;
        if filesz > memsz || paddr < phys_base || pend > phys_top {
            return Err(LoadError::BadSegment); // 含 DRAM 窗界检
        }
        if fend > elf.len() as u64 {
            return Err(LoadError::Truncated); // 段文件字节越出整档
        }
        if x86_efi {
            let align = rd_u64(p, 48);
            if rd_u64(p, 16) != paddr
                || (align > 1 && (!align.is_power_of_two() || paddr % align != file_off % align))
                || segs[..count].iter().any(|s| s.paddr < pend && paddr < s.paddr + s.memsz)
            {
                return Err(LoadError::BadSegment);
            }
            executable_entry |= rd_u32(p, 4) & 1 != 0 && entry >= paddr && entry - paddr < filesz;
        }
        segs[count] = BootSeg { file_off, paddr, filesz, memsz };
        count += 1;
    }
    if count == 0 {
        return Err(LoadError::NotSupported); // 无 PT_LOAD = 无可装载内容
    }
    // 入口须落在某段物理跨度内（各段 pend 已过窗检，加法不溢出）。
    let entry_covered = if x86_efi {
        executable_entry
    } else {
        segs[..count].iter().any(|s| entry >= s.paddr && entry < s.paddr + s.memsz)
    };
    if !entry_covered {
        return Err(LoadError::BadField); // 入口在装载映像外 = 跳飞死
    }
    Ok(BootElf { entry, segs, count })
}

// ==================== host 单元测试（AI 测试友好化：解析面不依赖 QEMU） ====================

#[cfg(test)]
mod tests {
    use super::*;

    // ---- 测试侧构造器：手搭 newc / ELF 字节 ----

    fn hex8(mut v: u64) -> [u8; 8] {
        let mut s = [0u8; 8];
        for i in (0..8).rev() {
            s[i] = match v & 0xF {
                d @ 0..=9 => b'0' + d as u8,
                d => b'A' + d as u8 - 10,
            };
            v >>= 4;
        }
        s
    }

    fn cpio_entry(name: &str, data: &[u8], ino: u64) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"070701");
        for v in [ino, 0o100755, 0, 0, 1, 0, data.len() as u64, 0, 0, 0, 0,
                  name.len() as u64 + 1, 0] {
            out.extend_from_slice(&hex8(v));
        }
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        while out.len() % PAGE_SIZE as usize != 0 {
            out.push(0);
        }
        out.extend_from_slice(data);
        while out.len() % PAGE_SIZE as usize != 0 {
            out.push(0);
        }
        out
    }

    fn cpio_archive(items: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, (n, d)) in items.iter().enumerate() {
            out.extend_from_slice(&cpio_entry(n, d, i as u64 + 1));
        }
        out.extend_from_slice(&cpio_entry(CPIO_TRAILER, b"", 0));
        out
    }

    fn phdr(ptype: u32, offset: u64, vaddr: u64, filesz: u64, memsz: u64) -> Vec<u8> {
        let mut p = vec![0u8; 56];
        p[0..4].copy_from_slice(&ptype.to_le_bytes());
        p[4..8].copy_from_slice(&5u32.to_le_bytes()); // p_flags RX
        p[8..16].copy_from_slice(&offset.to_le_bytes());
        p[16..24].copy_from_slice(&vaddr.to_le_bytes());
        p[32..40].copy_from_slice(&filesz.to_le_bytes());
        p[40..48].copy_from_slice(&memsz.to_le_bytes());
        p
    }

    fn ehdr(phoff: u64, phnum: u16, phdrs: &[u8], e_type: u16, machine: u16) -> Vec<u8> {
        let mut e = vec![0u8; 64];
        e[..4].copy_from_slice(b"\x7fELF");
        e[4] = 2; e[5] = 1; e[6] = 1; // 64 / LE / version
        e[16..18].copy_from_slice(&e_type.to_le_bytes());
        e[18..20].copy_from_slice(&machine.to_le_bytes());
        e[24..32].copy_from_slice(&0x1000u64.to_le_bytes()); // e_entry
        e[32..40].copy_from_slice(&phoff.to_le_bytes());
        e[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
        e[56..58].copy_from_slice(&phnum.to_le_bytes());
        let mut out = e;
        out.extend_from_slice(phdrs);
        out
    }

    fn elf_one_load(content: &[u8], memsz: u64) -> Vec<u8> {
        // 单 PT_LOAD @0x1000 内嵌整个文件（标准形态：首段含 ehdr/phdr +
        // 内容，p_offset=0）。filesz = 文件全长。
        let total = 64 + 56 + content.len();
        let p = phdr(1, 0, 0x1000, total as u64, memsz);
        let mut f = ehdr(64, 1, &p, 2, 183);
        f.extend_from_slice(content);
        f
    }

    fn x86_user_file(phdrs: &[u8]) -> Vec<u8> {
        let mut f = ehdr(64, (phdrs.len() / 56) as u16, phdrs, 2, EM_X86_64);
        f[20..24].copy_from_slice(&1u32.to_le_bytes());
        f[52..54].copy_from_slice(&64u16.to_le_bytes());
        f
    }

    #[test]
    fn x86_user_geometry_is_opt_in_and_uses_vaddr() {
        let mut p = phdr(1, 0, 0x1000, 120, 8192);
        p[24..32].copy_from_slice(&0x90000u64.to_le_bytes());
        let elf = x86_user_file(&p);
        let plan = elf_head_x86_user_strict(&elf, elf.len() as u64).unwrap();
        assert_eq!((plan.entry, plan.image_min, plan.image_span), (0x1000, 0x1000, 8192));
        assert_eq!(elf_head_strict(&elf, elf.len() as u64), Err(LoadError::NotSupported));
        assert_eq!(elf_head_x86_user_strict(&elf, 119), Err(LoadError::Truncated));
        let mut arm = elf;
        arm[18..20].copy_from_slice(&EM_AARCH64.to_le_bytes());
        assert!(elf_head_strict(&arm, arm.len() as u64).is_ok());
        assert_eq!(elf_head_x86_user_strict(&arm, arm.len() as u64), Err(LoadError::NotSupported));
    }

    #[test]
    fn x86_user_requires_file_backed_entry_and_consistent_alignment() {
        let mut p = phdr(1, 0, 0x1000, 120, 8192);
        let mut elf = x86_user_file(&p);
        elf[24..32].copy_from_slice(&0x1080u64.to_le_bytes());
        assert_eq!(elf_head_x86_user_strict(&elf, elf.len() as u64), Err(LoadError::BadField));
        p[48..56].copy_from_slice(&8192u64.to_le_bytes());
        let elf = x86_user_file(&p);
        assert_eq!(elf_head_x86_user_strict(&elf, elf.len() as u64), Err(LoadError::BadSegment));
    }

    #[test]
    fn x86_user_rejects_wx_shared_pages_and_dynamic_program_headers() {
        let mut p = phdr(1, 0, 0x1000, 120, 4096);
        p[4] = 7;
        let elf = x86_user_file(&p);
        assert_eq!(elf_head_x86_user_strict(&elf, elf.len() as u64), Err(LoadError::BadSegment));
        p[4] = 5;
        let shared = phdr(1, 0, 0x1800, 0, 2);
        let elf = x86_user_file(&[p.as_slice(), &shared].concat());
        assert_eq!(elf_head_x86_user_strict(&elf, elf.len() as u64), Err(LoadError::BadSegment));
        let interp = phdr(PT_INTERP, 0, 0, 0, 0);
        let elf = x86_user_file(&[p.as_slice(), &interp].concat());
        assert_eq!(elf_head_x86_user_strict(&elf, elf.len() as u64), Err(LoadError::NotSupported));
    }

    // ---- cpio 面 ----

    #[test]
    fn cpio_empty_and_zero_tail_end_cleanly() {
        assert_eq!(cpio_walk(b"").count(), 0);
        assert_eq!(cpio_walk(&[0u8; 64]).count(), 0); // 页垫零
    }

    #[test]
    fn cpio_single_entry_roundtrip() {
        let arc = cpio_archive(&[("bin/hello", b"ABC")]);
        let got: Vec<_> = cpio_walk(&arc).collect();
        assert_eq!(got.len(), 1);
        let e = got[0].as_ref().unwrap();
        assert_eq!((e.name, e.data), ("bin/hello", &b"ABC"[..]));
    }

    #[test]
    fn cpio_trailer_terminates_and_ignores_tail() {
        let mut arc = cpio_archive(&[("a", b"x")]);
        arc.extend_from_slice(&cpio_entry("after", b"?", 9)); // trailer 后的垃圾不看
        arc.extend_from_slice(&[0u8; 8]);
        assert_eq!(cpio_walk(&arc).count(), 1);
    }

    #[test]
    fn cpio_odd_name_and_data_alignment() {
        // 名 2B（奇）+ 数据 5B（非 4 倍）→ 两 entry 均可读回。
        let arc = cpio_archive(&[("a", b"12345"), ("b", b"67")]);
        let got: Vec<_> = cpio_walk(&arc).map(|e| e.unwrap()).collect();
        assert_eq!(got[0].data, b"12345");
        assert_eq!(got[1].data, b"67");
    }

    #[test]
    fn cpio_bad_magic() {
        let mut arc = cpio_archive(&[("a", b"x")]);
        arc[0] = b'9';
        assert_eq!(cpio_walk(&arc).next(), Some(Err(LoadError::BadMagic)));
    }

    #[test]
    fn cpio_magic_crc_variant_accepted() {
        let mut arc = cpio_archive(&[("a", b"x")]);
        arc[5] = b'2'; // 070702（CRC 变体）收
        assert!(cpio_walk(&arc).next().unwrap().is_ok());
    }

    #[test]
    fn cpio_namesize_lie_truncated() {
        let mut arc = cpio_archive(&[("a", b"x")]);
        // namesize 字段 @6+11*8=94，改成 0x3000 撒谎——垫页几何下档长
        // = 条目页倍数和，谎须越过档尾才截断（小于页垫的谎被垫吸收）。
        arc[94..102].copy_from_slice(&hex8(0x3000));
        assert_eq!(cpio_walk(&arc).next(), Some(Err(LoadError::Truncated)));
    }

    #[test]
    fn cpio_filesize_lie_truncated() {
        let mut arc = cpio_archive(&[("a", b"x")]);
        arc[54..62].copy_from_slice(&hex8(1 << 20));
        assert_eq!(cpio_walk(&arc).next(), Some(Err(LoadError::Truncated)));
    }

    #[test]
    fn cpio_nonzero_garbage_tail_truncated() {
        // 无 trailer、非零残尾（手搭单 entry 不加 trailer——cpio_archive 会补）。
        let mut arc = cpio_entry("a", b"x", 1);
        arc.extend_from_slice(b"garbage!!");
        assert_eq!(cpio_walk(&arc).last(), Some(Err(LoadError::Truncated)));
    }

    #[test]
    fn cpio_name_missing_nul_bad_field() {
        let mut a = cpio_archive(&[("a", b"x")]);
        a[111] = b'z'; // 名 = "a\0"（namesize 2），NUL 位改非零
        assert_eq!(cpio_walk(&a).next(), Some(Err(LoadError::BadField)));
    }

    #[test]
    fn cpio_hostile_huge_filesize_no_panic() {
        let mut arc = cpio_archive(&[("a", b"x")]);
        arc[54..62].copy_from_slice(&hex8(u64::MAX)); // 溢出面：不许 panic
        assert_eq!(cpio_walk(&arc).next(), Some(Err(LoadError::Truncated)));
    }

    #[test]
    fn cpio_hostile_huge_namesize_no_panic() {
        let mut arc = cpio_archive(&[("a", b"x")]);
        arc[94..102].copy_from_slice(&hex8(u64::MAX));
        assert_eq!(cpio_walk(&arc).next(), Some(Err(LoadError::Truncated)));
    }

    #[test]
    fn cpio_hex_garbage_bad_field() {
        let mut arc = cpio_archive(&[("a", b"x")]);
        arc[61] = b'x'; // filesize 字段（54..62）末位非 hex
        assert_eq!(cpio_walk(&arc).next(), Some(Err(LoadError::BadField)));
    }

    #[test]
    fn cpio_empty_file_entry() {
        let arc = cpio_archive(&[("dir/", b"")]);
        let e = cpio_walk(&arc).next().unwrap().unwrap();
        assert_eq!((e.name, e.data), ("dir/", &b""[..]));
    }

    // ---- ELF 面 ----

    #[test]
    fn elf_minimal_single_load() {
        let f = elf_one_load(b"CODE", 0x1000);
        let img = elf_parse(&f).unwrap();
        assert_eq!(img.entry, 0x1000);
        assert_eq!(img.segments().len(), 1);
        let s = &img.segments()[0];
        assert_eq!((s.vaddr, s.memsz), (0x1000, 0x1000));
        assert_eq!(s.data.len(), f.len()); // filesz = 文件全长（首段含头）
        assert_eq!(&s.data[..4], b"\x7fELF"); // 头在段首（标准形态）
        assert_eq!(&s.data[120..], b"CODE"); // 内容紧随 phdr
    }

    #[test]
    fn elf_bss_memsz_tail_beyond_filesz_ok() {
        let f = elf_one_load(b"AB", 0x3000); // memsz 3 页，filesz 68B
        let img = elf_parse(&f).unwrap();
        assert_eq!(img.segments()[0].memsz, 0x3000);
    }

    #[test]
    fn elf_truncated_under_ehdr() {
        assert_eq!(elf_parse(&[0u8; 63]), Err(LoadError::Truncated));
    }

    #[test]
    fn elf_bad_magic() {
        let mut f = elf_one_load(b"C", 0x1000);
        f[0] = 0x7e;
        assert_eq!(elf_parse(&f), Err(LoadError::BadMagic));
    }

    #[test]
    fn elf_32bit_class_not_supported() {
        let mut f = elf_one_load(b"C", 0x1000);
        f[4] = 1;
        assert_eq!(elf_parse(&f), Err(LoadError::NotSupported));
    }

    #[test]
    fn elf_dyn_not_supported() {
        let p = phdr(1, 0, 0x1000, 8, 0x1000);
        let f = ehdr(64, 1, &p, 3, 183); // ET_DYN
        assert_eq!(elf_parse(&f), Err(LoadError::NotSupported));
    }

    #[test]
    fn elf_wrong_machine_not_supported() {
        let p = phdr(1, 0, 0x1000, 8, 0x1000);
        let f = ehdr(64, 1, &p, 2, 62); // EM_X86_64
        assert_eq!(elf_parse(&f), Err(LoadError::NotSupported));
    }

    #[test]
    fn elf_unaligned_vaddr_accepted_parser() {
        // 真实 ld 形态（rust-lld RO 段 vaddr=0x10c0）：off ≡ vaddr (mod align)
        // 即合法——解析器收，页对齐由消费端页铺平消化（svcmgr spawn_elf）。
        let p = phdr(1, 0x80, 0x1080, 8, 0x1000);
        let mut f = ehdr(64, 1, &p, 2, 183);
        f.extend_from_slice(&[0u8; 0x88]);
        let img = elf_parse(&f).unwrap();
        assert_eq!(img.segments()[0].vaddr, 0x1080);
    }

    #[test]
    fn elf_filesz_over_memsz_bad_segment() {
        let p = phdr(1, 0, 0x1000, 0x2000, 0x1000);
        let f = ehdr(64, 1, &p, 2, 183);
        assert_eq!(elf_parse(&f), Err(LoadError::BadSegment));
    }

    #[test]
    fn elf_vaddr_over_user_top_bad_segment() {
        let p = phdr(1, 0, 1 << 39, 8, 0x1000);
        let f = ehdr(64, 1, &p, 2, 183);
        assert_eq!(elf_parse(&f), Err(LoadError::BadSegment));
    }

    #[test]
    fn elf_segment_beyond_file_truncated() {
        let p = phdr(1, 0x100, 0x1000, 0x1000, 0x1000); // offset 越文件尾
        let f = ehdr(64, 1, &p, 2, 183);
        assert_eq!(elf_parse(&f), Err(LoadError::Truncated));
    }

    #[test]
    fn elf_non_load_phdrs_skipped() {
        // PT_NOTE(4) + PT_LOAD：只出 1 段。
        let mut ph = phdr(4, 0, 0, 0x20, 0x20);
        ph.extend_from_slice(&phdr(1, 0, 0x1000, 8, 0x1000));
        let f = ehdr(64, 2, &ph, 2, 183);
        let img = elf_parse(&f).unwrap();
        assert_eq!(img.segments().len(), 1);
    }

    #[test]
    fn elf_multi_load_ordered() {
        let mut ph = phdr(1, 0, 0x1000, 0x10, 0x1000);
        ph.extend_from_slice(&phdr(1, 0x10, 0x2000, 0x10, 0x2000));
        let mut f = ehdr(64, 2, &ph, 2, 183);
        f.extend_from_slice(&[0u8; 0x20]); // 补段文件字节
        let img = elf_parse(&f).unwrap();
        assert_eq!(img.segments().len(), 2);
        assert_eq!(img.segments()[1].vaddr, 0x2000);
    }

    #[test]
    fn elf_too_many_loads_not_supported() {
        let mut ph = Vec::new();
        for i in 0..=MAX_SEGMENTS {
            ph.extend_from_slice(&phdr(1, 0, 0x1000 + (i as u64) * 0x1000, 8, 0x1000));
        }
        let f = ehdr(64, (MAX_SEGMENTS + 1) as u16, &ph, 2, 183);
        assert_eq!(elf_parse(&f), Err(LoadError::NotSupported));
    }

    #[test]
    fn elf_no_load_not_supported() {
        let p = phdr(4, 0, 0, 0x20, 0x20); // 只有 PT_NOTE
        let f = ehdr(64, 1, &p, 2, 183);
        assert_eq!(elf_parse(&f), Err(LoadError::NotSupported));
    }

    // ---- cpio 步进面（d-1b：流式消费几何） ----

    /// 以固定窗宽驱动 `cpio_step` 走完整个归档（模拟 svcmgr 的 vmo_read 开窗）。
    fn step_drive(arc: &[u8], win: usize) -> Vec<(String, Vec<u8>)> {
        let mut pos = 0u64;
        let mut out = Vec::new();
        while pos < arc.len() as u64 {
            let end = (pos + win as u64).min(arc.len() as u64) as usize;
            let w = &arc[pos as usize..end];
            match cpio_step(w, pos, arc.len() as u64).unwrap() {
                StepOutcome::End => break,
                StepOutcome::Entry(s) => {
                    out.push((
                        s.name.to_string(),
                        arc[s.data_off as usize..(s.data_off + s.data_len) as usize].to_vec(),
                    ));
                    pos = s.next_off;
                }
            }
        }
        out
    }

    #[test]
    fn cpio_step_equivalent_to_walk() {
        // 窗宽取最小可靠值（头 110 + 名 ≤ 56 有余）；奇名/奇数据逼出对齐路径。
        let mut arc = cpio_archive(&[("bin/hello", b"12345"), ("b", b"67"), ("dir/", b"")]);
        arc.extend_from_slice(&[0u8; 16]); // 页垫零尾（trailer 后不看，但驱动器会撞到）
        let via_step = step_drive(&arc, 160);
        let via_walk: Vec<_> = cpio_walk(&arc)
            .map(|e| (e.unwrap().name.to_string(), e.unwrap().data.to_vec()))
            .collect();
        assert_eq!(via_step, via_walk);
        assert_eq!(via_step.len(), 3);
    }

    #[test]
    fn cpio_step_geometry_arithmetic() {
        // "bin/hello"（9B+NUL=10）：name_off=110 → data_off=align_page(120)
        // =4096（X-3c 垫页：data_off 恒页对齐——demand 装载 delta 门），
        // 数据 4B → next=align_page(4100)=8192。
        let arc = cpio_archive(&[("bin/hello", b"ABCD")]);
        match cpio_step(&arc, 0, arc.len() as u64).unwrap() {
            StepOutcome::Entry(s) => {
                assert_eq!(s.name, "bin/hello");
                assert_eq!(s.data_off % PAGE_SIZE, 0);
                assert_eq!((s.data_off, s.data_len, s.next_off), (4096, 4, 8192));
            }
            _ => panic!("expected entry"),
        }
    }

    #[test]
    fn cpio_step_data_offsets_page_aligned() {
        // X-3c 产链契约：多形态条目（奇名/短名/恰页长数据/跨页数据）全档
        // 步进，每条 data_off 页对齐 + 数据逐字节在位（走查器与 mkcpio
        // 垫页几何互锁——任一侧漂移必炸此锚）。
        let items: &[(&str, &[u8])] = &[
            ("a", b"x"),
            ("bin/hexyl-ish-long-name", &[7u8; 4095]),
            ("dir/", b""),
            ("bb", &[9u8; 8192]),
        ];
        let arc = cpio_archive(items);
        let mut pos = 0u64;
        let mut seen = 0;
        while pos < arc.len() as u64 {
            let w = &arc[pos as usize..];
            match cpio_step(w, pos, arc.len() as u64).unwrap() {
                StepOutcome::End => break,
                StepOutcome::Entry(s) => {
                    assert_eq!(s.data_off % PAGE_SIZE, 0, "data_off 须页对齐");
                    let (_, want) = items[seen];
                    assert_eq!(
                        &arc[s.data_off as usize..(s.data_off + s.data_len) as usize],
                        want,
                        "数据漂移 @ {}",
                        s.name
                    );
                    seen += 1;
                    pos = s.next_off;
                }
            }
        }
        assert_eq!(seen, items.len());
    }

    #[test]
    fn cpio_step_data_need_not_be_in_window() {
        // 流式本义：4KiB 数据、窗只开 128B——几何照常出，数据偏移可信。
        let arc = cpio_archive(&[("big", &[7u8; 4096])]);
        let w = &arc[..128];
        match cpio_step(w, 0, arc.len() as u64).unwrap() {
            StepOutcome::Entry(s) => {
                assert_eq!(s.name, "big");
                assert_eq!(s.data_len, 4096);
                assert_eq!(&arc[s.data_off as usize..][..8], &[7u8; 8]);
            }
            _ => panic!("expected entry"),
        }
    }

    #[test]
    fn cpio_step_trailer_is_end() {
        let arc = cpio_archive(&[("a", b"x")]);
        // 手进到 trailer 头位置（单条目 next）。
        let first = match cpio_step(&arc, 0, arc.len() as u64).unwrap() {
            StepOutcome::Entry(s) => s.next_off,
            _ => panic!("expected entry"),
        };
        let w = &arc[first as usize..];
        assert_eq!(cpio_step(w, first, arc.len() as u64).unwrap(), StepOutcome::End);
    }

    #[test]
    fn cpio_step_zero_tail_end_nonzero_truncated() {
        // 无 trailer：数据后直接页垫零 → 零尾干净结束；非零残尾 = 截断。
        let mut arc = cpio_entry("a", b"x", 1);
        let entry_end = arc.len() as u64;
        arc.extend_from_slice(&[0u8; 32]);
        let w = &arc[entry_end as usize..];
        assert_eq!(cpio_step(w, entry_end, arc.len() as u64).unwrap(), StepOutcome::End);
        let nz: Vec<u8> = [1u8; 40].to_vec();
        assert_eq!(
            cpio_step(&nz, 0, nz.len() as u64),
            Err(LoadError::Truncated)
        );
    }

    #[test]
    fn cpio_step_window_too_small_for_header_truncated() {
        let arc = cpio_archive(&[("a", b"x")]);
        // 尾 ≥ 110 但窗只 64B：消费端窗太窄（区别于归档截断，同错误面诚实拒）。
        assert_eq!(cpio_step(&arc[..64], 0, arc.len() as u64), Err(LoadError::Truncated));
    }

    #[test]
    fn cpio_step_name_beyond_window_truncated() {
        let arc = cpio_archive(&[("bin/hello", b"x")]);
        // 窗到 111B：头 110 全在，名（10B）只盖 1B。
        assert_eq!(cpio_step(&arc[..111], 0, arc.len() as u64), Err(LoadError::Truncated));
    }

    #[test]
    fn cpio_step_pos_at_or_beyond_end_truncated() {
        let arc = cpio_archive(&[("a", b"x")]);
        assert_eq!(cpio_step(&arc, arc.len() as u64, arc.len() as u64), Err(LoadError::Truncated));
        assert_eq!(cpio_step(&arc, arc.len() as u64 + 8, arc.len() as u64), Err(LoadError::Truncated));
    }

    #[test]
    fn cpio_step_next_beyond_archive_truncated() {
        let mut arc = cpio_archive(&[("a", b"x")]);
        arc[54..62].copy_from_slice(&hex8(1 << 20)); // filesize 撒谎：next 越归档
        assert_eq!(cpio_step(&arc, 0, arc.len() as u64), Err(LoadError::Truncated));
    }

    #[test]
    fn cpio_step_hostile_huge_filesize_no_panic() {
        let mut arc = cpio_archive(&[("a", b"x")]);
        arc[54..62].copy_from_slice(&hex8(u64::MAX)); // 溢出面：不许 panic
        assert_eq!(cpio_step(&arc, 0, arc.len() as u64), Err(LoadError::Truncated));
    }

    #[test]
    fn cpio_step_hostile_huge_namesize_no_panic() {
        let mut arc = cpio_archive(&[("a", b"x")]);
        arc[94..102].copy_from_slice(&hex8(u64::MAX));
        assert_eq!(cpio_step(&arc, 0, arc.len() as u64), Err(LoadError::Truncated));
    }

    #[test]
    fn cpio_step_bad_magic_and_bad_field_parity() {
        let mut arc = cpio_archive(&[("a", b"x")]);
        arc[0] = b'9';
        assert_eq!(cpio_step(&arc, 0, arc.len() as u64), Err(LoadError::BadMagic));
        let mut arc = cpio_archive(&[("a", b"x")]);
        arc[111] = b'z'; // 名尾 NUL 位破坏
        assert_eq!(cpio_step(&arc, 0, arc.len() as u64), Err(LoadError::BadField));
    }

    // ---- ELF 头面（d-1b：流式装载几何） ----

    #[test]
    fn elf_head_stdhello_shape_geometry() {
        // stdhello 形态浓缩：RX/R/RW 三段，RW 段 memsz 远超 filesz（.bss 堆）。
        let mut ph = phdr(1, 0, 0x200000, 0x8000, 0x8000);
        ph.extend_from_slice(&phdr(1, 0x8000, 0x208000, 0x1000, 0x1000));
        ph.extend_from_slice(&phdr(1, 0x9000, 0x2098c0, 0x40, 0x41241));
        let mut head = ehdr(64, 3, &ph, 2, 183);
        head[24..32].copy_from_slice(&0x200100u64.to_le_bytes()); // entry 入映像
        // 首窗只有 ehdr+phdr（232B），声称文件长 0x9040——数据不进窗。
        let h = elf_head(&head, 0x9040).unwrap();
        assert_eq!(h.entry, 0x200100);
        assert_eq!(h.segments().len(), 3);
        assert_eq!((h.image_min, h.image_span), (0x200000, 0x24AB01 - 0x200000));
        assert_eq!(h.file_len_min, 0x9040);
        assert_eq!(
            h.segments()[2],
            SegHead { file_off: 0x9000, vaddr: 0x2098c0, filesz: 0x40, memsz: 0x41241, flags: PF_R | PF_X }
        );
        // Wave 0 W0-6b：测试分段 W^X 页不重叠判据（RX/RO/RW 页独立 → true；页重叠或 W+X → false）。
        let mut ph_wx = phdr(1, 0, 0x200000, 0x1000, 0x1000);
        ph_wx[4..8].copy_from_slice(&(PF_R | PF_X).to_le_bytes());
        let mut ph_ro = phdr(1, 0x1000, 0x201000, 0x800, 0x800);
        ph_ro[4..8].copy_from_slice(&PF_R.to_le_bytes());
        let mut ph_rw = phdr(1, 0x2000, 0x202000, 0x400, 0x1200);
        ph_rw[4..8].copy_from_slice(&(PF_R | PF_W).to_le_bytes());
        ph_wx.extend_from_slice(&ph_ro);
        ph_wx.extend_from_slice(&ph_rw);
        let mut head_wx = ehdr(64, 3, &ph_wx, 2, 183);
        head_wx[24..32].copy_from_slice(&0x200000u64.to_le_bytes());
        let h_wx = elf_head(&head_wx, 0x3000).unwrap();
        assert!(h_wx.wx_segments_page_disjoint());
        assert!(h_wx.segments()[0].is_exec() && !h_wx.segments()[0].is_write());
        assert!(!h_wx.segments()[1].is_exec() && !h_wx.segments()[1].is_write());
        assert!(!h_wx.segments()[2].is_exec() && h_wx.segments()[2].is_write());
        // 违 W^X（单段同时 W+X）必拒
        ph_wx[4..8].copy_from_slice(&(PF_R | PF_W | PF_X).to_le_bytes());
        let mut head_bad = ehdr(64, 3, &ph_wx, 2, 183);
        head_bad[24..32].copy_from_slice(&0x200000u64.to_le_bytes());
        assert!(!elf_head(&head_bad, 0x3000).unwrap().wx_segments_page_disjoint());
        // 装载端推导：基址 = 页底(min)，页数 = 页顶(span)。
        assert_eq!(page_floor(h.image_min), 0x200000);
        assert_eq!(page_ceil(h.image_span), 0x4B000);
    }

    #[test]
    fn elf_head_agrees_with_elf_parse() {
        let f = elf_one_load(b"CODE", 0x3000);
        let h = elf_head(&f, f.len() as u64).unwrap();
        let p = elf_parse(&f).unwrap();
        assert_eq!(h.entry, p.entry);
        assert_eq!(h.segments().len(), p.segments().len());
        assert_eq!(h.segments()[0].vaddr, p.segments()[0].vaddr);
        assert_eq!(h.segments()[0].memsz, p.segments()[0].memsz);
        assert_eq!(h.segments()[0].filesz as usize, p.segments()[0].data.len());
        assert_eq!(h.file_len_min as usize, f.len());
    }

    // ---- appspawn TLS 寄存器协议刀（2026-11-22）：elf_head 首 PT_TLS 提取 ----

    /// PT_TLS phdr（56B 全字段——测试 helper `phdr` 不写 align，TLS 面要）。
    fn phdr_tls(vaddr: u64, filesz: u64, memsz: u64, align: u64) -> Vec<u8> {
        let mut p = phdr(7, 0, vaddr, filesz, memsz);
        p[48..56].copy_from_slice(&align.to_le_bytes()); // p_align
        p
    }

    #[test]
    fn elf_head_extracts_first_ptls() {
        // appdemo 真形态浓缩：LOAD@0x1000 + PT_TLS filesz=0/memsz=0x18。
        let mut ph = phdr(1, 0x1000, 0x1000, 0x5000, 0x5000);
        ph.extend_from_slice(&phdr_tls(0x6d640, 0, 0x18, 0x10));
        ph.extend_from_slice(&phdr_tls(0x999000, 8, 8, 8)); // 第二段：首段胜
        let mut head = ehdr(64, 3, &ph, 2, 183);
        head[24..32].copy_from_slice(&0x1000u64.to_le_bytes()); // entry 入映像
        let h = elf_head(&head, 0x6000).unwrap();
        assert_eq!(
            h.tls,
            Some(TlsSeg { vaddr: 0x6d640, filesz: 0, memsz: 0x18, align: 0x10 })
        );
        // PT_TLS 不入段表/不扰装载几何。
        assert_eq!(h.segments().len(), 1);
        assert_eq!(h.image_min, 0x1000);
    }

    #[test]
    fn elf_head_ptls_absent_is_none() {
        // 无 PT_TLS（none 平像/裸族）：None = 缺席哨兵（x6 null 路径）。
        let p = phdr(1, 0, 0x1000, 0x80, 0x3000);
        let mut head = ehdr(64, 1, &p, 2, 183);
        head[24..32].copy_from_slice(&0x1000u64.to_le_bytes());
        let h = elf_head(&head, 0x80).unwrap();
        assert_eq!(h.tls, None);
    }

    #[test]
    fn elf_head_ptls_geometry_gate() {
        // filesz > memsz / vaddr+memsz 越 USER_TOP：BadSegment（与 tlsscan
        // F3 v2 对拍——python/rust 双份算术义务面）。
        let mut ph = phdr(1, 0x1000, 0x1000, 0x5000, 0x5000);
        ph.extend_from_slice(&phdr_tls(0x300000, 100, 50, 8));
        let mut head = ehdr(64, 2, &ph, 2, 183);
        head[24..32].copy_from_slice(&0x1000u64.to_le_bytes());
        assert!(matches!(elf_head(&head, 0x6000), Err(LoadError::BadSegment)));

        let mut ph = phdr(1, 0x1000, 0x1000, 0x5000, 0x5000);
        ph.extend_from_slice(&phdr_tls(1 << 39, 0, 16, 8)); // vaddr 恰 USER_TOP
        let mut head = ehdr(64, 2, &ph, 2, 183);
        head[24..32].copy_from_slice(&0x1000u64.to_le_bytes());
        assert!(matches!(elf_head(&head, 0x6000), Err(LoadError::BadSegment)));
    }

    #[test]
    fn elf_head_bss_span_uses_memsz() {
        // filesz 0x80 / memsz 0x3000：跨度按 memsz（.bss 计入）。
        let p = phdr(1, 0, 0x1000, 0x80, 0x3000);
        let head = ehdr(64, 1, &p, 2, 183);
        let h = elf_head(&head, 0x80).unwrap();
        assert_eq!((h.image_min, h.image_span), (0x1000, 0x3000));
    }

    #[test]
    fn elf_head_unaligned_min_vaddr_accepted() {
        let p = phdr(1, 0x80, 0x1080, 8, 0x1000); // 真实 lld RO 段形态
        let mut head = ehdr(64, 1, &p, 2, 183);
        head[24..32].copy_from_slice(&0x1084u64.to_le_bytes()); // entry 须入映像
        let h = elf_head(&head, 0x88).unwrap();
        assert_eq!(h.image_min, 0x1080);
        assert_eq!(page_floor(h.image_min), 0x1000); // 消费端页铺平基址
    }

    #[test]
    fn elf_head_entry_outside_span_bad_field() {
        // entry 0x1000 在映像 [0x1080, 0x2080) 之外 = 跳飞死，装载端拦。
        let p = phdr(1, 0x80, 0x1080, 8, 0x1000);
        let head = ehdr(64, 1, &p, 2, 183); // 默认 entry 0x1000
        assert_eq!(elf_head(&head, 0x88), Err(LoadError::BadField));
    }

    #[test]
    fn elf_head_vaddr_below_page_bad_segment() {
        // vaddr 0x800：页底 0 = EL0 界下（copy_from/to_user 下界 0x1000 同源）。
        let p = phdr(1, 0, 0x800, 8, 0x1000);
        let head = ehdr(64, 1, &p, 2, 183);
        assert_eq!(elf_head(&head, 0x1000), Err(LoadError::BadSegment));
    }

    #[test]
    fn elf_head_claimed_file_len_too_small_truncated() {
        // 段文件范围对**声称的 file_len**校验（不是首窗长度）：file_len 0x40
        // 盖不住 filesz 0x80——即使首窗本身装得下 phdr。
        let p = phdr(1, 0, 0x1000, 0x80, 0x1000);
        let head = ehdr(64, 1, &p, 2, 183);
        assert_eq!(elf_head(&head, 0x40), Err(LoadError::Truncated));
    }

    #[test]
    fn elf_head_head_window_missing_phdrs_truncated() {
        let p = phdr(1, 0, 0x1000, 0x80, 0x1000);
        let head = ehdr(64, 1, &p, 2, 183);
        assert_eq!(elf_head(&head[..100], 0x1000), Err(LoadError::Truncated)); // phdr 越首窗
        assert_eq!(elf_head(&head[..32], 0x1000), Err(LoadError::Truncated)); // ehdr 都不全
        assert_eq!(elf_head(&head, 0x1000).is_ok(), true);
    }

    #[test]
    fn elf_head_dyn_and_no_load_not_supported() {
        let p = phdr(3, 0, 0x1000, 8, 0x1000);
        let head = ehdr(64, 1, &p, 2, 183); // ET_DYN 由 e_type=3
        assert_eq!(elf_head(&head, 0x1000), Err(LoadError::NotSupported));
        let p2 = phdr(4, 0, 0, 0x20, 0x20); // 只有 PT_NOTE
        let head2 = ehdr(64, 1, &p2, 2, 183);
        assert_eq!(elf_head(&head2, 0x1000), Err(LoadError::NotSupported));
    }

    #[test]
    fn page_floor_ceil_edges() {
        assert_eq!(page_floor(0x1080), 0x1000);
        assert_eq!(page_floor(0x1000), 0x1000);
        assert_eq!(page_ceil(0x1000), 0x1000); // 已对齐不动
        assert_eq!(page_ceil(0x1001), 0x2000);
        assert_eq!(page_ceil(u64::MAX), u64::MAX); // 溢出饱和不 panic
    }

    // ---- ELF 引导视图（V-0b 刀 2：p_paddr 口径装载几何） ----

    /// QEMU virt `-m 128M` DRAM 窗（BerryBoot 传入值同源）。
    const PB: u64 = 0x4000_0000;
    const PT: u64 = 0x4800_0000;

    /// phdr + p_paddr（@24；[`phdr`] 助手只写 vaddr——引导视图读的是 paddr）。
    fn phdr_boot(offset: u64, vaddr: u64, paddr: u64, filesz: u64, memsz: u64) -> Vec<u8> {
        let mut p = phdr(1, offset, vaddr, filesz, memsz);
        p[24..32].copy_from_slice(&paddr.to_le_bytes());
        p
    }

    fn x86_efi_fixture() -> Vec<u8> {
        let mut text = phdr_boot(0x200, 0x100000, 0x100000, 0x20, 0x80);
        text[4..8].copy_from_slice(&5u32.to_le_bytes()); // PF_R | PF_X
        text.extend(phdr_boot(0x220, 0x101000, 0x101000, 0, 0x80));
        let mut f = ehdr(64, 2, &text, 2, 62);
        f[20..24].copy_from_slice(&1u32.to_le_bytes());
        f[24..32].copy_from_slice(&0x100000u64.to_le_bytes()); // legacy PVH entry
        f[52..54].copy_from_slice(&64u16.to_le_bytes());
        f.resize(0x220, 0);
        f
    }

    #[test]
    fn x86_efi_accepts_only_a_separate_file_backed_executable_entry() {
        let mut f = x86_efi_fixture();
        let parse = |f: &[u8], entry| boot_parse_x86_efi(f, 0x100000, 0x200000, entry);
        let plan = parse(&f, 0x100008).unwrap();
        assert_eq!(plan.entry, 0x100008);
        assert_eq!(plan.segments().len(), 2);
        assert_eq!(plan.span(), Some((0x100000, 0x102000)));
        assert_eq!(boot_parse_x86_efi(&f, 0x100000, 0x101081, 0x100008), Err(LoadError::BadField));
        for entry in [0, 0x100000, 0x100020, 0x101000] {
            assert!(parse(&f, entry).is_err());
        }
        f[68..72].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(parse(&f, 0x100008), Err(LoadError::BadField));
        assert_eq!(boot_parse(&f, 0x100000, 0x200000), Err(LoadError::NotSupported));
    }

    #[test]
    fn x86_efi_stage_copies_file_bytes_and_zeroes_the_whole_owned_window() {
        let mut elf = x86_efi_fixture();
        const BASE: u64 = 0x100000;
        // Non-page-aligned first byte exercises leading padding in addition to
        // the segment BSS tails, gap and trailing page padding.
        elf[80..88].copy_from_slice(&(BASE + 0x40).to_le_bytes());
        elf[88..96].copy_from_slice(&(BASE + 0x40).to_le_bytes());
        for (i, byte) in elf[0x200..0x220].iter_mut().enumerate() {
            *byte = i as u8 + 1;
        }
        let mut ram = vec![core::mem::MaybeUninit::uninit(); 0x2002];
        ram[0].write(0xa5);
        ram[0x2001].write(0xa5);
        let plan = boot_stage_x86_efi(&elf, BASE, &mut ram[1..0x2001], BASE + 0x48).unwrap();
        assert_eq!(plan.entry, BASE + 0x48);
        // SAFETY: staging succeeded and both outside sentinels were initialized.
        let ram: Vec<u8> = ram.into_iter().map(|slot| unsafe { slot.assume_init() }).collect();
        assert_eq!(ram[0], 0xa5);
        assert_eq!(ram[0x2001], 0xa5);
        assert_eq!(&ram[0x41..0x61], &elf[0x200..0x220]);
        assert!(ram[1..0x41].iter().chain(&ram[0x61..0x2001]).all(|b| *b == 0));
    }

    #[test]
    fn x86_efi_stage_errors_leave_ram_unchanged() {
        const BASE: u64 = 0x100000;
        let elf = x86_efi_fixture();
        let mut ram = vec![core::mem::MaybeUninit::new(0xa5); 0x3000];
        for (source, base, size, entry) in [
            (&elf[..], BASE, 0x1000, BASE + 8),
            (&elf[..], BASE, 0x3000, BASE + 8),
            (&elf[..], BASE - 0x1000, 0x3000, BASE + 8),
            (&elf[..elf.len() - 1], BASE, 0x2000, BASE + 8),
            (&elf[..], BASE, 0x2000, BASE),
            (&elf[..], u64::MAX - 0xfff, 0x2000, BASE + 8),
        ] {
            assert!(boot_stage_x86_efi(source, base, &mut ram[..size], entry).is_err());
            // SAFETY: all bytes were initialized up front.
            assert!(ram.iter().all(|b| unsafe { b.assume_init() } == 0xa5));
        }
    }

    #[test]
    fn x86_efi_rejects_bad_load_geometry_and_dynamic_inputs() {
        let parse = |f: &[u8]| boot_parse_x86_efi(f, 0x100000, 0x200000, 0x100008);
        let f = x86_efi_fixture();
        assert_eq!(parse(&f[..f.len()-1]), Err(LoadError::Truncated));
        for (off, bytes) in [
            (56, 65u16.to_le_bytes().to_vec()),
            (120, 3u32.to_le_bytes().to_vec()),
            (80, 0x200000u64.to_le_bytes().to_vec()),
            (112, 4096u64.to_le_bytes().to_vec()),
            (96, 0x100u64.to_le_bytes().to_vec()),
        ] {
            let mut bad = f.clone();
            bad[off..off+bytes.len()].copy_from_slice(&bytes);
            assert!(parse(&bad).is_err(), "accepted invalid field at {off}");
        }
        let mut overlap = f;
        overlap[136..144].copy_from_slice(&0x100040u64.to_le_bytes());
        overlap[144..152].copy_from_slice(&0x100040u64.to_le_bytes());
        assert_eq!(parse(&overlap), Err(LoadError::BadSegment));
    }

    #[test]
    fn boot_parse_kernel_shape() {
        // 内核 ELF 形态浓缩：低半 boot 头段 + filesz=0 的 .bss.boot 段 +
        // 高半 VMA 镜像段（真身 2026-10-24 dump：5 LOAD + GNU_STACK，此处
        // 取三段代表性形状——高半 vaddr 被忽略、paddr 是装载真值）。
        let mut ph = phdr_boot(0x0, 0x4000_0000, 0x4000_0000, 0xE8, 0xE8);
        ph.extend(phdr_boot(0x0, 0x4000_9000, 0x4000_9000, 0, 0x4000));
        ph.extend(phdr_boot(0x100, 0xffffff80_4000d000, 0x4000d000, 0x100, 0x200));
        let mut f = ehdr(64, 3, &ph, 2, 183);
        f[24..32].copy_from_slice(&0x4000_0000u64.to_le_bytes()); // entry = 首段 paddr
        f.resize(0x200, 0); // 补段文件字节（ehdr+3phdr=0xE8 < 0x200）
        let b = boot_parse(&f, PB, PT).unwrap();
        assert_eq!(b.entry, 0x4000_0000);
        assert_eq!(b.segments().len(), 3);
        assert_eq!(
            b.segments()[0],
            BootSeg { file_off: 0, paddr: 0x4000_0000, filesz: 0xE8, memsz: 0xE8 }
        );
        assert_eq!(b.segments()[1].filesz, 0); // .bss 类段：装载端清零尾部
        assert_eq!(b.segments()[2].paddr, 0x4000d000); // 高半 VMA 不进视图
        assert_eq!(b.segments()[2].memsz, 0x200); // memsz 口径含 .bss
    }

    #[test]
    fn boot_parse_agrees_with_elf_parse_when_paddr_eq_vaddr() {
        // paddr==vaddr 且同在低窗：两视图字段一致（同镜像双读共识）。
        let total = 64 + 56 + 4;
        let p = phdr_boot(0, 0x1000, 0x1000, total as u64, 0x3000);
        let mut f = ehdr(64, 1, &p, 2, 183);
        f.extend_from_slice(b"CODE");
        let b = boot_parse(&f, 0x1000, PT).unwrap();
        let u = elf_parse(&f).unwrap();
        assert_eq!(b.entry, u.entry);
        assert_eq!(b.segments().len(), u.segments().len());
        assert_eq!(b.segments()[0].paddr, u.segments()[0].vaddr);
        assert_eq!(b.segments()[0].filesz as usize, u.segments()[0].data.len());
        assert_eq!(b.segments()[0].memsz, u.segments()[0].memsz);
    }

    #[test]
    fn boot_parse_paddr_below_dram_bad_segment() {
        let p = phdr_boot(0, 0x1000, 0x1000, 8, 0x1000); // paddr 在窗下
        let f = ehdr(64, 1, &p, 2, 183);
        assert_eq!(boot_parse(&f, PB, PT), Err(LoadError::BadSegment));
    }

    #[test]
    fn boot_parse_pend_over_dram_top_bad_segment() {
        // paddr 在窗内但 paddr+memsz 越顶（0x4000_0000+0x800_1000 > 0x4800_0000；
        // 恰等 top 是半开窗内合法——本测钉「严格越过」面）。
        let p = phdr_boot(0, 0x4000_0000, 0x4000_0000, 8, 0x800_1000);
        let f = ehdr(64, 1, &p, 2, 183);
        assert_eq!(boot_parse(&f, PB, PT), Err(LoadError::BadSegment));
        // 恰等 top：段合法（半开窗 [base, top)），entry 默认 0x1000 出跨
        // 才拒——证明等值边界不误伤。
        let p2 = phdr_boot(0, 0x4000_0000, 0x4000_0000, 8, 0x800_0000);
        let mut f2 = ehdr(64, 1, &p2, 2, 183);
        f2[24..32].copy_from_slice(&0x4000_0000u64.to_le_bytes());
        assert!(boot_parse(&f2, PB, PT).is_ok());
    }

    #[test]
    fn boot_parse_hostile_paddr_no_panic() {
        // paddr+memsz 溢出：checked 拒（恶意野值面不许 panic）。
        let p = phdr_boot(0, 0, u64::MAX, 8, 0x1000);
        let f = ehdr(64, 1, &p, 2, 183);
        assert_eq!(boot_parse(&f, PB, PT), Err(LoadError::BadSegment));
    }

    #[test]
    fn boot_parse_entry_outside_image_bad_field() {
        // 段全绿但 entry（默认 0x1000）不在任何段物理跨度内 = 跳飞死，拦。
        let p = phdr_boot(0x80, 0x4000_0000, 0x4000_0000, 8, 0x1000);
        let mut f = ehdr(64, 1, &p, 2, 183);
        f.extend_from_slice(&[0u8; 0x88]);
        assert_eq!(boot_parse(&f, PB, PT), Err(LoadError::BadField));
    }

    #[test]
    fn boot_parse_filesz_over_memsz_and_file_range_parity() {
        // filesz>memsz：BadSegment；段文件字节越整档：Truncated（elf_parse 同面）。
        let p = phdr_boot(0, 0x4000_0000, 0x4000_0000, 0x2000, 0x1000);
        let f = ehdr(64, 1, &p, 2, 183);
        assert_eq!(boot_parse(&f, PB, PT), Err(LoadError::BadSegment));
        let p2 = phdr_boot(0x100, 0x4000_0000, 0x4000_0000, 0x100, 0x100);
        let f2 = ehdr(64, 1, &p2, 2, 183); // 文件仅 120B，off+filesz=0x200 越出
        assert_eq!(boot_parse(&f2, PB, PT), Err(LoadError::Truncated));
    }

    #[test]
    fn boot_parse_non_load_skipped_and_none_not_supported() {
        // PT_GNU_STACK（内核真身携带）跳过只出 1 段；只有非 LOAD = 无内容。
        let mut ph = phdr(6, 0, 0, 0, 0); // PT_GNU_STACK
        ph.extend(phdr_boot(0x0, 0x4000_0000, 0x4000_0000, 0xE8, 0xE8));
        let mut f = ehdr(64, 2, &ph, 2, 183);
        f[24..32].copy_from_slice(&0x4000_0000u64.to_le_bytes());
        f.resize(0xE8, 0);
        let b = boot_parse(&f, PB, PT).unwrap();
        assert_eq!(b.segments().len(), 1);
        let p2 = phdr(4, 0, 0, 0x20, 0x20); // 只有 PT_NOTE
        let f2 = ehdr(64, 1, &p2, 2, 183);
        assert_eq!(boot_parse(&f2, PB, PT), Err(LoadError::NotSupported));
    }

    // ---- 装载窗 span（V-0b 刀 3：整窗单次认领的几何源） ----

    #[test]
    fn boot_span_kernel_shape_with_gaps_and_bss() {
        // kernel_shape 同形：缝隙（0xE8..0x4000_9000）并入窗；末段 memsz
        // 决定上界（filesz 不是装载终点），页取整上界。
        let mut ph = phdr_boot(0x0, 0x4000_0000, 0x4000_0000, 0xE8, 0xE8);
        ph.extend(phdr_boot(0x0, 0x4000_9000, 0x4000_9000, 0, 0x4000));
        ph.extend(phdr_boot(0x100, 0xffffff80_4000d000, 0x4000d000, 0x100, 0x200));
        let mut f = ehdr(64, 3, &ph, 2, 183);
        f[24..32].copy_from_slice(&0x4000_0000u64.to_le_bytes());
        f.resize(0x200, 0);
        let b = boot_parse(&f, PB, PT).unwrap();
        assert_eq!(b.span(), Some((0x4000_0000, 0x4000_e000)));
    }

    #[test]
    fn boot_span_disorder_independent_and_exact_page_edge() {
        // 段序乱排（ELF 惯序非契约）：span 只看 min/max，不看段序；上界
        // 恰落页界时不多取一页（半开窗语义，AllocatePages 页数不多付）。
        let mut ph = phdr_boot(0x1000, 0x4000_2000, 0x4000_2000, 0x800, 0x1000);
        ph.extend(phdr_boot(0x0, 0x4000_0000, 0x4000_0000, 0x800, 0x800));
        let mut f = ehdr(64, 2, &ph, 2, 183);
        f[24..32].copy_from_slice(&0x4000_2000u64.to_le_bytes());
        f.resize(0x1800, 0);
        let b = boot_parse(&f, PB, PT).unwrap();
        assert_eq!(b.span(), Some((0x4000_0000, 0x4000_3000)));
    }

    #[test]
    fn cpio_symlink_mode_parsed_in_walk_and_step() {
        // 符号链接条目（mode = 0o120777 = 0x0000A1FF）与普通文件（0o100755 = 0x000081ED）
        // 在 cpio_walk 与 cpio_step 双路上都准确回传 mode 与 is_symlink()。
        let mut sym = cpio_entry("bin/ls", b"bin/uubox", 1);
        sym[14..22].copy_from_slice(&hex8(0o120777));
        let mut arc = sym;
        arc.extend_from_slice(&cpio_entry("bin/uubox", b"\x7fELF", 2));
        arc.extend_from_slice(&cpio_entry(CPIO_TRAILER, b"", 0));

        let got: Vec<_> = cpio_walk(&arc).map(|r| r.unwrap()).collect();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].name, "bin/ls");
        assert_eq!(got[0].mode, 0o120777);
        assert!(got[0].is_symlink());
        assert_eq!(got[0].data, b"bin/uubox");
        assert_eq!(got[1].name, "bin/uubox");
        assert_eq!(got[1].mode, 0o100755);
        assert!(!got[1].is_symlink());

        // cpio_step 同归档步进对拍
        let total = arc.len() as u64;
        let s0 = match cpio_step(&arc[..512], 0, total).unwrap() {
            StepOutcome::Entry(s) => s,
            StepOutcome::End => panic!("unexpected end"),
        };
        assert_eq!(s0.name, "bin/ls");
        assert_eq!(s0.mode, 0o120777);
        assert!(s0.is_symlink());
        assert_eq!(&arc[s0.data_off as usize..(s0.data_off + s0.data_len) as usize], b"bin/uubox");

        let p1 = s0.next_off as usize;
        let s1 = match cpio_step(&arc[p1..p1 + 512], s0.next_off, total).unwrap() {
            StepOutcome::Entry(s) => s,
            StepOutcome::End => panic!("unexpected end"),
        };
        assert_eq!(s1.name, "bin/uubox");
        assert!(!s1.is_symlink());

        // 损坏的 mode 字段必须报 BadField
        let mut bad = cpio_archive(&[("bin/a", b"x")]);
        bad[14..22].copy_from_slice(b"ZZZZZZZZ");
        assert_eq!(cpio_walk(&bad).next(), Some(Err(LoadError::BadField)));
        assert_eq!(cpio_step(&bad[..512], 0, bad.len() as u64), Err(LoadError::BadField));
    }

    #[test]
    fn symlink_resolve_lexical_cases() {
        let mut out = [0u8; CPIO_SYMLINK_MAX];
        let res = |l: &str, t: &str, buf: &mut [u8]| -> Option<String> {
            let n = symlink_resolve(l.as_bytes(), t.as_bytes(), buf)?;
            Some(core::str::from_utf8(&buf[..n]).unwrap().to_string())
        };
        // 同目录相对目标（标准 POSIX：`bin/ls -> uubox` → `bin/uubox`）
        assert_eq!(res("bin/ls", "uubox", &mut out).as_deref(), Some("bin/uubox"));
        assert_eq!(res("bin/ls", "./uubox", &mut out).as_deref(), Some("bin/uubox"));
        assert_eq!(res("bin/ls", "../bin/uubox", &mut out).as_deref(), Some("bin/uubox"));
        // 绝对目标从归档根起算
        assert_eq!(res("bin/ls", "/bin/uubox", &mut out).as_deref(), Some("bin/uubox"));
        assert_eq!(res("a/b/c", "/x//y/./z", &mut out).as_deref(), Some("x/y/z"));
        // 根级链接相对目标
        assert_eq!(res("top", "bin/uubox", &mut out).as_deref(), Some("bin/uubox"));
        // 拒面：空、含 NUL、越出根、解到根本身、缓冲不够
        assert_eq!(res("bin/ls", "", &mut out), None);
        assert_eq!(res("bin/ls", "uu\0box", &mut out), None);
        assert_eq!(res("bin/ls", "../../etc", &mut out), None);
        assert_eq!(res("bin/ls", "/", &mut out), None);
        assert_eq!(res("bin/ls", "..", &mut out), None);
        let mut tiny = [0u8; 4];
        assert_eq!(symlink_resolve(b"bin/ls", b"uubox", &mut tiny), None);
    }

    #[test]
    fn resolve_link_chains_cycles_and_dangling() {
        struct MemStore(Vec<(String, u32, Vec<u8>)>);
        impl LinkStore for MemStore {
            fn lookup(&mut self, name: &[u8]) -> Option<CpioHit> {
                let s = core::str::from_utf8(name).ok()?;
                self.0.iter().enumerate().find(|(_, (n, _, _))| n == s).map(|(i, (_, m, d))| {
                    CpioHit { mode: *m, data_off: (i as u64 + 1) * 4096, data_len: d.len() as u64 }
                })
            }
            fn read_link(&mut self, hit: &CpioHit, buf: &mut [u8]) -> Option<usize> {
                let idx = (hit.data_off / 4096).checked_sub(1)? as usize;
                let data = &self.0.get(idx)?.2;
                if data.len() > buf.len() { return None; }
                buf[..data.len()].copy_from_slice(data);
                Some(data.len())
            }
        }
        let mut st = MemStore(vec![
            ("bin/uubox".into(), 0o100755, b"\x7fELF".to_vec()),
            ("bin/ls".into(), 0o120777, b"uubox".to_vec()),
            ("bin/dir".into(), 0o120777, b"ls".to_vec()),
            ("bin/abs".into(), 0o120777, b"/bin/uubox".to_vec()),
            ("bin/cyc1".into(), 0o120777, b"cyc2".to_vec()),
            ("bin/cyc2".into(), 0o120777, b"cyc1".to_vec()),
            ("bin/dang".into(), 0o120777, b"missing".to_vec()),
            ("bin/esc".into(), 0o120777, b"../../outside".to_vec()),
        ]);
        let mut work = [[0u8; CPIO_SYMLINK_MAX]; 3];
        let target = st.lookup(b"bin/uubox").unwrap();
        // 普通文件直中
        assert_eq!(resolve_link(&mut st, b"bin/uubox", &mut work), Some(target));
        // 一跳 / 两跳 / 绝对目标全落到 uubox
        assert_eq!(resolve_link(&mut st, b"bin/ls", &mut work), Some(target));
        assert_eq!(resolve_link(&mut st, b"bin/dir", &mut work), Some(target));
        assert_eq!(resolve_link(&mut st, b"bin/abs", &mut work), Some(target));
        // 成环 / 悬空 / 越根 / 查无此名全 None
        assert_eq!(resolve_link(&mut st, b"bin/cyc1", &mut work), None);
        assert_eq!(resolve_link(&mut st, b"bin/dang", &mut work), None);
        assert_eq!(resolve_link(&mut st, b"bin/esc", &mut work), None);
        assert_eq!(resolve_link(&mut st, b"bin/nope", &mut work), None);

        // 跳数边界：恰 SYMLINK_HOP_MAX 跳通，SYMLINK_HOP_MAX + 1 跳拒
        let mut chain = vec![("bin/t".into(), 0o100755, b"ok".to_vec())];
        for i in 0..=SYMLINK_HOP_MAX {
            let next = if i == 0 { "t".to_string() } else { format!("h{}", i - 1) };
            chain.push((format!("bin/h{i}"), 0o120777, next.into_bytes()));
        }
        let mut cst = MemStore(chain);
        let tok = cst.lookup(b"bin/t").unwrap();
        let ok_name = format!("bin/h{}", SYMLINK_HOP_MAX - 1);
        let over_name = format!("bin/h{}", SYMLINK_HOP_MAX);
        assert_eq!(resolve_link(&mut cst, ok_name.as_bytes(), &mut work), Some(tok));
        assert_eq!(resolve_link(&mut cst, over_name.as_bytes(), &mut work), None);
    }

    #[test]
    fn boot_span_real_kernel_five_loads() {
        // 真身五段全量（2026-10-24 dump：boot 头段/.bss.boot fsz=0/三个高半
        // 镜像段）→ [0x4000_0000, 0x4006_6000) = 0x66 页——BerryBoot 刀 3
        // 认领面基准（真身 phdr 漂移 = 此测先炸）。
        let mut ph = phdr_boot(0x10000, 0x4000_0000, 0x4000_0000, 0x1f0, 0x1f0);
        ph.extend(phdr_boot(0x19000, 0x4000_9000, 0x4000_9000, 0, 0x4000));
        ph.extend(phdr_boot(0x1d000, 0xffffff80_4000d000, 0x4000d000, 0x240c8, 0x240c8));
        ph.extend(phdr_boot(0x42000, 0xffffff80_40032000, 0x40032000, 0x1fa48, 0x1fa48));
        ph.extend(phdr_boot(0x62000, 0xffffff80_40052000, 0x40052000, 0x978, 0x13810));
        let mut f = ehdr(64, 5, &ph, 2, 183);
        f[24..32].copy_from_slice(&0x4000_0000u64.to_le_bytes());
        f.resize(0x63000, 0);
        let b = boot_parse(&f, PB, PT).unwrap();
        assert_eq!(b.segments().len(), 5);
        assert_eq!(b.span(), Some((0x4000_0000, 0x4006_6000)));
    }

    #[test]
    fn elf_head_strict_enforces_wx_dynamic_interp_and_entry() {
        // 正例：RX + RW 页分离，entry 落在 RX 段内
        let mut ph = phdr(1, 0, 0x200000, 0x1000, 0x1000);
        ph[4..8].copy_from_slice(&(PF_R | PF_X).to_le_bytes());
        let mut rw = phdr(1, 0x1000, 0x201000, 0x400, 0x1000);
        rw[4..8].copy_from_slice(&(PF_R | PF_W).to_le_bytes());
        ph.extend_from_slice(&rw);
        let mut head = ehdr(64, 2, &ph, 2, 183);
        head[24..32].copy_from_slice(&0x200100u64.to_le_bytes());
        assert!(elf_head_strict(&head, 0x2000).is_ok());

        // 负例 1：entry 落在 RW 不可执行段
        let mut bad_entry = head.clone();
        bad_entry[24..32].copy_from_slice(&0x201010u64.to_le_bytes());
        assert_eq!(elf_head_strict(&bad_entry, 0x2000), Err(LoadError::BadField));

        // 负例 2：单段违 W^X (R|W|X)
        let mut ph_wx = ph.clone();
        ph_wx[4..8].copy_from_slice(&(PF_R | PF_W | PF_X).to_le_bytes());
        let mut bad_wx = ehdr(64, 2, &ph_wx, 2, 183);
        bad_wx[24..32].copy_from_slice(&0x200100u64.to_le_bytes());
        assert_eq!(elf_head_strict(&bad_wx, 0x2000), Err(LoadError::BadSegment));

        // 负例 3 & 4：PT_DYNAMIC 与 PT_INTERP 必拒
        for ptype in [PT_DYNAMIC, PT_INTERP] {
            let mut ph_dyn = ph.clone();
            ph_dyn.extend_from_slice(&phdr(ptype, 0x1000, 0x201000, 0x10, 0x10));
            let mut bad_dyn = ehdr(64, 3, &ph_dyn, 2, 183);
            bad_dyn[24..32].copy_from_slice(&0x200100u64.to_le_bytes());
            assert_eq!(elf_head_strict(&bad_dyn, 0x2000), Err(LoadError::NotSupported));
        }
    }
}
