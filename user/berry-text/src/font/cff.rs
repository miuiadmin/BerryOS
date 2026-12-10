//! CFF（紧凑字库格式）轮廓：索引、字典、字符集、字体字典选择与 Type 2
//! 字符串解释器。
//!
//! CFF 字库（OpenType 的 `.otf`）的字形是一段 Type 2 字符串：一串后缀
//! 表达式，画出来的曲线是三次贝塞尔。本模块读四样东西——`CharStrings`
//! 索引（每个字形一段）、`charset`（字形号到字符号的映射）、私有字典
//! （局部子程序）、子程序索引（全局与每个字体字典的局部）——然后解释
//! 字符串得到轮廓。
//!
//! CID 字库（思源黑体与 Noto CJK 都是）多两样：`FDArray`（若干字体字典，
//! 各带一份私有字典）与 `FDSelect`（字形号到字体字典号的映射）。名字
//! 字库只有顶层字典里那一份私有字典。
//!
//! 敌意输入的帽：操作数栈 48 项（规范的上限）、操作数幅值 2 的 28 次方、
//! 子程序调用深度 10 层、单个字形的子程序调用总数 10 万、每个字形的轮廓
//! 动词数 65536；重音合成的组成部分不得再带重音合成。可变字库的混合算子
//! （`blend`）不支持，即拒。

use crate::font::{FontError, Path};
use crate::reader::Rd;

/// 操作数栈深度（规范上限）。
const STACK_MAX: usize = 48;
/// 子程序调用深度帽。
const CALL_DEPTH_MAX: u32 = 10;
/// 单个字形的子程序调用总数帽。
const CALL_TOTAL_MAX: usize = 100_000;
/// 单个字形的轮廓动词数帽。
const VERBS_MAX: usize = 65536;
/// 算术算子的瞬态数组长度（规范定值）。
const TRANSIENT_MAX: usize = 32;
/// 操作数的幅值帽（2 的 28 次方个设计单位——每 em 至多 16384 个单位，这是 1.6 万个 em）。
/// 字符串里的整数操作数本来就不过 16 位；算术算子却能把栈上的数翻倍几十回。帽住操作数，
/// 后面的算术就都溢不出 i64：每个动词至多把三个操作数加进位置、每个字形至多 65536 个
/// 动词，位置至多 3 × 65536 × 2 的 28 次方；落进路径乘二、换成像素再乘字号（至多
/// 2 的 16 次方），那条链写在下面的编译期断言里。曲线的临时和、弹性曲线的五个操作数之
/// 和同理；`mul` 的积至多 2 的 56 次方、`div` 的被除数至多 2 的 44 次方，取整除法里那次
/// 取负碰不到最小值；子程序号加偏置同理。
const OPERAND_MAX: u64 = 1 << 28;
const _: () = assert!(
    3 * VERBS_MAX as u128 * OPERAND_MAX as u128 * 2 * (64 * 1024) + (1 << 44) < i64::MAX as u128,
    "操作数帽、动词数帽与字号帽要一起保证换成像素的那次乘法不溢出 i64"
);

/// 索引：一组变长数据，偏移是 1 基的。
#[derive(Debug, Clone, Copy)]
struct Index<'a> {
    offsets: &'a [u8],
    off_size: usize,
    data: &'a [u8],
    count: usize,
}

fn read_offset(b: &[u8], i: usize, size: usize) -> Option<usize> {
    let s = b.get(i * size..(i + 1) * size)?;
    Some(s.iter().fold(0usize, |acc, &x| (acc << 8) | usize::from(x)))
}

impl<'a> Index<'a> {
    /// 从 `at` 起解析一个索引，返回索引与它之后的偏移。
    fn parse(d: &'a [u8], at: usize) -> Result<(Index<'a>, usize), FontError> {
        let bad = FontError::BadTable("CFF 索引");
        let mut r = Rd::new(d).at(at);
        let count = r.u16()? as usize;
        if count == 0 {
            return Ok((Index { offsets: &[], off_size: 1, data: &[], count: 0 }, r.p));
        }
        let off_size = r.u8()? as usize;
        if !(1..=4).contains(&off_size) {
            return Err(bad);
        }
        let offsets = r.bytes(count.checked_mul(off_size).ok_or(bad)?.checked_add(off_size).ok_or(bad)?)?;
        let last = read_offset(offsets, count, off_size).ok_or(bad)?;
        if last == 0 {
            return Err(bad);
        }
        let data = r.bytes(last - 1)?;
        Ok((Index { offsets, off_size, data, count }, r.p))
    }

    fn get(&self, i: usize) -> Option<&'a [u8]> {
        if i >= self.count {
            return None;
        }
        let a = read_offset(self.offsets, i, self.off_size)?;
        let b = read_offset(self.offsets, i + 1, self.off_size)?;
        if a == 0 || b < a {
            return None;
        }
        self.data.get(a - 1..b - 1)
    }
}

fn round_div(v: i64, d: i64) -> i64 {
    if v >= 0 {
        (v + d / 2) / d
    } else {
        -((-v + d / 2) / d)
    }
}

/// 十的幂（指数夹到 18 以内，防敌意输入的巨数）。
fn pow10(n: u32) -> i64 {
    10i64.pow(n.min(18))
}

/// 读一个操作数。实数（30）与 16.16 定点（255）取整到最近的整数——本库的
/// 轮廓走整数坐标；这两种形只在小数坐标的字库里出现。
fn read_number(r: &mut Rd<'_>, b0: u8) -> Result<i64, FontError> {
    Ok(match b0 {
        32..=246 => i64::from(b0) - 139,
        247..=250 => i64::from(b0 - 247) * 256 + i64::from(r.u8()?) + 108,
        251..=254 => -(i64::from(b0 - 251) * 256 + i64::from(r.u8()?) + 108),
        28 => i64::from(r.i16()?),
        29 => i64::from(r.i32()?),
        255 => round_div(i64::from(r.u32()? as i32), 65536),
        30 => read_real(r)?,
        _ => return Err(FontError::BadTable("CFF 数")),
    })
}

/// 实数（二进制编码的十进制）：尾数、小数位数与指数各归各位，再取整。
fn read_real(r: &mut Rd<'_>) -> Result<i64, FontError> {
    let (mut mantissa, mut neg, mut frac, mut exp) = (0i64, false, 0u32, 0u32);
    // `point` 记小数点之后有没有开始数位；`in_exp` 之后来的数位归指数。
    let (mut point, mut in_exp, mut exp_neg, mut digits) = (false, false, false, 0u32);
    let mut done = false;
    while !done {
        let b = r.u8()?;
        for nib in [b >> 4, b & 0xF] {
            match nib {
                0..=9 if in_exp => exp = exp.saturating_mul(10).saturating_add(u32::from(nib)),
                0..=9 if digits < 18 => {
                    mantissa = mantissa * 10 + i64::from(nib);
                    digits += 1;
                    if point {
                        frac += 1;
                    }
                }
                0xA => point = true,
                0xB => in_exp = true,
                0xC => (in_exp, exp_neg) = (true, true),
                0xE => neg = true,
                0xF => done = true,
                _ => {} // 超出精度的数位丢掉；0xD 是保留位
            }
        }
    }
    let v = if exp_neg {
        round_div(mantissa, pow10(frac.saturating_add(exp)))
    } else if exp >= frac {
        mantissa.saturating_mul(pow10(exp - frac))
    } else {
        round_div(mantissa, pow10(frac - exp))
    };
    Ok(if neg { -v } else { v })
}

/// 遍历一份字典：每遇到一个算子，回调（算子首字节、转义字节或 0）与其前的
/// 操作数。
fn scan_dict(d: &[u8], f: &mut dyn FnMut(u8, u8, &[i64])) -> Result<(), FontError> {
    let bad = FontError::BadTable("CFF 字典");
    let mut r = Rd::new(d);
    let mut args = [0i64; STACK_MAX];
    let mut n = 0usize;
    while r.left() > 0 {
        let b0 = r.u8()?;
        if (28..=30).contains(&b0) || b0 == 255 || b0 >= 32 {
            if n == STACK_MAX {
                return Err(bad);
            }
            args[n] = read_number(&mut r, b0)?;
            n += 1;
            continue;
        }
        let b1 = if b0 == 12 { r.u8()? } else { 0 };
        f(b0, b1, &args[..n]);
        n = 0;
    }
    Ok(())
}

/// 字符集：字形号 → 字符号。预定义的三种（ISOAdobe、Expert、ExpertSubset）
/// 按恒等映射处理。
#[derive(Debug, Clone, Copy)]
enum Charset<'a> {
    Identity,
    Format0(&'a [u8]),
    Format1(&'a [u8]),
    Format2(&'a [u8]),
}

impl Charset<'_> {
    fn cid(&self, gid: u16) -> usize {
        let gid = usize::from(gid);
        let (d, wide) = match self {
            Charset::Identity => return gid,
            Charset::Format0(d) => {
                return Rd::new(d).at(gid.saturating_sub(1) * 2).u16().map_or(0, usize::from);
            }
            Charset::Format1(d) => (d, false),
            Charset::Format2(d) => (d, true),
        };
        // 区间形：首字符号加连续个数（不含 0 号），逐段走到目标字形号。
        let stride = if wide { 4 } else { 3 };
        let (mut g, mut p) = (1usize, 0usize);
        while p + stride <= d.len() {
            let mut r = Rd::new(d).at(p);
            let first = usize::from(r.u16().unwrap_or(0));
            let n_left = if wide {
                usize::from(r.at(2).u16().unwrap_or(0))
            } else {
                usize::from(r.at(2).u8().unwrap_or(0))
            };
            if gid <= g + n_left {
                return first + (gid - g);
            }
            g += n_left + 1;
            p += stride;
        }
        0
    }

    /// 字符号 → 字形号（线性找；只在 `endchar` 的重音合成里用）。
    fn gid_of_cid(&self, cid: usize, n_glyphs: usize) -> Option<u16> {
        if cid == 0 {
            return None;
        }
        (1..n_glyphs.min(65536)).find(|&g| self.cid(g as u16) == cid).map(|g| g as u16)
    }
}

/// 一份私有字典：起始偏移（相对 CFF 表）与大小。
#[derive(Debug, Clone, Copy)]
struct Private {
    off: usize,
    len: usize,
}

/// 解析好的 CFF 表。
#[derive(Debug, Clone, Copy)]
pub struct Cff<'a> {
    d: &'a [u8],
    char_strings: Index<'a>,
    gsubrs: Index<'a>,
    charset: Charset<'a>,
    /// 名字字库的私有字典；CID 字库为 `None`（每个字体字典各有一份）。
    private: Option<Private>,
    /// CID 字库的字体字典数组与字体字典选择表的偏移。
    fd_array: Option<Index<'a>>,
    fd_select: Option<usize>,
}

/// 字符串解释的结束方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// `return`：回到调用者继续。
    Return,
    /// `endchar`：字形画完。
    Done,
    /// `endchar` 带重音合成：(adx, ady, 底字符号, 重音字符号)。
    Seac(i64, i64, i64, i64),
}

impl<'a> Cff<'a> {
    pub fn parse(d: &'a [u8]) -> Result<Cff<'a>, FontError> {
        let bad = || FontError::BadTable("CFF ");
        let mut h = Rd::new(d);
        h.skip(2)?; // 主次版本
        let hdr_size = h.u8()? as usize;
        let (_names, p) = Index::parse(d, hdr_size)?;
        let (tops, p) = Index::parse(d, p)?;
        let top = tops.get(0).ok_or_else(bad)?;
        let (_strings, p) = Index::parse(d, p)?;
        let (gsubrs, _) = Index::parse(d, p)?;
        // 顶层字典要的五项。
        let mut charset: i64 = 0;
        let mut char_strings_off: Option<usize> = None;
        let mut private: Option<Private> = None;
        let mut fd_array_off: Option<usize> = None;
        let mut fd_select_off: Option<usize> = None;
        scan_dict(top, &mut |b0, b1, args| {
            // 操作数不够的算子按坏数据：偏移取到表外，后面读的时候报截断。
            let arg = |i: usize| args.get(i).copied().unwrap_or(-1);
            let off = || usize::try_from(arg(0)).ok();
            match (b0, b1) {
                (15, _) => charset = arg(0),
                (17, _) => char_strings_off = off(),
                (18, _) => {
                    private = Some(Private {
                        len: usize::try_from(arg(0)).unwrap_or(usize::MAX),
                        off: usize::try_from(arg(1)).unwrap_or(usize::MAX),
                    })
                }
                (12, 36) => fd_array_off = off(),
                (12, 37) => fd_select_off = off(),
                _ => {}
            }
        })?;
        let char_strings = Index::parse(d, char_strings_off.ok_or_else(bad)?)?.0;
        let charset = match charset {
            -1..=2 => Charset::Identity,
            off => {
                let off = usize::try_from(off).map_err(|_| bad())?;
                let (fmt, rest) = d.get(off..).and_then(|s| s.split_first()).ok_or(FontError::Truncated)?;
                match fmt {
                    0 => Charset::Format0(rest),
                    1 => Charset::Format1(rest),
                    2 => Charset::Format2(rest),
                    _ => return Err(bad()),
                }
            }
        };
        let fd_array = match fd_array_off {
            Some(off) => Some(Index::parse(d, off)?.0),
            None => None,
        };
        Ok(Cff { d, char_strings, gsubrs, charset, private, fd_array, fd_select: fd_select_off })
    }

    /// 字形所在字体字典的私有字典。
    fn private_of(&self, gid: u16) -> Result<Option<Private>, FontError> {
        let Some(fds) = self.fd_array else { return Ok(self.private) };
        let fd = self.fd_of(gid)?;
        let mut private = None;
        scan_dict(fds.get(fd).ok_or(FontError::BadTable("CFF FDArray"))?, &mut |b0, _, args| {
            if b0 == 18 {
                let arg = |i: usize| args.get(i).copied().unwrap_or(-1);
                private = Some(Private {
                    len: usize::try_from(arg(0)).unwrap_or(usize::MAX),
                    off: usize::try_from(arg(1)).unwrap_or(usize::MAX),
                });
            }
        })?;
        Ok(private)
    }

    /// 字体字典选择表：字形号 → 字体字典号。
    fn fd_of(&self, gid: u16) -> Result<usize, FontError> {
        let bad = FontError::BadTable("CFF FDSelect");
        let off = self.fd_select.ok_or(bad)?;
        let r = Rd::new(self.d);
        match r.at(off).u8()? {
            0 => {
                let mut s = r.at(off + 1);
                s.skip(usize::from(gid))?;
                Ok(usize::from(s.u8()?))
            }
            3 => {
                let n = r.at(off + 1).u16()? as usize;
                // 区间按首字形号升序；取最后一个首字形号不大于 gid 的区间。
                let (mut found, mut first_seen) = (None, 0usize);
                for i in 0..n {
                    let first = r.at(off + 3 + 3 * i).u16()? as usize;
                    if usize::from(gid) >= first && first >= first_seen {
                        first_seen = first;
                        found = Some(r.at(off + 3 + 3 * i + 2).u8()? as usize);
                    }
                }
                found.ok_or(bad)
            }
            _ => Err(bad),
        }
    }

    /// 一个字形的轮廓（字体设计单位，y 轴向上）。空字形返空路径。
    pub fn outline(&self, gid: u16, path: &mut Path) -> Result<(), FontError> {
        self.run_glyph(gid, 0, 0, false, path)
    }

    /// 解释字形 `gid` 的字符串，起点在 `(x0, y0)`（重音合成的重音字形带偏移）。
    /// `part` 说的是这个字形是不是重音合成的组成部分（底字或重音字）：组成部分
    /// 不得再带重音合成（规范如此），带了即拒——不带这道门，一个指向自己的 `seac`
    /// 就无限递归、栈溢出。
    fn run_glyph(&self, gid: u16, x0: i64, y0: i64, part: bool, path: &mut Path) -> Result<(), FontError> {
        // 字符串按字形号直接取；字符集（字形号到字符号）只在重音合成里反查用。
        let cs = self.char_strings.get(usize::from(gid)).ok_or(FontError::BadTable("CFF CharStrings"))?;
        let mut lsubrs = Index { offsets: &[], off_size: 1, data: &[], count: 0 };
        if let Some(p) = self.private_of(gid)? {
            let dict = self.d.get(p.off..p.off.saturating_add(p.len)).ok_or(FontError::Truncated)?;
            let mut subrs_off = None;
            scan_dict(dict, &mut |b0, _, args| {
                if b0 == 19 {
                    subrs_off = args.first().and_then(|&v| usize::try_from(v).ok());
                }
            })?;
            if let Some(s) = subrs_off {
                lsubrs = Index::parse(self.d, p.off + s)?.0;
            }
        }
        let end = Interp {
            gsubrs: self.gsubrs,
            lsubrs,
            path,
            x: x0,
            y: y0,
            open: false,
            stack: [0; STACK_MAX],
            n: 0,
            nstems: 0,
            width_seen: false,
            calls: 0,
            transient: [0; TRANSIENT_MAX],
        }
        .run(cs, 0)?;
        if part && matches!(end, End::Seac(..)) {
            return Err(FontError::BadTable("CFF endchar"));
        }
        match end {
            End::Done | End::Return => Ok(()),
            End::Seac(adx, ady, base, accent) => {
                let n = self.char_strings.count;
                let bad = FontError::BadTable("CFF endchar");
                let base = self.charset.gid_of_cid(base as usize, n).ok_or(bad)?;
                let accent = self.charset.gid_of_cid(accent as usize, n).ok_or(bad)?;
                self.run_glyph(base, 0, 0, true, path)?;
                self.run_glyph(accent, adx, ady, true, path)
            }
        }
    }
}

/// Type 2 字符串解释器。
struct Interp<'a, 'p> {
    gsubrs: Index<'a>,
    lsubrs: Index<'a>,
    path: &'p mut Path,
    /// 当前点（字体设计单位）。
    x: i64,
    y: i64,
    /// 有没有开着的子路径。
    open: bool,
    stack: [i64; STACK_MAX],
    n: usize,
    /// 到目前为止的提示杆数（提示掩码的字节数由它定）。
    nstems: usize,
    width_seen: bool,
    calls: usize,
    transient: [i64; TRANSIENT_MAX],
}

impl<'a, 'p> Interp<'a, 'p> {
    /// 子程序号的偏置（规范按子程序总数分三档）。
    fn bias(idx: &Index<'_>) -> i64 {
        if idx.count < 1240 {
            107
        } else if idx.count < 33900 {
            1131
        } else {
            32768
        }
    }

    fn push(&mut self, v: i64) -> Result<(), FontError> {
        if self.n >= STACK_MAX {
            return Err(FontError::BadTable("字符栈"));
        }
        if v.unsigned_abs() > OPERAND_MAX {
            return Err(FontError::TooLarge("CFF 操作数"));
        }
        self.stack[self.n] = v;
        self.n += 1;
        Ok(())
    }

    fn pop(&mut self) -> Result<i64, FontError> {
        if self.n == 0 {
            return Err(FontError::BadTable("字符栈"));
        }
        self.n -= 1;
        Ok(self.stack[self.n])
    }

    /// 取走全部操作数，返回一份拷贝与个数（拷贝是为了边画边读时不相互借用）。
    fn take(&mut self) -> ([i64; STACK_MAX], usize) {
        let n = core::mem::take(&mut self.n);
        let mut s = [0i64; STACK_MAX];
        s[..n].copy_from_slice(&self.stack[..n]);
        (s, n)
    }

    /// 第一个清栈算子之前看一眼宽度。这个算子自身要吃 `need` 个操作数；栈上比
    /// 它多出奇数个时，最早那一个是宽度，抹掉。提示杆与计数器提示的 `need` 是零，
    /// 操作数奇数个即带宽度；移动的 `need` 是它自己的位移（横纵各一、相对移动
    /// 两个），所以带不带宽度看的是相反的奇偶——`hmoveto` 只给一个数是位移，
    /// 给两个数头一个是宽度。
    fn take_width_for(&mut self, need: usize) {
        if !self.width_seen {
            self.width_seen = true;
            if self.n > need && (self.n - need) % 2 == 1 {
                self.stack.copy_within(1..self.n, 0);
                self.n -= 1;
            }
        }
    }

    fn room(&self) -> Result<(), FontError> {
        if self.path.verbs.len() >= VERBS_MAX {
            Err(FontError::TooLarge("字形轮廓"))
        } else {
            Ok(())
        }
    }

    fn move_to(&mut self, x: i64, y: i64) -> Result<(), FontError> {
        self.close_if_open();
        self.room()?;
        (self.x, self.y) = (x, y);
        self.path.move_to(2 * x, 2 * y);
        self.open = true;
        Ok(())
    }

    /// 开着子路径就落一笔，没开就先从当前点起一个（字符串没有以移动起头时
    /// 不让曲线悬空）。
    fn open_subpath(&mut self) -> Result<(), FontError> {
        if !self.open {
            self.room()?;
            self.path.move_to(2 * self.x, 2 * self.y);
            self.open = true;
        }
        Ok(())
    }

    fn line(&mut self, x: i64, y: i64) -> Result<(), FontError> {
        self.open_subpath()?;
        self.room()?;
        (self.x, self.y) = (x, y);
        self.path.line_to(2 * x, 2 * y);
        Ok(())
    }

    fn curve(&mut self, c1: (i64, i64), c2: (i64, i64), end: (i64, i64)) -> Result<(), FontError> {
        self.open_subpath()?;
        self.room()?;
        (self.x, self.y) = end;
        self.path.cubic_to(2 * c1.0, 2 * c1.1, 2 * c2.0, 2 * c2.1, 2 * end.0, 2 * end.1);
        Ok(())
    }

    fn close_if_open(&mut self) {
        if self.open {
            self.path.close();
            self.open = false;
        }
    }

    /// 解释一段字符串。`depth` 是子程序嵌套深度。
    fn run(&mut self, code: &'a [u8], depth: u32) -> Result<End, FontError> {
        if depth > CALL_DEPTH_MAX {
            return Err(FontError::TooLarge("子程序深度"));
        }
        let bad = FontError::BadTable("charstring");
        let mut r = Rd::new(code);
        while r.left() > 0 {
            let b0 = r.u8()?;
            match b0 {
                // —— 操作数：28 是短整数，255 是 16.16 定点，其余是 32 到 254 ——
                28 | 255 | 32..=254 => {
                    let v = read_number(&mut r, b0)?;
                    self.push(v)?;
                }
                // —— 提示杆与计数器提示：只认宽度，不画 ——
                1 | 3 | 18 | 23 => {
                    self.take_width_for(0);
                    if self.n % 2 != 0 {
                        return Err(bad);
                    }
                    self.nstems += self.n / 2;
                    self.n = 0;
                }
                19 | 20 => {
                    self.take_width_for(0);
                    if self.n % 2 != 0 {
                        return Err(bad);
                    }
                    self.nstems += self.n / 2;
                    self.n = 0;
                    r.skip(self.nstems.div_ceil(8))?;
                }
                // —— 移动：横纵各一个位移、相对移动两个，多出的数只可能是宽度 ——
                21 | 22 | 4 => {
                    let need = if b0 == 21 { 2 } else { 1 };
                    self.take_width_for(need);
                    if self.n != need {
                        return Err(bad);
                    }
                    let (dx, dy) = match b0 {
                        21 => (self.stack[self.n - 2], self.stack[self.n - 1]),
                        22 => (self.stack[self.n - 1], 0),
                        _ => (0, self.stack[self.n - 1]),
                    };
                    self.n = 0;
                    self.move_to(self.x + dx, self.y + dy)?;
                }
                // —— 直线 ——
                5 => {
                    let (s, n) = self.take();
                    if n == 0 || n % 2 != 0 {
                        return Err(bad);
                    }
                    for d in s[..n].chunks_exact(2) {
                        self.line(self.x + d[0], self.y + d[1])?;
                    }
                }
                6 | 7 => {
                    // hlineto（6）先横后纵交替，vlineto（7）先纵后横。
                    let (s, n) = self.take();
                    let mut h = b0 == 6;
                    for &d in &s[..n] {
                        if h {
                            self.line(self.x + d, self.y)?;
                        } else {
                            self.line(self.x, self.y + d)?;
                        }
                        h = !h;
                    }
                }
                // —— 曲线 ——
                8 => {
                    // rrcurveto：每六个操作数一段。
                    let (s, n) = self.take();
                    if n == 0 || n % 6 != 0 {
                        return Err(bad);
                    }
                    for d in s[..n].chunks_exact(6) {
                        let c1 = (self.x + d[0], self.y + d[1]);
                        let c2 = (c1.0 + d[2], c1.1 + d[3]);
                        self.curve(c1, c2, (c2.0 + d[4], c2.1 + d[5]))?;
                    }
                }
                24 => {
                    // rcurveline：末两个操作数是直线，前面每六个是一段曲线。
                    let (s, n) = self.take();
                    if n < 8 || (n - 2) % 6 != 0 {
                        return Err(bad);
                    }
                    for d in s[..n - 2].chunks_exact(6) {
                        let c1 = (self.x + d[0], self.y + d[1]);
                        let c2 = (c1.0 + d[2], c1.1 + d[3]);
                        self.curve(c1, c2, (c2.0 + d[4], c2.1 + d[5]))?;
                    }
                    self.line(self.x + s[n - 2], self.y + s[n - 1])?;
                }
                25 => {
                    // rlinecurve：前面每两个是一条直线，末六个是一段曲线。
                    let (s, n) = self.take();
                    if n < 8 || (n - 6) % 2 != 0 {
                        return Err(bad);
                    }
                    for d in s[..n - 6].chunks_exact(2) {
                        self.line(self.x + d[0], self.y + d[1])?;
                    }
                    let d = &s[n - 6..n];
                    let c1 = (self.x + d[0], self.y + d[1]);
                    let c2 = (c1.0 + d[2], c1.1 + d[3]);
                    self.curve(c1, c2, (c2.0 + d[4], c2.1 + d[5]))?;
                }
                26 | 27 => {
                    // vvcurveto（26）：[dx1] (dy1 dx2 dy2 dy3)+；hhcurveto（27）：[dy1] (dx1 dx2 dy2 dx3)+。
                    // 奇数个操作数时首一个只作用于第一段曲线。
                    let (s, n) = self.take();
                    let (odd, start) = if n % 2 == 1 { (s[0], 1) } else { (0, 0) };
                    if start == n || (n - start) % 4 != 0 {
                        return Err(bad);
                    }
                    for (k, d) in s[start..n].chunks_exact(4).enumerate() {
                        let odd = if k == 0 { odd } else { 0 };
                        let (c1, c2, end) = if b0 == 26 {
                            let c1 = (self.x + odd, self.y + d[0]);
                            let c2 = (c1.0 + d[1], c1.1 + d[2]);
                            (c1, c2, (c2.0, c2.1 + d[3]))
                        } else {
                            let c1 = (self.x + d[0], self.y + odd);
                            let c2 = (c1.0 + d[1], c1.1 + d[2]);
                            (c1, c2, (c2.0 + d[3], c2.1))
                        };
                        self.curve(c1, c2, end)?;
                    }
                }
                30 | 31 => {
                    // vhcurveto（30）与 hvcurveto（31）：每四个操作数一段，首段的方向由算子定，
                    // 之后逐段交替。四个操作数依次是：第一控制点沿首轴的位移、第二控制点沿
                    // 首轴的位移、第二控制点沿另一轴的位移、末点沿另一轴的位移——首段里末点
                    // 落在另一轴上。总操作数是「四的倍数加一」时多出的那一个只归末段，是末点
                    // 沿首轴的补充位移——末段是横起步就补横坐标（规范里叫 dx4），纵起步就补
                    // 纵坐标（dy4）；四分之一圆弧的终点因此可以两个坐标都离轴。
                    let (s, n) = self.take();
                    if n < 4 || n % 4 > 1 {
                        return Err(bad);
                    }
                    let mut h_first = b0 == 31;
                    let mut i = 0usize;
                    while i + 4 <= n {
                        let d = &s[i..i + 4];
                        let extra = if i + 5 == n { s[n - 1] } else { 0 };
                        let (c1, c2, mut end) = if h_first {
                            // hv：首轴横，末点纵走 dy3。
                            let c1 = (self.x + d[0], self.y);
                            let c2 = (c1.0 + d[1], c1.1 + d[2]);
                            (c1, c2, (c2.0, c2.1 + d[3]))
                        } else {
                            // vh：首轴纵（dy1 dx2 dy2 dx3），末点横走 dx3。
                            let c1 = (self.x, self.y + d[0]);
                            let c2 = (c1.0 + d[1], c1.1 + d[2]);
                            (c1, c2, (c2.0 + d[3], c2.1))
                        };
                        if h_first {
                            end.0 += extra;
                        } else {
                            end.1 += extra;
                        }
                        self.curve(c1, c2, end)?;
                        h_first = !h_first;
                        i += 4;
                    }
                }
                // —— 子程序与结束 ——
                10 | 29 => {
                    let (idx, sub) = if b0 == 10 {
                        (self.pop()? + Self::bias(&self.lsubrs), self.lsubrs)
                    } else {
                        (self.pop()? + Self::bias(&self.gsubrs), self.gsubrs)
                    };
                    let sub = sub.get(usize::try_from(idx).map_err(|_| bad)?).ok_or(FontError::BadTable("子程序"))?;
                    self.calls += 1;
                    if self.calls > CALL_TOTAL_MAX {
                        return Err(FontError::TooLarge("子程序调用数"));
                    }
                    // 子程序以 return 结束就回到这里继续；endchar（含重音合成）结束整个字形。
                    match self.run(sub, depth + 1)? {
                        End::Return => {}
                        end => return Ok(end),
                    }
                }
                11 => return Ok(End::Return),
                14 => {
                    self.close_if_open();
                    // endchar 带宽度：操作数奇数个且还没见过清栈算子时，首一个是宽度。
                    if !self.width_seen && self.n % 2 == 1 {
                        self.stack.copy_within(1..self.n, 0);
                        self.n -= 1;
                    }
                    return match self.n {
                        0 => Ok(End::Done),
                        4 => Ok(End::Seac(self.stack[0], self.stack[1], self.stack[2], self.stack[3])),
                        _ => Err(bad),
                    };
                }
                15 => self.n = 0, // vsindex：不可变字库里空操作
                16 => return Err(FontError::BadTable("blend")), // 可变字库的混合算子：不支持
                12 => {
                    let b1 = r.u8()?;
                    if (34..=37).contains(&b1) {
                        self.flex(b1)?;
                    } else {
                        self.escape(b1)?;
                    }
                }
                _ => return Err(bad),
            }
        }
        Err(FontError::BadTable("charstring 没有结束算子"))
    }

    /// 弹性曲线：两段三次贝塞尔，缺省的坐标由其余坐标推出来。
    fn flex(&mut self, kind: u8) -> Result<(), FontError> {
        let bad = FontError::BadTable("charstring");
        let n = self.n;
        let s = &self.stack;
        let (x0, y0) = (self.x, self.y);
        let (c1, c2, p, c3, c4, end) = match (kind, n) {
            // hflex：dx1 dx2 dy2 dx3 dx4 dx5 dx6——首末点与两个中间控制点的纵坐标都是起点纵坐标。
            (34, 7) => {
                let c1 = (x0 + s[0], y0);
                let c2 = (c1.0 + s[1], y0 + s[2]);
                let p = (c2.0 + s[3], c2.1);
                let c3 = (p.0 + s[4], p.1);
                let c4 = (c3.0 + s[5], y0);
                (c1, c2, p, c3, c4, (c4.0 + s[6], y0))
            }
            // flex：十二个增量。
            (35, 12) => {
                let c1 = (x0 + s[0], y0 + s[1]);
                let c2 = (c1.0 + s[2], c1.1 + s[3]);
                let p = (c2.0 + s[4], c2.1 + s[5]);
                let c3 = (p.0 + s[6], p.1 + s[7]);
                let c4 = (c3.0 + s[8], c3.1 + s[9]);
                (c1, c2, p, c3, c4, (c4.0 + s[10], c4.1 + s[11]))
            }
            // hflex1：dx1 dy1 dx2 dy2 dx3 dy3 dx4 dy4 dx5 [dx6]——末点纵坐标回到起点；
            // 横向增量之和为零时末点的横向位移必须给足十个操作数，否则它就是那个和。
            (36, 9) | (36, 10) => {
                let c1 = (x0 + s[0], y0 + s[1]);
                let c2 = (c1.0 + s[2], c1.1 + s[3]);
                let p = (c2.0 + s[4], c2.1 + s[5]);
                let c3 = (p.0 + s[6], p.1);
                let c4 = (c3.0 + s[8], y0);
                let last = if n == 10 { s[9] } else { s[0] + s[2] + s[4] + s[6] + s[8] };
                (c1, c2, p, c3, c4, (c4.0 + last, y0))
            }
            // flex1：十一个增量——末点在位移大的那个轴上由给定量收尾，另一个轴回到起点。
            (37, 11) => {
                let c1 = (x0 + s[0], y0 + s[1]);
                let c2 = (c1.0 + s[2], c1.1 + s[3]);
                let p = (c2.0 + s[4], c2.1 + s[5]);
                let c3 = (p.0 + s[6], p.1 + s[7]);
                let c4 = (c3.0 + s[8], c3.1 + s[9]);
                let dx = s[0] + s[2] + s[4] + s[6] + s[8];
                let dy = s[1] + s[3] + s[5] + s[7] + s[9];
                let end = if dx.abs() > dy.abs() { (c4.0 + s[10], y0) } else { (x0, c4.1 + s[10]) };
                (c1, c2, p, c3, c4, end)
            }
            _ => return Err(bad),
        };
        self.n = 0;
        self.curve(c1, c2, p)?;
        self.curve(c3, c4, end)
    }

    /// 算术与逻辑算子（老字库在字符串里算坐标时用）。操作数留在栈上。
    fn escape(&mut self, b1: u8) -> Result<(), FontError> {
        let bad = FontError::BadTable("charstring 算子");
        match b1 {
            3 | 4 | 10 | 11 | 12 | 15 => {
                let (b, a) = (self.pop()?, self.pop()?);
                let v = match b1 {
                    3 => i64::from(a != 0 && b != 0),
                    4 => i64::from(a != 0 || b != 0),
                    10 => a.wrapping_add(b),
                    11 => a.wrapping_sub(b),
                    12 => {
                        if b == 0 {
                            return Err(bad);
                        }
                        round_div(a.wrapping_shl(16), b)
                    }
                    _ => i64::from(a == b),
                };
                self.push(v)
            }
            24 => {
                // mul：积按 16.16 定点理解，取整。
                let (b, a) = (self.pop()?, self.pop()?);
                self.push(round_div(a.wrapping_mul(b), 65536))
            }
            5 | 9 | 14 | 18 | 26 => {
                let a = self.pop()?;
                match b1 {
                    5 => self.push(i64::from(a == 0)),
                    9 => self.push(a.wrapping_abs()),
                    14 => self.push(a.wrapping_neg()),
                    18 => Ok(()),
                    _ => {
                        if a < 0 {
                            return Err(bad);
                        }
                        self.push(isqrt(a))
                    }
                }
            }
            27 => {
                // dup：复制栈顶。
                let a = self.pop()?;
                self.push(a)?;
                self.push(a)
            }
            20 => {
                let (i, v) = (self.pop()?, self.pop()?);
                let i = usize::try_from(i).map_err(|_| bad)?;
                *self.transient.get_mut(i).ok_or(bad)? = v;
                Ok(())
            }
            21 => {
                let i = usize::try_from(self.pop()?).map_err(|_| bad)?;
                self.push(*self.transient.get(i).ok_or(bad)?)
            }
            22 => {
                // any1 any2 s1 s2 ifelse：s1 不大于 s2 取 any1，否则取 any2。
                let (s2, s1, any2, any1) = (self.pop()?, self.pop()?, self.pop()?, self.pop()?);
                self.push(if s1 <= s2 { any1 } else { any2 })
            }
            23 => {
                // min max random：本库不出随机数，取下界。
                let _max = self.pop()?;
                let min = self.pop()?;
                self.push(min)
            }
            28 => {
                let a = self.pop()?;
                let b = self.pop()?;
                self.push(a)?;
                self.push(b)
            }
            29 => {
                // index：自栈顶起第 s1 个（0 起）复制一份压栈。
                let i = self.pop()?;
                let i = usize::try_from(i).map_err(|_| bad)?;
                let at = self.n.checked_sub(1 + i).ok_or(bad)?;
                self.push(*self.stack.get(at).ok_or(bad)?)
            }
            30 => {
                // roll：s1 s2 roll——s1 是转的格数（正数朝栈顶转），s2 是参转的元素个数。
                let count = usize::try_from(self.pop()?).map_err(|_| bad)?;
                let amount = self.pop()?;
                if count > self.n {
                    return Err(bad);
                }
                if count > 0 {
                    let shift = amount.rem_euclid(count as i64) as usize;
                    self.stack[self.n - count..self.n].rotate_right(shift);
                }
                Ok(())
            }
            _ => Err(bad),
        }
    }
}

/// 整数平方根（向下取整）：牛顿迭代，不用浮点。
fn isqrt(v: i64) -> i64 {
    if v == 0 {
        return 0;
    }
    let v = v as u64;
    let bits = 64 - v.leading_zeros();
    let mut g = 1u64 << bits.div_ceil(2);
    while (g as u128) * u128::from(g) > u128::from(v) {
        g = (g + v / g) / 2;
    }
    g as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::PathVerb as V;

    /// 把一批数据排成一个索引（偏移宽 1 字节）。
    fn index(items: &[&[u8]]) -> Vec<u8> {
        // 空索引只有计数的两个字节。
        if items.is_empty() {
            return vec![0, 0];
        }
        let mut v = vec![0, items.len() as u8, 1];
        let mut off = 1u8;
        v.push(off);
        for it in items {
            off += it.len() as u8;
            v.push(off);
        }
        for it in items {
            v.extend_from_slice(it);
        }
        v
    }

    /// 整数操作数的编码。
    fn enc(v: i64) -> Vec<u8> {
        if (-107..=107).contains(&v) {
            vec![(v + 139) as u8]
        } else if (108..=1131).contains(&v) {
            let n = v - 108;
            vec![(247 + n / 256) as u8, (n % 256) as u8]
        } else if (-1131..=-108).contains(&v) {
            let n = -v - 108;
            vec![(251 + n / 256) as u8, (n % 256) as u8]
        } else {
            vec![28, (v >> 8) as u8, v as u8]
        }
    }

    /// 若干整数操作数依次编码。
    fn n(args: &[i64]) -> Vec<u8> {
        args.iter().flat_map(|a| enc(*a)).collect()
    }

    /// 算子字节（原样）。
    fn op(b: &[u8]) -> Vec<u8> {
        b.to_vec()
    }

    /// 字符串拼接。
    fn c(parts: &[Vec<u8>]) -> Vec<u8> {
        parts.iter().flat_map(|p| p.iter().copied()).collect()
    }

    /// 5 字节形的整数操作数（29 加 32 位）：字典里的偏移用它，长度恒定。
    fn num5(v: i64) -> Vec<u8> {
        let mut b = vec![29];
        b.extend_from_slice(&(v as i32).to_be_bytes());
        b
    }

    /// 手拼一张名字字库：格式 0 的恒等字符集，私有字典带局部子程序，另有
    /// 全局子程序。布局依次是头、名字索引、顶层字典索引、空串表、全局子程序、
    /// 字符集、字符字符串索引、私有字典、局部子程序。
    fn build(charstrings: &[Vec<u8>], lsubrs: &[Vec<u8>], gsubrs: &[Vec<u8>]) -> Vec<u8> {
        let top = |charset: i64, cs: i64, private: i64, private_len: i64| -> Vec<u8> {
            c(&[num5(charset), op(&[15]), num5(cs), op(&[17]), num5(private_len), num5(private), op(&[18])])
        };
        let (strings, gsubr_idx, cs_idx) =
            (index(&[]), index(&refs(gsubrs)), index(&refs(charstrings)));
        let mut charset = vec![0u8]; // 格式 0：字形 i 的字符号是 i
        for sid in 1..charstrings.len() {
            charset.extend_from_slice(&(sid as u16).to_be_bytes());
        }
        const PRIV_LEN: usize = 12; // 5 字节操作数加算子，两回
        let mut p = 4 + index(&[b"Foo"]).len() + index(&[&top(0, 0, 0, 0)]).len();
        p += strings.len() + gsubr_idx.len();
        let charset_off = p;
        let cs_off = charset_off + charset.len();
        let priv_off = cs_off + cs_idx.len();
        let priv_dict = c(&[num5(0), op(&[20]), num5(PRIV_LEN as i64), op(&[19])]);
        assert_eq!(priv_dict.len(), PRIV_LEN);
        let mut v = vec![0, 1, 4, 1];
        v.extend(index(&[b"Foo"]));
        v.extend(index(&[&top(charset_off as i64, cs_off as i64, priv_off as i64, PRIV_LEN as i64)]));
        v.extend(strings);
        v.extend(gsubr_idx);
        v.extend(charset);
        v.extend(cs_idx);
        v.extend(priv_dict);
        v.extend(index(&refs(lsubrs)));
        v
    }

    /// 把各段数据借成切片。
fn refs(v: &[Vec<u8>]) -> Vec<&[u8]> {
    v.iter().map(|x| &x[..]).collect()
}

fn one(cs: &[Vec<u8>], lsubrs: &[Vec<u8>], gsubrs: &[Vec<u8>]) -> Vec<u8> {
        build(&[c(cs)], lsubrs, gsubrs)
    }

    const NONE: &[Vec<u8>] = &[];

    fn outline(data: &[u8], gid: u16) -> Result<Path, FontError> {
        let mut p = Path::new();
        Cff::parse(data)?.outline(gid, &mut p)?;
        Ok(p)
    }

    /// 一条语句：操作数在前、算子在后。
    fn st(args: &[i64], opb: &[u8]) -> Vec<u8> {
        c(&[n(args), op(opb)])
    }

    /// 一段字符串：若干条语句依次排开。
    fn cs(stmts: &[(&[i64], &[u8])]) -> Vec<u8> {
        c(&stmts.iter().map(|(a, o)| st(a, o)).collect::<Vec<_>>())
    }

    // —— 宽度、移动、直线、子程序与闭合 ——
    #[test]
    fn width_lines_and_subroutines() {
        // 局部子程序 0：往回画方框的另外三边；全局子程序 0：接着画一条横线。
        let l0 = cs(&[(&[-100, 0, 0, -100], &[5]), (&[], &[11])]);
        let g0 = cs(&[(&[7, 0], &[5]), (&[], &[11])]);
        // 栈上的子程序号要加偏置才是真号（子程序不足 1240 条时偏置是 107）：栈上给 −107 即 0 号。
        let main = cs(&[(&[300, 10, 20], &[21]), (&[100, 0, 0, 100], &[5]), (&[-107], &[10]), (&[-107], &[29]), (&[], &[14])]);
        assert_eq!(
            outline(&one(&[main], &[l0], &[g0]), 0).unwrap().verbs,
            vec![
                V::Move(20, 40),
                V::Line(220, 40),
                V::Line(220, 240),
                V::Line(20, 240),
                V::Line(20, 40),
                V::Line(34, 40),
                V::Close
            ]
        );
        // 子程序里的移动接着外面的轮廓走；宽度在首个清栈算子处已经被吃掉。
        let l0b = cs(&[(&[5], &[22]), (&[], &[11])]);
        let main = cs(&[(&[0, 0], &[21]), (&[-107], &[10]), (&[], &[14])]);
        // 再移动一次等于把先前那个只有起点的子路径关掉。
        assert_eq!(
            outline(&one(&[main], &[l0b], NONE), 0).unwrap().verbs,
            vec![V::Move(0, 0), V::Close, V::Move(10, 0), V::Close]
        );
        let g1 = cs(&[(&[9], &[4]), (&[], &[11])]);
        let main = cs(&[(&[0, 0], &[21]), (&[-107], &[29]), (&[], &[14])]);
        assert_eq!(
            outline(&one(&[main], NONE, &[g1]), 0).unwrap().verbs,
            vec![V::Move(0, 0), V::Close, V::Move(0, 18), V::Close]
        );
    }

    // —— 提示杆与计数器提示跳过掩码字节；弹性曲线 hflex；宽度只在首个清栈算子处 ——
    #[test]
    fn hints_hintmask_and_hflex() {
        let main = cs(&[
            (&[40, 0, 60, 100], &[1]),
            (&[], &[19, 0xC0]), // 两根杆的掩码占一字节
            (&[20], &[22]),
            (&[10, 20, 5, 30, 0, 20, 10], &[12, 34]),
            (&[], &[14]),
        ]);
        assert_eq!(
            outline(&one(&[main], NONE, NONE), 0).unwrap().verbs,
            vec![V::Move(40, 0), V::Cubic(60, 0, 100, 10, 160, 10), V::Cubic(160, 10, 200, 0, 220, 0), V::Close]
        );
        // 提示杆带宽度（操作数五个，奇数）；计数器提示的掩码跳过一个字节。
        let main = cs(&[(&[333, 40, 0, 60, 100], &[3]), (&[], &[20, 0xAA]), (&[0, 0], &[21]), (&[], &[14])]);
        assert_eq!(outline(&one(&[main], NONE, NONE), 0).unwrap().verbs, vec![V::Move(0, 0), V::Close]);
        // endchar 自己带宽度。
        let main = cs(&[(&[333], &[14])]);
        assert!(outline(&one(&[main], NONE, NONE), 0).unwrap().verbs.is_empty());
        // 开头就 hmoveto 只给一个数：那是位移，不带宽度；给两个数头一个才是宽度。
        let main = cs(&[(&[5], &[22]), (&[7], &[4]), (&[], &[14])]);
        assert_eq!(outline(&one(&[main], NONE, NONE), 0).unwrap().verbs, vec![V::Move(10, 0), V::Close, V::Move(10, 14), V::Close]);
        let main = cs(&[(&[333, 5], &[22]), (&[], &[14])]);
        assert_eq!(outline(&one(&[main], NONE, NONE), 0).unwrap().verbs, vec![V::Move(10, 0), V::Close]);
        // 移动的操作数个数不对（抹掉可能的宽度之后还多）：拒。提示杆的操作数奇数个
        // 是带宽度，抹掉之后必是偶数个，拒不了。
        let rejects: [&[(&[i64], &[u8])]; 2] = [&[(&[1, 2, 3, 4], &[21]), (&[], &[14])], &[(&[1, 2, 3], &[22]), (&[], &[14])]];
        for stmts in rejects {
            assert_eq!(outline(&one(&[cs(stmts)], NONE, NONE), 0).unwrap_err(), FontError::BadTable("charstring"), "{:?}", stmts);
        }
    }

    // —— 纵横曲线：参数次序、交替与末端修正量 ——
    #[test]
    fn vh_and_hv_curves() {
        let g0 = cs(&[(&[7, 0], &[5]), (&[], &[11])]);
        // 五个操作数：一段（纵起步），末点补纵坐标（8）——(17 + 5, 60 + 8)。
        let main = cs(&[(&[-107], &[29]), (&[40, 10, 20, 5, 8], &[30]), (&[], &[14])]);
        assert_eq!(
            outline(&one(&[main], NONE, &[g0]), 0).unwrap().verbs,
            vec![V::Move(0, 0), V::Line(14, 0), V::Cubic(14, 80, 34, 120, 44, 136), V::Close]
        );
        // 九个操作数：四加五——末一段带补充位移，补在哪条轴看末段：vhcurveto 的末段是横起步，
        // 补横坐标：末点 (96 + 3, 72)。
        let main = cs(&[(&[0, 0], &[21]), (&[10, 20, 5, 30, 40, 6, 7, 50, 3], &[30]), (&[], &[14])]);
        assert_eq!(
            outline(&one(&[main], NONE, NONE), 0).unwrap().verbs,
            vec![V::Move(0, 0), V::Cubic(0, 20, 40, 30, 100, 30), V::Cubic(180, 30, 192, 44, 198, 144), V::Close]
        );
        // 同样的九个操作数给 hvcurveto：末段是纵起步，补纵坐标：末点 (86, 82 + 3)。
        let main = cs(&[(&[0, 0], &[21]), (&[10, 20, 5, 30, 40, 6, 7, 50, 3], &[31]), (&[], &[14])]);
        assert_eq!(
            outline(&one(&[main], NONE, NONE), 0).unwrap().verbs,
            vec![V::Move(0, 0), V::Cubic(20, 0, 60, 10, 60, 70), V::Cubic(60, 150, 72, 164, 172, 170), V::Close]
        );
        // 十二个操作数：三段、段间交替、没有修正量。
        let main = cs(&[(&[0, 0], &[21]), (&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], &[31]), (&[], &[14])]);
        assert_eq!(
            outline(&one(&[main], NONE, NONE), 0).unwrap().verbs,
            vec![
                V::Move(0, 0),
                V::Cubic(2, 0, 6, 6, 6, 14),
                V::Cubic(6, 24, 18, 38, 34, 38),
                V::Cubic(52, 38, 72, 60, 72, 84),
                V::Close
            ]
        );
    }

    // —— 横横与纵纵曲线：奇数个操作数时首一个只管第一段 ——
    #[test]
    fn hh_and_vv_curves() {
        let main = cs(&[
            (&[0, 5], &[22]),
            (&[3, 10, 4, 20, 30], &[27]),
            (&[2, 8, 6, 10, 12], &[30]),
            (&[], &[14]),
        ]);
        assert_eq!(
            outline(&one(&[main], NONE, NONE), 0).unwrap().verbs,
            vec![V::Move(10, 0), V::Cubic(30, 6, 38, 46, 98, 46), V::Cubic(98, 50, 114, 62, 134, 86), V::Close]
        );
        let main = cs(&[(&[0, 0], &[21]), (&[10, 5, 5, 0, 10, 5, 5, 0], &[26]), (&[], &[14])]);
        assert_eq!(
            outline(&one(&[main], NONE, NONE), 0).unwrap().verbs,
            vec![V::Move(0, 0), V::Cubic(0, 20, 10, 30, 10, 30), V::Cubic(10, 50, 20, 60, 20, 60), V::Close]
        );
    }

    // —— 曲线接直线与直线接曲线；几种带缺省坐标的弹性曲线 ——
    #[test]
    fn mixed_lines_curves_and_flex() {
        let main = cs(&[
            (&[0, 0], &[21]),
            (&[10, 0, 20, 10, 30, 0, 5, 5], &[24]),
            (&[3, 4, 5, 6, 10, 0, 20, 10, 30, 0], &[25]),
            (&[], &[14]),
        ]);
        assert_eq!(
            outline(&one(&[main], NONE, NONE), 0).unwrap().verbs,
            vec![
                V::Move(0, 0),
                V::Cubic(20, 0, 60, 20, 120, 20),
                V::Line(130, 30),
                V::Line(136, 38),
                V::Line(146, 50),
                V::Cubic(166, 50, 206, 70, 266, 70),
                V::Close
            ]
        );
        let flex = |esc: u8, args: &[i64]| {
            let main = cs(&[(&[0, 0], &[21]), (args, &[12, esc]), (&[], &[14])]);
            outline(&one(&[main], NONE, NONE), 0).unwrap().verbs
        };
        let (a, b) = (V::Move(0, 0), V::Close);
        assert_eq!(
            flex(35, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]),
            vec![a, V::Cubic(2, 4, 8, 12, 18, 24), V::Cubic(32, 40, 50, 60, 72, 84), b]
        );
        assert_eq!(
            flex(36, &[10, 5, 10, 5, 10, 5, 10, 5, 10]),
            vec![a, V::Cubic(20, 10, 40, 20, 60, 30), V::Cubic(80, 30, 100, 0, 200, 0), b]
        );
        assert_eq!(
            flex(36, &[10, 5, 10, 5, 10, 5, 10, 5, 10, 60]),
            vec![a, V::Cubic(20, 10, 40, 20, 60, 30), V::Cubic(80, 30, 100, 0, 220, 0), b]
        );
        assert_eq!(
            flex(37, &[10, 1, 10, 1, 10, 1, 10, 1, 10, 1, 7]),
            vec![a, V::Cubic(20, 2, 40, 4, 60, 6), V::Cubic(80, 8, 100, 10, 114, 0), b]
        );
        assert_eq!(
            flex(37, &[1, 10, 1, 10, 1, 10, 1, 10, 1, 10, 7]),
            vec![a, V::Cubic(2, 20, 4, 40, 6, 60), V::Cubic(8, 80, 10, 100, 0, 114), b]
        );
        // 弹性曲线的操作数个数不对：拒。
        for bad in [[11, 35], [13, 35], [6, 34], [8, 34], [8, 36], [11, 36], [10, 37], [12, 37]].iter() {
            let main = cs(&[(&[0, 0], &[21]), (&vec![1; bad[0] as usize][..], &[12, bad[1] as u8]), (&[], &[14])]);
            assert_eq!(outline(&one(&[main], NONE, NONE), 0).unwrap_err(), FontError::BadTable("charstring"));
        }
    }

    // —— endchar 的重音合成：底字形在原点，重音字形平移到 (adx, ady) ——
    #[test]
    fn seac_composes_accent() {
        let base = cs(&[(&[100, 0], &[21]), (&[50, 0], &[5]), (&[], &[14])]);
        let accent = cs(&[(&[30, 0], &[5]), (&[], &[14])]);
        let top = cs(&[(&[5, 5, 1, 2], &[14])]);
        let d = build(&[top, base, accent], &[], &[]);
        assert_eq!(
            outline(&d, 0).unwrap().verbs,
            vec![V::Move(200, 0), V::Line(300, 0), V::Close, V::Move(10, 10), V::Line(70, 10), V::Close]
        );
    }

    // —— 算术、逻辑与栈操作算子 ——
    #[test]
    fn arithmetic_logic_and_stack_escapes() {
        // ((√9 + 16 − 1) ÷ 2) × 1 = 9；取绝对值、取负两次：移到 (9, 5)。
        let main = cs(&[
            (&[9], &[12, 26]),
            (&[16], &[12, 10]),
            (&[1], &[12, 11]),
            (&[2], &[12, 12]),
            (&[1], &[12, 24]),
            (&[], &[12, 9]),
            (&[], &[12, 14]),
            (&[], &[12, 14]),
            (&[5], &[21]),
            (&[], &[14]),
        ]);
        assert_eq!(outline(&one(&[main], NONE, NONE), 0).unwrap().verbs, vec![V::Move(18, 10), V::Close]);
        // put 存、get 取：两格各存一个数，取回来给移动用：移到 (3, 7)。
        let main = cs(&[
            (&[0, 0], &[21]),
            (&[7, 2], &[12, 20]),
            (&[3, 3], &[12, 20]),
            (&[3], &[12, 21]),
            (&[2], &[12, 21]),
            (&[], &[21]),
            (&[], &[14]),
        ]);
        assert_eq!(outline(&one(&[main], NONE, NONE), 0).unwrap().verbs, vec![V::Move(0, 0), V::Close, V::Move(6, 14), V::Close]);
        // ifelse：s1 不大于 s2 取 any1，否则取 any2。
        let pick = |s: &[i64; 2]| {
            let main = cs(&[
                (&[0, 0], &[21]),
                (&[100, 200, s[0], s[1]], &[12, 22]),
                (&[0], &[21]),
                (&[], &[14]),
            ]);
            outline(&one(&[main], NONE, NONE), 0).unwrap().verbs
        };
        assert_eq!(pick(&[1, 2]), vec![V::Move(0, 0), V::Close, V::Move(200, 0), V::Close]);
        assert_eq!(pick(&[3, 2]), vec![V::Move(0, 0), V::Close, V::Move(400, 0), V::Close]);
        // and、or、not、eq：结果依次是 0、1、0、1、0——末态栈是 [0, 0]，再压一个 0 凑成位移 (0, 0)。
        let main = cs(&[
            (&[0, 0], &[21]),
            (&[3, 0], &[12, 3]),
            (&[0, 5], &[12, 4]),
            (&[], &[12, 3]),
            (&[0], &[12, 5]),
            (&[], &[12, 15]),
            (&[0], &[21]),
            (&[], &[14]),
        ]);
        assert_eq!(outline(&one(&[main], NONE, NONE), 0).unwrap().verbs, vec![V::Move(0, 0), V::Close, V::Move(0, 0), V::Close]);
        // 栈自底向上：[10, 20] → exch → [20, 10] → 压 30、dup、drop → [20, 10, 30] → index 1 取回 10
        // → roll（三件转两格）→ [20, 30, 10, 10] → drop 三次 → [20] → vmoveto。
        let main = cs(&[
            (&[0, 0], &[21]),
            (&[10, 20], &[12, 28]),
            (&[30], &[12, 27]),
            (&[], &[12, 18]),
            (&[1], &[12, 29]),
            (&[2, 3], &[12, 30]),
            (&[], &[12, 18]),
            (&[], &[12, 18]),
            (&[], &[12, 18]),
            (&[], &[4]),
            (&[], &[14]),
        ]);
        assert_eq!(outline(&one(&[main], NONE, NONE), 0).unwrap().verbs, vec![V::Move(0, 0), V::Close, V::Move(0, 40), V::Close]);
    }

    // —— 拒面：不支持与畸形的字符串一律报错 ——
    #[test]
    fn rejects_malformed_charstrings() {
        let o = |stmts: &[(&[i64], &[u8])]| outline(&one(&[cs(stmts)], NONE, NONE), 0);
        let bad = FontError::BadTable;
        assert_eq!(o(&[(&[], &[16])]).unwrap_err(), bad("blend"));
        assert_eq!(o(&[(&[], &[13]), (&[], &[14])]).unwrap_err(), bad("charstring"), "没定义的算子");
        assert_eq!(o(&[(&[0, 0], &[21])]).unwrap_err(), bad("charstring 没有结束算子"));
        assert_eq!(o(&[(&[], &[4]), (&[], &[14])]).unwrap_err(), bad("charstring"), "vmoveto 没有位移");
        assert_eq!(o(&[(&[1, 2, 3], &[5]), (&[], &[14])]).unwrap_err(), bad("charstring"), "rlineto 操作数奇数个");
        assert_eq!(o(&[(&[1, 2, 3, 4, 5], &[8]), (&[], &[14])]).unwrap_err(), bad("charstring"));
        assert_eq!(o(&[(&[0; 49], &[14])]).unwrap_err(), bad("字符栈"), "操作数栈到帽");
        assert_eq!(o(&[(&[], &[12, 99])]).unwrap_err(), bad("charstring 算子"));
        assert_eq!(o(&[(&[1, 0], &[12, 12]), (&[], &[14])]).unwrap_err(), bad("charstring 算子"), "除零");
        // 子程序自引用与互相引用：深度到帽。
        let selfref = cs(&[(&[-107], &[29])]);
        let main = cs(&[(&[-107], &[29]), (&[], &[14])]);
        assert_eq!(outline(&one(&[main], NONE, &[selfref]), 0).unwrap_err(), FontError::TooLarge("子程序深度"));
        let (a, b) = (cs(&[(&[-106], &[10])]), cs(&[(&[-107], &[10])]));
        let main = cs(&[(&[-107], &[10]), (&[], &[14])]);
        assert_eq!(outline(&one(&[main], &[a, b], NONE), 0).unwrap_err(), FontError::TooLarge("子程序深度"));
        // 子程序号越界、字形号越界、重音合成找不到字形。
        let main = cs(&[(&[500], &[10]), (&[], &[14])]);
        assert_eq!(outline(&one(&[main], NONE, NONE), 0).unwrap_err(), bad("子程序"));
        assert_eq!(outline(&one(&[cs(&[(&[], &[14])])], NONE, NONE), 7).unwrap_err(), bad("CFF CharStrings"));
        assert_eq!(o(&[(&[5, 5, 90, 91], &[14])]).unwrap_err(), bad("CFF endchar"));
    }

    // —— 整张表逐字节截断与随机破坏：报错或不 panic ——
    #[test]
    fn table_never_panics_on_corruption() {
        let d = build(
            &[cs(&[(&[0, 0], &[21]), (&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], &[12, 35]), (&[], &[14])])],
            &[cs(&[(&[7, 0], &[5]), (&[], &[11])])],
            &[cs(&[(&[0, 7], &[5]), (&[], &[11])])],
        );
        assert!(Cff::parse(&d).is_ok());
        let mut bad_cuts = 0;
        for cut in 0..d.len() {
            if let Ok(c) = Cff::parse(&d[..cut]) {
                let mut p = Path::new();
                let _ = c.outline(0, &mut p);
            } else {
                bad_cuts += 1;
            }
        }
        assert!(bad_cuts > d.len() / 2, "多数截断点该报错：{}", bad_cuts);
        let mut seed = 0x0BADC0DEu64;
        for _ in 0..20000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let mut m = d.clone();
            for _ in 0..4 {
                let i = (seed >> 33) as usize % m.len();
                m[i] = (seed >> 13) as u8;
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(7919);
            }
            if let Ok(c) = Cff::parse(&m) {
                let mut p = Path::new();
                let _ = c.outline((seed >> 40) as u16 % 4, &mut p);
            }
        }
    }

    // —— 实数与定点操作数取整；整数平方根 ——
    #[test]
    fn number_encodings() {
        let mut r = Rd::new(&[0x00, 0x01, 0x80, 0x00]); // 255 之后的四字节：16.16 的 1.5
        assert_eq!(read_number(&mut r, 255).unwrap(), 2);
        assert_eq!(r.left(), 0);
        let reals: [(&[u8], i64); 4] = [
            (&[0xE2, 0xA5, 0xB2, 0xFF], -250), // -2.5E2
            (&[0x0A, 0x5F], 1),                // 0.5
            (&[0x12, 0x3A, 0x45, 0x6F], 123),  // 123.456
            (&[0x1A, 0x0B, 0x03, 0xFF], 1000), // 1.0E3
        ];
        for (bytes, want) in reals {
            assert_eq!(read_real(&mut Rd::new(bytes)).unwrap(), want, "{:02X?}", bytes);
        }
        assert_eq!(read_number(&mut Rd::new(&[0xFF, 0x9C]), 28).unwrap(), -100);
        assert_eq!(read_number(&mut Rd::new(&[0]), 251).unwrap(), -108);
        assert_eq!(read_number(&mut Rd::new(&[255]), 250).unwrap(), 1131);
        assert_eq!(read_number(&mut Rd::new(&[0]), 246).unwrap(), 107);
        assert_eq!(read_number(&mut Rd::new(&[139]), 139).unwrap(), 0);
        assert_eq!(isqrt(144), 12);
        assert_eq!(isqrt(143), 11);
        assert_eq!(isqrt(1 << 40), 1 << 20);
    }
    /// seac 的底字与重音字不得再带 seac（规范如此）：指向自己或互相指的字形拒——
    /// 不带这道门就是一个字形的 seac 指向自己，无限递归把栈溢出、进程崩溃。
    #[test]
    fn seac_components_may_not_contain_seac() {
        let seac = |base: i64, accent: i64| c(&[n(&[0, 0, base, accent]), op(&[14])]);
        let fonts = build(&[op(&[14]), seac(1, 1)], &[], &[]);
        let cff = Cff::parse(&fonts).unwrap();
        assert_eq!(cff.outline(1, &mut Path::new()), Err(FontError::BadTable("CFF endchar")), "seac 指向自己");
        let fonts = build(&[op(&[14]), seac(2, 2), seac(1, 1)], &[], &[]);
        let cff = Cff::parse(&fonts).unwrap();
        assert_eq!(cff.outline(1, &mut Path::new()), Err(FontError::BadTable("CFF endchar")), "两个字形互相指");
        // 底字简单、重音字带 seac：同样拒。
        let fonts = build(&[op(&[14]), seac(0, 2), seac(0, 0)], &[], &[]);
        let cff = Cff::parse(&fonts).unwrap();
        assert_eq!(cff.outline(1, &mut Path::new()), Err(FontError::BadTable("CFF endchar")));
    }
    /// 算术算子把栈上的数涨到帽之外：拒，不 panic。先前各自在不同行上溢出的四种字符串
    /// （位置累加、落进路径时的乘二、`mul` 里那次取负、子程序号加偏置）都要先把栈上的数
    /// 涨过帽——帽住操作数，它们在半路上就停了。
    #[test]
    fn operands_beyond_the_cap_are_refused() {
        let doubled = |times: usize, first: i64| {
            let mut cs = n(&[first]);
            for _ in 0..times {
                cs.extend_from_slice(&[12, 27, 12, 10]); // dup add：翻倍
            }
            cs
        };
        // 四条尾巴各异（测试助手 `index()` 的偏移只有一个字节，每条字符串都得短于 255 字节）。
        let tails: [(&str, Vec<u8>); 4] = [
            // 2 的 28 次方恰在帽上：存进瞬态、取出来当位移用；再取一份翻一倍就越帽。
            ("位置", c(&[doubled(28, 1), n(&[0]), op(&[12, 20]), n(&[0]), op(&[12, 21]), n(&[0]), op(&[21]), n(&[0]), op(&[12, 21]), op(&[12, 27, 12, 10])])),
            ("子程序号加偏置", c(&[doubled(40, 1), op(&[12, 27]), n(&[1]), op(&[12, 11]), op(&[12, 10]), op(&[10])])),
            ("mul 里那次取负", c(&[doubled(40, -1), n(&[1]), doubled(12, 1), op(&[12, 24]), op(&[14])])),
            ("flex1", c(&[doubled(40, 1), op(&[12, 27]), op(&[12, 27]), op(&[12, 27]), op(&[12, 37])])),
        ];
        for (what, cs) in tails {
            let fonts = build(&[op(&[14]), cs], &[], &[]);
            let cff = Cff::parse(&fonts).unwrap();
            let mut path = Path::new();
            assert_eq!(cff.outline(1, &mut path), Err(FontError::TooLarge("CFF 操作数")), "{what}");
        }
    }

    /// 帽上的值照常：2 的 28 次方恰在帽上，能当位移用，落进路径是它的两倍。
    #[test]
    fn an_operand_on_the_cap_still_works() {
        let mut cs = n(&[1]);
        for _ in 0..28 {
            cs.extend_from_slice(&[12, 27, 12, 10]);
        }
        cs.extend(n(&[0]));
        cs.extend(op(&[21]));
        cs.extend(n(&[1, 0]));
        cs.extend(op(&[5]));
        cs.push(14);
        let fonts = build(&[op(&[14]), cs], &[], &[]);
        let cff = Cff::parse(&fonts).unwrap();
        let mut path = Path::new();
        cff.outline(1, &mut path).unwrap();
        assert_eq!(path.verbs, vec![V::Move(1 << 29, 0), V::Line((1 << 29) + 2, 0), V::Close]);
    }
}
