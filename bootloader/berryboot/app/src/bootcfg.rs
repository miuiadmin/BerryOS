//! 开机双模式（契约 `ev/CONTRACT.md` §3、§4、§8）：装载器侧的纯逻辑面——全部
//! 零分配、零 unsafe、零全局，宿主可测（`#[cfg(test)]` 下放开 std）。
//!
//! 五件事：
//! 1. `opt/berry/display` 的 `WxH[@Hz]` 解析（与内核 `display_mode_req` 同式）与
//!    宽度 32 对齐（与内核 `(w0 + 31) & !31` 同源——对齐规则一处写、两侧引用）；
//! 2. `opt/berry/bootmode` 与 `BOOT.JSN` 的 `boot` 键容错读（verbose 即 1，headless
//!    即 2，其余一律 splash=0——读不到、认不出都降级成缺省）；
//! 3. 内核 ELF 的版本门注记读取（`PT_NOTE` 里名 `BERRY`、类型 4、描述一个 u32）；
//! 4. `CNTVCT_EL0`/`CNTFRQ_EL0` 换毫秒（读不到频率全零）；
//! 5. 装载器日志页的追加与帽（LF 行尾、无 ANSI、帽 2048、超出的整行丢弃）。

/// UEFI 内存图描述符里哪些类型代表物理内存（与 `berry_mm::ramtop::is_ram_kind` 同表）：
/// `Unusable`(8) / `MemoryMappedIO`(11) / `MemoryMappedIOPortSpace`(12) / `PalCode`(13)
/// 不是 DRAM，不参与计算物理内存顶。
#[inline]
pub const fn is_ram_kind(kind: u32) -> bool {
    !matches!(kind, 8 | 11 | 12 | 13)
}

/// 从 UEFI `GetMemoryMap` 快照计算物理内存上限（夹在 `[dram_base, window_max]`）：
/// 取全部 RAM 类段在窗内的最大末址；找不到任何合法段时退 `fallback`。
/// 让小内存机（32/48/64MiB）与大内存机（256/512/1024MiB）交接的 `dram_top`
/// 都是真物理上限，不再写死 128MiB 模板。
pub fn probe_dram_top_from_map<I>(descs: I, dram_base: u64, window_max: u64, fallback: u64) -> u64
where
    I: IntoIterator<Item = (u32, u64, u64)>,
{
    let mut best: Option<u64> = None;
    for (kind, start, npages) in descs {
        if !is_ram_kind(kind) || npages == 0 {
            continue;
        }
        let Some(len) = npages.checked_mul(4096) else { continue };
        let Some(end) = start.checked_add(len) else { continue };
        if end <= dram_base || start >= window_max {
            continue;
        }
        let clipped = end.min(window_max);
        best = Some(best.map_or(clipped, |m| m.max(clipped)));
    }
    best.unwrap_or(fallback).clamp(dram_base, window_max)
}

/// `boot_face` 取值（契约 §4 表 312 行）。
pub const BOOT_FACE_SPLASH: u32 = 0;
pub const BOOT_FACE_VERBOSE: u32 = 1;
pub const BOOT_FACE_HEADLESS: u32 = 2;

/// `fb_flags` 位（契约 §4 表 316 行）。
pub const FB_FLAG_LOGO_DRAWN: u32 = 1 << 0;
pub const FB_FLAG_FB_OWNED: u32 = 1 << 1;
pub const FB_FLAG_FB_IS_BLT_ONLY: u32 = 1 << 2;
/// `fb_hz` 来自显示键（面板节拍真值）；未置位 = 回落 60。镜像 `berry_hofface::FB_FLAG_FB_HZ_FROM_KEY`。
pub const FB_FLAG_FB_HZ_FROM_KEY: u32 = 1 << 3;

/// 装载器日志帽（字节）——契约 §4 表 324 行，与 `hofface::LOADER_LOG_CAP` 同值。
pub const LOADER_LOG_CAP: usize = 2048;

/// `loader_ms` 槽数（五段终点加一保留）。
pub const LOADER_MS_N: usize = 6;

/// 五个终点的下标（契约 §6.1）。
pub const MS_DISPLAY: usize = 0;
pub const MS_FRAME0: usize = 1;
pub const MS_KERNEL: usize = 2;
pub const MS_INITRD: usize = 3;
pub const MS_LOAD: usize = 4;

/// 宽度 32 像素对齐（ramfb 对齐规则，2026-11-15 会审定谳——与内核 `main.rs`
/// `(w0 + 31) & !31` 同源；非对齐宽传 QEMU 后 surface 按对齐几何建、扫出断裂）。
#[inline]
pub const fn align_width(w0: u32) -> u32 {
    w0.saturating_add(31) & !31
}

/// 几何上限：版式单源 `Layout::for_screen` 拒绝超过 `1 << 15` 的边；缓冲字节
/// 帽 64 MiB（`stride × h`——1088×1920 是 8.36 MB，帽只防荒谬值）。
pub const MAX_EDGE: u32 = 1 << 15;
pub const MAX_FB_BYTES: u64 = 64 << 20;

/// 目标几何。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Geometry {
    /// 像素宽（已按 [`align_width`] 对齐；无键时就是线性 GOP 的当前宽）。
    pub width: u32,
    /// 像素高。
    pub height: u32,
    /// 行字节数（恒 `width × 4`）。
    pub stride: u32,
    /// 刷新率。
    pub hz: u32,
}

impl Geometry {
    /// 由目标宽高造几何并做界检：边在 `[16, MAX_EDGE]`、`stride × h` 不超帽。
    /// 界外返回 `None`（调用方按「无几何」降级：不分配、不编程）。
    pub fn new(width: u32, height: u32, hz: u32) -> Option<Geometry> {
        if width < 16 || height < 16 || width > MAX_EDGE || height > MAX_EDGE {
            return None;
        }
        let w = align_width(width);
        if w > MAX_EDGE {
            return None;
        }
        let stride = w.checked_mul(4)?;
        let bytes = (stride as u64) * (height as u64);
        if bytes > MAX_FB_BYTES {
            return None;
        }
        Some(Geometry { width: w, height, stride, hz })
    }

    /// 缓冲字节数（`stride × h`）。
    #[inline]
    pub const fn bytes(&self) -> u64 {
        (self.stride as u64) * (self.height as u64)
    }

    /// 缓冲页数（4 KiB 页，向上取整）。
    #[inline]
    pub const fn pages(&self) -> usize {
        ((self.bytes() + 4095) / 4096) as usize
    }
}

/// 去掉首尾的 NUL 与 ASCII 空白（fw_cfg 字符串项可能带尾 NUL/换行——与内核
/// `display_mode_req` 的 trim 同口径）。
fn trimmed(s: &[u8]) -> &[u8] {
    let is_pad = |c: u8| c == 0 || c == b' ' || c == b'\t' || c == b'\r' || c == b'\n';
    let mut a = 0;
    let mut b = s.len();
    while a < b && is_pad(s[a]) {
        a += 1;
    }
    while b > a && is_pad(s[b - 1]) {
        b -= 1;
    }
    &s[a..b]
}

/// ASCII 十进制解析（只收数字，空串与溢出都 `None`；不收符号与空白）。
fn parse_u32(s: &[u8]) -> Option<u32> {
    if s.is_empty() || s.len() > 10 {
        return None;
    }
    let mut v: u32 = 0;
    for &c in s {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v.checked_mul(10)?.checked_add((c - b'0') as u32)?;
    }
    Some(v)
}

/// 解析 `opt/berry/display` 的 `WxH[@Hz]`（内核 `display_mode_req` 同式：率缺席
/// 或非法取 60；宽高非十进制即 `None`）。宽先按 [`align_width`] 对齐。
pub fn parse_display(item: &[u8]) -> Option<Geometry> {
    parse_display_with_truth(item).map(|(g, _)| g)
}

/// [`parse_display`] 的带真值形：第二元 = `@Hz` 是否**显式且合法**（面板节拍真值）。
/// false = 率缺席/非法回落 60——内核据此（`fb_flags.bit3`）不把 `fb_hz` 当真值去压制
/// form 声明的面板能力。几何合法性与 [`parse_display`] 同律。
pub fn parse_display_with_truth(item: &[u8]) -> Option<(Geometry, bool)> {
    let s = trimmed(item);
    let (geom, hz_s) = match s.iter().position(|&c| c == b'@') {
        Some(at) => (&s[..at], Some(&s[at + 1..])),
        None => (s, None),
    };
    let (hz, truth) = match hz_s {
        None => (60, false),
        Some(t) => match parse_u32(trimmed(t)) {
            Some(v) if (1..=1000).contains(&v) => (v, true),
            _ => (60, false), // 内核同式：非法率回退 60（内核多打一行 DISP hz fail，装载器不打）
        },
    };
    let x = geom.iter().position(|&c| c == b'x')?;
    let w0 = parse_u32(trimmed(&geom[..x]))?;
    let h = parse_u32(trimmed(&geom[x + 1..]))?;
    Some((Geometry::new(w0, h, hz)?, truth))
}

/// ASCII 不分大小写相等。
fn eq_ignore_ascii_case(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(x, y)| x.to_ascii_lowercase() == y.to_ascii_lowercase())
}

/// 解析 `opt/berry/bootmode`：`verbose` 即 1、`headless` 即 2，其余（含空串、
/// 认不出的值）一律 splash=0——缺省 splash（契约 §3 第 3 条）。
pub fn parse_bootmode(item: &[u8]) -> u32 {
    let s = trimmed(item);
    if eq_ignore_ascii_case(s, b"verbose") {
        BOOT_FACE_VERBOSE
    } else if eq_ignore_ascii_case(s, b"headless") {
        BOOT_FACE_HEADLESS
    } else {
        BOOT_FACE_SPLASH
    }
}

/// `BOOT.JSN` 容错读（契约 §3 第 2 条）：找 `"boot"` 键，跳过冒号与空白，取
/// 引号串的值；值 `verbose` 即 1、`headless` 即 2，其余一律 splash=0。
///
/// 只做子串容错，不做 JSON 语法：启动器 canonical 形是 `{"boot":"verbose"}` /
/// `{"boot":"splash"}`（`user/bins/berry-launcher/src/settings_io.rs`），这里
/// 允许键值间多空白、单引号值、大小写漂移；找不到键、值没闭合、文件为空
/// 都返回 `None`（没有键——逐卷读时换下一卷）。键匹配区分大小写（键名是
/// 启动器写的，不漂）。
pub fn boot_jsn_key(doc: &[u8]) -> Option<u32> {
    let mut i = 0usize;
    loop {
        let key = next_key(doc, i)?;
        let mut j = key + 6;
        // 跳空白与冒号（冒号可有可无——容错）。
        while j < doc.len() && doc[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < doc.len() && doc[j] == b':' {
            j += 1;
            while j < doc.len() && doc[j].is_ascii_whitespace() {
                j += 1;
            }
        }
        match doc.get(j) {
            Some(&q) if q == b'"' || q == b'\'' => {
                let rest = &doc[j + 1..];
                let end = rest.iter().position(|&c| c == q)?;
                let value = trimmed(&rest[..end]);
                return Some(if eq_ignore_ascii_case(value, b"verbose") {
                    BOOT_FACE_VERBOSE
                } else if eq_ignore_ascii_case(value, b"headless") {
                    BOOT_FACE_HEADLESS
                } else {
                    BOOT_FACE_SPLASH
                });
            }
            _ => {
                i = key + 6; // 键后不是引号串（或值没闭合被当成键）：试下一个键位
            }
        }
    }
}

/// 最早的键位：`"boot"` 与 `'boot'` 两种引号形都认（启动器写双引号；单引号
/// 键只是容错面）。
fn next_key(doc: &[u8], from: usize) -> Option<usize> {
    match (find(doc, b"\"boot\"", from), find(doc, b"'boot'", from)) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// [`boot_jsn_key`] 的降级形：没有键也是 splash（测试面用；装载器逐卷读要
/// 区分「有键值为 splash」与「没有键」，走 [`boot_jsn_key`]）。
#[cfg(test)]
fn parse_boot_jsn(doc: &[u8]) -> u32 {
    boot_jsn_key(doc).unwrap_or(BOOT_FACE_SPLASH)
}

/// 子串查找（`from` 起；越界即 `None`）。
fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from > hay.len() || needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (from..=hay.len() - needle.len()).find(|&i| &hay[i..i + needle.len()] == needle)
}

// ==================== 版本门注记 ====================

/// ELF64 程序头项长（`Elf64_Phdr`）。
const PHDR_SZ: usize = 56;
/// `PT_NOTE` 类型值。
const PT_NOTE: u32 = 4;
/// `SHT_NOTE` 节类型值。
const SHT_NOTE: u32 = 7;

/// 读内核 ELF 的版本门注记（契约 §4 版本门）：先遍历程序头里的 `PT_NOTE` 段，
/// 段内按 ELF note 格式（`namesz u32, descsz u32, type u32`，名字与描述各 4 字节
/// 对齐）找名 `name`（NUL 结尾比较）、类型 `note_type` 的那条，描述的前 4 字节
/// LE u32 即返回值；程序头里没有就退到节头（`SHT_NOTE` 节，KERNEL.ELF 是带节
/// 表的整档）——内核链接脚本今天把 `.note*` 整节丢掉、修法未定，两种落法都认。
///
/// 认不出（非 ELF64 LE、程序头/节头越界、段越界、note 格式畸形、没有这条注）一律
/// `None`——调用方按老内核处理（写 v3）。零 panic：全部界检。
pub fn elf_note_u32(elf: &[u8], name: &[u8], note_type: u32) -> Option<u32> {
    if elf.len() < 64 || &elf[..4] != b"\x7fELF" || elf[4] != 2 || elf[5] != 1 {
        return None; // 非 ELF64 小端
    }
    let rd_u16 = |o: usize| -> Option<u16> { Some(u16::from_le_bytes(elf.get(o..o + 2)?.try_into().ok()?)) };
    let rd_u32 = |o: usize| -> Option<u32> { Some(u32::from_le_bytes(elf.get(o..o + 4)?.try_into().ok()?)) };
    let rd_u64 = |o: usize| -> Option<u64> { Some(u64::from_le_bytes(elf.get(o..o + 8)?.try_into().ok()?)) };
    let phoff = rd_u64(32)? as usize;
    let phentsize = rd_u16(54)? as usize;
    let phnum = rd_u16(56)? as usize;
    if phentsize < PHDR_SZ || phoff == 0 {
        return None;
    }
    let phend = phoff.checked_add(phnum.checked_mul(phentsize)?)?;
    if phend > elf.len() {
        return None;
    }
    for i in 0..phnum {
        let p = phoff + i * phentsize;
        if rd_u32(p)? != PT_NOTE {
            continue;
        }
        let off = rd_u64(p + 8)?;
        let size = rd_u64(p + 32)?;
        let Some(notes) = note_payload(elf, off, size) else {
            continue; // 单个无效段不遮蔽后续可读注记。
        };
        if let Some(v) = notes_find(notes, name, note_type) {
            return Some(v);
        }
    }
    // 退到节头：SHT_NOTE（type 7）节按 sh_offset/sh_size 取字节流。
    let shoff = rd_u64(40)? as usize;
    let shentsize = rd_u16(58)? as usize;
    let shnum = rd_u16(60)? as usize;
    if shoff == 0 || shentsize < 64 {
        return None;
    }
    let shend = shoff.checked_add(shnum.checked_mul(shentsize)?)?;
    if shend > elf.len() {
        return None;
    }
    for i in 0..shnum {
        let s = shoff + i * shentsize;
        if rd_u32(s + 4)? != SHT_NOTE {
            continue;
        }
        let off = rd_u64(s + 24)?;
        let size = rd_u64(s + 32)?;
        let Some(notes) = note_payload(elf, off, size) else {
            continue;
        };
        if let Some(v) = notes_find(notes, name, note_type) {
            return Some(v);
        }
    }
    None
}

/// 无效的单条文件区间不影响同表的其他条目。
fn note_payload(elf: &[u8], offset: u64, size: u64) -> Option<&[u8]> {
    let start = usize::try_from(offset).ok()?;
    let len = usize::try_from(size).ok()?;
    elf.get(start..start.checked_add(len)?)
}

/// 在一段 note 字节流里按名与类型找描述首 u32。
fn notes_find(notes: &[u8], name: &[u8], note_type: u32) -> Option<u32> {
    let rd_u32 = |o: usize| -> Option<u32> { Some(u32::from_le_bytes(notes.get(o..o + 4)?.try_into().ok()?)) };
    let align4 = |n: usize| (n + 3) & !3;
    let mut pos = 0usize;
    while pos + 12 <= notes.len() {
        let namesz = rd_u32(pos)? as usize;
        let descsz = rd_u32(pos + 4)? as usize;
        let typ = rd_u32(pos + 8)?;
        let name_at = pos + 12;
        let name_len = namesz.min(64); // 名帽：正常注记名 ≤ 几十字节，畸形大数按 64 截
        let name_field = notes.get(name_at..name_at.checked_add(name_len)?)?;
        let desc_at = name_at.checked_add(align4(namesz))?;
        if descsz >= 4 {
            let desc = notes.get(desc_at..desc_at.checked_add(descsz.min(64))?)?;
            let hit = typ == note_type
                && (name_field == name || name_field.split(|&c| c == 0).next() == Some(name));
            if hit {
                return Some(u32::from_le_bytes(desc[..4].try_into().ok()?));
            }
        }
        pos = desc_at.checked_add(align4(descsz))?;
        if descsz == 0 && namesz == 0 {
            return None; // 空注防死循环
        }
    }
    None
}

// ==================== 计时 ====================

/// 装载器时钟快照：入口计数与频率（频率为 0 = 读不到，毫秒全零）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct LoaderClock {
    /// `CNTFRQ_EL0`（Hz；0 = 读不到）。
    pub freq: u64,
    /// `efi_main` 入口的 `CNTVCT_EL0`。
    pub t0: u64,
}

impl LoaderClock {
    /// 频率读不到时恒零（测试面：真机入口走 `clock_now`，读不到频率它自然给零）。
    #[cfg(test)]
    pub const fn blind() -> LoaderClock {
        LoaderClock { freq: 0, t0: 0 }
    }

    /// 入口以来经过的毫秒（饱和到 `u32::MAX`；频率为 0 恒 0；计数倒退按 0）。
    pub fn ms_since_entry(&self, now: u64) -> u32 {
        if self.freq == 0 || now < self.t0 {
            return 0;
        }
        ticks_to_ms(now - self.t0, self.freq)
    }
}

/// 计数差换毫秒（`delta × 1000 ÷ freq`，u128 一次乘除——`delta × 1000` 在 u64
/// 会溢出；BerryBoot 现役产物本就带 `__udivti3`，不引新符号族）。饱和到
/// `u32::MAX`；`freq == 0` 恒 0。
pub fn ticks_to_ms(delta: u64, freq: u64) -> u32 {
    if freq == 0 {
        return 0;
    }
    let ms = (delta as u128) * 1000 / (freq as u128);
    if ms > u32::MAX as u128 {
        u32::MAX
    } else {
        ms as u32
    }
}

/// 五个终点的毫秒数（交接帧 `loader_ms`；`[5]` 保留零）。`mark` 取「入口以来」
/// 的毫秒（`now` 是 `CNTVCT_EL0` 现值）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct LoaderMarks {
    pub ms: [u32; LOADER_MS_N],
}

impl LoaderMarks {
    pub const fn new() -> LoaderMarks {
        LoaderMarks { ms: [0; LOADER_MS_N] }
    }

    /// 记一个终点（下标越界静默忽略）。
    pub fn mark(&mut self, i: usize, clock: &LoaderClock, now: u64) {
        if i < LOADER_MS_N {
            self.ms[i] = clock.ms_since_entry(now);
        }
    }

    /// 段耗时（毫秒）：终点 `b` 减终点 `a`（读不到频率全零）。
    #[cfg(test)]
    pub fn span(&self, a: usize, b: usize) -> u32 {
        if a < LOADER_MS_N && b < LOADER_MS_N {
            self.ms[b].saturating_sub(self.ms[a])
        } else {
            0
        }
    }
}

/// 日志行清洗迭代器：剥 ANSI CSI 序列与 CR/LF，其余字节原样。
struct Cleaned<'a>(&'a [u8]);

impl<'a> Iterator for Cleaned<'a> {
    type Item = u8;
    fn next(&mut self) -> Option<u8> {
        loop {
            let c = *self.0.first()?;
            self.0 = &self.0[1..];
            if c == 0x1b && self.0.first() == Some(&b'[') {
                self.0 = &self.0[1..];
                while let Some(&t) = self.0.first() {
                    self.0 = &self.0[1..];
                    if (0x40..=0x7e).contains(&t) {
                        break;
                    }
                }
                continue;
            }
            if c == b'\r' || c == b'\n' {
                continue;
            }
            return Some(c);
        }
    }
}

// ==================== 装载器日志页 ====================

/// 装载器日志（契约 §4 表 324/328 行）：一块调用方给的缓冲（整页，帽
/// [`LOADER_LOG_CAP`]），每行以 LF 结尾、不带 ANSI 追加；帽满后整行丢弃
/// （不写半行）。`dropped` 计丢弃行数供自证行读。
#[derive(Debug)]
pub struct LoaderLog<'a> {
    buf: &'a mut [u8],
    /// 有效字节数（交接帧 `loader_log_len`）。
    pub len: usize,
    /// 帽满后丢弃的行数。
    pub dropped: usize,
}

impl<'a> LoaderLog<'a> {
    /// 绑定缓冲；有效长归零（不清缓冲——有效长之外的字节内核不读）。
    pub fn new(buf: &'a mut [u8]) -> LoaderLog<'a> {
        LoaderLog { buf, len: 0, dropped: 0 }
    }

    /// 剩余可写字节数。
    #[inline]
    pub fn room(&self) -> usize {
        self.buf.len().min(LOADER_LOG_CAP).saturating_sub(self.len)
    }

    /// 追加一行（`line` 不带行尾；写入时补 LF）。超出帽即整行丢弃并计一行，
    /// 返回 `false`。去掉 ANSI CSI 序列（`ESC [ … m`）——装载器行今天没有
    /// ANSI，这一步是防御。行内若有 `\r`/`\n` 一律剥掉（ConOut 的 CRLF 行尾
    /// 变成 LF）。清洗两遍迭代（先数后写），零临时缓冲。
    pub fn append_line(&mut self, line: &[u8]) -> bool {
        let n = Cleaned(line).count();
        if n + 1 > self.room() {
            self.dropped += 1;
            return false;
        }
        for (i, b) in Cleaned(line).enumerate() {
            self.buf[self.len + i] = b;
        }
        self.buf[self.len + n] = b'\n';
        self.len += n + 1;
        true
    }

    /// 有效内容（测试面；内核按 `loader_log_pa/len` 从页里拷）。
    #[cfg(test)]
    pub fn content(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `fb_flags.bit3` 的真值律：只有显示键带**合法** `@Hz` 才是面板节拍真值；率缺席 /
    /// 非法回落 60 都是非真值——内核不得据此压制 form 声明的面板能力。
    #[test]
    fn display_hz_truth_only_for_explicit_valid_rate() {
        let (_, t) = parse_display_with_truth(b"1080x1920@120").unwrap();
        assert!(t, "显式合法 @Hz = 真值");
        let (_, t) = parse_display_with_truth(b"800x600@90\n").unwrap();
        assert!(t, "尾换行剥壳后仍真值");
        let (g, t) = parse_display_with_truth(b"480x1000").unwrap();
        assert_eq!(g.hz, 60);
        assert!(!t, "率缺席 → 回落 60 非真值");
        let (g, t) = parse_display_with_truth(b"640x480@0").unwrap();
        assert_eq!(g.hz, 60);
        assert!(!t, "非法率（0）→ 回落 60 非真值");
        let (g, t) = parse_display_with_truth(b"640x480@abc").unwrap();
        assert_eq!(g.hz, 60);
        assert!(!t, "非数字率 → 回落 60 非真值");
        assert_eq!(parse_display_with_truth(b"abc"), None, "几何非法 → None");
        // 薄壳与带真值形几何同律。
        assert_eq!(parse_display(b"1080x1920@120").unwrap(), parse_display_with_truth(b"1080x1920@120").unwrap().0);
    }

    #[test]
    fn display_parses_like_the_kernel() {
        // 生产键：1080 → 对齐 1088；率取 @ 后。
        let g = parse_display(b"1080x1920@60").unwrap();
        assert_eq!((g.width, g.height, g.stride, g.hz), (1088, 1920, 4352, 60));
        assert_eq!(g.bytes(), 4352 * 1920);
        assert_eq!(g.pages(), 2040); // 与内核今天从 buddy 取的 2040 页同数
        // 率缺席 → 60；尾 NUL/换行/空白剥掉；已对齐宽不动。
        assert_eq!(parse_display(b"480x1000").unwrap().hz, 60);
        assert_eq!(parse_display(b"800x600@90\n").unwrap(), Geometry::new(800, 600, 90).unwrap());
        assert_eq!(parse_display(b"\x00800x600\x00").unwrap().width, 800);
        // 非法率回退 60（内核同式）；非法几何 None。
        assert_eq!(parse_display(b"640x480@0").unwrap().hz, 60);
        assert_eq!(parse_display(b"640x480@abc").unwrap().hz, 60);
        assert!(parse_display(b"640x480@1001").unwrap().hz == 60);
        assert!(parse_display(b"").is_none());
        assert!(parse_display(b"ax480").is_none());
        assert!(parse_display(b"640x").is_none());
        assert!(parse_display(b"640").is_none());
        assert!(parse_display(b"0x480").is_none(), "零宽拒");
        assert!(parse_display(b"640x0").is_none(), "零高拒");
        assert!(parse_display(b"8x8").is_none(), "小于 16 拒");
        assert!(parse_display(b"99999999999x480").is_none(), "溢出拒");
        assert!(parse_display(b"40000x40000").is_none(), "超版式上限拒");
        assert!(parse_display(b"-640x480").is_none(), "符号拒");
    }

    #[test]
    fn caller_capacity_limits_loader_log() {
        let mut empty = LoaderLog::new(&mut []);
        assert!(!empty.append_line(b""));
        assert_eq!(empty.dropped, 1);

        let mut bytes = [0; 4];
        let mut log = LoaderLog::new(&mut bytes);
        assert!(log.append_line(b"abc"));
        assert_eq!(log.room(), 0);
        assert!(!log.append_line(b"x"));
        assert_eq!(log.content(), b"abc\n");
        assert_eq!(log.dropped, 1);
    }

    #[test]
    fn note_payload_checks_file_bounds() {
        assert_eq!(note_payload(b"abcd", 2, 2), Some(&b"cd"[..]));
        assert_eq!(note_payload(b"abcd", 2, 3), None);
    }

    #[test]
    fn align_width_matches_kernel_rule() {
        assert_eq!(align_width(u32::MAX), u32::MAX & !31);
        assert_eq!(align_width(1080), 1088);
        assert_eq!(align_width(1088), 1088);
        assert_eq!(align_width(480), 480);
        assert_eq!(align_width(1), 32);
        assert_eq!(align_width(31), 32);
        assert_eq!(align_width(32), 32);
        assert_eq!(align_width(33), 64);
        // 32753 对齐后 32768 恰等于版式上限（Layout::for_screen 拒 > 1<<15）；32785 对齐后 32800 超上限拒。
        assert_eq!(Geometry::new(32753, 100, 60).unwrap().width, 32768);
        assert_eq!(Geometry::new(32785, 100, 60), None);
        assert!(Geometry::new(32752, 100, 60).is_some());
    }

    #[test]
    fn geometry_pages_round_up() {
        let g = Geometry::new(800, 600, 60).unwrap();
        assert_eq!(g.bytes(), 1_920_000);
        assert_eq!(g.pages(), 469); // 1_920_000 / 4096 = 468.75 → 469
        assert_eq!(Geometry::new(1088, 1920, 60).unwrap().pages(), 2040);
    }

    #[test]
    fn bootmode_values() {
        assert_eq!(parse_bootmode(b"verbose"), BOOT_FACE_VERBOSE);
        assert_eq!(parse_bootmode(b"VERBOSE\n"), BOOT_FACE_VERBOSE, "大小写与尾空白容错");
        assert_eq!(parse_bootmode(b"headless"), BOOT_FACE_HEADLESS);
        assert_eq!(parse_bootmode(b"splash"), BOOT_FACE_SPLASH);
        assert_eq!(parse_bootmode(b""), BOOT_FACE_SPLASH);
        assert_eq!(parse_bootmode(b"verbose2"), BOOT_FACE_SPLASH, "只认整词");
        assert_eq!(parse_bootmode(b"\x00"), BOOT_FACE_SPLASH);
    }

    #[test]
    fn boot_jsn_canonical_and_tolerant() {
        assert_eq!(parse_boot_jsn(br#"{"boot":"verbose"}"#), BOOT_FACE_VERBOSE);
        assert_eq!(parse_boot_jsn(br#"{"boot":"splash"}"#), BOOT_FACE_SPLASH);
        assert_eq!(parse_boot_jsn(br#"{"boot":"headless"}"#), BOOT_FACE_HEADLESS);
        // 容错：多空白、大小写、单引号、别键在前。
        assert_eq!(parse_boot_jsn(b"{ \"theme\" : 0, \"boot\" : \"Verbose\" }"), BOOT_FACE_VERBOSE);
        assert_eq!(parse_boot_jsn(b"{'boot':'verbose'}"), BOOT_FACE_VERBOSE);
        assert_eq!(parse_boot_jsn(b"{\"boot\":\n \"verbose\"}\n"), BOOT_FACE_VERBOSE);
        assert_eq!(parse_boot_jsn(b"{\"boot\":\"verbose\",\"x\":1}"), BOOT_FACE_VERBOSE);
        // 嵌套或前缀键不算（"bootx" 不是 "boot"）。
        assert_eq!(parse_boot_jsn(br#"{"bootx":"verbose"}"#), BOOT_FACE_SPLASH);
        assert_eq!(parse_boot_jsn(br#"{"reboot":"verbose"}"#), BOOT_FACE_SPLASH);
        // 坏件：空、无键、值没闭合、键后不是引号串 → 没有键（逐卷读换下一卷）。
        assert_eq!(parse_boot_jsn(b""), BOOT_FACE_SPLASH);
        assert_eq!(boot_jsn_key(b""), None);
        assert_eq!(boot_jsn_key(br#"{"anim":1}"#), None);
        assert_eq!(boot_jsn_key(br#"{"boot":"verbose"#), None);
        assert_eq!(boot_jsn_key(br#"{"boot":true}"#), None);
        assert_eq!(boot_jsn_key(br#"{"boot":"splash"}"#), Some(BOOT_FACE_SPLASH), "有键值为 splash 是有键");
        // 坏值 → splash（其余一律 splash）。
        assert_eq!(parse_boot_jsn(br#"{"boot":"quiet"}"#), BOOT_FACE_SPLASH);
        // 截断到 2 KiB 内的半行也不 panic。
        let big = [b'x'; 2048];
        assert_eq!(parse_boot_jsn(&big), BOOT_FACE_SPLASH);
    }

    #[test]
    fn probe_dram_top_low_high_and_non_ram() {
        const B: u64 = 0x4000_0000;
        const W: u64 = 0x8000_0000;
        const FB: u64 = 0x4800_0000;
        // 64MiB 机（高址 MMIO 不得抬高顶）
        let d64 = [(4, B, 0x400), (7, B + 0x40_0000, 0x3C00), (11, 0x7F00_0000, 0x100)];
        assert_eq!(probe_dram_top_from_map(d64, B, W, FB), 0x4400_0000);
        // 512MiB 机与 2GiB 机（超过 1GiB 窗夹到 window_max）
        assert_eq!(probe_dram_top_from_map([(7, B, 0x2_0000)], B, W, FB), 0x6000_0000);
        assert_eq!(probe_dram_top_from_map([(7, B, 0x8_0000)], B, W, FB), W);
        // 空图 / 仅非 RAM / 溢出：退 fallback
        assert_eq!(probe_dram_top_from_map([], B, W, FB), FB);
        assert_eq!(probe_dram_top_from_map([(11, B, 0x1000)], B, W, FB), FB);
        assert_eq!(probe_dram_top_from_map([(7, B, u64::MAX)], B, W, FB), FB);
    }

    // —— ELF 注记：用 berry-loader 测试同款的合成 ELF 头。

    fn elf_with_notes(notes: &[u8]) -> Vec<u8> {
        // 布局：ELF 头 64 + 一个 Phdr 56 + 注记段（紧随）。
        let phoff = 64usize;
        let note_off = phoff + PHDR_SZ;
        let mut v = vec![0u8; note_off + notes.len()];
        v[..4].copy_from_slice(b"\x7fELF");
        v[4] = 2; // ELFCLASS64
        v[5] = 1; // little endian
        v[6] = 1; // EV_CURRENT
        v[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
        v[18..20].copy_from_slice(&183u16.to_le_bytes()); // EM_AARCH64
        v[20..24].copy_from_slice(&1u32.to_le_bytes());
        v[24..32].copy_from_slice(&0x4000_0300u64.to_le_bytes());
        v[32..40].copy_from_slice(&(phoff as u64).to_le_bytes());
        v[52..54].copy_from_slice(&64u16.to_le_bytes());
        v[54..56].copy_from_slice(&(PHDR_SZ as u16).to_le_bytes());
        v[56..58].copy_from_slice(&1u16.to_le_bytes()); // phnum
        let p = &mut v[phoff..phoff + PHDR_SZ];
        p[0..4].copy_from_slice(&4u32.to_le_bytes()); // PT_NOTE
        p[8..16].copy_from_slice(&(note_off as u64).to_le_bytes());
        p[32..40].copy_from_slice(&(notes.len() as u64).to_le_bytes());
        v[note_off..].copy_from_slice(notes);
        v
    }

    /// 内核 `kernel/src/handoff.rs::HANDOFF_NOTE` 的字节形：namesz=5、descsz=4、
    /// type=4、`BERRY\0`（补到 8）、desc = 版本。
    fn berry_note(version: u32) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&5u32.to_le_bytes());
        v.extend_from_slice(&4u32.to_le_bytes());
        v.extend_from_slice(&4u32.to_le_bytes());
        v.extend_from_slice(b"BERRY\0\0\0");
        v.extend_from_slice(&version.to_le_bytes());
        v
    }

    #[test]
    fn elf_note_reads_kernel_handoff_version() {
        let elf = elf_with_notes(&berry_note(4));
        assert_eq!(elf_note_u32(&elf, b"BERRY", 4), Some(4));
        let elf3 = elf_with_notes(&berry_note(3));
        assert_eq!(elf_note_u32(&elf3, b"BERRY", 4), Some(3), "读到 3：调用方按老内核处理");
    }

    #[test]
    fn elf_note_skips_other_notes_and_segments() {
        // 别的注（GNU build-id：名 GNU、type 3）在前、BERRY 在后。
        let mut notes = Vec::new();
        notes.extend_from_slice(&4u32.to_le_bytes());
        notes.extend_from_slice(&8u32.to_le_bytes());
        notes.extend_from_slice(&3u32.to_le_bytes());
        notes.extend_from_slice(b"GNU\0");
        notes.extend_from_slice(&[0xab; 8]);
        notes.extend(berry_note(4));
        let elf = elf_with_notes(&notes);
        assert_eq!(elf_note_u32(&elf, b"BERRY", 4), Some(4));
        assert_eq!(elf_note_u32(&elf, b"GNU", 3), Some(0xabab_abab));
        // 名对类型不对 / 类型对名不对 都 None。
        assert_eq!(elf_note_u32(&elf, b"BERRY", 3), None);
        assert_eq!(elf_note_u32(&elf, b"BERR", 4), None);
        // desc 不止 4 字节也读首 u32。
        let mut long = berry_note(4);
        long[4..8].copy_from_slice(&8u32.to_le_bytes());
        long.extend_from_slice(&[0xaa; 4]);
        assert_eq!(elf_note_u32(&elf_with_notes(&long), b"BERRY", 4), Some(4));
    }

    /// 无 PT_NOTE 程序头、注记只在节表里的 ELF（内核链接脚本若只保节不保
    /// 段头的形态）：布局 = ELF 头 64 + 一个 PT_LOAD Phdr 56 + 注记 + 节表。
    fn elf_with_note_section_only(notes: &[u8]) -> Vec<u8> {
        let phoff = 64usize;
        let note_off = phoff + PHDR_SZ;
        let shoff = note_off + notes.len();
        let mut v = vec![0u8; shoff + 64];
        v[..4].copy_from_slice(b"\x7fELF");
        v[4] = 2;
        v[5] = 1;
        v[6] = 1;
        v[16..18].copy_from_slice(&2u16.to_le_bytes());
        v[18..20].copy_from_slice(&183u16.to_le_bytes());
        v[32..40].copy_from_slice(&(phoff as u64).to_le_bytes());
        v[40..48].copy_from_slice(&(shoff as u64).to_le_bytes());
        v[52..54].copy_from_slice(&64u16.to_le_bytes());
        v[54..56].copy_from_slice(&(PHDR_SZ as u16).to_le_bytes());
        v[56..58].copy_from_slice(&1u16.to_le_bytes());
        v[58..60].copy_from_slice(&64u16.to_le_bytes());
        v[60..62].copy_from_slice(&1u16.to_le_bytes());
        // 唯一程序头是 PT_LOAD（不是 PT_NOTE）。
        v[phoff..phoff + 4].copy_from_slice(&1u32.to_le_bytes());
        v[note_off..note_off + notes.len()].copy_from_slice(notes);
        let s = shoff;
        v[s + 4..s + 8].copy_from_slice(&SHT_NOTE.to_le_bytes());
        v[s + 24..s + 32].copy_from_slice(&(note_off as u64).to_le_bytes());
        v[s + 32..s + 40].copy_from_slice(&(notes.len() as u64).to_le_bytes());
        v
    }

    #[test]
    fn elf_note_falls_back_to_section_headers() {
        let elf = elf_with_note_section_only(&berry_note(4));
        assert_eq!(elf_note_u32(&elf, b"BERRY", 4), Some(4), "只有 SHT_NOTE 节也能读到");
        let elf = elf_with_note_section_only(&berry_note(3));
        assert_eq!(elf_note_u32(&elf, b"BERRY", 4), Some(3));
        // 节类型不是 NOTE / 节偏移越界 / 节表越界 → None。
        let mut bad = elf.clone();
        let shoff = bad[40..48].iter().enumerate().fold(0u64, |a, (i, b)| a | ((*b as u64) << (8 * i))) as usize;
        bad[shoff + 4..shoff + 8].copy_from_slice(&1u32.to_le_bytes()); // PROGBITS
        assert_eq!(elf_note_u32(&bad, b"BERRY", 4), None);
        let mut bad = elf.clone();
        bad[shoff + 24..shoff + 32].copy_from_slice(&0xFFFF_FFFFu64.to_le_bytes());
        assert_eq!(elf_note_u32(&bad, b"BERRY", 4), None);
        let mut bad = elf.clone();
        bad[60..62].copy_from_slice(&0xFFFFu16.to_le_bytes());
        assert_eq!(elf_note_u32(&bad, b"BERRY", 4), None);
        let mut bad = elf.clone();
        bad[58..60].copy_from_slice(&32u16.to_le_bytes());
        assert_eq!(elf_note_u32(&bad, b"BERRY", 4), None);
    }

    /// 对拍真内核 ELF（环境变量 `BERRY_KERNEL_ELF` 指路；没设就跳过）：内核车道
    /// 2026-11-30 修过 `tools/linker-aarch64.ld` 后 `.note.berry.handoff` 单独成节、
    /// lld 生成 PT_NOTE——这里验证装载器读法在真 ELF 上读到内核认的版本。
    #[test]
    fn elf_note_on_the_real_kernel_elf() {
        let Ok(path) = std::env::var("BERRY_KERNEL_ELF") else { return };
        let elf = std::fs::read(&path).expect("读内核 ELF");
        let v = elf_note_u32(&elf, b"BERRY", 4).unwrap_or_else(|| panic!("{path} 里没有 BERRY/4 注记"));
        assert!(v >= 4, "内核认的版本 {v}");
        // 同一份 ELF 里再确认：名字或类型任一不符都读不到。
        assert_eq!(elf_note_u32(&elf, b"BERRY", 3), None);
        assert_eq!(elf_note_u32(&elf, b"GNU", 3).is_some(), elf.windows(4).any(|w| w == b"GNU\0"));
    }

    #[test]
    fn elf_note_rejects_malformed() {
        assert_eq!(elf_note_u32(&[], b"BERRY", 4), None);
        assert_eq!(elf_note_u32(b"\x7fELF", b"BERRY", 4), None);
        let mut elf = elf_with_notes(&berry_note(4));
        elf[4] = 1; // ELFCLASS32
        assert_eq!(elf_note_u32(&elf, b"BERRY", 4), None);
        let elf = elf_with_notes(&berry_note(4));
        // 程序头越界。
        let mut bad = elf.clone();
        bad[56..58].copy_from_slice(&0xFFFFu16.to_le_bytes());
        assert_eq!(elf_note_u32(&bad, b"BERRY", 4), None);
        // 段 filesz 越出整档 → 跳过该段。
        let mut bad = elf.clone();
        let phoff = 64usize;
        bad[phoff + 32..phoff + 40].copy_from_slice(&0xFFFF_FFFFu64.to_le_bytes());
        assert_eq!(elf_note_u32(&bad, b"BERRY", 4), None);
        // 段长 0 → 无注。
        let mut bad = elf.clone();
        bad[phoff + 32..phoff + 40].copy_from_slice(&0u64.to_le_bytes());
        assert_eq!(elf_note_u32(&bad, b"BERRY", 4), None);
        // 非 PT_NOTE 段（PT_LOAD）不读。
        let mut bad = elf.clone();
        bad[phoff..phoff + 4].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(elf_note_u32(&bad, b"BERRY", 4), None);
        // namesz 畸形大数（0xFFFFFFFF）：按帽截、不 panic、不命中。
        let mut n = berry_note(4);
        n[0..4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        assert_eq!(elf_note_u32(&elf_with_notes(&n), b"BERRY", 4), None);
        // 全空注记流不死循环。
        let zeros = [0u8; 64];
        assert_eq!(elf_note_u32(&elf_with_notes(&zeros), b"BERRY", 4), None);
        // phentsize 小于 56 → None。
        let mut bad = elf.clone();
        bad[54..56].copy_from_slice(&32u16.to_le_bytes());
        assert_eq!(elf_note_u32(&bad, b"BERRY", 4), None);
    }

    #[test]
    fn ticks_to_ms_faces() {
        assert_eq!(ticks_to_ms(0, 0), 0, "频率零恒零");
        assert_eq!(ticks_to_ms(1_000_000, 0), 0);
        // 62.5 MHz（QEMU virt 默认 CNTFRQ）：1 s、1 ms、0.5 ms。
        assert_eq!(ticks_to_ms(62_500_000, 62_500_000), 1000);
        assert_eq!(ticks_to_ms(62_500, 62_500_000), 1);
        assert_eq!(ticks_to_ms(31_250, 62_500_000), 0, "半毫秒向下取整");
        assert_eq!(ticks_to_ms(93_750, 62_500_000), 1);
        // 24 MHz（真机常见）：整段与余数段拼合。
        assert_eq!(ticks_to_ms(24_000_000 + 12_000, 24_000_000), 1000);
        assert_eq!(ticks_to_ms(36_000, 24_000_000), 1);
        // 1 Hz：余数乘 1000 不溢出；delta 巨大饱和 u32::MAX。
        assert_eq!(ticks_to_ms(5, 1), 5000);
        assert_eq!(ticks_to_ms(u64::MAX, 1), u32::MAX);
        assert_eq!(ticks_to_ms(u64::MAX, 62_500_000), u32::MAX, "u64::MAX / 62.5M ≈ 2.9e11 ms 超 u32");
        assert_eq!(ticks_to_ms(4_294_967 * 62_500_000, 62_500_000), 4_294_967_000u64.min(u32::MAX as u64) as u32);
        assert_eq!(ticks_to_ms(u64::MAX, u64::MAX), 1000);
    }

    #[test]
    fn loader_marks_record_endpoints() {
        let c = LoaderClock { freq: 1000, t0: 10 };
        let mut m = LoaderMarks::new();
        m.mark(MS_DISPLAY, &c, 15);
        m.mark(MS_FRAME0, &c, 20);
        m.mark(MS_KERNEL, &c, 30);
        m.mark(MS_INITRD, &c, 45);
        m.mark(MS_LOAD, &c, 47);
        m.mark(99, &c, 1000);
        assert_eq!(m.ms, [5, 10, 20, 35, 37, 0], "[5] 保留零、越界下标忽略");
        assert_eq!(m.span(MS_FRAME0, MS_KERNEL), 10);
        assert_eq!(m.span(4, 7), 0);
    }

    #[test]
    fn loader_clock_since_entry() {
        let blind = LoaderClock::blind();
        assert_eq!(blind.ms_since_entry(123), 0, "读不到频率全零");
        let c = LoaderClock { freq: 62_500_000, t0: 1_000_000 };
        assert_eq!(c.ms_since_entry(1_062_500), 1);
        assert_eq!(c.ms_since_entry(999_999), 0, "计数倒退按零");
    }

    #[test]
    fn loader_log_append_cap_and_lf() {
        let mut page = [0xAAu8; 4096];
        {
            let mut log = LoaderLog::new(&mut page);
            assert!(log.append_line(b"BerryBoot EFI skeleton (V-0a)"));
            assert!(log.append_line(b"fw: EDK II rev=0x10000"));
            assert_eq!(log.len, b"BerryBoot EFI skeleton (V-0a)".len() + 1 + b"fw: EDK II rev=0x10000".len() + 1);
            assert_eq!(log.content(), b"BerryBoot EFI skeleton (V-0a)\nfw: EDK II rev=0x10000\n");
            // CRLF 与 CR 剥掉：ConOut 行尾进日志只留 LF。
            assert!(log.append_line(b"gop: 800x600 fmt=1\r\n"));
            assert!(log.content().ends_with(b"fmt=1\n"));
            // ANSI CSI 剥掉（防御）。
            assert!(log.append_line(b"\x1b[2J\x1b[01;01Htext\x1b[0m"));
            assert!(log.content().ends_with(b"\ntext\n"));
            // 帽：填到只剩 0 字节，再追加放不下的行 → 丢弃计一行、不写半行。
            let room = log.room();
            let filler = vec![b'a'; room - 1];
            assert!(log.append_line(&filler));
            assert_eq!(log.len, LOADER_LOG_CAP);
            assert!(!log.append_line(b"x"));
            assert_eq!(log.dropped, 1);
            assert!(!log.append_line(b""));
            assert_eq!(log.dropped, 2, "帽满后空行也放不下（要补 LF）");
            assert_eq!(log.len, LOADER_LOG_CAP, "长度钉在帽上");
            // 帽外字节不动。
            assert!(page[LOADER_LOG_CAP..].iter().all(|&b| b == 0xAA));
        }
    }

    #[test]
    fn loader_log_drops_whole_line_not_half() {
        let mut page = [0u8; 4096];
        let mut log = LoaderLog::new(&mut page);
        // 比帽还长的行整行丢弃、一个字节都不写。
        let big = vec![b'z'; LOADER_LOG_CAP + 10];
        assert!(!log.append_line(&big));
        assert_eq!(log.len, 0);
        assert_eq!(log.dropped, 1);
        // 恰好放得下（含 LF）的行收下，帽满后的行整行丢弃、不写半行。
        let mid = vec![b'y'; 2000];
        assert!(log.append_line(&mid));
        assert_eq!(log.len, 2001);
        let rest = vec![b'f'; LOADER_LOG_CAP - 2001 - 1];
        assert!(log.append_line(&rest));
        assert_eq!(log.len, LOADER_LOG_CAP);
        let snapshot = log.content().to_vec();
        assert!(!log.append_line(&[b'x'; 200]));
        assert!(!log.append_line(b""));
        assert_eq!(log.content(), &snapshot[..]);
        assert_eq!(log.dropped, 3);
        // 剩余空间恰 0：空行（要补 LF）也放不下；剩余空间 1：空行放得下。
        let mut page = [0u8; 4096];
        let mut log = LoaderLog::new(&mut page);
        assert!(log.append_line(&vec![b'k'; LOADER_LOG_CAP - 1]));
        assert!(!log.append_line(b""));
        let mut page = [0u8; 4096];
        let mut log = LoaderLog::new(&mut page);
        assert!(log.append_line(&vec![b'k'; LOADER_LOG_CAP - 2]));
        assert!(log.append_line(b""));
        assert_eq!(log.len, LOADER_LOG_CAP);
        assert_eq!(log.content()[LOADER_LOG_CAP - 1], b'\n');
    }
}
