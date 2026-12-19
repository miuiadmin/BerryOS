//! berry-fatfs —— FAT12/FAT16 只读解析纯函数库（P6 A-5，`berry-loader`/
//! `berry-fsproto`/`berry-blkproto` 先例「解析器即产品」第 4 例：零分配、
//! 零 unsafe、零依赖，输入只借用）。
//!
//! 职责边界：本库只做**字节 ↔ 结构**的无状态编解码（BPB 几何 / FAT12
//! 紧包与 FAT16 定宽表项 / 根目录项 / 8.3 名转换 + A-6 写基元
//! `fat12_set`/`fat16_set`/`find_free_cluster`/`encode_file_entry` + C-2
//! 刀 2 `count_free_clusters`（df/STATFS 空闲真值）+ 2026-11-29 分页刀的
//! 子项表分页扫描 `dir_scan`（READDIR 分页的纯核：一段目录项 → 跳过前
//! `skip` 个可见项 → 逐项交给调用方入页）；扇区读写（vblk 经
//! `berry-blkproto` RPC）、簇链缓存、staging/commit 编排全在消费方
//! fsmgr（`user/bins/fsmgr/src/fat.rs`）。
//!
//! 卷几何约定：本库一切扇区号**卷相对**（boot 扇区 = 0）；盘绝对 LBA 由
//! 消费方加 BPB 的 `hidden`（卷前缀扇区数）折算——mkfat 盘 = 16 扇区
//! vblk 测试保留区 + 卷 @ LBA16，解析器不硬编码。
//!
//! 合法域执法（V-2 起双域 FAT12+FAT16，原文纪律保留）：
//! - bps ∈ {512, 1024, 2048, 4096}（规范幂二档；**消费方 fsmgr 另断言
//!   == 512**——vblk 服务单扇区粒度，非 512 盘的簇读取会跨扇区错位）；
//! - spc 幂二且 ≥ 1、reserved ≥ 1、nfats ≥ 1、根目录 32B 项填整扇区；
//! - **簇数 = 版本域单一事实源**（BPB :54 fstype 串不读——串是建议性
//!   提示，判宽只看簇数）：簇数 < 4085 → Fat12、4085..=65524 → Fat16、
//!   ≥ 65525 → Fat32（V-3 GPT+FAT32 刀：地界解禁——根目录簇链 + 28 位
//!   表项走查；FAT32 判定 = 簇数 ≥ 65525 ∧ BPB 根目录项数 0 ∧ 16 位
//!   FAT 尺寸 0（三者同在才按 32 位解，缺一 = 畸形）。
//!
//! 8.3 名命名空间：[`name_to_fat11`] 只收 **[A-Z0-9]**（小写/连字符/空格
//! 全拒）——RAM 层名字（t64.bin、h.hex 等小写）按构造永不落进 FAT 名空间
//! = 双层名字无碰撞面；FAT 层名字（mkfat 造的 HELLO.TXT 等）恒大写。这是
//! P6 A-5 覆盖层（overlay）语义的地基：同一名字按写法天然只命中一层。
//!
//! host 测试对 `tests/volume_fixture.bin`（`tools/mkfat.py --fixture`
//! 产物，确定性字节进 git）做跨实现共识——python 造盘与 Rust 解析互不借
//! 码、双绿即独立收敛；几何/链/内容三面全钉。V-2 起双宽双基准：
//! `volume_fixture_fat16.bin`（`--fixture16` 产物，4087 簇 FAT16 域）仿
//! 同名模式钉 FAT16 面。**改 mkfat 须重产 fixture**（`mkfat.py x.img
//! --fixture tests/volume_fixture.bin` / `--fixture16 …
//! volume_fixture_fat16.bin`）——`just test-host` 前置 `--check-fixture`
//! 双行重产比对守卫，基准漂移即 FAIL（防共识测试对陈旧基准假绿，A-5
//! 对抗审查实抓）。

#![cfg_attr(not(test), no_std)]

/// boot 扇区长（bps 最小档；本库输入的最小切片长度）。
pub const SECTOR: usize = 512;
/// FAT12/FAT16 簇数上限（≥ 此值为 FAT16 地界）。
pub const FAT12_MAX_CLUSTERS: u32 = 4085;
/// EOC 起始值（0xFF8..=0xFFF 皆链尾）。
pub const FAT12_EOC_MIN: u32 = 0xFF8;
/// 坏簇标记值。
pub const FAT12_BAD: u32 = 0xFF7;
/// 本库写侧恒用的链尾标记（0xFF8..=0xFFF 皆合法 EOC；写读跨实现共识——
/// mkfat `fat12_set(fat, …, 0xFFF)` 同值钉死）。
pub const FAT12_EOC: u32 = 0xFFF;
/// FAT16 簇数上限（≥ 此值为 FAT32 地界）。
pub const FAT16_MAX_CLUSTERS: u32 = 65524;
/// FAT32 簇数下限（规范定值：簇数 ≥ 此值必须按 FAT32 解）。
pub const FAT32_MIN_CLUSTERS: u32 = 65525;
/// FAT32 表项低 28 位掩码（高 4 位保留——读侧掩除，写侧保零）。
pub const FAT32_MASK: u32 = 0x0FFF_FFFF;
/// FAT32 坏簇标记（低 28 位域内；mkfat 写侧同值钉死）。
pub const FAT32_BAD: u32 = 0x0FFF_FFF7;
/// FAT32 链尾下界（≥ 此值 = EOC；0x0FFFFFF8..=0x0FFFFFFF 皆合法）。
pub const FAT32_EOC_MIN: u32 = 0x0FFF_FFF8;
/// FAT32 写侧恒用的链尾标记（mkfat `fat32_set` 同值钉死——写读跨实现共识）。
pub const FAT32_EOC: u32 = 0x0FFF_FFFF;
/// FAT16 EOC 起始值（0xFFF8..=0xFFFF 皆链尾）。
pub const FAT16_EOC_MIN: u32 = 0xFFF8;
/// FAT16 坏簇标记值。
pub const FAT16_BAD: u32 = 0xFFF7;
/// FAT16 写侧恒用的链尾标记（0xFFF8..=0xFFFF 皆合法 EOC；写读跨实现
/// 共识——mkfat `fat16_set(fat, …, 0xFFFF)` 同值钉死）。
pub const FAT16_EOC: u32 = 0xFFFF;
/// 文件项日期字段定值（2020-01-01 = (40<<9)|(1<<5)|1，mkfat DATE 同值——
/// 确定性纪律：无时刻输入，归档字节只随内容变）。
const FAT_ENTRY_DATE: u16 = 0x5021;

/// 卷几何（[`parse_bpb`] 产物；一切扇区号卷相对）。
#[derive(Debug, PartialEq, Eq)]
pub struct Bpb {
    /// 每扇区字节。
    pub bps: u16,
    /// 每簇扇区。
    pub spc: u8,
    /// 保留扇区数（首个 FAT 前）。
    pub reserved: u16,
    /// FAT 份数。
    pub nfats: u8,
    /// 根目录项数（32B 每项）。
    pub root_entries: u16,
    /// 卷总扇区（16/32 位字段合成）。
    pub total: u32,
    /// 每 FAT 扇区数。
    pub fat_sz: u32,
    /// 卷前缀扇区数（盘绝对 LBA = 卷相对 + 此值；mkfat = 16）。
    pub hidden: u32,
    /// 首个 FAT 起始扇区（= reserved）。
    pub fat_sector: u32,
    /// 根目录起始扇区。
    pub root_sector: u32,
    /// 根目录占用扇区数。
    pub root_secs: u32,
    /// 数据区起始扇区（簇 2 起点）。
    pub data_sector: u32,
    /// 数据区簇数。
    pub cluster_count: u32,
    /// FAT 位宽（簇数分派：< 4085 = Fat12 / 4085..=65524 = Fat16 /
    /// ≥ 65525 = Fat32——版本域单一事实源，BPB :54 fstype 串不读）。
    pub fat_bits: FatBits,
    /// FAT32 根目录簇链头（Fat12/16 恒 0——根目录不在数据区；FAT32 由
    /// BPB :44 读得，≥ 2）。根目录走查消费方按 fat_bits 分派：Fat12/16
    /// 扫 root_sector..+root_secs 定长区，Fat32 走 root_cluster 簇链。
    pub root_cluster: u32,
}

/// 目录文件项（32B 项的可消费面；名字保持 8.3 原始 11B 形态）。
#[derive(Debug, PartialEq, Eq)]
pub struct DirFile {
    /// 8.3 名（"NAME    EXT" 填空格形态——比较用 [`name_to_fat11`] 折算）。
    pub name: [u8; 11],
    /// 首簇号。
    pub first_clus: u32,
    /// 文件字节数（簇尾零填不在此数内）。
    pub size: u32,
}

/// 根目录项分类（读面：目录是真项——簇链可走查（C-0 刀 3）；LFN/卷标/
/// 删除项 Skip）。
#[derive(Debug, PartialEq, Eq)]
pub enum DirKind {
    /// 0x00 起始——目录终结（其后全无效，遍历即停）。
    End,
    /// 跳过项（0xE5 删除 / attr 带卷标位 0x08——LFN 0x0F、卷标 0x08 及混置）。
    Skip,
    /// 子目录（attr 含 0x10 且不含 0x08）：`first_clus` = 子项表簇链头（走查消费方 fsmgr）；
    /// `size` 恒 0（规范面——非 0 解码即拒）；first_clus 0 = 空目录。
    Dir(DirFile),
    /// 普通文件（attr 0x20 且非删除）。
    File(DirFile),
}

/// FAT 位宽（V-2）：由 [`parse_bpb`] 按簇数分派（< 4085 = Fat12、
/// 4085..=65524 = Fat16），一切按宽分派的基元（`find_free_cluster` /
/// `encode_file_entry`）以它选臂——消费方不经手拼。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FatBits {
    /// 12 位紧包表项（FAT12 域）。
    Fat12,
    /// 16 位定宽表项（FAT16 域）。
    Fat16,
    /// 32 位定宽表项、低 28 位有效（FAT32 域；V-3 GPT+FAT32 刀）。
    Fat32,
}

/// FAT 表项分类（12/16 位同构——Free/Next/Eoc/Bad 四态值域各宽自带）。
#[derive(Debug, PartialEq, Eq)]
pub enum FatEntry {
    /// 0x000——空簇。
    Free,
    /// 链下一簇（Fat12: 2..=0xFF6 / Fat16: 2..=0xFFF6）。
    Next(u32),
    /// 链尾（Fat12: 0xFF8..=0xFFF / Fat16: 0xFFF8..=0xFFFF）。
    Eoc,
    /// 坏簇（Fat12: 0xFF7 / Fat16: 0xFFF7）。
    Bad,
}

fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn is_pow2(v: u32) -> bool {
    v != 0 && v & (v - 1) == 0
}

/// 解析 boot 扇区 → 卷几何（坏签名 / 非法 BPB → None；消费方另断言
/// bps==512——见模块头注）。V-3 GPT+FAT32 刀：簇数 ≥ 65525 ∧ 根目录项数
/// 0 ∧ 16 位 FAT 尺寸 0 = FAT32 形（根目录簇链头读 BPB :44；数据区紧跟
/// FAT 无根区）；三条件缺一（如簇数 FAT16 域而根项 0 = 畸形 FAT16）→ None。
pub fn parse_bpb(boot: &[u8]) -> Option<Bpb> {
    if boot.len() < SECTOR {
        return None;
    }
    if u16le(boot, 510) != 0xAA55 {
        return None; // 签名字节 55 AA——LE u16 读出即 0xAA55（勿按字面写 0x55AA）
    }
    let bps = u16le(boot, 11);
    if !matches!(bps, 512 | 1024 | 2048 | 4096) {
        return None; // 规范外（非幂二档拒——静默按其它值解会全盘错位）
    }
    let spc = boot[13] as u32;
    if !is_pow2(spc) {
        return None;
    }
    let reserved = u16le(boot, 14) as u32;
    if reserved == 0 {
        return None;
    }
    let nfats = boot[16] as u32;
    if nfats == 0 {
        return None;
    }
    // FAT32 形判定三条件先取（V-3）：根项 0 ∧ 16 位 FAT 尺寸 0 ∧（簇数
    // 算出后）≥ 65525。根项 0 而 16 位 FAT 尺寸非 0 = 畸形 FAT12/16（规范
    // 不许零根项）→ None（2026-12-07 对抗巡检判例保留）。
    let root_entries_raw = u16le(boot, 17) as u32;
    let fat_sz16 = u16le(boot, 22) as u32;
    let fat32_form = root_entries_raw == 0 && fat_sz16 == 0;
    if root_entries_raw == 0 && fat_sz16 != 0 {
        return None; // 零根项 + 在位的 16 位 FAT 尺寸 = 畸形（非 FAT32 形）
    }
    let (root_entries, root_bytes): (u32, u32) = if fat32_form {
        (0, 0) // FAT32 根目录在数据区簇链——BPB 根项域恒 0
    } else {
        let root_bytes = root_entries_raw * 32;
        if root_bytes % bps as u32 != 0 {
            return None; // 根目录不填整扇区（规范外；跨扇区遍历会错位）
        }
        (root_entries_raw, root_bytes)
    };
    let t16 = u16le(boot, 19) as u32;
    let t32 = u32le(boot, 32);
    let total = match (t16, t32) {
        (0, 0) => return None,
        (0, t) => t,
        (t, _) => t, // 16 位在场优先（32 位为 0 或冗余——规范约定）
    };
    // FAT 尺寸：FAT32 读 32 位域（:36），16 位域恒 0；12/16 位读 16 位域
    //（非 0 已验）。
    let fat_sz = if fat32_form {
        let f32sz = u32le(boot, 36);
        if f32sz == 0 {
            return None; // FAT32 形而 32 位 FAT 尺寸 0 = 畸形
        }
        f32sz
    } else {
        if fat_sz16 == 0 {
            return None; // 12/16 位无 32 位 FAT 尺寸字段，0 = 畸形（旧判例保留）
        }
        fat_sz16
    };
    let fat_sector = reserved;
    // FAT 份数 × 每 FAT 扇区数：FAT32 的 fat_sz 是 32 位域（fuzz 变异可到
    // u32 顶）——乘加全走 checked（零 panic；越顶 = 畸形 None）。
    let Some(fat_span) = nfats.checked_mul(fat_sz) else {
        return None;
    };
    let (root_sector, root_secs, data_sector): (u32, u32, u32) = if fat32_form {
        // FAT32：数据区紧跟 FAT 份数——根目录不走定长区（root_cluster 链）。
        let Some(data_sector) = fat_sector.checked_add(fat_span) else {
            return None;
        };
        (0, 0, data_sector)
    } else {
        let Some(root_sector) = fat_sector.checked_add(fat_span) else {
            return None;
        };
        let root_secs = root_bytes / bps as u32;
        let Some(data_sector) = root_sector.checked_add(root_secs) else {
            return None;
        };
        (root_sector, root_secs, data_sector)
    };
    if total <= data_sector {
        return None; // 无数据区
    }
    let cluster_count = (total - data_sector) / spc;
    if cluster_count == 0 {
        return None; // 数据区不足一簇 = 无数据区（截短/撕裂的总扇区字段的典型产物）
    }
    // 版本域三分派（V-2 单源 + V-3 解禁）：簇数是 FAT 宽度的单一事实源
    //（fstype 串不读）；FAT32 形但簇数 < 65525 = 自不一致（形与域错位——
    // 畸形拒），非 FAT32 形而簇数 ≥ 65525 = 12/16 位按 32 位解会错位读，同拒。
    let fat_bits = if fat32_form {
        if cluster_count < FAT32_MIN_CLUSTERS {
            return None; // FAT32 形而簇数在地界下 = 畸形（形域不一致）
        }
        FatBits::Fat32
    } else if cluster_count < FAT12_MAX_CLUSTERS {
        FatBits::Fat12
    } else if cluster_count <= FAT16_MAX_CLUSTERS {
        FatBits::Fat16
    } else {
        return None; // 非 FAT32 形而簇数入地界 = 畸形
    };
    // FAT32 根簇链头（:44）：≥ 2 且在数据簇域内（2..2+cluster_count 开区间
    // 上界——越域链头 = 遍历即越界的畸形）。
    let root_cluster: u32 = if fat32_form {
        let rc = u32le(boot, 44);
        if rc < 2 || rc >= 2 + cluster_count {
            return None; // 链头越域（含 0/1 保留与数据区外）
        }
        rc
    } else {
        0
    };
    Some(Bpb {
        bps,
        spc: spc as u8,
        reserved: reserved as u16,
        nfats: nfats as u8,
        root_entries: root_entries as u16,
        total,
        fat_sz,
        hidden: u32le(boot, 28),
        fat_sector,
        root_sector,
        root_secs,
        data_sector,
        cluster_count,
        fat_bits,
        root_cluster,
    })
}

/// 读 FAT12 表项（`fat` = 单份 FAT 切片；`clus` ≥ 2；切片不够长 → None）。
pub fn fat12_entry(fat: &[u8], clus: u32) -> Option<FatEntry> {
    if clus < 2 {
        return None; // 0/1 保留项——不是文件簇
    }
    let off = (clus as usize * 3) / 2;
    if fat.len() < off + 2 {
        return None;
    }
    let v = if clus % 2 == 0 {
        fat[off] as u32 | ((fat[off + 1] as u32 & 0x0F) << 8)
    } else {
        (fat[off] as u32 >> 4) | ((fat[off + 1] as u32) << 4)
    };
    match v {
        0 => Some(FatEntry::Free),
        FAT12_BAD => Some(FatEntry::Bad),
        FAT12_EOC_MIN..=0xFFF => Some(FatEntry::Eoc),
        2..=0xFF6 => Some(FatEntry::Next(v)),
        _ => None, // 0/1 出现在文件簇位 = 畸形（保留值非链指针）
    }
}

/// 写 FAT12 表项（[`fat12_entry`] 的写侧镜像——12 位紧包逆运算；簇 < 2 /
/// 值 1（保留值——落文件簇位即读侧认不回的畸形项）/ 值 > 0xFFF / 切片不够长
/// → None，None 拒绝契约：写不出就拒绝）。mkfat `fat12_set` 同式——python/
/// Rust 双实现写读共识。2026-12-07 起拒值 1：写成功 ⇒ 读侧必认回。
pub fn fat12_set(fat: &mut [u8], clus: u32, v: u32) -> Option<()> {
    if clus < 2 || v == 1 || v > 0xFFF {
        return None;
    }
    let off = (clus as usize * 3) / 2;
    if fat.len() < off + 2 {
        return None;
    }
    if clus % 2 == 0 {
        fat[off] = (v & 0xFF) as u8;
        fat[off + 1] = (fat[off + 1] & 0xF0) | ((v >> 8) as u8 & 0x0F);
    } else {
        fat[off] = (fat[off] & 0x0F) | (((v & 0x0F) as u8) << 4);
        fat[off + 1] = (v >> 4) as u8;
    }
    Some(())
}

/// 读 FAT16 表项（`fat12_entry` 的宽域对偶——u16le@2n 定宽，无奇偶紧包；
/// `clus` ≥ 2；切片不够长 → None）。
pub fn fat16_entry(fat: &[u8], clus: u32) -> Option<FatEntry> {
    if clus < 2 {
        return None; // 0/1 保留项——不是文件簇
    }
    let off = clus as usize * 2;
    if fat.len() < off + 2 {
        return None;
    }
    let v = u16le(fat, off) as u32;
    match v {
        0 => Some(FatEntry::Free),
        FAT16_BAD => Some(FatEntry::Bad),
        FAT16_EOC_MIN..=0xFFFF => Some(FatEntry::Eoc),
        2..=0xFFF6 => Some(FatEntry::Next(v)),
        _ => None, // 1 出现在文件簇位 = 畸形（保留值非链指针）
    }
}

/// 写 FAT16 表项（`fat16_entry` 的写侧镜像 / [`fat12_set`] 的宽域对偶——
/// 定宽全字节覆盖无邻位半 nibble；簇 < 2 / 值 > 0xFFFF / 切片不够长 →
/// None，None 拒绝契约同款；值 1 同 [`fat12_set`] 拒——写成功 ⇒ 读侧必认回）。
/// mkfat `fat16_set` 同式——python/Rust 双
/// 实现写读共识。
pub fn fat16_set(fat: &mut [u8], clus: u32, v: u32) -> Option<()> {
    if clus < 2 || v == 1 || v > 0xFFFF {
        return None;
    }
    let off = clus as usize * 2;
    if fat.len() < off + 2 {
        return None;
    }
    fat[off..off + 2].copy_from_slice(&(v as u16).to_le_bytes());
    Some(())
}

/// 读 FAT32 表项（`fat16_entry` 的宽域对偶——u32le@4n 定宽，低 28 位有效：
/// 高 4 位保留位读侧掩除不校验〔写侧保零〕）。`clus` ≥ 2；切片不够长 → None。
/// 值域：0 = Free、0x0FFFFFF7 = Bad、≥ 0x0FFFFFF8 = Eoc、2..=0x0FFFFFF6 =
/// Next；0/1 出现在文件簇位 = 畸形（None——与 12/16 位同契约）。
pub fn fat32_entry(fat: &[u8], clus: u32) -> Option<FatEntry> {
    if clus < 2 {
        return None; // 0/1 保留项——不是文件簇
    }
    let off = clus as usize * 4;
    if fat.len() < off + 4 {
        return None;
    }
    let v = u32le(fat, off) & FAT32_MASK;
    match v {
        0 => Some(FatEntry::Free),
        FAT32_BAD => Some(FatEntry::Bad),
        FAT32_EOC_MIN..=FAT32_MASK => Some(FatEntry::Eoc),
        2..=0x0FFF_FFF6 => Some(FatEntry::Next(v)),
        _ => None, // 1 出现在文件簇位 = 畸形（保留值非链指针）
    }
}

/// 写 FAT32 表项（`fat16_set` 的写侧对偶——u32le 定宽全字节覆盖，高 4 位
/// 保留位写零〔28 位域外值先拒——`v > FAT32_MASK` = None，读回必在域内〕；
/// 簇 < 2 / 值 1 或 0x0FFFFFF7 以上域外形态 / 切片不够长 → None，None 拒绝
/// 契约同款。mkfat `fat32_set` 同式——写读跨实现共识（FAT32_EOC 定值同源）。
pub fn fat32_set(fat: &mut [u8], clus: u32, v: u32) -> Option<()> {
    if clus < 2 || v == 1 || v > FAT32_MASK {
        return None;
    }
    let off = clus as usize * 4;
    if fat.len() < off + 4 {
        return None;
    }
    fat[off..off + 4].copy_from_slice(&v.to_le_bytes());
    Some(())
}

/// 从 `from` 起找首个空簇（Free）；`from < 2` 钳到 2（保留项不是分配
/// 域），扫描界 = `2 + cluster_count`（开区间）。None = 域内无空簇（调用
/// 方诚实拒—— fsmgr 侧 ST_FULL）。`bits` = 按宽选 entry 解码（V-2——
/// 12 位紧包流按 16 位解（反之亦然）是错位读，构造性不跨宽）。
pub fn find_free_cluster(
    fat: &[u8],
    from: u32,
    cluster_count: u32,
    bits: FatBits,
) -> Option<u32> {
    // 扫描界 = 盘面域（2 + cluster_count）与「切片读得出多少项」取小，全程 u64：
    // 此前 `2 + cluster_count` 在 u32 上算——`cluster_count` 给到 u32::MAX - 1 以上
    // 就回绕（debug panic；release 回绕成空区间，静默回 None），短切片配大域还要
    // 空转到域顶（2026-12-09 对抗巡检）。
    let end = (2u64 + cluster_count as u64).min(fat_entries(fat, bits)).min(u32::MAX as u64) as u32;
    let mut c = if from < 2 { 2 } else { from };
    if c >= end {
        return None;
    }
    match bits {
        FatBits::Fat16 => {
            // Only a zero word denotes a free cluster. The range guard
            // and fat_entries bound exclude partial words and empty ranges.
            fat[c as usize * 2..end as usize * 2]
                .chunks_exact(2)
                .position(|entry| entry == [0, 0])
                .map(|offset| c + offset as u32)
        }
        FatBits::Fat32 => {
            // Fixed-width entries: walk the rest of the bounded range as
            // whole 4-byte words, keeping the low 28 bits only (the
            // reserved high nibble is masked, never validated, exactly as
            // `fat32_entry` does). `end <= fat.len() / 4`, so every word
            // is whole and a partial tail is never read.
            let stop = end as usize * 4;
            fat[c as usize * 4..stop]
                .chunks_exact(4)
                .position(|e| u32le(e, 0) & FAT32_MASK == 0)
                .map(|i| c + i as u32)
        }
        FatBits::Fat12 => {
            // Align to the even member of a packed pair. The two edges
            // may be unpaired, so keep the ordinary decoder for them.
            if c & 1 != 0 {
                if matches!(fat12_entry(fat, c), Some(FatEntry::Free)) {
                    return Some(c);
                }
                c += 1;
            }
            let pairs = &fat[c as usize / 2 * 3..end as usize / 2 * 3];
            for bytes in pairs.chunks_exact(3) {
                if bytes[0] == 0 && bytes[1] & 0x0f == 0 {
                    return Some(c);
                }
                if bytes[2] == 0 && bytes[1] & 0xf0 == 0 {
                    return Some(c + 1);
                }
                c += 2;
            }
            (c < end && matches!(fat12_entry(fat, c), Some(FatEntry::Free))).then_some(c)
        }
    }
}

/// 计 FAT 域 2..2+cluster_count 内 Free 项数（C-2 刀 2：df/STATFS 的卷级
/// 空闲真值——[`find_free_cluster`] 的计数版）。任一项解码失败（切片短 /
/// 保留值落文件簇位 = 畸形）→ None 诚实拒：空闲计数是上报真值，不静默
/// 少计（alloc 扫描 [`find_free_cluster`] 跳过畸形项继续找——找得到首个
/// 空簇即够用，两面语义按消费方分立）。
pub fn count_free_clusters(fat: &[u8], cluster_count: u32, bits: FatBits) -> Option<u32> {
    // 切片须盖住整个盘面域（簇号 2..2 + cluster_count），盖不住 = 切片短 = 畸形：
    // 当场回 None，不进循环（循环界同样不再在 u32 上加——见 [`find_free_cluster`]）。
    let need = 2u64 + cluster_count as u64;
    if fat_entries(fat, bits) < need {
        return None;
    }
    let mut n = 0u32;
    if matches!(bits, FatBits::Fat16) {
        // Fixed-width entries: the FAT16 mirror of the FAT32 path below,
        // walked as whole 2-byte words. The coverage gate above guarantees
        // `fat.len() >= 2 * need`, so every word is whole; cluster 2 starts
        // at byte 4, so clusters 2..need are exactly bytes 4..2*need.
        let stop = (need.min(u32::MAX as u64) as usize) * 2;
        for e in fat[4..stop].chunks_exact(2) {
            match u16le(e, 0) {
                0 => n += 1,
                // Reserved value 1: the only value `fat16_entry` rejects
                // for an in-range, covered cluster (malformed) -> abort
                // with None exactly like `?` did.
                1 => return None,
                // Bad / Eoc / Next: not free, nothing else to do.
                _ => {}
            }
        }
        return Some(n);
    }
    if matches!(bits, FatBits::Fat32) {
        // Fixed-width entries: walk the whole bounded range as whole 4-byte
        // words, keeping the low 28 bits only (the reserved high nibble is
        // masked, never validated, exactly as `fat32_entry` does). The
        // coverage gate above guarantees `fat.len() >= 4 * need`, so every
        // word is whole and a partial tail is never read. `stop` is the same
        // bound as the packed scan below, clamped to the u32 cluster domain.
        let stop = (need.min(u32::MAX as u64) as usize) * 4;
        for e in fat[8..stop].chunks_exact(4) {
            match u32le(e, 0) & FAT32_MASK {
                0 => n += 1,
                // The only value `fat32_entry` rejects for an in-range,
                // covered cluster (reserved value 1 = malformed): abort with
                // None exactly like `?` did.
                1 => return None,
                // Bad / Eoc / Next: not free, nothing else to do.
                _ => {}
            }
        }
        return Some(n);
    }
    // FAT12 packs two entries in three bytes. Skip reserved entries 0/1.
    // Unlike allocation, counting must reject value 1 in either half.
    let end = need.min(u32::MAX as u64) as u32;
    let stop = end as usize / 2 * 3;
    for pair in fat[3..stop].chunks_exact(3) {
        let even = u16le(pair, 0) & 0x0fff;
        let odd = u16le(pair, 1) >> 4;
        if even == 1 || odd == 1 {
            return None;
        }
        n += u32::from(even == 0) + u32::from(odd == 0);
    }
    // An odd count ends with a single even entry. Its neighbour's high
    // nibble may be present but is outside the requested domain.
    if end & 1 != 0 && matches!(fat12_entry(fat, end - 1)?, FatEntry::Free) {
        n += 1;
    }
    Some(n)
}

#[cfg(test)]
mod count_free_clusters_fat32_diff_tests {
    use super::*;

    /// Oracle: the generic per-entry shape (every cluster decoded through
    /// `fat32_entry`, a malformed entry aborting with None). The word-walk
    /// FAT32 path must agree with it on every input.
    fn entrywise(fat: &[u8], cluster_count: u32) -> Option<u32> {
        let need = 2u64 + cluster_count as u64;
        if fat_entries(fat, FatBits::Fat32) < need {
            return None;
        }
        let mut n = 0u32;
        for c in 2..need.min(u32::MAX as u64) as u32 {
            if matches!(fat32_entry(fat, c)?, FatEntry::Free) {
                n += 1;
            }
        }
        Some(n)
    }

    fn put(fat: &mut [u8], clus: u32, v: u32) {
        let off = clus as usize * 4;
        fat[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }

    #[test]
    fn fat32_word_walk_matches_entrywise_decode_exhaustively() {
        // One raw word per class `fat32_entry` tells apart, including words
        // whose reserved high nibble is set: 0xF000_0000 masks to Free,
        // 0xF000_0001 masks to the malformed reserved value 1, 0x1000_0002
        // masks to a plain Next. Entries 0/1 carry garbage on purpose: they
        // are reserved and must never be consulted.
        let values: [u32; 10] = [
            0x0000_0000, 0x0000_0001, 0x0000_0002, 0x0FFF_FFF6, 0x0FFF_FFF7,
            0x0FFF_FFF8, 0x0FFF_FFFF, 0xF000_0000, 0xF000_0001, 0x1000_0002,
        ];
        let mut fat = [0u8; 32];
        put(&mut fat, 0, 0xFFFF_FFF0);
        put(&mut fat, 1, 0xFFFF_FFF1);
        put(&mut fat, 5, 0x0FFF_FFF7);
        put(&mut fat, 6, 0xF000_0000);
        put(&mut fat, 7, 0x0000_0001);
        for &a in &values {
            for &b in &values {
                for &c in &values {
                    put(&mut fat, 2, a);
                    put(&mut fat, 3, b);
                    put(&mut fat, 4, c);
                    // Fully covered tables.
                    for cluster_count in 0..=6u32 {
                        assert_eq!(
                            count_free_clusters(&fat, cluster_count, FatBits::Fat32),
                            entrywise(&fat, cluster_count),
                            "a={:#x} b={:#x} c={:#x} cluster_count={}",
                            a,
                            b,
                            c,
                            cluster_count
                        );
                    }
                    // Every shorter slice, partial trailing bytes included:
                    // the coverage gate must fire exactly where the oracle's does.
                    for cluster_count in 0..=6u32 {
                        let covered = (2 + cluster_count as usize) * 4;
                        for len in 0..covered {
                            let short = &fat[..len];
                            assert_eq!(
                                count_free_clusters(short, cluster_count, FatBits::Fat32),
                                entrywise(short, cluster_count),
                                "a={:#x} b={:#x} c={:#x} len={} cluster_count={}",
                                a,
                                b,
                                c,
                                len,
                                cluster_count
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn fat32_word_walk_matches_entrywise_decode_on_long_tables() {
        // Deterministic xorshift, so the test is reproducible without deps.
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..200 {
            let entries = 2 + (next() % 4096) as usize;
            // 0..=3 trailing bytes that never form a whole entry.
            let mut fat = vec![0u8; entries * 4 + (next() % 4) as usize];
            for clus in 0..entries as u32 {
                let v = match next() % 16 {
                    0..=5 => 0,
                    6 => 1,
                    7 => 0x0FFF_FFF7,
                    8 | 9 => 0x0FFF_FFF8 | ((next() & 7) as u32),
                    10 => 0xF000_0000,
                    11 => 0xF000_0001,
                    _ => ((next() as u32) & 0x0FFF_FFF6) | 2,
                };
                put(&mut fat, clus, v);
            }
            // Sampled counts: covered ones (both ends and the middle) and
            // ones that overshoot the table so the gate is exercised too.
            let e = entries as u32;
            for &cluster_count in &[0, 1, e / 2, e - 2, e - 1, e, e + 1, e + 3] {
                assert_eq!(
                    count_free_clusters(&fat, cluster_count, FatBits::Fat32),
                    entrywise(&fat, cluster_count),
                    "entries={} cluster_count={}",
                    entries,
                    cluster_count
                );
            }
        }
    }
}

/// 解析 32B 根目录项（长度 != 32 → None）。子目录（attr 含 0x10 且不含 0x08）与文件同
/// 构解码（C-0 刀 3：DIR 属性项即目录文件——簇链头的载体）；目录的
/// size 域按规范恒 0、簇 1 保留同拒。
pub fn dir_entry(e: &[u8]) -> Option<DirKind> {
    if e.len() != 32 {
        return None;
    }
    match e[0] {
        0x00 => return Some(DirKind::End),
        0xE5 => return Some(DirKind::Skip), // 删除项
        _ => {}
    }
    let decode = |kind: fn(DirFile) -> DirKind| -> Option<DirKind> {
        let mut name = [0u8; 11];
        name.copy_from_slice(&e[0..11]);
        let first = u16le(e, 26) as u32;
        let size = u32le(e, 28);
        if first == 1 || (first == 0 && size > 0) {
            return None; // 簇 1 保留；首簇 0 仅配 size=0（空文件/空目录——
        }              // A-6 `>` 建空文件面），带长度即畸形
        Some(kind(DirFile { name, first_clus: first, size }))
    };
    // 卷标位（0x08）置位即非文件非目录：LFN 段（0x0F）、卷标（0x08）与两者跟
    // 别的位混置的畸形项全在此——与 `dir_cluster_is_empty` 同口径（此前只认
    // 0x0F/0x08 两个精确值，0x09/0x18/0x28 一类被当成文件列出、rmdir 却按
    // 卷标略过：列得出的目录删得掉。2026-12-07 对抗巡检）。
    match e[11] {
        a if a & 0x08 != 0 => Some(DirKind::Skip),
        // Directory is a flag, not a complete attribute value. Volume
        // labels (including LFN fragments) have already been skipped.
        a if a & 0x10 != 0 => {
            if u32le(e, 28) != 0 {
                return None; // 目录项 size 域规范恒 0（两端同约定——mkfat
            }              // 造 0，非 0 = 畸形拒绝不静默按文件面目走查）
            decode(DirKind::Dir)
        }
        _ => decode(DirKind::File),
    }
}

/// 子项表扫描的停机因（[`dir_scan`] 的返回）。
#[derive(Debug, PartialEq, Eq)]
pub enum DirScan {
    /// 这一段扫完：目录可能还有后续项——调用方续下一段（簇链的下一簇）；
    /// 没有下一段就是目录尽。
    Continue,
    /// 页满：`emit` 拒收了当前项——它与它之后的项都还没进页（目录的
    /// more 置真；客户端续取的下一页首项就是它）。
    Full,
    /// 撞上 0x00 终结项：目录尽，之后的段不用看。
    End,
}

/// 子项表分页扫描（纯核——fsmgr 的簇链走查与根目录区共用）：`buf` = 一段
/// 连续的 32B 目录项（一个簇，或根目录区；尾巴不是整项的部分不看）。
/// 自第 `*skip` 个**可见项**起，逐项把显示名交给 `emit(name, is_dir)`
/// （返回 false = 页满）；`*skip` 随扫随减，调用方跨段续扫时原样传入
/// （进页过程中它保持 0）。可见项 = 文件/子目录项里显示名不在 `shadow`
/// 表中的（`None` = 不设影子；根 overlay 用它滤掉 RAM 已有的同名项）；
/// 卷标/LFN/删除项/畸形项/显示名编不出的项（含名域带 NUL、域内空格、空基名
/// 的项——[`fat11_display`] 的拒面）一律跳过且**不计入项序**。
pub fn dir_scan(
    buf: &[u8],
    skip: &mut usize,
    shadow: Option<&[&[u8]]>,
    emit: &mut dyn FnMut(&[u8], bool) -> bool,
) -> DirScan {
    let mut tmp = [0u8; 12]; // 8.3 显示名最长 12（8+1+3）
    for i in 0..buf.len() / 32 {
        let e = &buf[i * 32..i * 32 + 32];
        let (name11, is_dir) = match dir_entry(e) {
            Some(DirKind::File(f)) => (f.name, false),
            Some(DirKind::Dir(d)) => (d.name, true), // 子目录名同列（名字面无区分）
            Some(DirKind::End) => return DirScan::End,
            _ => continue, // 卷标/LFN/删除项/畸形项
        };
        // 子目录首两项 `.` / `..`（FAT 规范的自身与父目录指针，fsmgr 建目录与 mkfat
        // FAT16 引导卷都写）不是可列项——READDIR 的消费方是 ls 一类，照 POSIX 不列
        // 点项（2026-12-03 FAT 子目录写入刀；此前 FAT16 样件里它们会当两个目录列出）。
        if &name11 == b".          " || &name11 == b"..         " {
            continue;
        }
        let Some(dn) = fat11_display(&name11, &mut tmp) else { continue };
        let disp = &tmp[..dn];
        if shadow.is_some_and(|s| s.iter().any(|rn| *rn == disp)) {
            continue; // 被上层影子（RAM 副本已列）
        }
        if *skip > 0 {
            *skip -= 1; // 前面各页已列过的项
            continue;
        }
        if !emit(disp, is_dir) {
            return DirScan::Full;
        }
    }
    DirScan::Continue
}

/// 编码 32B 根目录文件项（A-6 写基元）：attr = 0x20 ARCHIVE、日期定值
/// `FAT_ENTRY_DATE`、时间戳零——与 mkfat `dir_entry` **逐字节同形**（写读
/// 跨实现共识的可对拍面）。`first_clus` 1 / 标记值域（`bits` 分派：Fat12
/// 拒 > 0xFF6、Fat16 拒 > 0xFFF6）/ 0 配 size>0 → None——与 [`dir_entry`]
/// 拒面互为镜像；输出可被 [`dir_entry`] 原样认回。
pub fn encode_file_entry(
    name11: &[u8; 11],
    first_clus: u32,
    size: u32,
    out: &mut [u8; 32],
    bits: FatBits,
) -> Option<()> {
    let clus_max = match bits {
        FatBits::Fat12 => 0xFF6,
        FatBits::Fat16 => 0xFFF6,
        // FAT32 首簇 64 位双域（:20 高 16 + :26 低 16）——本编码器现只写 :26
        // 低域，故 Fat32 域暂限 first_clus ≤ 0xFFFF（目录项高域补写随消费刀）。
        FatBits::Fat32 => 0xFFFF,
    };
    if first_clus == 1 || first_clus > clus_max || (first_clus == 0 && size > 0) {
        return None;
    }
    *out = [0u8; 32];
    out[..11].copy_from_slice(name11);
    out[11] = 0x20; // ATTR_ARCHIVE
    out[24..26].copy_from_slice(&FAT_ENTRY_DATE.to_le_bytes());
    out[26..28].copy_from_slice(&(first_clus as u16).to_le_bytes());
    out[28..32].copy_from_slice(&size.to_le_bytes());
    Some(())
}

/// 8.3 名（"NAME    EXT"）→ 显示名（"NAME.EXT"，去基名/扩展名尾随空格；
/// 无扩展名则无点）。out 太短，或名域不规整——带 NUL、基名全空格、空格不在
/// 域尾（域内空格）——→ None（None 拒绝契约：编不出就拒绝）。
///
/// 名域规整是传输安全前提：显示名进的是分隔符协议（READDIR 面 NUL 分隔、
/// LIST 面空格分隔）——带 NUL 或空格的名字会在消费方撕裂成别的项/空项，
/// 空名进不了页。畸形/撕裂目录项里的这类名字一律不出显示名（各消费点
/// `None` 即跳过该项），而不是原样透传（2026-12-07 对抗巡检）。字符集本身
/// 不限（规范许可的 `~` `+` 与 OEM 高位字节照过；小写/分隔符以外的控制字符
/// 属展示面）。
pub fn fat11_display(name11: &[u8; 11], out: &mut [u8]) -> Option<usize> {
    let shaped = |f: &[u8]| match f.iter().position(|&b| b == b' ') {
        // 首个空格之后全是空格（空格只做域尾填充），之前没有 NUL。
        Some(i) => f[i..].iter().all(|&b| b == b' ') && f[..i].iter().all(|&b| b != 0),
        None => f.iter().all(|&b| b != 0),
    };
    if name11[0] == b' ' || !shaped(&name11[..8]) || !shaped(&name11[8..]) {
        return None;
    }
    let base_end = 8 - name11[0..8].iter().rev().take_while(|&&b| b == b' ').count();
    let ext_end = 11 - name11[8..11].iter().rev().take_while(|&&b| b == b' ').count();
    let need = base_end + if ext_end > 8 { 1 + (ext_end - 8) } else { 0 };
    if out.len() < need {
        return None;
    }
    let mut n = 0;
    out[..base_end].copy_from_slice(&name11[..base_end]);
    n += base_end;
    if ext_end > 8 {
        out[n] = b'.';
        n += 1;
        out[n..n + (ext_end - 8)].copy_from_slice(&name11[8..ext_end]);
        n += ext_end - 8;
    }
    Some(n)
}

/// 显示名 → 8.3 名（只收 **[A-Z0-9]**：小写/其它字符全拒——命名空间按
/// 构造隔离 RAM 层小写名；基名 ≤ 8、扩展名 ≤ 3、至多一个点、非空基名）。
pub fn name_to_fat11(name: &[u8]) -> Option<[u8; 11]> {
    let (base, ext) = match name.iter().position(|&b| b == b'.') {
        Some(i) => (&name[..i], &name[i + 1..]),
        None => (name, &[][..]),
    };
    if base.is_empty() || base.len() > 8 || ext.len() > 3 {
        return None;
    }
    if name.iter().filter(|&&b| b == b'.').count() > 1 {
        return None;
    }
    let ok = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit();
    if !base.iter().all(|&b| ok(b)) || !ext.iter().all(|&b| ok(b)) {
        return None;
    }
    let mut n11 = [b' '; 11];
    n11[..base.len()].copy_from_slice(base);
    n11[8..8 + ext.len()].copy_from_slice(ext);
    Some(n11)
}

/// 按 FAT 位宽取写侧链尾标记（[`FAT12_EOC`] / [`FAT16_EOC`]）。
#[inline]
pub const fn fat_eoc(bits: FatBits) -> u32 {
    match bits {
        FatBits::Fat12 => FAT12_EOC,
        FatBits::Fat16 => FAT16_EOC,
        FatBits::Fat32 => FAT32_EOC,
    }
}

/// 按 FAT 位宽读第 `clus` 号表项（[`fat12_entry`] / [`fat16_entry`] 统一分派）。
#[inline]
pub fn fat_entry(fat: &[u8], clus: u32, bits: FatBits) -> Option<FatEntry> {
    match bits {
        FatBits::Fat12 => fat12_entry(fat, clus),
        FatBits::Fat16 => fat16_entry(fat, clus),
        FatBits::Fat32 => fat32_entry(fat, clus),
    }
}

/// 按 FAT 位宽写第 `clus` 号表项（[`fat12_set`] / [`fat16_set`] 统一分派）。
#[inline]
pub fn fat_set(fat: &mut [u8], clus: u32, v: u32, bits: FatBits) -> Option<()> {
    match bits {
        FatBits::Fat12 => fat12_set(fat, clus, v),
        FatBits::Fat16 => fat16_set(fat, clus, v),
        FatBits::Fat32 => fat32_set(fat, clus, v),
    }
}

/// FAT 切片读得出多少个表项（簇号小于它的才读得出）：Fat16 每项 2 字节，Fat12 每项
/// 12 位（奇数项要读到下一字节，所以是 `len * 2 / 3` 而不是 `(len - 1) * 2 / 3`——
/// 与 [`fat12_entry`] 的 `off + 2 <= len` 同口径）。
const fn fat_entries(fat: &[u8], bits: FatBits) -> u64 {
    match bits {
        FatBits::Fat16 => fat.len() as u64 / 2,
        FatBits::Fat12 => fat.len() as u64 * 2 / 3,
        FatBits::Fat32 => fat.len() as u64 / 4,
    }
}

/// 校验 BPB 声明的 FAT 字节宽是否足以覆盖全部 `2 + cluster_count` 个表项：
/// 拦「簇数落在 FAT16 域而 `fat_sz` 只有 2 扇区」之类自不一致的畸形 BPB（无此门
/// 则后续查高簇号时表内越界）。
pub fn fat_table_covers_clusters(bpb: &Bpb) -> bool {
    let Some(entries) = (bpb.cluster_count as u64).checked_add(2) else {
        return false;
    };
    let Some(need_bytes) = (match bpb.fat_bits {
        FatBits::Fat12 => entries.checked_mul(3).and_then(|v| v.checked_add(1)).map(|v| v / 2),
        FatBits::Fat16 => entries.checked_mul(2),
        FatBits::Fat32 => entries.checked_mul(4),
    }) else {
        return false;
    };
    let Some(have_bytes) = (bpb.fat_sz as u64).checked_mul(bpb.bps as u64) else {
        return false;
    };
    have_bytes >= need_bytes
}

/// 扫描 LBA0 扇区的 MBR 分区表，返回首个 FAT12/FAT16 分区（类型 `0x01`/`0x04`/
/// `0x06`/`0x0E` 且起始 LBA 与扇区数均非零）的起始 LBA。无 `0x55AA` 签名或无
/// FAT 分区返回 `None`（零分配、纯字节检查）。
pub fn mbr_fat_lba(lba0: &[u8; 512]) -> Option<u32> {
    if lba0[510] != 0x55 || lba0[511] != 0xAA {
        return None;
    }
    for slot in 0..4 {
        let o = 446 + slot * 16;
        let ptype = lba0[o + 4];
        if !matches!(ptype, 0x01 | 0x04 | 0x06 | 0x0E) {
            continue;
        }
        let lba = u32::from_le_bytes([lba0[o + 8], lba0[o + 9], lba0[o + 10], lba0[o + 11]]);
        let secs = u32::from_le_bytes([lba0[o + 12], lba0[o + 13], lba0[o + 14], lba0[o + 15]]);
        if lba > 0 && secs > 0 {
            return Some(lba);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// FAT 子目录写入刀（2026-12-03）：路径键与目录项表的写侧基元。全是「字节 ↔ 结构」的
// 无状态纯函数（零分配、零 unsafe）；扇区读写、簇链走查、崩溃次序的编排全在 fsmgr。
// ---------------------------------------------------------------------------

/// FAT 路径的段数帽（与 berry-fsproto 的 `PATH_DEPTH_MAX` 同值——测试里对拍）。
pub const FAT_PATH_SEGS_MAX: usize = 8;

/// wire 路径（NUL 分段）→ 全大写 8.3 路径：逐段折成 11 字节名写进 `segs`，回段数。
/// 任一段为空、段数超帽、或不是大写 8.3 名（小写、连字符、多点）都回 None——
/// 这类路径按构造留在 RAM 覆盖层（名字空间按写法分层，模块头注）。
pub fn parse_fat_path(path: &[u8], segs: &mut [[u8; 11]; FAT_PATH_SEGS_MAX]) -> Option<usize> {
    let mut n = 0usize;
    for seg in path.split(|&b| b == 0) {
        let slot = segs.get_mut(n)?;
        *slot = name_to_fat11(seg)?;
        n += 1;
    }
    (n > 0).then_some(n)
}

/// 一段目录项表里可放新项的槽位（[`dir_free_slot`] 的返回）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirSlot {
    /// 第 idx 项是删除项（0xE5）——沿用：终结标记仍在后面，最省事。
    Reuse(usize),
    /// 第 idx 项起从未用过（0x00 终结标记处）。
    Fresh(usize),
    /// 这一段没有空槽。
    Full,
}

/// 在一段连续目录项表里找可放新项的槽：按项序扫，删除项（0xE5）与终结项（0x00）
/// 谁先出现用谁；都没有回 [`DirSlot::Full`]。调用方对 `Fresh` 另管终结标记——它若是
/// 目录最后一段的最后一项，写完后目录就没有 0x00 结尾了，fsmgr 在那种情形下先给目录
/// 接一个清零簇。
pub fn dir_free_slot(buf: &[u8]) -> DirSlot {
    for i in 0..buf.len() / 32 {
        match buf[i * 32] {
            0xE5 => return DirSlot::Reuse(i),
            0x00 => return DirSlot::Fresh(i),
            _ => {}
        }
    }
    DirSlot::Full
}

/// 在一段目录项表里找名为 `n11` 的项，回（项序，分类）；没有回 None。终结项即停。
pub fn dir_find(buf: &[u8], n11: &[u8; 11]) -> Option<(usize, DirKind)> {
    for i in 0..buf.len() / 32 {
        let e = &buf[i * 32..i * 32 + 32];
        match dir_entry(e) {
            Some(DirKind::End) => return None,
            Some(DirKind::File(f)) if &f.name == n11 => return Some((i, DirKind::File(f))),
            Some(DirKind::Dir(d)) if &d.name == n11 => return Some((i, DirKind::Dir(d))),
            _ => {}
        }
    }
    None
}

/// 把一项写进目录项表的第 `idx` 槽（越界回 false，不动表）。
pub fn dir_put_entry(buf: &mut [u8], idx: usize, e: &[u8; 32]) -> bool {
    let Some(end) = idx.checked_add(1).and_then(|n| n.checked_mul(32)) else {
        return false;
    };
    if end > buf.len() {
        return false;
    }
    buf[end - 32..end].copy_from_slice(e);
    true
}

/// 把目录项表的第 `idx` 槽标成删除项（首字节 0xE5，其余字节原样——留给卸载工具
/// 与 fsck 认旧名）；越界回 false，不动表。
pub fn dir_mark_deleted(buf: &mut [u8], idx: usize) -> bool {
    let Some(end) = idx.checked_add(1).and_then(|n| n.checked_mul(32)) else {
        return false;
    };
    if end > buf.len() {
        return false;
    }
    buf[end - 32] = 0xE5;
    true
}

/// 一段目录项表里的项数上限。
pub const fn dir_entries(buf_len: usize) -> usize {
    buf_len / 32
}

/// 子目录的一簇是不是「空目录」：除了自身（`.`）与父目录（`..`）两项，没有任何活动
/// 项。0x00 终结项之后不看；删除项、长名段、卷标不算活动项。回 false = 里面还有
/// 文件或子目录（rmdir 该拒）。
pub fn dir_cluster_is_empty(buf: &[u8]) -> bool {
    for i in 0..buf.len() / 32 {
        let e = &buf[i * 32..i * 32 + 32];
        match e[0] {
            0x00 => return true,
            0xE5 => continue,
            _ => {}
        }
        if e[11] == 0x0F || e[11] & 0x08 != 0 {
            continue; // 长名段 / 卷标
        }
        if &e[..11] == b".          " || &e[..11] == b"..         " {
            continue;
        }
        return false;
    }
    true
}

/// 目录项（子目录）：attr = 0x10、size 恒 0、日期定值。`first_clus` 须在簇号域内
/// （与 [`encode_file_entry`] 同拒面；空目录的 0 首簇不收——fsmgr 建目录必给簇）。
pub fn encode_dir_entry(
    name11: &[u8; 11],
    first_clus: u32,
    out: &mut [u8; 32],
    bits: FatBits,
) -> Option<()> {
    let clus_max = match bits {
        FatBits::Fat12 => 0xFF6,
        FatBits::Fat16 => 0xFFF6,
        // Fat32 首簇双域（:20 高 + :26 低）——本编码器只写 :26 低域，暂限
        // ≤ 0xFFFF（高域补写随消费刀；encode_file_entry 同约定）。
        FatBits::Fat32 => 0xFFFF,
    };
    if first_clus < 2 || first_clus > clus_max {
        return None;
    }
    *out = [0u8; 32];
    out[..11].copy_from_slice(name11);
    out[11] = 0x10; // ATTR_DIRECTORY
    out[24..26].copy_from_slice(&FAT_ENTRY_DATE.to_le_bytes());
    out[26..28].copy_from_slice(&(first_clus as u16).to_le_bytes());
    Some(())
}

/// 初始化新建子目录的首簇：整簇清零，头两项写 `.`（指本簇）与 `..`（指父目录的
/// 首簇；父是根目录按规范写 0）。`buf` 至少 64 字节。自身簇号越域回 None；
/// 父簇号须是 0 或本宽域内的簇（≥ 2 且 ≤ 标记值域下界）——越域/保留簇 1
/// 同拒，不静默截成 16 位写盘（读侧 `dir_entry` 认不回 `..`）。
pub fn init_dir_cluster(buf: &mut [u8], self_clus: u32, parent_clus: u32, bits: FatBits) -> Option<()> {
    let clus_max = match bits {
        FatBits::Fat12 => 0xFF6,
        FatBits::Fat16 => 0xFFF6,
        FatBits::Fat32 => 0xFFFF, // 同 encode_dir_entry：:20 高域随消费刀。
    };
    if buf.len() < 64
        || self_clus < 2
        || self_clus > clus_max
        || parent_clus == 1
        || parent_clus > clus_max
    {
        return None;
    }
    buf.fill(0);
    let mut dot = [0u8; 32];
    encode_dir_entry(b".          ", self_clus, &mut dot, bits)?;
    buf[..32].copy_from_slice(&dot);
    let mut dotdot = [0u8; 32];
    // `..` 的首簇可以是 0（父是根）——encode_dir_entry 不收 0，手写这一项。
    dotdot[..11].copy_from_slice(b"..         ");
    dotdot[11] = 0x10;
    dotdot[24..26].copy_from_slice(&FAT_ENTRY_DATE.to_le_bytes());
    dotdot[26..28].copy_from_slice(&(parent_clus as u16).to_le_bytes());
    buf[32..64].copy_from_slice(&dotdot);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// mkfat.py --fixture 产物（确定性字节进 git）：卷前缀 30 扇区 =
    /// boot(1) + 双 FAT(4) + 根目录(1) + 簇 2..7 数据（文件 + fixture
    /// 专列子目录 DATA——C-0 刀 3 共识基准，默认盘不含）。
    const FX: &[u8] = include_bytes!("../tests/volume_fixture.bin");

    /// mkfat.py --fixture16 产物（V-2 FAT16 共识基准，确定性字节进 git）：
    /// 16384 扇区卷的确定性前缀 58 扇区 = boot(1) + 双 FAT(16×2=32) +
    /// 根目录(1) + 簇 2..7 数据（6 簇 ×4 扇区）；簇数 4087 恰贴 FAT12/16
    /// 分界。子目录构造体与 FAT12 侧不同形（build_volume_puts 产 `./..`
    /// 首两项——EDK2 FatDxe 友好），两端约定见 mkfat.py 头注。
    const FX16: &[u8] = include_bytes!("../tests/volume_fixture_fat16.bin");

    fn fat0() -> &'static [u8] {
        &FX[512..512 + 1024] // FAT0 @ 卷扇区 1
    }

    fn root() -> &'static [u8] {
        &FX[5 * 512..6 * 512] // 根目录 @ 卷扇区 5
    }

    /// FX16 的 FAT0 切片（字面偏移与 parse 派生值互检——两源钉板防漂移）。
    fn fat0_16() -> &'static [u8] {
        let g = parse_bpb(&FX16[..512]).unwrap();
        assert_eq!((g.fat_sector, g.fat_sz), (1, 16));
        &FX16[512..17 * 512] // FAT0 @ 卷扇区 1..17
    }

    /// FX16 的根目录切片（同上互检）。
    fn root_16() -> &'static [u8] {
        let g = parse_bpb(&FX16[..512]).unwrap();
        assert_eq!((g.root_sector, g.root_secs), (33, 1));
        &FX16[33 * 512..34 * 512] // 根目录 @ 卷扇区 33
    }

    /// mkfat `fat12_set` 同式写侧（**独立于** [`fat12_set`] 的钉板实现——
    /// 双绿即跨实现写侧共识；被 `fat12_set_consensus_and_bounds` 对拍、
    /// `fat12_parity_and_exact_fit`/`find_free_cluster_scan` 复用）。
    fn pack(fat: &mut [u8], n: u32, v: u32) {
        let off = (n as usize * 3) / 2;
        if n % 2 == 0 {
            fat[off] = (v & 0xFF) as u8;
            fat[off + 1] = (fat[off + 1] & 0xF0) | ((v >> 8) as u8 & 0x0F);
        } else {
            fat[off] = (fat[off] & 0x0F) | (((v & 0x0F) as u8) << 4);
            fat[off + 1] = (v >> 4) as u8;
        }
    }

    /// mkfat `fat16_set` 同式写侧（`pack` 的宽域对偶——独立于 [`fat16_set`]
    /// 的 u16le 定宽钉板，双绿即跨实现写侧共识）。
    fn pack16(fat: &mut [u8], n: u32, v: u32) {
        let off = n as usize * 2;
        fat[off..off + 2].copy_from_slice(&(v as u16).to_le_bytes());
    }

    #[test]
    fn bpb_fixture_consensus() {
        // 跨实现共识①：mkfat 造的 BPB 被 Rust 解析器逐字段认回。
        let g = parse_bpb(&FX[..512]).unwrap();
        assert_eq!(g.bps, 512);
        assert_eq!(g.spc, 4);
        assert_eq!(g.reserved, 1);
        assert_eq!(g.nfats, 2);
        assert_eq!(g.root_entries, 16);
        assert_eq!(g.total, 2032);
        assert_eq!(g.fat_sz, 2);
        assert_eq!(g.hidden, 16);
        assert_eq!(g.fat_sector, 1);
        assert_eq!(g.root_sector, 5);
        assert_eq!(g.root_secs, 1);
        assert_eq!(g.data_sector, 6);
        assert_eq!(g.cluster_count, 506);
    }

    #[test]
    fn fat_chain_fixture_consensus() {
        // 跨实现共识②：HELLO.TXT 单簇（2, EOC）；PATTERN.BIN 链 3→4→5；
        // fixture 专列 DATA 目录单簇 6、其子 NOTE.TXT 单簇 7（C-0 刀 3）。
        let fat = fat0();
        assert_eq!(fat12_entry(fat, 2), Some(FatEntry::Eoc));
        assert_eq!(fat12_entry(fat, 3), Some(FatEntry::Next(4)));
        assert_eq!(fat12_entry(fat, 4), Some(FatEntry::Next(5)));
        assert_eq!(fat12_entry(fat, 5), Some(FatEntry::Eoc));
        assert_eq!(fat12_entry(fat, 6), Some(FatEntry::Eoc));
        assert_eq!(fat12_entry(fat, 7), Some(FatEntry::Eoc));
        assert_eq!(fat12_entry(fat, 8), Some(FatEntry::Free));
    }

    #[test]
    fn dir_fixture_consensus() {
        // 跨实现共识③：卷标 Skip + 两文件项 + 目录项（fixture 专列）+ End。
        let r = root();
        assert_eq!(dir_entry(&r[0..32]), Some(DirKind::Skip)); // BERRYOS 卷标
        match dir_entry(&r[32..64]).unwrap() {
            DirKind::File(f) => {
                assert_eq!(&f.name, b"HELLO   TXT");
                assert_eq!((f.first_clus, f.size), (2, 28));
            }
            other => panic!("项 1 应为文件：{:?}", other),
        }
        match dir_entry(&r[64..96]).unwrap() {
            DirKind::File(f) => {
                assert_eq!(&f.name, b"PATTERN BIN");
                assert_eq!((f.first_clus, f.size), (3, 5000));
            }
            other => panic!("项 2 应为文件：{:?}", other),
        }
        match dir_entry(&r[96..128]).unwrap() {
            DirKind::Dir(d) => {
                assert_eq!(&d.name, b"DATA       ");
                assert_eq!((d.first_clus, d.size), (6, 0));
            }
            other => panic!("项 3 应为目录：{:?}", other),
        }
        assert_eq!(dir_entry(&r[128..160]), Some(DirKind::End));
    }

    #[test]
    fn subdir_chain_consensus() {
        // 跨实现共识⑤（C-0 刀 3）：子目录链走查——根 DATA@6 → 目录簇 6
        // = 子项表（NOTE.TXT@7 + End 终结 + 尾零）→ 簇 7 = 子文件字节
        // （簇尾零填）。fsmgr resolve 同几何消费，此处先钉。
        let g = parse_bpb(&FX[..512]).unwrap();
        let clus_off = |c: u32| -> usize {
            (g.data_sector as usize + (c as usize - 2) * g.spc as usize) * g.bps as usize
        };
        let d = &FX[clus_off(6)..];
        match dir_entry(&d[0..32]).unwrap() {
            DirKind::File(f) => {
                assert_eq!(&f.name, b"NOTE    TXT");
                assert_eq!((f.first_clus, f.size), (7, 24));
            }
            other => panic!("目录簇首项应为 NOTE.TXT：{:?}", other),
        }
        assert_eq!(dir_entry(&d[32..64]), Some(DirKind::End));
        assert!(d[64..2048].iter().all(|&b| b == 0)); // 终结后整簇余零
        let n = clus_off(7);
        assert_eq!(&FX[n..n + 24], b"berryos fat subdir note\n");
        assert!(FX[n + 24..n + 2048].iter().all(|&b| b == 0)); // 簇尾零填
    }

    #[test]
    fn file_bytes_fixture_consensus() {
        // 跨实现共识④：几何折算（data_sector + (clus-2)*spc）下文件字节
        // 逐位对上——fsmgr 同式消费，此处先钉。
        let g = parse_bpb(&FX[..512]).unwrap();
        let clus_off = |c: u32| -> usize {
            (g.data_sector as usize + (c as usize - 2) * g.spc as usize) * g.bps as usize
        };
        let hello = &FX[clus_off(2)..clus_off(2) + 28];
        assert_eq!(hello, b"berryos fat read-only hello\n");
        // PATTERN.BIN 跨 3 簇（5000B > 2 簇 4096B——链尾簇偏移越过簇界）。
        let mut expect = [0u8; 5000];
        for (i, b) in expect.iter_mut().enumerate() {
            *b = ((i * 31 + 7) % 256) as u8;
        }
        let c3 = clus_off(3);
        assert_eq!(&FX[c3..c3 + 5000], &expect);
        // 簇尾零填（size 之外到簇界）。
        assert!(FX[c3 + 5000..c3 + 3 * 2048].iter().all(|&b| b == 0));
    }

    #[test]
    fn bpb_rejects_malformed() {
        // 局部小工具（切片参数——各 bad 副本共用）。
        fn u16at(b: &mut [u8], o: usize, v: u16) {
            b[o..o + 2].copy_from_slice(&v.to_le_bytes());
        }
        fn u32at(b: &mut [u8], o: usize, v: u32) {
            b[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
        let mut b = [0u8; 512];
        b[510] = 0x55;
        b[511] = 0xAA;
        // 合法基线（此后逐字段改坏）。
        u16at(&mut b, 11, 512);
        b[13] = 4;
        u16at(&mut b, 14, 1);
        b[16] = 2;
        u16at(&mut b, 17, 16);
        u16at(&mut b, 19, 2032);
        u16at(&mut b, 22, 2);
        u32at(&mut b, 28, 16);
        // 合法基线（此后逐字段改坏）：506 簇 = FAT12 域。
        assert_eq!(parse_bpb(&b).map(|g| g.fat_bits), Some(FatBits::Fat12));
        // 逐字段坏面：签名 / bps 档 / spc 幂二 / reserved / nfats / 根整除 /
        // 双 total 零 / fat_sz 零 / 无数据区 / FAT16 地界。
        let mut bad = b;
        bad[511] = 0x00;
        assert_eq!(parse_bpb(&bad), None);
        let mut bad = b;
        u16at(&mut bad, 11, 513);
        assert_eq!(parse_bpb(&bad), None);
        let mut bad = b;
        u16at(&mut bad, 11, 256);
        assert_eq!(parse_bpb(&bad), None);
        let mut bad = b;
        bad[13] = 3;
        assert_eq!(parse_bpb(&bad), None);
        let mut bad = b;
        u16at(&mut bad, 14, 0);
        assert_eq!(parse_bpb(&bad), None);
        let mut bad = b;
        bad[16] = 0;
        assert_eq!(parse_bpb(&bad), None);
        let mut bad = b;
        u16at(&mut bad, 17, 15); // 15*32=480 不填整 512 扇区
        assert_eq!(parse_bpb(&bad), None);
        let mut bad = b;
        u16at(&mut bad, 19, 0);
        u32at(&mut bad, 32, 0);
        assert_eq!(parse_bpb(&bad), None);
        let mut bad = b;
        u16at(&mut bad, 22, 0);
        assert_eq!(parse_bpb(&bad), None);
        let mut bad = b;
        u16at(&mut bad, 19, 6); // total == data_sector（零数据区）
        assert_eq!(parse_bpb(&bad), None);
        // 簇数分派界（V-2 语义翻转）：4085 起落 FAT16 域（原「FAT16 地界
        // 拒」上移）；拒面 = ≥ 65525（FAT32 地界）。
        let mut wide = b;
        u16at(&mut wide, 19, 16346); // 簇数 (16346-6)/4 = 4085 → Fat16（分界含）
        let g = parse_bpb(&wide).unwrap();
        assert_eq!(g.fat_bits, FatBits::Fat16);
        assert_eq!(g.cluster_count, 4085);
        let mut bad = b;
        u16at(&mut bad, 19, 0);
        u32at(&mut bad, 32, 65536 * 4); // 簇数 (262144-6)/4 = 65534 ≥ 65525 → FAT32 地界
        assert_eq!(parse_bpb(&bad), None);
        // 短输入。
        assert_eq!(parse_bpb(&b[..511]), None);
    }

    #[test]
    fn bpb_total32_path() {
        // total16=0 + total32 在场——32 位合成路径（合法档）。
        let mut b = FX[..512].to_vec();
        b[19] = 0;
        b[20] = 0;
        b[32..36].copy_from_slice(&2032u32.to_le_bytes());
        let g = parse_bpb(&b).unwrap();
        assert_eq!(g.total, 2032);
    }

    #[test]
    fn fat12_parity_and_exact_fit() {
        // 奇偶打包钉板：pack = mkfat `fat12_set` 同式写侧（写读两侧独立实现
        // 共识）；解析按 偶 = b0|(b1&0xF)<<8 / 奇 = b0>>4|b1<<4 折开。
        let mut fat = [0u8; 12]; // 项 7 @ off 10 触及 byte 11——恰合切片用
        for (n, v) in [(2u32, 0xABCu32), (3, 0x123), (4, 5), (5, 0xFF8), (7, 0xFF7)] {
            pack(&mut fat, n, v);
        }
        assert_eq!(fat12_entry(&fat, 2), Some(FatEntry::Next(0xABC)));
        assert_eq!(fat12_entry(&fat, 3), Some(FatEntry::Next(0x123)));
        assert_eq!(fat12_entry(&fat, 4), Some(FatEntry::Next(5)));
        assert_eq!(fat12_entry(&fat, 5), Some(FatEntry::Eoc));
        assert_eq!(fat12_entry(&fat, 7), Some(FatEntry::Bad));
        // 恰合切片（exact fit）：项 7 偶 @ off 10 需 12 字节——11 字节 None。
        assert_eq!(fat12_entry(&fat[..11], 7), None);
        assert_eq!(fat12_entry(&fat[..12], 7), Some(FatEntry::Bad));
        // 保留簇号 0/1 与保留值 0/1 落文件位。
        assert_eq!(fat12_entry(&fat, 0), None);
        assert_eq!(fat12_entry(&fat, 1), None);
        let mut f2 = [0u8; 5]; // 项 2 @ off 3 触及 byte 4
        pack(&mut f2, 2, 1); // 文件簇位存保留值 1 → 畸形
        assert_eq!(fat12_entry(&f2, 2), None);
    }

    #[test]
    fn dir_kinds() {
        let mk = |first: u8, attr: u8| {
            let mut e = [0u8; 32];
            e[0] = first;
            e[11] = attr;
            e
        };
        assert_eq!(dir_entry(&mk(0x00, 0)), Some(DirKind::End));
        assert_eq!(dir_entry(&mk(0xE5, 0x20)), Some(DirKind::Skip)); // 删除
        assert_eq!(dir_entry(&mk(b'A', 0x0F)), Some(DirKind::Skip)); // LFN
        assert_eq!(dir_entry(&mk(b'A', 0x08)), Some(DirKind::Skip)); // 卷标
        // 子目录：簇 0 + size 0 = 空目录（合法——首簇 0 仅配零 size）。
        match dir_entry(&mk(b'A', 0x10)).unwrap() {
            DirKind::Dir(d) => {
                assert_eq!(d.first_clus, 0);
                assert_eq!(d.size, 0);
                assert_eq!(d.name[0], b'A');
            }
            other => panic!("应为目录项：{:?}", other),
        }
        // 文件项：首簇 0 + size 0 = 空文件（A-6 `>` 建空文件面）——合法。
        match dir_entry(&mk(b'A', 0x20)).unwrap() {
            DirKind::File(f) => {
                assert_eq!(f.first_clus, 0);
                assert_eq!(f.size, 0);
                assert_eq!(f.name[0], b'A');
            }
            other => panic!("应为空文件项：{:?}", other),
        }
        // 首簇 0 配 size>0 → 畸形（无簇却带声明长度）。
        let mut e01 = mk(b'A', 0x20);
        e01[28..32].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(dir_entry(&e01), None);
        // 首簇 1（保留项）→ 畸形（即使 size=0）。
        let mut e1 = mk(b'A', 0x20);
        e1[26..28].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(dir_entry(&e1), None);
        // 长度面：31/33 → None。
        assert_eq!(dir_entry(&[0u8; 31]), None);
        assert_eq!(dir_entry(&[0u8; 33]), None);
    }

    #[test]
    fn dir_entry_subdir_faces() {
        // 目录项专面（C-0 刀 3）：合法形（簇 ≥ 2 + size 0）/ 拒面（size>0
        // ——规范目录 size 恒 0；簇 1 保留）。
        let mk = |name: &[u8], clus: u16, size: u32| {
            let mut e = [0u8; 32];
            e[..name.len()].copy_from_slice(name);
            e[11] = 0x10;
            e[26..28].copy_from_slice(&clus.to_le_bytes());
            e[28..32].copy_from_slice(&size.to_le_bytes());
            e
        };
        match dir_entry(&mk(b"DATA", 6, 0)).unwrap() {
            DirKind::Dir(d) => {
                assert_eq!(&d.name[..4], b"DATA");
                assert_eq!((d.first_clus, d.size), (6, 0));
            }
            other => panic!("应为目录项：{:?}", other),
        }
        assert_eq!(dir_entry(&mk(b"DATA", 6, 1)), None); // size>0 畸形
        assert_eq!(dir_entry(&mk(b"DATA", 1, 0)), None); // 簇 1 保留
    }

    #[test]
    fn name_roundtrip() {
        let mut out = [0u8; 16];
        for (disp, n11) in [
            (&b"HELLO.TXT"[..], &b"HELLO   TXT"[..]),
            (&b"PATTERN.BIN"[..], &b"PATTERN BIN"[..]),
            (&b"A.1"[..], &b"A       1  "[..]),
            (&b"README"[..], &b"README     "[..]), // 无扩展名 → 无点
        ] {
            let packed = name_to_fat11(disp).unwrap();
            assert_eq!(&packed[..], n11);
            let n = fat11_display(&packed, &mut out).unwrap();
            assert_eq!(&out[..n], disp);
        }
    }

    #[test]
    fn name_rejects() {
        // 小写 / 长 base / 长 ext / 双点 / 空名 / 空基名 / 非法字符。
        for bad in [
            &b"hello.txt"[..],
            &b"TOOLONGNAME.X"[..],
            &b"A.ABCD"[..],
            &b"A.B.C"[..],
            &b""[..],
            &b".TXT"[..],
            &b"A-B.TXT"[..],
            &b"A B"[..],
            &b"A._1"[..],
        ] {
            assert_eq!(name_to_fat11(bad), None, "应拒: {:?}", bad);
        }
    }

    #[test]
    fn fat11_display_bounds() {
        let mut out = [0u8; 4];
        // "PATTERN.BIN" 11 字符——4 字节 out → None（不截断）。
        let n11 = name_to_fat11(b"PATTERN.BIN").unwrap();
        assert_eq!(fat11_display(&n11, &mut out), None);
        let mut out = [0u8; 11];
        assert_eq!(fat11_display(&n11, &mut out), Some(11));
        // 空 out 一律 None（None 拒绝契约）。
        assert_eq!(fat11_display(&n11, &mut []), None);
        // 无扩展名：need == base 长（"READMEX" 7 字面直断无点路径）。
        let n11 = name_to_fat11(b"READMEX").unwrap();
        let mut out = [0u8; 7];
        assert_eq!(fat11_display(&n11, &mut out), Some(7));
        assert_eq!(&out, b"READMEX");
    }

    #[test]
    fn fat12_set_consensus_and_bounds() {
        // 写侧共识：与 pack（mkfat 同式独立实现）逐字节全等 + fat12_entry
        // 往返认回（写 → 读闭环）。
        for (n, v) in [
            (2u32, 0x345u32),
            (3, 0x678),
            (4, 2),
            (5, FAT12_EOC),
            (6, 0), // Free 写（commit 的旧链释放路径）
            (7, FAT12_BAD),
            (9, 0xFFF),
            (10, 0x00A),
        ] {
            let mut a = [0u8; 20];
            let mut b = [0u8; 20];
            fat12_set(&mut a, n, v).unwrap();
            pack(&mut b, n, v);
            assert_eq!(a, b, "写侧双实现分歧 @ ({n}, {v:#x})");
            let expect = match v {
                0 => FatEntry::Free,
                FAT12_BAD => FatEntry::Bad,
                FAT12_EOC_MIN..=0xFFF => FatEntry::Eoc,
                _ => FatEntry::Next(v),
            };
            assert_eq!(fat12_entry(&a, n), Some(expect));
        }
        // 邻居独立（12 位紧包只动自家 nibble）：奇项写不扰两侧偶项、后写
        // 偶项的共享字节半位不扰先写奇项。
        let mut fat = [0u8; 20];
        fat12_set(&mut fat, 2, 0x123).unwrap();
        fat12_set(&mut fat, 4, 0x456).unwrap();
        fat12_set(&mut fat, 3, 0x789).unwrap(); // 奇项 3 夹在偶项 2/4 间
        assert_eq!(fat12_entry(&fat, 2), Some(FatEntry::Next(0x123)));
        assert_eq!(fat12_entry(&fat, 4), Some(FatEntry::Next(0x456)));
        fat12_set(&mut fat, 5, 0xABC).unwrap(); // 奇项 5 与偶项 4 共享 byte 7
        assert_eq!(fat12_entry(&fat, 4), Some(FatEntry::Next(0x456)));
        assert_eq!(fat12_entry(&fat, 5), Some(FatEntry::Next(0xABC)));
        // 拒面：簇 0/1、值 > 0xFFF、切片短；恰合（exact fit）双向过。
        assert_eq!(fat12_set(&mut [0u8; 20], 0, 2), None);
        assert_eq!(fat12_set(&mut [0u8; 20], 1, 2), None);
        assert_eq!(fat12_set(&mut [0u8; 20], 2, 0x1000), None);
        let mut short = [0u8; 4]; // 项 2 @ off 3 需 5 字节
        assert_eq!(fat12_set(&mut short, 2, 3), None);
        let mut exact = [0u8; 5]; // 恰合：项 2 需 [3,5) 两字节
        assert_eq!(fat12_set(&mut exact, 2, 3), Some(()));
        assert_eq!(fat12_entry(&exact, 2), Some(FatEntry::Next(3)));
    }

    #[test]
    fn encode_entry_roundtrip() {
        // encode → dir_entry 往返认回（含空文件面）。V-2 起 bits 参按宽分派
        // 标记域拒面（FAT12 现役面传 FatBits::Fat12——断言零改动）。
        let n11 = name_to_fat11(b"RW.TXT").unwrap();
        let mut e = [0u8; 32];
        encode_file_entry(&n11, 6, 3000, &mut e, FatBits::Fat12).unwrap();
        match dir_entry(&e).unwrap() {
            DirKind::File(f) => {
                assert_eq!(&f.name, b"RW      TXT");
                assert_eq!(f.first_clus, 6);
                assert_eq!(f.size, 3000);
            }
            other => panic!("应为文件项：{:?}", other),
        }
        // 空文件：首簇 0 + size 0。
        let mut e = [0u8; 32];
        encode_file_entry(&n11, 0, 0, &mut e, FatBits::Fat12).unwrap();
        match dir_entry(&e).unwrap() {
            DirKind::File(f) => assert_eq!((f.first_clus, f.size), (0, 0)),
            other => panic!("应为空文件项：{:?}", other),
        }
        // 拒面（与 dir_entry 镜像）：簇 1 / 簇 0 配 size>0 / 标记值域。
        let mut e = [0u8; 32];
        assert_eq!(encode_file_entry(&n11, 1, 0, &mut e, FatBits::Fat12), None);
        assert_eq!(encode_file_entry(&n11, 0, 1, &mut e, FatBits::Fat12), None);
        assert_eq!(encode_file_entry(&n11, 0xFF7, 0, &mut e, FatBits::Fat12), None);
        assert_eq!(encode_file_entry(&n11, 0xFFF, 0, &mut e, FatBits::Fat12), None);
        // 逐字节共识：Rust 编码器产 HELLO.TXT 项 == mkfat 造的 fixture 项
        // （attr/时间戳定值/字段偏移全同形——python 写 Rust 读再写回去）。
        let mut e = [0u8; 32];
        encode_file_entry(b"HELLO   TXT", 2, 28, &mut e, FatBits::Fat12).unwrap();
        assert_eq!(&e, &root()[32..64]);
    }

    #[test]
    fn find_free_cluster_scan() {
        // fixture：簇 2..7 占用（文件 + DATA 目录面）→ 首空 = 8；from 钳位
        // 与越过语义（FAT12 现役面传 FatBits::Fat12——断言零改动）。
        assert_eq!(find_free_cluster(fat0(), 2, 506, FatBits::Fat12), Some(8));
        assert_eq!(find_free_cluster(fat0(), 0, 506, FatBits::Fat12), Some(8));
        assert_eq!(find_free_cluster(fat0(), 7, 506, FatBits::Fat12), Some(8));
        assert_eq!(find_free_cluster(fat0(), 8, 506, FatBits::Fat12), Some(8));
        // 域界 = 2 + cluster_count（开区间）：count 收窄后扫描界随之。
        let mut fat = [0u8; 16]; // 覆盖项 2..9（项 8 @ off 12 需 14B）
        fat12_set(&mut fat, 2, FAT12_EOC).unwrap();
        assert_eq!(find_free_cluster(&fat, 2, 7, FatBits::Fat12), Some(3)); // 界 9 → 3..8 域内
        assert_eq!(find_free_cluster(&fat, 3, 1, FatBits::Fat12), None); // 界 3 → 域空
        // 盘满：域内全 EOC → None。
        let mut full = [0u8; 16];
        for c in 2..9u32 {
            fat12_set(&mut full, c, FAT12_EOC).unwrap();
        }
        assert_eq!(find_free_cluster(&full, 2, 7, FatBits::Fat12), None);
    }

    #[test]
    fn bpb_fat16_fixture_consensus() {
        // 跨实现共识①（FAT16 面，V-2）：mkfat --fixture16 造的 BPB 被 Rust
        // 解析器逐字段认回；判宽 = 簇数域单一事实源（fstype 串仅记录面）。
        let g = parse_bpb(&FX16[..512]).unwrap();
        assert_eq!(g.fat_bits, FatBits::Fat16);
        assert_eq!(g.bps, 512);
        assert_eq!(g.spc, 4);
        assert_eq!(g.reserved, 1);
        assert_eq!(g.nfats, 2);
        assert_eq!(g.root_entries, 16);
        assert_eq!(g.total, 16384);
        assert_eq!(g.fat_sz, 16);
        assert_eq!(g.hidden, 0); // build_volume_puts 无 vblk 保留区前缀
        assert_eq!(g.fat_sector, 1);
        assert_eq!(g.root_sector, 33);
        assert_eq!(g.root_secs, 1);
        assert_eq!(g.data_sector, 34);
        assert_eq!(g.cluster_count, 4087); // 恰贴 FAT12/16 分界（≥ 4085）
        assert_eq!(&FX16[54..62], b"FAT16   "); // 串不读——判宽只看簇数
    }

    #[test]
    fn fat16_chain_fixture_consensus() {
        // 跨实现共识②（FAT16 面）：HELLO.TXT 单簇（2, EOC）；PATTERN.BIN
        // 链 3→4→5；DATA 目录单簇 6、其子 NOTE.TXT 单簇 7；8 起 Free。
        // 保留项 FAT[0]=0xFF00|media(0xF0)=0xFFF0 / FAT[1]=0xFFFF、链尾
        // 编码恒 0xFFFF——与 mkfat fat16_set 双端同值。
        let fat = fat0_16();
        assert_eq!(fat16_entry(fat, 2), Some(FatEntry::Eoc));
        assert_eq!(fat16_entry(fat, 3), Some(FatEntry::Next(4)));
        assert_eq!(fat16_entry(fat, 4), Some(FatEntry::Next(5)));
        assert_eq!(fat16_entry(fat, 5), Some(FatEntry::Eoc));
        assert_eq!(fat16_entry(fat, 6), Some(FatEntry::Eoc));
        assert_eq!(fat16_entry(fat, 7), Some(FatEntry::Eoc));
        assert_eq!(fat16_entry(fat, 8), Some(FatEntry::Free));
        assert_eq!(u16le(fat, 0), 0xFFF0); // FAT[0] = 0xFF00|media
        assert_eq!(u16le(fat, 2), 0xFFFF); // FAT[1]
        assert_eq!(u16le(fat, 5 * 2), FAT16_EOC as u16); // 链尾编码值
    }

    #[test]
    fn dir16_fixture_consensus() {
        // 跨实现共识③（FAT16 面）：BERRYBOOT 卷标 Skip + 两文件项 + DATA
        // 目录项 + End；DATA 簇子项表 = `.`自指@6 + `..`指根@0 + NOTE.TXT@7
        // + End（build_volume_puts 构造体产 ./..——与 FAT12 侧扁平 dirs
        // 不同形，两端约定见 mkfat.py 头注）。
        let r = root_16();
        assert_eq!(dir_entry(&r[0..32]), Some(DirKind::Skip)); // BERRYBOOT 卷标
        match dir_entry(&r[32..64]).unwrap() {
            DirKind::File(f) => {
                assert_eq!(&f.name, b"HELLO   TXT");
                assert_eq!((f.first_clus, f.size), (2, 28));
            }
            other => panic!("项 1 应为文件：{:?}", other),
        }
        match dir_entry(&r[64..96]).unwrap() {
            DirKind::File(f) => {
                assert_eq!(&f.name, b"PATTERN BIN");
                assert_eq!((f.first_clus, f.size), (3, 5000));
            }
            other => panic!("项 2 应为文件：{:?}", other),
        }
        match dir_entry(&r[96..128]).unwrap() {
            DirKind::Dir(d) => {
                assert_eq!(&d.name, b"DATA       ");
                assert_eq!((d.first_clus, d.size), (6, 0));
            }
            other => panic!("项 3 应为目录：{:?}", other),
        }
        assert_eq!(dir_entry(&r[128..160]), Some(DirKind::End));
        // DATA 簇 6 子项表。
        let g = parse_bpb(&FX16[..512]).unwrap();
        let off6 = (g.data_sector as usize + 4 * g.spc as usize) * g.bps as usize;
        let d = &FX16[off6..];
        match dir_entry(&d[0..32]).unwrap() {
            DirKind::Dir(dd) => {
                assert_eq!(&dd.name, b".          ");
                assert_eq!((dd.first_clus, dd.size), (6, 0)); // 自指
            }
            other => panic!("DATA 首项应为 `.`：{:?}", other),
        }
        match dir_entry(&d[32..64]).unwrap() {
            DirKind::Dir(dd) => {
                assert_eq!(&dd.name, b"..         ");
                assert_eq!((dd.first_clus, dd.size), (0, 0)); // 根上指 0
            }
            other => panic!("DATA 次项应为 `..`：{:?}", other),
        }
        match dir_entry(&d[64..96]).unwrap() {
            DirKind::File(f) => {
                assert_eq!(&f.name, b"NOTE    TXT");
                assert_eq!((f.first_clus, f.size), (7, 24));
            }
            other => panic!("DATA 三项应为 NOTE.TXT：{:?}", other),
        }
        assert_eq!(dir_entry(&d[96..128]), Some(DirKind::End));
        assert!(d[128..2048].iter().all(|&b| b == 0)); // 终结后整簇余零
    }

    #[test]
    fn file16_bytes_fixture_consensus() {
        // 跨实现共识④（FAT16 面）：fat16_entry 驱动内联 16 位链走读
        // PATTERN 5000B 与生成式对拍（fsmgr nth_clus 同几何）；HELLO/
        // NOTE 单簇字节与链尾簇零填（内容与 FAT12 fixture 同串——双宽
        // 同源）。
        let g = parse_bpb(&FX16[..512]).unwrap();
        let csz = g.spc as usize * g.bps as usize;
        let clus_off = |c: u32| -> usize {
            (g.data_sector as usize + (c as usize - 2) * g.spc as usize) * g.bps as usize
        };
        let fat = fat0_16();
        let mut buf = [0u8; 5000];
        let mut off = 0usize;
        let mut c = 3u32;
        while off < buf.len() {
            let take = csz.min(buf.len() - off);
            buf[off..off + take].copy_from_slice(&FX16[clus_off(c)..clus_off(c) + take]);
            off += take;
            if off < buf.len() {
                c = match fat16_entry(fat, c) {
                    Some(FatEntry::Next(v)) => v,
                    Some(FatEntry::Eoc) => panic!("EOC 早到 @ off={off}"),
                    _ => panic!("链断 @ clus={c}"),
                };
            }
        }
        let mut expect = [0u8; 5000];
        for (i, b) in expect.iter_mut().enumerate() {
            *b = ((i * 31 + 7) % 256) as u8;
        }
        assert_eq!(buf, expect);
        assert_eq!(&FX16[clus_off(2)..clus_off(2) + 28], b"berryos fat read-only hello\n");
        assert_eq!(&FX16[clus_off(7)..clus_off(7) + 24], b"berryos fat subdir note\n");
        // 链尾簇零填（3 簇 6144B，size 5000 之外到链尾全零）。
        assert!(FX16[clus_off(3) + 5000..clus_off(3) + 3 * csz].iter().all(|&b| b == 0));
    }

    #[test]
    fn fat16_entry_bounds() {
        // 值域四态分类 + 切片界 + 保留簇号/保留值拒面（fat12 版的宽域
        // 对偶——12 位版见 fat12_parity_and_exact_fit）。
        let mut fat = [0u8; 24]; // 项 2..11 定宽（项 n @ 2n）
        pack16(&mut fat, 2, 0); // Free
        pack16(&mut fat, 3, FAT16_BAD); // Bad 0xFFF7
        pack16(&mut fat, 4, FAT16_EOC_MIN); // Eoc 下界 0xFFF8
        pack16(&mut fat, 5, FAT16_EOC); // Eoc 上界 0xFFFF（写侧恒用值）
        pack16(&mut fat, 6, 2); // Next 下界
        pack16(&mut fat, 7, 0xFFF6); // Next 上界
        assert_eq!(fat16_entry(&fat, 2), Some(FatEntry::Free));
        assert_eq!(fat16_entry(&fat, 3), Some(FatEntry::Bad));
        assert_eq!(fat16_entry(&fat, 4), Some(FatEntry::Eoc));
        assert_eq!(fat16_entry(&fat, 5), Some(FatEntry::Eoc));
        assert_eq!(fat16_entry(&fat, 6), Some(FatEntry::Next(2)));
        assert_eq!(fat16_entry(&fat, 7), Some(FatEntry::Next(0xFFF6)));
        // 保留簇号 0/1——不是文件簇。
        assert_eq!(fat16_entry(&fat, 0), None);
        assert_eq!(fat16_entry(&fat, 1), None);
        // 切片界：项 7 @ off 14 需 [14,16)——15 字节 None、16 字节恰合。
        assert_eq!(fat16_entry(&fat[..15], 7), None);
        assert_eq!(fat16_entry(&fat[..16], 7), Some(FatEntry::Next(0xFFF6)));
        // 保留值 1 出文件簇位 = 畸形（0 是 Free 分类，见上项 2）。
        let mut f1 = [0u8; 8];
        pack16(&mut f1, 2, 1);
        assert_eq!(fat16_entry(&f1, 2), None);
    }

    #[test]
    fn fat16_set_consensus_and_bounds() {
        // 写侧共识（FAT16 面）：与 pack16（mkfat 同式独立实现）逐字节全等
        // + fat16_entry 往返认回（写 → 读闭环）。
        for (n, v) in [
            (2u32, 0x1234u32),
            (3, 2),
            (4, FAT16_EOC),
            (5, 0), // Free 写（commit 的旧链释放路径）
            (6, FAT16_BAD),
            (7, 0xABCD),
            (9, 0xFFFF),
            (10, 0x00FF),
        ] {
            let mut a = [0u8; 24];
            let mut b = [0u8; 24];
            fat16_set(&mut a, n, v).unwrap();
            pack16(&mut b, n, v);
            assert_eq!(a, b, "写侧双实现分歧 @ ({n}, {v:#x})");
            let expect = match v {
                0 => FatEntry::Free,
                FAT16_BAD => FatEntry::Bad,
                FAT16_EOC_MIN..=0xFFFF => FatEntry::Eoc,
                _ => FatEntry::Next(v),
            };
            assert_eq!(fat16_entry(&a, n), Some(expect));
        }
        // 邻居独立（定宽全字节覆盖——无 12 位版的共享 nibble 面）：写 n
        // 不扰 n±1。
        let mut fat = [0u8; 24];
        fat16_set(&mut fat, 4, 0xFFFF).unwrap();
        fat16_set(&mut fat, 5, 0x1234).unwrap();
        fat16_set(&mut fat, 6, 0xABCD).unwrap();
        assert_eq!(fat16_entry(&fat, 4), Some(FatEntry::Eoc));
        assert_eq!(fat16_entry(&fat, 5), Some(FatEntry::Next(0x1234)));
        assert_eq!(fat16_entry(&fat, 6), Some(FatEntry::Next(0xABCD)));
        // 拒面：簇 0/1、值 > 0xFFFF、切片短（半项）；恰合（exact fit）过。
        assert_eq!(fat16_set(&mut [0u8; 24], 0, 2), None);
        assert_eq!(fat16_set(&mut [0u8; 24], 1, 2), None);
        assert_eq!(fat16_set(&mut [0u8; 24], 2, 0x10000), None);
        let mut short = [0u8; 5]; // 项 2 @ [4,6)——半项
        assert_eq!(fat16_set(&mut short, 2, 3), None);
        let mut exact = [0u8; 6]; // 恰合：项 2 需 [4,6) 两字节
        assert_eq!(fat16_set(&mut exact, 2, 3), Some(()));
        assert_eq!(fat16_entry(&exact, 2), Some(FatEntry::Next(3)));
    }

    #[test]
    fn encode_entry_fat16_domain() {
        // 标记值域按宽分派：Fat16 收 0xFFF6 拒 0xFFF7；Fat12 收 0xFF6 拒
        // 0xFF7；Fat12 同拒 FAT16 域簇号（宽域值不静默截断）。双宽
        // roundtrip（dir_entry 无宽度参数——值域内原样认回）。
        let n11 = name_to_fat11(b"RW.TXT").unwrap();
        let mut e = [0u8; 32];
        assert!(encode_file_entry(&n11, 0xFFF6, 0, &mut e, FatBits::Fat16).is_some());
        assert_eq!(encode_file_entry(&n11, 0xFFF7, 0, &mut e, FatBits::Fat16), None);
        assert!(encode_file_entry(&n11, 0xFF6, 0, &mut e, FatBits::Fat12).is_some());
        assert_eq!(encode_file_entry(&n11, 0xFF7, 0, &mut e, FatBits::Fat12), None);
        assert_eq!(encode_file_entry(&n11, 0xFFF6, 0, &mut e, FatBits::Fat12), None);
        encode_file_entry(&n11, 0xFFF6, 3000, &mut e, FatBits::Fat16).unwrap();
        match dir_entry(&e).unwrap() {
            DirKind::File(f) => assert_eq!((f.first_clus, f.size), (0xFFF6, 3000)),
            other => panic!("应为 Fat16 域文件项：{:?}", other),
        }
        encode_file_entry(&n11, 0xFF6, 3000, &mut e, FatBits::Fat12).unwrap();
        match dir_entry(&e).unwrap() {
            DirKind::File(f) => assert_eq!((f.first_clus, f.size), (0xFF6, 3000)),
            other => panic!("应为 Fat12 域文件项：{:?}", other),
        }
    }

    #[test]
    fn find_free_cluster_fat16() {
        // bits 参扫描（FAT16 面）：fixture16 链面 2..7 占用 → 首空 = 8；
        // fat16_set 造盘态的域界/盘满（fat12 版镜像见 find_free_cluster_scan）。
        assert_eq!(find_free_cluster(fat0_16(), 2, 4087, FatBits::Fat16), Some(8));
        assert_eq!(find_free_cluster(fat0_16(), 0, 4087, FatBits::Fat16), Some(8));
        assert_eq!(find_free_cluster(fat0_16(), 8, 4087, FatBits::Fat16), Some(8));
        let mut fat = [0u8; 24]; // 项 2..11 定宽（项 10 @ 20 需 22B）
        fat16_set(&mut fat, 2, FAT16_EOC).unwrap();
        assert_eq!(find_free_cluster(&fat, 2, 7, FatBits::Fat16), Some(3)); // 界 9 → 3..8 域内
        assert_eq!(find_free_cluster(&fat, 3, 1, FatBits::Fat16), None); // 界 3 → 域空
        let mut full = [0u8; 24];
        for c in 2..9u32 {
            fat16_set(&mut full, c, FAT16_EOC).unwrap();
        }
        assert_eq!(find_free_cluster(&full, 2, 7, FatBits::Fat16), None);
    }

    #[test]
    fn fat16_first_free_obeys_start_domain_and_short_table() {
        // Two reserved words followed by a variable word, a malformed
        // entry (1), a free cluster, an EOC, then another free cluster.
        let mut fat = [0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0xff, 0xff, 0, 0];
        for value in 0..=u16::MAX {
            fat[4..6].copy_from_slice(&value.to_le_bytes());
            let expected = if value == 0 { 2 } else { 4 };
            assert_eq!(find_free_cluster(&fat, 0, 5, FatBits::Fat16), Some(expected));
        }
        for len in 0..=fat.len() {
            for start in [0, 2, 3, 4, 5, 6, 7, u32::MAX] {
                for count in [0, 1, 2, 3, 4, 5, u32::MAX] {
                    let end = (len / 2).min(2 + count.min(5) as usize) as u32;
                    let want = (start.max(2)..end).find(|&idx| {
                        fat16_entry(&fat[..len], idx) == Some(FatEntry::Free)
                    });
                    assert_eq!(find_free_cluster(&fat[..len], start, count, FatBits::Fat16), want);
                }
            }
        }
    }

    #[test]
    fn packed_fat12_search_respects_nibbles_start_and_truncation() {
        // Cluster 2 and 3 share byte 4. Exercise all combinations of
        // their shared nibbles, with and without nonzero outer bytes.
        for middle in 0..=u8::MAX {
            for (lo, hi) in [(0, 0), (0, 255), (255, 0), (255, 255)] {
                let fat = [0, 0, 0, lo, middle, hi, 0, 0, 0];
                for len in 0..=fat.len() {
                    for start in [0, 2, 3, 4, 5, 6, u32::MAX] {
                        for count in [0, 1, 2, 3, 4, u32::MAX] {
                            let table = &fat[..len];
                            let want = (start.max(2)..2 + count.min(4)).find(|&c| {
                                fat12_entry(table, c) == Some(FatEntry::Free)
                            });
                            assert_eq!(find_free_cluster(table, start, count, FatBits::Fat12), want);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn find_free_cluster_fat32() {
        // FAT32 arm: fixed-width 4-byte entries (entry n at 4n), low 28 bits
        // only. 48 bytes hold entries 0..=11; cluster_count 10 puts the scan
        // bound at 12.
        let mut fat = [0u8; 48];
        fat32_set(&mut fat, 2, FAT32_EOC).unwrap();
        fat32_set(&mut fat, 3, 4).unwrap(); // Next
        fat32_set(&mut fat, 4, FAT32_BAD).unwrap();
        // Reserved high nibble: 0xF000_0000 is Free and 0xFFFF_FFF8 is Eoc
        // once masked. fat32_set refuses values above FAT32_MASK, so these are
        // written raw. Entry 7 carries reserved value 1 (malformed, skipped).
        fat[20..24].copy_from_slice(&0xF000_0000u32.to_le_bytes()); // entry 5
        fat[24..28].copy_from_slice(&0xFFFF_FFF8u32.to_le_bytes()); // entry 6
        fat[28..32].copy_from_slice(&1u32.to_le_bytes()); // entry 7
        fat32_set(&mut fat, 10, FAT32_EOC).unwrap();
        fat32_set(&mut fat, 11, 5).unwrap();
        // Entries 8 and 9 are zero. First free: 5 from the start, 8 after the
        // Eoc and the malformed entry, 9 from 9, nothing from 10 on.
        assert_eq!(find_free_cluster(&fat, 2, 10, FatBits::Fat32), Some(5));
        assert_eq!(find_free_cluster(&fat, 0, 10, FatBits::Fat32), Some(5)); // from clamped to 2
        assert_eq!(find_free_cluster(&fat, 1, 10, FatBits::Fat32), Some(5));
        assert_eq!(find_free_cluster(&fat, 6, 10, FatBits::Fat32), Some(8));
        assert_eq!(find_free_cluster(&fat, 9, 10, FatBits::Fat32), Some(9));
        assert_eq!(find_free_cluster(&fat, 10, 10, FatBits::Fat32), None);
        assert_eq!(find_free_cluster(&fat, 12, 10, FatBits::Fat32), None); // from at the bound
        assert_eq!(find_free_cluster(&fat, u32::MAX, 10, FatBits::Fat32), None);
        // Domain bound: a narrower cluster_count stops the scan before entry 5.
        assert_eq!(find_free_cluster(&fat, 2, 3, FatBits::Fat32), None);
        assert_eq!(find_free_cluster(&fat, 2, 6, FatBits::Fat32), Some(5));
        assert_eq!(find_free_cluster(&fat, 2, 0, FatBits::Fat32), None);
        // A huge cluster_count is clamped by the table size, never overflowed.
        assert_eq!(find_free_cluster(&fat, 2, u32::MAX, FatBits::Fat32), Some(5));
        // Short table: only whole entries count. 34 bytes leave entry 8
        // partial (bound 8, not scanned); 36 bytes make it whole.
        assert_eq!(find_free_cluster(&fat[..34], 6, 10, FatBits::Fat32), None);
        assert_eq!(find_free_cluster(&fat[..36], 6, 10, FatBits::Fat32), Some(8));
        // 26 bytes leave entry 6 partial (never read): entry 5 is still found
        // from 2, while from 6 the range is empty.
        assert_eq!(find_free_cluster(&fat[..26], 2, 10, FatBits::Fat32), Some(5));
        assert_eq!(find_free_cluster(&fat[..26], 6, 10, FatBits::Fat32), None);
        assert_eq!(find_free_cluster(&fat[..7], 2, 10, FatBits::Fat32), None); // one whole entry
        // Oracle: from every start, the chunked scan agrees with a plain
        // per-entry walk over fat32_entry (the decode it replaces).
        for start in 2..=12u32 {
            let want = (start..12u32).find(|&k| fat32_entry(&fat, k) == Some(FatEntry::Free));
            assert_eq!(find_free_cluster(&fat, start, 10, FatBits::Fat32), want, "start={start}");
        }
        // Wider mixed table: free every 7th entry (every other one carries the
        // high nibble), Bad every 5th, Eoc every 3rd, malformed every 11th,
        // Next otherwise. Same oracle from every start.
        let mut big = vec![0u8; 4 * 300];
        for n in 2..300u32 {
            let v = if n % 7 == 0 {
                if n % 14 == 0 {
                    0xF000_0000 // Free with the reserved high nibble set
                } else {
                    0
                }
            } else if n % 5 == 0 {
                0xFFFF_FFF7 // Bad with the high nibble set
            } else if n % 3 == 0 {
                0xFFFF_FFFF // Eoc with the high nibble set
            } else if n % 11 == 0 {
                1 // reserved value in a file-cluster slot: malformed
            } else {
                0xF000_0000 | n // Next(n) with the high nibble set
            };
            big[n as usize * 4..n as usize * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        for start in 2..=300u32 {
            let want = (start..300u32).find(|&k| fat32_entry(&big, k) == Some(FatEntry::Free));
            assert_eq!(find_free_cluster(&big, start, 298, FatBits::Fat32), want, "start={start}");
        }
    }

    #[test]
    fn count_free_fat16_checks_only_the_requested_words() {
        // Reserved entries and the out-of-range tail must not affect the count.
        let mut table = [1, 0, 1, 0, 0, 0, 0, 0, 1, 0];
        for raw in 0..=u16::MAX {
            table[6..8].copy_from_slice(&raw.to_le_bytes());
            let expected = fat16_entry(&table, 3).map(|entry| 1 + u32::from(entry == FatEntry::Free));
            assert_eq!(count_free_clusters(&table, 2, FatBits::Fat16), expected);
        }
        assert_eq!(count_free_clusters(&table[..7], 2, FatBits::Fat16), None);
        assert_eq!(count_free_clusters(&table, 3, FatBits::Fat16), None);
        assert_eq!(count_free_clusters(&table, u32::MAX, FatBits::Fat16), None);
    }


    #[test]
    fn directory_flag_is_independent_of_other_attributes() {
        let mut e = [0u8; 32];
        e[..11].copy_from_slice(b"FOLDER     ");
        e[26] = 2;
        for attr in 0u8..64 {
            e[11] = attr;
            e[28] = 0;
            let kind = dir_entry(&e);
            if attr & 0x08 != 0 {
                assert!(matches!(kind, Some(DirKind::Skip)), "attr={attr:#x}");
            } else if attr & 0x10 != 0 {
                assert!(matches!(kind, Some(DirKind::Dir(_))), "attr={attr:#x}");
                e[28] = 1;
                assert!(dir_entry(&e).is_none(), "directory with nonzero size: {attr:#x}");
            } else {
                assert!(matches!(kind, Some(DirKind::File(_))), "attr={attr:#x}");
            }
        }
    }

    #[test]
    fn directory_scan_reports_hidden_system_directory() {
        let mut table = [0u8; 96];
        for entry in table[..64].chunks_exact_mut(32) {
            entry[..11].copy_from_slice(b"FOLDER     ");
            entry[11] = 0x16;
            entry[26] = 2;
        }
        table[28] = 1; // malformed directory, not a visible file
        let mut seen = Vec::new();
        let end = dir_scan(&table, &mut 0, None, &mut |_, dir| {
            seen.push(dir);
            true
        });
        assert_eq!(end, DirScan::End);
        assert_eq!(seen, [true]);
    }

    #[test]
    fn fat12_free_count_obeys_shared_nibbles_and_odd_tail() {
        // Entries 0/1 are reserved. The final byte may be incomplete.
        for shared in 0..=u8::MAX {
            for lo in [0, 1, 2, 255] {
                for hi in [0, 1, 255] {
                    let fat = [1, 0, 0, lo, shared, hi, 0, 0x10, 0];
                    for count in 0..=4 {
                        for len in 3..=fat.len() {
                            let table = &fat[..len];
                            let expected = (2..2 + count).try_fold(0, |sum, c| {
                                fat12_entry(table, c).map(|e| sum + u32::from(e == FatEntry::Free))
                            });
                            assert_eq!(count_free_clusters(table, count, FatBits::Fat12), expected);
                        }
                    }
                }
            }
        }
        assert_eq!(count_free_clusters(&[0; 2], 0, FatBits::Fat12), None);
        assert_eq!(count_free_clusters(&[0; 9], u32::MAX, FatBits::Fat12), None);
    }

    #[test]
    fn count_free_clusters_fixture_consensus() {
        // 跨实现共识⑥（C-2 刀 2）：双宽 fixture 空闲簇字面钉板——簇 2..7
        // 占用（HELLO 单簇 + PATTERN 链 3 簇 + DATA 单簇 + NOTE 单簇）→
        // FAT12 506-6=500 / FAT16 4087-6=4081（df 对拍 oracle 的纯函数侧锚）。
        assert_eq!(count_free_clusters(fat0(), 506, FatBits::Fat12), Some(500));
        assert_eq!(count_free_clusters(fat0_16(), 4087, FatBits::Fat16), Some(4081));
    }

    #[test]
    fn count_free_clusters_bounds() {
        // 全闲（零 FAT = 域内全 Free，count == cluster_count）/ 全忙（全
        // EOC = 0）/ 空域（cluster_count=0）三界 + 非零值族（Bad/EOC/Next）
        // 皆不计。FAT12 面（项 8 @ off 12 需 14B——16B 切片盖 2..8 域）。
        let z12 = [0u8; 16];
        assert_eq!(count_free_clusters(&z12, 7, FatBits::Fat12), Some(7));
        let mut full = [0u8; 16];
        for c in 2..9u32 {
            fat12_set(&mut full, c, FAT12_EOC).unwrap();
        }
        assert_eq!(count_free_clusters(&full, 7, FatBits::Fat12), Some(0));
        assert_eq!(count_free_clusters(&z12, 0, FatBits::Fat12), Some(0));
        let mut mix = [0u8; 16];
        fat12_set(&mut mix, 2, FAT12_BAD).unwrap();
        fat12_set(&mut mix, 3, FAT12_EOC).unwrap();
        fat12_set(&mut mix, 4, 5).unwrap(); // Next
        assert_eq!(count_free_clusters(&mix, 7, FatBits::Fat12), Some(4)); // 5..8 四项闲
        // FAT16 对偶（项 n @ 2n——8 项域需 18B）。
        let z16 = [0u8; 18];
        assert_eq!(count_free_clusters(&z16, 7, FatBits::Fat16), Some(7));
        let mut full16 = [0u8; 18];
        for c in 2..9u32 {
            fat16_set(&mut full16, c, FAT16_EOC).unwrap();
        }
        assert_eq!(count_free_clusters(&full16, 7, FatBits::Fat16), Some(0));
        // 畸形/切片短 → None 诚实拒（上报真值不猜——与 find 的跳过面分立）。
        assert_eq!(count_free_clusters(&[0u8; 4], 506, FatBits::Fat12), None);
        assert_eq!(count_free_clusters(&[0u8; 4], 4087, FatBits::Fat16), None);
        let mut bad = [0u8; 16];
        pack(&mut bad, 2, 1); // 保留值 1 落文件簇位 = 畸形（fat12_set 拒写 1，用独立写实现造）
        assert_eq!(count_free_clusters(&bad, 7, FatBits::Fat12), None);
        let mut bad16 = [0u8; 18];
        pack16(&mut bad16, 2, 1);
        assert_eq!(count_free_clusters(&bad16, 7, FatBits::Fat16), None);
    }

    #[test]
    fn bpb_fat16_boundary_dispatch() {
        // 簇数分派四界钉板（FX boot 补丁 total——data_sector=6/spc=4 恒定）：
        // cc 4084 → Fat12、4085 → Fat16（分界含）、65524（total32 合成路）→
        // Fat16、65525 → None（FAT32 地界拒）。
        let patch = |t16: u16, t32: u32| {
            let mut b = FX[..512].to_vec();
            b[19..21].copy_from_slice(&t16.to_le_bytes());
            b[32..36].copy_from_slice(&t32.to_le_bytes());
            b
        };
        let g = parse_bpb(&patch(16342, 0)).unwrap(); // (16342-6)/4 = 4084
        assert_eq!(g.fat_bits, FatBits::Fat12);
        assert_eq!(g.cluster_count, 4084);
        let g = parse_bpb(&patch(16346, 0)).unwrap(); // 4085
        assert_eq!(g.fat_bits, FatBits::Fat16);
        assert_eq!(g.cluster_count, 4085);
        let g = parse_bpb(&patch(0, 262102)).unwrap(); // 65524（t16=0 走 32 位合成）
        assert_eq!(g.fat_bits, FatBits::Fat16);
        assert_eq!(g.cluster_count, 65524);
        assert_eq!(parse_bpb(&patch(0, 262106)), None); // 65525 → FAT32 地界
    }

    // ── B4 撕裂面基元族（掉电安全首刀）────────────────────────────
    // 覆写 commit 的撕裂窗「FAT 已写、根未写」在盘面 = 旧链已 Free、根
    // 仍指旧首簇。恢复 commit 会撞上：smoke 单文件覆写负载下旧首簇是
    // 最低 Free → 升序分配复用其为新链头（一般负载可中段复用/不复用）
    // → 释放旧链必须跳过 ∈ 新链者（fsmgr fat.rs ④ 守卫，成员制）。
    // 本族把该窗的 FAT 级基元逐件钉板（毒环前提可复现、不靠运气采样）。

    #[test]
    fn torn_fat_poison_window_primitives() {
        // 毒环态逐基元：FX FAT0 副本上 Free 掉 PATTERN 链头（簇 3）——
        // 盘面 FAT 视角等价于撕裂窗里「旧链已释放」的瞬间。
        let mut fat = fat0().to_vec();
        fat12_set(&mut fat, 3, 0).unwrap();
        assert_eq!(fat12_entry(&fat, 3), Some(FatEntry::Free));
        // 空闲计数 +1（df/STATFS 面对撕裂盘仍出真值）。
        assert_eq!(count_free_clusters(&fat, 506, FatBits::Fat12), Some(501));
        // 毒环前提钉板：本 fixture 内簇 3 是全域最低 Free → find(2..)
        // 升序分配必命中它——smoke 负载下恢复 commit 的新链头就是旧首
        // 簇本身（④ 守卫按成员制不依赖头部复用，此处钉的是复用力学
        // 前提本身，非防御性兜底）。
        assert_eq!(find_free_cluster(&fat, 2, 506, FatBits::Fat12), Some(3));
        // 根目录项不受 FAT 撕裂影响（decode 面）：仍指簇 3——「根指 first、
        // FAT[first]=Free」即毒环态的字面形状。
        match dir_entry(&root()[64..96]).unwrap() {
            DirKind::File(f) => assert_eq!((f.first_clus, f.size), (3, 5000)),
            other => panic!("PATTERN 槽应为文件项：{:?}", other),
        }
        // 重链恢复：新链写回簇 3 → Next(4) 原样认回（守卫跳过释放后，
        // 新链头存活、后续簇号无损）。
        fat12_set(&mut fat, 3, 4).unwrap();
        assert_eq!(fat12_entry(&fat, 3), Some(FatEntry::Next(4)));
        assert_eq!(count_free_clusters(&fat, 506, FatBits::Fat12), Some(500));
    }

    #[test]
    fn torn_fat_midchain_free() {
        // 假设性中链 Free 形态的基元回归（防 decode/find 语义漂移）：由现
        // commit 写序（④ 纯内存 + 链内升序 + 整扇区 FAT 写）在盘面结构性
        // 不可达——中段 Free 先于链头 Free 出现无路径（见评估 §1 与 smoke
        // Boot B 的 midchain 负向断言）。
        let mut fat = fat0().to_vec();
        fat12_set(&mut fat, 4, 0).unwrap();
        assert_eq!(fat12_entry(&fat, 4), Some(FatEntry::Free));
        assert_eq!(fat12_entry(&fat, 3), Some(FatEntry::Next(4)));
        assert_eq!(count_free_clusters(&fat, 506, FatBits::Fat12), Some(501));
        assert_eq!(find_free_cluster(&fat, 2, 506, FatBits::Fat12), Some(4));
        fat12_set(&mut fat, 4, 5).unwrap();
        assert_eq!(fat12_entry(&fat, 4), Some(FatEntry::Next(5)));
    }

    #[test]
    fn torn_fat_value_domain_honesty() {
        // 撕裂盘上的畸形项（保留值 1 落文件簇位——半写 12 位紧包的典型
        // 产物）：count 诚实拒 None（上报真值不猜）、find 跳过畸形继续找
        // ——两面语义按消费方分立的撕裂盘回归钉板。
        let mut fat = fat0().to_vec();
        pack(&mut fat, 8, 1); // 独立写实现造畸形（fat12_set 值域拦不住 1）
        assert_eq!(fat12_entry(&fat, 8), None);
        assert_eq!(count_free_clusters(&fat, 506, FatBits::Fat12), None);
        assert_eq!(find_free_cluster(&fat, 2, 506, FatBits::Fat12), Some(9));
    }

    #[test]
    fn torn_fat16_poison_twin() {
        // FAT16 能力层孪生（V-2 面；生产写路径 v1 仅 FAT12——fat.rs 同
        // 形守卫的未来扩面基线）：簇 3 Free → 升序命中 3 → 重链认回。
        let mut fat = fat0_16().to_vec();
        fat16_set(&mut fat, 3, 0).unwrap();
        assert_eq!(fat16_entry(&fat, 3), Some(FatEntry::Free));
        assert_eq!(count_free_clusters(&fat, 4087, FatBits::Fat16), Some(4082));
        assert_eq!(find_free_cluster(&fat, 2, 4087, FatBits::Fat16), Some(3));
        fat16_set(&mut fat, 3, 4).unwrap();
        assert_eq!(fat16_entry(&fat, 3), Some(FatEntry::Next(4)));
    }

    // ---- 子项表分页扫描（2026-11-29 分页刀）----

    /// 测试用子目录项（attr 0x10、首簇 2、size 0——`dir_entry` 的目录形）。
    fn dir_entry_raw(name11: &[u8; 11]) -> [u8; 32] {
        let mut e = [0u8; 32];
        e[..11].copy_from_slice(name11);
        e[11] = 0x10;
        e[26..28].copy_from_slice(&2u16.to_le_bytes());
        e
    }

    /// 一段目录项拼成一个 512B 的「簇」（16 项位；不足补零 = 其后即 End）。
    fn seg_of(entries: &[[u8; 32]]) -> Vec<u8> {
        let mut s = vec![0u8; 512];
        for (i, e) in entries.iter().enumerate() {
            s[i * 32..i * 32 + 32].copy_from_slice(e);
        }
        s
    }

    /// 分页循环的测试侧驱动——与 fsmgr `Fat::readdir_page` 同形：段序列 =
    /// 簇链，逐段 `dir_scan`，页满（`ty` 缓冲只备 `page_items` 项）即 more。
    /// 返回（全目录的 (显示名, 是否目录) 序列，各页项数）。
    fn list_paged(
        segs: &[&[u8]],
        shadow: Option<&[&[u8]]>,
        page_items: usize,
    ) -> (Vec<(Vec<u8>, bool)>, Vec<usize>) {
        use berry_fsproto::{DirPage, DIR_PAGE_MAX, TYPE_DIR, TYPE_FILE};
        let mut all = Vec::new();
        let mut pages = Vec::new();
        let mut start = 0usize;
        loop {
            let mut nb = [0u8; DIR_PAGE_MAX];
            let mut tb = vec![0u8; page_items];
            let mut page = DirPage::new(&mut nb, &mut tb);
            let mut skip = start;
            let mut full = false;
            for seg in segs {
                match dir_scan(seg, &mut skip, shadow, &mut |n, d| {
                    page.push(n, if d { TYPE_DIR } else { TYPE_FILE })
                }) {
                    DirScan::Continue => {}
                    DirScan::Full => {
                        full = true; // 页满 = 还有后续项
                        break;
                    }
                    DirScan::End => break, // 目录尽
                }
            }
            let more = full;
            pages.push(page.count());
            let names = page.names();
            let mut pos = 0usize;
            for &ty in page.types() {
                let end = names[pos..].iter().position(|&b| b == 0).map_or(names.len(), |o| pos + o);
                all.push((names[pos..end].to_vec(), ty == TYPE_DIR));
                pos = (end + 1).min(names.len());
            }
            if !more {
                break;
            }
            assert!(page.count() > 0, "more=true 的页至少一项（否则客户端空转）");
            start += page.count();
            assert!(start < 10_000, "分页不收敛");
        }
        (all, pages)
    }

    /// 真盘对拍：mkfat fixture 的根目录区与子目录簇各扫一页——卷标跳过、
    /// 文件/目录定型正确、撞 End 收尾；影子表滤掉同名项。
    #[test]
    fn dir_scan_fixture_root_and_subdir() {
        let collect = |buf: &[u8], shadow: Option<&[&[u8]]>| -> (Vec<(Vec<u8>, bool)>, DirScan) {
            let mut got = Vec::new();
            let r = dir_scan(buf, &mut 0, shadow, &mut |n, d| {
                got.push((n.to_vec(), d));
                true
            });
            (got, r)
        };
        let pair = |names: &[(&[u8], bool)]| -> Vec<(Vec<u8>, bool)> { names.iter().map(|(n, d)| (n.to_vec(), *d)).collect() };
        let (got, r) = collect(root(), None);
        assert_eq!(got, pair(&[(b"HELLO.TXT", false), (b"PATTERN.BIN", false), (b"DATA", true)]));
        assert_eq!(r, DirScan::End, "根第 4 项是终结项");
        let (got, r) = collect(root(), Some(&[b"PATTERN.BIN"]));
        assert_eq!(got, pair(&[(b"HELLO.TXT", false), (b"DATA", true)]), "影子项不列");
        assert_eq!(r, DirScan::End);
        // 子目录簇（fixture 专列 DATA@6）：NOTE.TXT + End。
        let g = parse_bpb(&FX[..512]).unwrap();
        let off = (g.data_sector as usize + (6 - 2) * g.spc as usize) * g.bps as usize;
        let (got, r) = collect(&FX[off..off + 2048], None);
        assert_eq!(got, pair(&[(b"NOTE.TXT", false)]));
        assert_eq!(r, DirScan::End);
        // 自第 1 个可见项起（已在目录尾之后）：空手而归 + End，skip 减到 0。
        let mut skip = 1usize;
        let mut got = 0usize;
        let r = dir_scan(&FX[off..off + 2048], &mut skip, None, &mut |_, _| {
            got += 1;
            true
        });
        assert_eq!((r, got, skip), (DirScan::End, 0, 0));
        // 自第 5 个可见项起（越过目录尾）：skip 还剩 2——调用方据此知道
        // start 越界，回空页 + more=0。
        let mut skip = 5usize;
        let r = dir_scan(root(), &mut skip, None, &mut |_, _| panic!("越界不该出项"));
        assert_eq!((r, skip), (DirScan::End, 2));
    }

    /// 跨簇分页：三簇 42 个可见项 + 噪声项（卷标/删除项/LFN/畸形项）。逐页
    /// 续取恰好覆盖全目录：不重不漏、次序 = 盘面次序；项数帽 7 / 1 / 13（恰
    /// 在簇界，第 2 页首项跨簇续）与载荷帽先到的 22/20 四种切法各验一遍。
    #[test]
    fn dir_scan_pages_across_clusters() {
        let f = |base: &[u8], i: usize| -> [u8; 32] {
            let mut n11 = [b' '; 11];
            n11[..3].copy_from_slice(base);
            n11[3] = b'0' + (i / 10) as u8;
            n11[4] = b'0' + (i % 10) as u8;
            n11[8..11].copy_from_slice(b"TXT");
            let mut e = [0u8; 32];
            encode_file_entry(&n11, 2, 0, &mut e, FatBits::Fat12).unwrap();
            e
        };
        let mut s0 = seg_of(&[]); // 16 项位
        // 簇 0：卷标 / 已删除项 / LFN 段（都不计项序）+ FIL00..FIL12；
        // 簇 1：两个子目录 + FIL13..FIL25 + 一个畸形项（首簇 1 保留——不计）。
        s0[0..11].copy_from_slice(b"BERRYOS    ");
        s0[11] = 0x08; // 卷标
        s0[32] = 0xE5; // 删除项
        s0[64] = 0x41; // LFN 段（序号字节——首字节为 0 就是终结项了）
        s0[64 + 11] = 0x0F;
        for i in 0..13 {
            s0[96 + i * 32..128 + i * 32].copy_from_slice(&f(b"FIL", i));
        }
        // 簇 1：两个子目录 + FIL13..FIL25 + 一个畸形项（首簇 1 保留——不计）。
        let mut s1 = seg_of(&[dir_entry_raw(b"SUBA       "), dir_entry_raw(b"SUBB       ")]);
        for i in 13..26 {
            s1[64 + (i - 13) * 32..96 + (i - 13) * 32].copy_from_slice(&f(b"FIL", i));
        }
        let mut bad = f(b"BAD", 0);
        bad[26..28].copy_from_slice(&1u16.to_le_bytes());
        s1[480..512].copy_from_slice(&bad);
        // 簇 2：FIL26..FIL39 + 终结项（其后零）。
        let mut s2 = seg_of(&[]);
        for i in 26..40 {
            s2[(i - 26) * 32..(i - 25) * 32].copy_from_slice(&f(b"FIL", i));
        }
        let mut want = Vec::new();
        for i in 0..13 {
            want.push((format!("FIL{i:02}.TXT").into_bytes(), false));
        }
        for d in ["SUBA", "SUBB"] {
            want.push((d.as_bytes().to_vec(), true));
        }
        for i in 13..40 {
            want.push((format!("FIL{i:02}.TXT").into_bytes(), false));
        }
        let segs = [&s0[..], &s1[..], &s2[..]];
        let (got, pages) = list_paged(&segs, None, 7);
        assert_eq!(got, want, "跨三簇逐页续取不重不漏、次序如盘");
        assert_eq!(pages, vec![7, 7, 7, 7, 7, 7]);
        // 项数帽放到 80（大过目录）：载荷帽先到——FILnn.TXT 每项 11 字节
        // （分隔 + 9 字符名 + 类型）、首项 10、子目录项 6：10 + 12×11 + 2×6
        // + 7×11 = 231 ≤ 240 < 242 → 22 / 20 两页。
        let (got, pages) = list_paged(&segs, None, 80);
        assert_eq!(got, want);
        assert_eq!(pages, vec![22, 20], "载荷帽（DIR_PAGE_MAX）先于项数帽到");
        let (got, pages) = list_paged(&segs, None, 1);
        assert_eq!(got, want);
        assert_eq!(pages.len(), 42, "页帽 1：一项一页");
        // 页帽恰在簇界（13 项在簇 0）：第 2 页首项跨簇续（SUBA）。
        let (got, pages) = list_paged(&segs, None, 13);
        assert_eq!(got, want);
        assert_eq!(pages, vec![13, 13, 13, 3]);
        // 只给簇 2（14 项 + 终结项）：一页收齐——撞 End 收尾、more=0。
        let (got, pages) = list_paged(&[&s2[..]], None, 80);
        assert_eq!(got, want[28..]);
        assert_eq!(pages, vec![14]);
        // 目录在簇 0 的第 7 项位（3 个噪声项 + FIL00..FIL02 之后）就终结
        // （其后零）：只出 3 项，后两簇不用看。
        let mut cut = s0.clone();
        cut[6 * 32..].fill(0);
        let (got, pages) = list_paged(&[&cut[..], &s1[..], &s2[..]], None, 80);
        assert_eq!(got, want[..3]);
        assert_eq!(pages, vec![3]);
    }

    /// 影子与跳过只数可见项：影子项不占项序；`skip` 落点精确。
    #[test]
    fn dir_scan_shadow_and_skip_count_visible_only() {
        let mut s = seg_of(&[
            dir_entry_raw(b"APPS       "),
            dir_entry_raw(b"ETC        "),
        ]);
        for (i, n) in ["A", "B", "C", "D"].iter().enumerate() {
            let mut n11 = [b' '; 11];
            n11[0] = *n.as_bytes().first().unwrap();
            n11[8..11].copy_from_slice(b"TXT");
            let mut e = [0u8; 32];
            encode_file_entry(&n11, 2, 0, &mut e, FatBits::Fat12).unwrap();
            s[64 + i * 32..96 + i * 32].copy_from_slice(&e);
        }
        let all = [b"APPS"[..].to_vec(), b"ETC".to_vec(), b"A.TXT".to_vec(), b"B.TXT".to_vec(), b"C.TXT".to_vec(), b"D.TXT".to_vec()];
        let shadow: [&[u8]; 2] = [b"APPS", b"B.TXT"];
        // 逐个起点：第 k 个可见项起 = 可见序列去掉前 k 项。
        let vis: Vec<Vec<u8>> = all.iter().filter(|n| !shadow.contains(&n.as_slice())).cloned().collect();
        assert_eq!(vis.len(), 4);
        for k in 0..=vis.len() {
            let mut got = Vec::new();
            let mut skip = k;
            let r = dir_scan(&s, &mut skip, Some(&shadow), &mut |n, _| {
                got.push(n.to_vec());
                true
            });
            assert_eq!(got, vis[k..], "start={k}");
            // 段尾补零 = 终结项：扫到头就是 End。
            assert_eq!((r, skip), (DirScan::End, 0), "start={k}");
        }
        let mut skip = vis.len() + 3;
        let r = dir_scan(&s, &mut skip, Some(&shadow), &mut |_, _| panic!("越界不该出项"));
        assert_eq!((r, skip), (DirScan::End, 3));
        // 影子表整页驱动：影子项永不出现。
        let (got, _) = list_paged(&[&s[..]], Some(&shadow), 3);
        assert_eq!(got.into_iter().map(|(n, _)| n).collect::<Vec<_>>(), vis);
    }

    /// 页满那一项不被吞：被拒后 `skip` 已是 0（那一项留给下一页）；尾巴
    /// 不是整项的字节不看。
    #[test]
    fn dir_scan_full_leaves_refused_item_and_ignores_partial_tail() {
        let s = seg_of(&[dir_entry_raw(b"ONE        "), dir_entry_raw(b"TWO        "), dir_entry_raw(b"THREE      ")]);
        let mut got = 0usize;
        let mut skip = 0usize;
        let r = dir_scan(&s, &mut skip, None, &mut |_, _| {
            got += 1;
            got < 2 // 收两项后拒第三项
        });
        assert_eq!((r, got, skip), (DirScan::Full, 2, 0), "被拒项不计入已列");
        // 第一项就被拒（空页）：Full + 一项未列——装配面保证空页只可能是
        // 缓冲为零（真页放得下任何一项），客户端另有「空页报 more = 断链」兜底。
        let r = dir_scan(&s, &mut 0, None, &mut |_, _| false);
        assert_eq!(r, DirScan::Full);
        // 70 字节 = 2 整项 + 6 字节残尾：只看 2 项，Continue（不把残尾当 End）。
        let mut got = 0usize;
        let r = dir_scan(&s[..70], &mut 0, None, &mut |_, _| {
            got += 1;
            true
        });
        assert_eq!((r, got), (DirScan::Continue, 2));
        // 空段：Continue、不出项、skip 原样。
        let mut skip = 4usize;
        let r = dir_scan(&[], &mut skip, None, &mut |_, _| panic!("空段不该出项"));
        assert_eq!((r, skip), (DirScan::Continue, 4));
    }

    #[test]
    fn fat_unified_dispatch_and_table_coverage() {
        let g12 = parse_bpb(&FX[..512]).unwrap();
        let g16 = parse_bpb(&FX16[..512]).unwrap();
        assert!(fat_table_covers_clusters(&g12));
        assert!(fat_table_covers_clusters(&g16));
        // 畸形 BPB：FAT16 域簇数配 1 扇区 FAT（只够 256 项 << 4089）必须拒。
        let mut bad16 = g16;
        bad16.fat_sz = 1;
        assert!(!fat_table_covers_clusters(&bad16));
        // FAT12/FAT16 统一分派读写一致。
        let mut f12 = fat0().to_vec();
        let mut f16 = fat0_16().to_vec();
        assert_eq!(fat_eoc(FatBits::Fat12), FAT12_EOC);
        assert_eq!(fat_eoc(FatBits::Fat16), FAT16_EOC);
        fat_set(&mut f12, 20, 21, FatBits::Fat12).unwrap();
        fat_set(&mut f12, 21, fat_eoc(FatBits::Fat12), FatBits::Fat12).unwrap();
        assert_eq!(fat_entry(&f12, 20, FatBits::Fat12), Some(FatEntry::Next(21)));
        assert_eq!(fat_entry(&f12, 21, FatBits::Fat12), Some(FatEntry::Eoc));
        fat_set(&mut f16, 4080, 4081, FatBits::Fat16).unwrap();
        fat_set(&mut f16, 4081, fat_eoc(FatBits::Fat16), FatBits::Fat16).unwrap();
        assert_eq!(fat_entry(&f16, 4080, FatBits::Fat16), Some(FatEntry::Next(4081)));
        assert_eq!(fat_entry(&f16, 4081, FatBits::Fat16), Some(FatEntry::Eoc));
    }

    /// 测试用一段目录项表：`n` 项位，全 0x00。
    fn blank_dir(n: usize) -> Vec<u8> {
        vec![0u8; n * 32]
    }

    fn file_entry(name11: &[u8; 11], first: u32, size: u32) -> [u8; 32] {
        let mut e = [0u8; 32];
        encode_file_entry(name11, first, size, &mut e, FatBits::Fat16).unwrap();
        e
    }

    #[test]
    fn fat_path_key_parses_only_uppercase_83_segments() {
        let mut segs = [[0u8; 11]; FAT_PATH_SEGS_MAX];
        assert_eq!(parse_fat_path(b"HELLO.TXT", &mut segs), Some(1));
        assert_eq!(&segs[0], b"HELLO   TXT");
        assert_eq!(parse_fat_path(b"WORK\0SUB\0A.LOG", &mut segs), Some(3));
        assert_eq!((&segs[0], &segs[1], &segs[2]), (b"WORK       ", b"SUB        ", b"A       LOG"));
        // 小写 / 混合 / 空段 / 超段 / 空路径：None（这些路径留在 RAM 覆盖层）。
        assert_eq!(parse_fat_path(b"", &mut segs), None);
        assert_eq!(parse_fat_path(b"WORK\0note.txt", &mut segs), None);
        assert_eq!(parse_fat_path(b"u1d\0OUT.TXT", &mut segs), None);
        assert_eq!(parse_fat_path(b"A\0\0B", &mut segs), None);
        assert_eq!(parse_fat_path(b"A\0B\0C\0D\0E\0F\0G\0H\0I", &mut segs), None);
        assert_eq!(parse_fat_path(b"A\0B\0C\0D\0E\0F\0G\0H", &mut segs), Some(8), "恰 8 段收");
        // 段数帽与协议深度帽同值（dev-dependency 对拍）。
        assert_eq!(FAT_PATH_SEGS_MAX, berry_fsproto::PATH_DEPTH_MAX);
        assert_eq!(FAT_PATH_SEGS_MAX * 11, berry_fsproto::write_txn::TXN_KEY_MAX);
    }

    #[test]
    fn dir_free_slot_prefers_earliest_of_deleted_or_end() {
        // 空表：第 0 项是终结项 → Fresh(0)。
        assert_eq!(dir_free_slot(&blank_dir(16)), DirSlot::Fresh(0));
        // 一项在用：第 1 项 → Fresh(1)。
        let mut d = blank_dir(16);
        assert!(dir_put_entry(&mut d, 0, &file_entry(b"A          ", 2, 5)));
        assert_eq!(dir_free_slot(&d), DirSlot::Fresh(1));
        // 删除项在终结项之前：先用删除项（终结标记不动）。
        assert!(dir_mark_deleted(&mut d, 0));
        assert_eq!(dir_free_slot(&d), DirSlot::Reuse(0));
        // 删除项排在已用项之后、终结项之前，仍是最早的空槽。
        let mut d = blank_dir(16);
        assert!(dir_put_entry(&mut d, 0, &file_entry(b"A          ", 2, 5)));
        assert!(dir_put_entry(&mut d, 1, &file_entry(b"B          ", 3, 6)));
        assert!(dir_put_entry(&mut d, 2, &file_entry(b"C          ", 4, 7)));
        assert!(dir_mark_deleted(&mut d, 1));
        assert_eq!(dir_free_slot(&d), DirSlot::Reuse(1));
        // 满表（没有删除项也没有终结项）→ Full。
        let mut d = blank_dir(4);
        for (i, nm) in [b"A          ", b"B          ", b"C          ", b"D          "].iter().enumerate() {
            assert!(dir_put_entry(&mut d, i, &file_entry(nm, 2, 1)));
        }
        assert_eq!(dir_free_slot(&d), DirSlot::Full);
        // 尾巴不足一项的字节不看。
        assert_eq!(dir_free_slot(&[0xE5; 40]), DirSlot::Reuse(0));
        assert_eq!(dir_free_slot(&[0u8; 31]), DirSlot::Full);
    }

    #[test]
    fn dir_find_put_and_mark_deleted() {
        let mut d = blank_dir(16);
        assert!(dir_put_entry(&mut d, 0, &file_entry(b"HELLO   TXT", 2, 28)));
        let mut dir_e = [0u8; 32];
        encode_dir_entry(b"DATA       ", 9, &mut dir_e, FatBits::Fat16).unwrap();
        assert!(dir_put_entry(&mut d, 1, &dir_e));
        match dir_find(&d, b"HELLO   TXT") {
            Some((0, DirKind::File(f))) => assert_eq!((f.first_clus, f.size), (2, 28)),
            other => panic!("未命中文件项：{other:?}"),
        }
        assert!(matches!(dir_find(&d, b"DATA       "), Some((1, DirKind::Dir(_)))));
        assert_eq!(dir_find(&d, b"NOPE       "), None, "终结项处即停");
        assert_eq!(dir_find(&d, b"hello   txt"), None, "大小写敏感：小写名不在 FAT 名空间");
        // 标删除后找不到，槽可复用；再写新项认回。
        assert!(dir_mark_deleted(&mut d, 0));
        assert_eq!(dir_find(&d, b"HELLO   TXT"), None);
        assert_eq!(dir_free_slot(&d), DirSlot::Reuse(0));
        assert!(dir_put_entry(&mut d, 0, &file_entry(b"NEW        ", 5, 1)));
        assert!(matches!(dir_find(&d, b"NEW        "), Some((0, DirKind::File(_)))));
        // 越界：不动表、回 false / None。
        let before = d.clone();
        assert!(!dir_put_entry(&mut d, 16, &dir_e));
        assert!(!dir_mark_deleted(&mut d, 16));
        assert_eq!(d, before);
        assert_eq!(dir_entries(d.len()), 16);
    }

    #[test]
    fn dir_cluster_empty_and_init() {
        // 空簇（全 0x00）= 空；只有删除项 = 空；只有 . 与 .. = 空。
        assert!(dir_cluster_is_empty(&blank_dir(64)));
        let mut d = blank_dir(64);
        d[0] = 0xE5;
        assert!(dir_cluster_is_empty(&d));
        init_dir_cluster(&mut d, 4090, 0, FatBits::Fat16).unwrap();
        assert!(dir_cluster_is_empty(&d));
        assert_eq!(&d[0..11], b".          ");
        assert_eq!(&d[32..43], b"..         ");
        assert_eq!(&d[26..28], &4090u16.to_le_bytes());
        assert_eq!(&d[58..60], &0u16.to_le_bytes(), "父是根目录写 0");
        assert_eq!(dir_find(&d, b".          "), Some((0, DirKind::Dir(DirFile { name: *b".          ", first_clus: 4090, size: 0 }))));
        assert_eq!(dir_find(&d, b"..         "), Some((1, DirKind::Dir(DirFile { name: *b"..         ", first_clus: 0, size: 0 }))));
        assert_eq!(dir_find(&d, b"WORK       "), None, "第三项起是终结项");
        assert_eq!(dir_free_slot(&d), DirSlot::Fresh(2), "建完目录后第一个空槽是第三项");
        // 放进一个活动文件后非空；标删除后恢复为空。
        assert!(dir_put_entry(&mut d, 2, &file_entry(b"NOTE    TXT", 4091, 12)));
        assert!(!dir_cluster_is_empty(&d));
        d[64] = 0xE5;
        assert!(dir_cluster_is_empty(&d));
        // 父目录簇号落进 ..；缓冲太短拒；自身簇号越域拒。
        let mut e = blank_dir(64);
        init_dir_cluster(&mut e, 2, 77, FatBits::Fat12).unwrap();
        assert_eq!(&e[58..60], &77u16.to_le_bytes());
        assert!(init_dir_cluster(&mut [0u8; 32], 2, 0, FatBits::Fat12).is_none());
        assert!(init_dir_cluster(&mut blank_dir(64), 1, 0, FatBits::Fat12).is_none());
        assert!(encode_dir_entry(b"WORK       ", 0, &mut [0u8; 32], FatBits::Fat12).is_none());
    }

    #[test]
    fn dir_scan_skips_dot_entries() {
        // 子目录写入刀：`.` / `..` 不列（此前 FAT16 样件的 DATA 目录会把它们当两个目录列出）。
        let mut s = blank_dir(16);
        init_dir_cluster(&mut s, 6, 0, FatBits::Fat16).unwrap();
        assert!(dir_put_entry(&mut s, 2, &file_entry(b"NOTE    TXT", 7, 26)));
        let mut names: Vec<Vec<u8>> = Vec::new();
        assert_eq!(dir_scan(&s, &mut 0, None, &mut |n, _| { names.push(n.to_vec()); true }), DirScan::End);
        assert_eq!(names, vec![b"NOTE.TXT".to_vec()]);
        // FAT16 共识样件里的 DATA 目录（mkfat 产 `.`/`..` 首两项）：同样只列 NOTE.TXT。
        let mut names: Vec<Vec<u8>> = Vec::new();
        let g = parse_bpb(&FX16[..512]).unwrap();
        let dir16_off = (g.data_sector as usize + 4 * g.spc as usize) * g.bps as usize; // 簇 6 = DATA
        let dir16 = &FX16[dir16_off..dir16_off + g.spc as usize * g.bps as usize];
        assert_eq!(dir_scan(dir16, &mut 0, None, &mut |n, _| { names.push(n.to_vec()); true }), DirScan::End);
        assert_eq!(names, vec![b"NOTE.TXT".to_vec()]);
    }

    #[test]
    fn mbr_fat_lba_cases() {
        let mut mbr = [0u8; 512];
        assert_eq!(mbr_fat_lba(&mbr), None); // 无 0x55AA
        mbr[510] = 0x55;
        mbr[511] = 0xAA;
        assert_eq!(mbr_fat_lba(&mbr), None); // 全空槽
        // 槽 0 放非 FAT（0xDA），槽 1 放 FAT16 LBA（0x0E）@ LBA 2048
        mbr[446 + 4] = 0xDA;
        mbr[446 + 8..446 + 12].copy_from_slice(&16u32.to_le_bytes());
        mbr[446 + 12..446 + 16].copy_from_slice(&100u32.to_le_bytes());
        let o1 = 446 + 16;
        mbr[o1 + 4] = 0x0E;
        mbr[o1 + 8..o1 + 12].copy_from_slice(&2048u32.to_le_bytes());
        mbr[o1 + 12..o1 + 16].copy_from_slice(&32768u32.to_le_bytes());
        assert_eq!(mbr_fat_lba(&mbr), Some(2048));
        // 零扇区数的表项忽略。
        mbr[o1 + 12..o1 + 16].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(mbr_fat_lba(&mbr), None);
    }
}
