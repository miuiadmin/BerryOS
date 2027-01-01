//! fontgift —— 图形进程的系统资产窗口：常量、规划与拼装（纯函数面）。
//!
//! 规则 17 的「系统字体单源」：应用不得自带字体表，字库由系统供给。字库文件登记在
//! `tools/rootfs-manifest.toml`：系统盘里有四份，这一条口子只映射主字库
//! `font/BerrySansSC-Regular.otf`，三份回落字库等字体回落链接线。系统符号包
//! （`symbols/BerrySymbols-Regular.bin`，`tools/gensymbols.py` 的产物——全系统一份的界面符号；
//! 源与产物在 `user/berry-ui/symbols/`）同理。svcmgr 第一次拉起图形进程时把它们装进一枚 VMO，
//! 之后常驻：字库在前，符号包接在字库页取整之后；每次拉起启动器与应用时经进程规格的
//! `mmio_vmo`/`mmio_va` 口子、按**只读档**在进程启动之前映射进子进程的固定地址 [`FONT_VA`]
//! ——子进程只拿映射、不拿句柄，随行句柄的四个槽一个不占；两段各自的地址与长度经环境变量
//! 告知子进程（[`Gift::env_lines`]）。物理页全系统一份：哪个进程都改不了（叶是只读的，
//! `vmar_protect` 只降不升），每个图形进程不再各占一份字库拷贝，应用二进制里也不带符号表。
//!
//! 造 VMO 与持有句柄的面在 `main.rs` 的 `font_vmo`（平像只在那边编得出）；这里是不碰系统
//! 调用的常量与拼装，host 上可测。

/// 系统资产 VMO 在子进程里的映射地址：高带定值，远离映像与栈，也在帧缓冲
/// （0x5100_0000）之外。窗口里别的件要占固定地址时须避开本窗口（预留给系统字体与符号共享只读映射）。
pub const FONT_VA: u64 = 0x5300_0000;
/// 系统盘里的字库条目名。
pub const FONT_ENTRY: &[u8] = b"font/BerrySansSC-Regular.otf";
/// 告知子进程字库范围的两个环境变量（值是十进制）。
pub const ENV_VA: &[u8] = b"BERRY_FONT_VA";
pub const ENV_LEN: &[u8] = b"BERRY_FONT_LEN";
/// 生产形旗（开机双模式 §9、任务书 V6）：拉起方是生产形时**才**导出这一项
/// （值恒 `1`）——启动器据它把翻页自测 `PAGE ok` 的门补上「`noktest` 缺席」
/// 这一臂（launcher 读 `std::env::var_os`）。缺席 = ktest 形，启动器行为零漂；
/// 老 svcmgr 配新启动器亦然（项缺席即旧门）。
pub const ENV_PROD_FORM: &[u8] = b"BERRY_PROD_FORM";
/// 系统字库文件的大小帽：桌面字库 1.6 MB；超帽说明条目不是字库，不映射。
pub const FONT_MAX: u64 = 4 << 20;
/// 系统盘里的系统符号包条目名。
pub const SYMBOLS_ENTRY: &[u8] = b"symbols/BerrySymbols-Regular.bin";
/// 告知子进程符号包范围的两个环境变量（值是十进制）。
pub const ENV_SYMBOLS_VA: &[u8] = b"BERRY_SYMBOLS_VA";
pub const ENV_SYMBOLS_LEN: &[u8] = b"BERRY_SYMBOLS_LEN";
/// 符号包的大小帽：现役约 53 千字节；超帽说明条目不是符号包，不装。
pub const SYMBOLS_MAX: u64 = 64 << 10;
/// 系统盘里的等宽矢量字库条目名（`tools/genmonofont.py` 产物）。
pub const MONO_ENTRY: &[u8] = b"font/NotoSansMono-Regular.ttf";
/// 等宽字库的大小帽：现役约 51 千字节；超帽不装。
pub const MONO_MAX: u64 = 512 << 10;
/// 系统资产目录页在子进程里的映射地址（十进制）：指向共享只读 VMO 里的 `BRYAST01` 目录页，
/// 一次公布主字库、等宽字库、符号包及后续扩展资产（避免每添一份资产就增两行环境变量撑破 256B 帽）。
pub const ENV_ASSETS_VA: &[u8] = b"BERRY_ASSETS_VA";
/// 资产目录头魔数与版本（8B 魔数 + u32 版本 + u32 条目数 + N × 24B 条目）。
pub const ASSETS_MAGIC: &[u8; 8] = b"BRYAST01";
pub const ASSETS_VERSION: u32 = 1;
pub const ASSET_FONT_SANS: u32 = 1;
pub const ASSET_FONT_MONO: u32 = 2;
pub const ASSET_FONT_SERIF: u32 = 3;
pub const ASSET_FONT_FALLBACK: u32 = 4;
pub const ASSET_SYMBOLS: u32 = 5;
/// 资产目录编码缓冲上限（16B 头 + 最多 8 × 24B 条目 = 208B ≤ 256B）。
pub const ASSETS_DIR_BUF: usize = 256;

const PAGE: u64 = 4096;
/// 一行 `KEY=VALUE` 的静态拼装缓冲。
const LINE: usize = 40;
/// 环境变量的行数帽：字库两行、符号包两行、资产目录地址一行、生产形旗一行。
const LINES: usize = 6;

static mut ENV_LINES: [[u8; LINE]; LINES] = [[0; LINE]; LINES];
static mut ENV_SLICES: [&'static [u8]; LINES] = [&[]; LINES];

/// 映射范围的页取整长度。文件长度不合法（零、超帽）或取整溢出都返 `None`。
pub fn map_len(len: u64) -> Option<u64> {
    if len == 0 || len > FONT_MAX {
        return None;
    }
    Some(len.checked_add(PAGE - 1)? & !(PAGE - 1))
}

/// 一枚系统资产 VMO 装了什么：主字库在前，符号包、等宽字库与可选的资产目录页依次页对齐接续。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gift {
    /// 主字库文件的长度（在 VMO 的偏移 0 起）。
    pub font_len: u64,
    /// 系统符号包在 VMO 里的偏移（页对齐）与文件长度；`None` = 这枚 VMO 里没有它。
    pub symbols: Option<(u64, u64)>,
    /// 系统等宽字库在 VMO 里的偏移（页对齐）与文件长度；`None` = 这枚 VMO 里没有它。
    pub mono: Option<(u64, u64)>,
    /// `BRYAST01` 资产目录页在 VMO 里的偏移（页对齐、占 1 页）；`None` = 仅旧变量兼容形。
    pub dir_off: Option<u64>,
}

impl Gift {
    /// VMO 的页取整总长（也就是映进子进程的窗口幅）。
    pub fn vmo_len(&self) -> u64 {
        if let Some(off) = self.dir_off {
            return off + PAGE;
        }
        let font_pages = map_len(self.font_len).unwrap_or(PAGE);
        let mut end = font_pages;
        if let Some((off, len)) = self.symbols {
            end = off + ((len + PAGE - 1) & !(PAGE - 1));
        }
        if let Some((off, len)) = self.mono {
            end = off + ((len + PAGE - 1) & !(PAGE - 1));
        }
        end
    }

    /// 符号包在子进程里的映射地址（页对齐：接在字库那一段的后面）。
    pub fn symbols_va(&self) -> Option<u64> {
        self.symbols.map(|(off, _)| FONT_VA + off)
    }

    /// 等宽字库在子进程里的映射地址（页对齐）。
    pub fn mono_va(&self) -> Option<u64> {
        self.mono.map(|(off, _)| FONT_VA + off)
    }

    /// 资产目录页在子进程里的映射地址（页对齐）。
    pub fn assets_va(&self) -> Option<u64> {
        self.dir_off.map(|off| FONT_VA + off)
    }

    /// 编码 `BRYAST01` 资产目录二进制（16B 头 + 每项 24B），返回写入字节数。
    pub fn encode_dir(&self, dst: &mut [u8; ASSETS_DIR_BUF]) -> usize {
        dst.fill(0);
        let mut count = 0u32;
        let mut pos = 16usize;
        let mut push = |kind: u32, va: u64, len: u64| {
            if pos + 24 > dst.len() {
                return;
            }
            dst[pos..pos + 4].copy_from_slice(&kind.to_le_bytes());
            dst[pos + 4..pos + 8].copy_from_slice(&0u32.to_le_bytes());
            dst[pos + 8..pos + 16].copy_from_slice(&va.to_le_bytes());
            dst[pos + 16..pos + 24].copy_from_slice(&len.to_le_bytes());
            pos += 24;
            count += 1;
        };
        push(ASSET_FONT_SANS, FONT_VA, self.font_len);
        if let Some((off, len)) = self.mono {
            push(ASSET_FONT_MONO, FONT_VA + off, len);
        }
        if let Some((off, len)) = self.symbols {
            push(ASSET_SYMBOLS, FONT_VA + off, len);
        }
        dst[0..8].copy_from_slice(ASSETS_MAGIC);
        dst[8..12].copy_from_slice(&ASSETS_VERSION.to_le_bytes());
        dst[12..16].copy_from_slice(&count.to_le_bytes());
        pos
    }

    /// 随进程规格发给子进程的环境变量（现役调用方——不带生产形旗）：恒
    /// [`Self::env_lines_with`]`(false)`。
    pub fn env_lines(&self) -> &'static [&'static [u8]] {
        self.env_lines_with(false)
    }

    /// 随进程规格发给子进程的环境变量：`KEY=VALUE` 若干行——字库的地址与长度，符号包在
    /// 位再加它的地址与长度，`prod_form` 为真再加一行生产形旗 [`ENV_PROD_FORM`]`=1`
    /// （启动器与 bsh 消费；缺席 = ktest 形，它们的行为零漂）。行序固定，没用到的行是
    /// 空片（发送侧 `env_blob` 跳过空项；libc 的环境块 256 字节、16 项帽内——五行合计
    /// 不到 130 字节）。静态拼装：svcmgr 单线程，spawn 读完才返回，下一次调用再覆写。
    pub fn env_lines_with(&self, prod_form: bool) -> &'static [&'static [u8]] {
        // SAFETY: 只在 svcmgr 主线程调用；两块缓冲只在这里读写。
        unsafe {
            let lines = core::ptr::addr_of_mut!(ENV_LINES);
            let mut n = 0;
            let mut push = |key: &[u8], value: u64| {
                let wrote = write_line(&mut (*lines)[n], key, value);
                n += usize::from(wrote != 0);
            };
            push(ENV_VA, FONT_VA);
            push(ENV_LEN, self.font_len);
            if let Some(len) = self.symbols.map(|(_, len)| len) {
                push(ENV_SYMBOLS_VA, self.symbols_va().unwrap_or(0));
                push(ENV_SYMBOLS_LEN, len);
            }
            if let Some(ava) = self.assets_va() {
                push(ENV_ASSETS_VA, ava);
            }
            if prod_form {
                push(ENV_PROD_FORM, 1);
            }
            fill_slices(n)
        }
    }
}

/// 行数固定的一片切片表：前 `n` 项指向各行（到首个零字节为止），其余是空片。
/// SAFETY 的前提由调用方给（只在 svcmgr 主线程）。
unsafe fn fill_slices(n: usize) -> &'static [&'static [u8]] {
    let lines = core::ptr::addr_of!(ENV_LINES);
    let slices = core::ptr::addr_of_mut!(ENV_SLICES);
    for (i, s) in (*slices).iter_mut().enumerate() {
        let line = &(*lines)[i];
        *s = if i < n {
            let len = line.iter().position(|&b| b == 0).unwrap_or(line.len());
            core::slice::from_raw_parts(line.as_ptr(), len)
        } else {
            &[]
        };
    }
    &*slices
}

/// 只有生产形旗一行（字库缺席形用——[`Gift::env_lines_with`] 在字库不在位时没处挂旗，
/// 启动器装配臂改调本函数；bsh 不带字库，也走这里）。
pub fn prod_form_lines() -> &'static [&'static [u8]] {
    // SAFETY: 只在 svcmgr 主线程调用；缓冲与切片表只在这里读写。
    unsafe {
        let n = write_line(&mut (*core::ptr::addr_of_mut!(ENV_LINES))[0], ENV_PROD_FORM, 1);
        // 只有第一行：行数（不是字节数）交给切片表，其余行清成空片。
        fill_slices(usize::from(n != 0))
    }
}

/// 规划一枚系统资产 VMO。字库长度必须合法（否则 `None`——字库不是生存面，造不出就不映
/// 射）；符号包长度不合法（零、超帽）就当系统盘里没有它，字库照给。
/// 旧二参形态保留（无等宽、无目录页，兼容既有调用与单测）。
pub fn plan(font_len: u64, symbols_len: Option<u64>) -> Option<Gift> {
    let font_pages = map_len(font_len)?;
    let symbols = match symbols_len {
        Some(len) if len != 0 && len <= SYMBOLS_MAX => Some((font_pages, len)),
        _ => None,
    };
    Some(Gift { font_len, symbols, mono: None, dir_off: None })
}

/// 规划完整系统资产 VMO：主字库 + 可选符号包 + 可选等宽字库 + 末页 `BRYAST01` 资产目录。
/// 主字库长度必须合法；其余条目缺席或超帽则单项跳过、其余资产照给。
pub fn plan_all(font_len: u64, symbols_len: Option<u64>, mono_len: Option<u64>) -> Option<Gift> {
    let mut cursor = map_len(font_len)?;
    let symbols = match symbols_len {
        Some(len) if len != 0 && len <= SYMBOLS_MAX => {
            let off = cursor;
            cursor = cursor.checked_add((len + PAGE - 1) & !(PAGE - 1))?;
            Some((off, len))
        }
        _ => None,
    };
    let mono = match mono_len {
        Some(len) if len != 0 && len <= MONO_MAX => {
            let off = cursor;
            cursor = cursor.checked_add((len + PAGE - 1) & !(PAGE - 1))?;
            Some((off, len))
        }
        _ => None,
    };
    Some(Gift { font_len, symbols, mono, dir_off: Some(cursor) })
}

/// 一行拼成 `KEY=VALUE`，返长度；缓冲其余部分清零。缓冲不够返零（调用方丢掉这一行）。
fn write_line(dst: &mut [u8], key: &[u8], value: u64) -> usize {
    let mut digits = [0u8; 20];
    let mut n = 0;
    let mut v = value;
    loop {
        digits[n] = b'0' + (v % 10) as u8;
        n += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    let need = key.len() + 1 + n;
    if dst.len() < need {
        return 0;
    }
    dst[..key.len()].copy_from_slice(key);
    dst[key.len()] = b'=';
    for i in 0..n {
        dst[key.len() + 1 + i] = digits[n - 1 - i];
    }
    dst[need..].fill(0);
    need
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 样例长度取在册主字库的字节数（2026-11-29 按 #108 重生成之后）；页取整是 1_671_168。
    const FONT: u64 = 1_668_756;
    const SYMBOLS: u64 = 53_256;

    #[test]
    fn plan_puts_symbols_after_the_font_pages() {
        let g = plan(FONT, Some(SYMBOLS)).unwrap();
        assert_eq!(g.font_len, FONT);
        assert_eq!(g.symbols, Some((1_671_168, SYMBOLS)), "符号包接在字库页取整之后");
        assert_eq!(g.vmo_len(), 1_671_168 + 57_344, "窗口幅 = 字库页 + 符号包页");
        assert_eq!(g.symbols_va(), Some(FONT_VA + 1_671_168));
        assert_eq!(g.symbols_va().unwrap() % 4096, 0, "符号包的地址页对齐（函数库按页对齐验范围）");
    }

    #[test]
    fn plan_without_symbols_is_the_font_alone() {
        let g = plan(FONT, None).unwrap();
        assert_eq!(g.symbols, None);
        assert_eq!(g.vmo_len(), 1_671_168);
        assert_eq!(g.symbols_va(), None);
        // 符号包长度不合法：当作没有，字库照给。
        assert_eq!(plan(FONT, Some(0)).unwrap().symbols, None, "零长度的符号包不装");
        assert_eq!(plan(FONT, Some(SYMBOLS_MAX + 1)).unwrap().symbols, None, "超帽的符号包不装");
        assert_eq!(plan(FONT, Some(SYMBOLS_MAX)).unwrap().symbols, Some((1_671_168, SYMBOLS_MAX)));
        assert_eq!(plan(FONT, Some(SYMBOLS_MAX)).unwrap().vmo_len(), 1_671_168 + 65_536);
    }

    #[test]
    fn plan_needs_a_legal_font() {
        assert!(plan(0, Some(SYMBOLS)).is_none(), "空字库不映射");
        assert!(plan(FONT_MAX + 1, None).is_none(), "超帽的字库不映射");
        assert!(plan(u64::MAX, None).is_none());
    }

    // 三个断言面并在一条测试里：环境变量的几行拼在一块静态缓冲上（svcmgr 单线程），几条
    // 测试各调各的会互相覆写；测试框架又是并行跑它们的，就时过时不过（只筛这几条跑 120 次，
    // 并成一条之前红 43 次）。后两个面是不带 `#[test]` 的子函数，由这一条顺序调用。
    #[test]
    fn env_lines_are_key_value_decimal_and_do_not_leak() {
        let lines = plan(FONT, Some(SYMBOLS)).unwrap().env_lines();
        assert_eq!(lines.len(), LINES);
        assert_eq!(lines[0], b"BERRY_FONT_VA=1392508928");
        assert_eq!(lines[1], b"BERRY_FONT_LEN=1668756");
        assert_eq!(lines[2], b"BERRY_SYMBOLS_VA=1394180096");
        assert_eq!(lines[3], b"BERRY_SYMBOLS_LEN=53256");
        assert_eq!(lines[4], b"", "现役调用方不带生产形旗");
        // 同一块缓冲复用：没有符号包的一次只剩字库两行，后面的行是空片；更短的一行不带着
        // 上一回的尾巴。
        let _ = plan(4_194_304 - 4096, Some(SYMBOLS)).unwrap().env_lines();
        let lines = plan(FONT, None).unwrap().env_lines();
        assert_eq!(lines.len(), LINES);
        assert_eq!(lines[0], b"BERRY_FONT_VA=1392508928");
        assert_eq!(lines[1], b"BERRY_FONT_LEN=1668756");
        assert!(lines[2..].iter().all(|l| l.is_empty()));
        prod_form_line_comes_last_only_when_requested();
        prod_form_lines_alone_is_exactly_one_line();
        plan_all_encodes_directory_and_env_line();
    }

    // —— 开机双模式 §9（任务书 V6）：生产形旗一行只在生产形出现，排在资产行之后 ——

    fn prod_form_line_comes_last_only_when_requested() {
        let ktest = plan(1_609_220, None).unwrap().env_lines_with(false);
        assert_eq!(ktest.len(), LINES);
        assert_eq!((ktest[0], ktest[1]), (b"BERRY_FONT_VA=1392508928".as_slice(), b"BERRY_FONT_LEN=1609220".as_slice()));
        assert!(ktest[2..].iter().all(|l| l.is_empty()), "ktest 形只有字库两行（现行为零漂）");
        let prod = plan(1_609_220, None).unwrap().env_lines_with(true);
        assert_eq!(prod[2], b"BERRY_PROD_FORM=1", "字库在、符号包不在：旗是第三行");
        assert!(prod[3..].iter().all(|l| l.is_empty()));
        let both = plan(FONT, Some(SYMBOLS)).unwrap().env_lines_with(true);
        assert_eq!(both[4], b"BERRY_PROD_FORM=1", "符号包在位：旗排最后");
        assert_eq!(both[3], b"BERRY_SYMBOLS_LEN=53256");
        // 五行的一次之后再来一次不带旗、不带符号包的：后面的行全是空片，不带着上一回的尾巴。
        let after = plan(1_609_220, None).unwrap().env_lines_with(false);
        assert!(after[2..].iter().all(|l| l.is_empty()));
    }

    fn prod_form_lines_alone_is_exactly_one_line() {
        let lines = prod_form_lines();
        assert_eq!(lines.len(), LINES);
        assert_eq!(lines[0], b"BERRY_PROD_FORM=1");
        assert!(lines[1..].iter().all(|l| l.is_empty()));
    }

    fn plan_all_encodes_directory_and_env_line() {
        let mono_len = 51_132u64;
        let g = plan_all(FONT, Some(SYMBOLS), Some(mono_len)).unwrap();
        assert_eq!(g.symbols, Some((1_671_168, SYMBOLS)));
        let mono_off = 1_671_168 + 57_344;
        assert_eq!(g.mono, Some((mono_off, mono_len)));
        let dir_off = mono_off + 53_248;
        assert_eq!(g.dir_off, Some(dir_off));
        assert_eq!(g.vmo_len(), dir_off + 4096);
        assert_eq!(g.assets_va(), Some(FONT_VA + dir_off));
        assert_eq!(g.mono_va(), Some(FONT_VA + mono_off));

        let mut buf = [0u8; ASSETS_DIR_BUF];
        let n = g.encode_dir(&mut buf);
        assert_eq!(n, 16 + 3 * 24);
        assert_eq!(&buf[0..8], ASSETS_MAGIC);
        assert_eq!(u32::from_le_bytes(buf[8..12].try_into().unwrap()), ASSETS_VERSION);
        assert_eq!(u32::from_le_bytes(buf[12..16].try_into().unwrap()), 3);
        assert_eq!(u32::from_le_bytes(buf[16..20].try_into().unwrap()), ASSET_FONT_SANS);
        assert_eq!(u64::from_le_bytes(buf[24..32].try_into().unwrap()), FONT_VA);
        assert_eq!(u64::from_le_bytes(buf[32..40].try_into().unwrap()), FONT);
        assert_eq!(u32::from_le_bytes(buf[40..44].try_into().unwrap()), ASSET_FONT_MONO);
        assert_eq!(u64::from_le_bytes(buf[48..56].try_into().unwrap()), FONT_VA + mono_off);
        assert_eq!(u64::from_le_bytes(buf[56..64].try_into().unwrap()), mono_len);
        assert_eq!(u32::from_le_bytes(buf[64..68].try_into().unwrap()), ASSET_SYMBOLS);

        let lines = g.env_lines_with(true);
        assert_eq!(lines[0], b"BERRY_FONT_VA=1392508928");
        assert_eq!(lines[4], b"BERRY_ASSETS_VA=1394290688");
        assert_eq!(lines[5], b"BERRY_PROD_FORM=1");
    }

    #[test]
    fn map_len_rounds_up_to_pages() {
        assert_eq!(map_len(1), Some(4096));
        assert_eq!(map_len(4096), Some(4096));
        assert_eq!(map_len(FONT), Some(1_671_168));
        assert_eq!(map_len(0), None, "空文件不映射");
        assert_eq!(map_len(FONT_MAX + 1), None, "超帽不映射");
        assert_eq!(map_len(u64::MAX), None);
    }

    #[test]
    fn write_line_fits_or_reports_zero() {
        let mut small = [0u8; 4];
        assert_eq!(write_line(&mut small, b"K", 12345), 0);
        let mut big = [0u8; LINE];
        assert_eq!(write_line(&mut big, b"K", 1234567), 9);
        assert_eq!(write_line(&mut big, b"K", 0), 3);
        assert_eq!(&big[..3], b"K=0");
        assert!(big[3..].iter().all(|&b| b == 0), "缓冲其余部分清零");
    }
}
