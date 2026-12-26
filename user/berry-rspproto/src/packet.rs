//! RSP 包体：GDB 发来的请求包怎么解、桩怎么拒，停止应答（`S`、`T` 包）怎么编、怎么读。
//!
//! 这里只管包数据——去掉帧与转义之后的那一段字节；帧本身在 [`crate::frame`]。

use crate::frame::{Error, HEX};

/// 陷阱信号：断点与观察点命中都报它。手册的停止应答一节：带了停止原因，信号应是 `05`。
/// 值是 GDB 信号表里的 5，写进包里是 `05`。
pub const SIGTRAP: u8 = 5;

/// 页故障的信号号：GDB 信号表里的 11。写进包里是两位十六进制，也就是 `0b`（存根发
/// `T0b…`），不是 `T11`。手册正文只给了陷阱信号；其余按 GDB 信号表的传统次序。
pub const SIGSEGV: u8 = 11;

/// 畸形包的应答 `E01`。协议不规定错误号的含义，这里取 `01`。
pub const MALFORMED: Reply<'static> = Reply::Err(0x01);

/// 十六进制一位的值。
fn digit(b: u8) -> Option<u64> {
    match b {
        b'0'..=b'9' => Some((b - b'0') as u64),
        b'a'..=b'f' => Some((b - b'a' + 10) as u64),
        b'A'..=b'F' => Some((b - b'A' + 10) as u64),
        _ => None,
    }
}

/// 包里的一个数：十六进制，前导零可省。空串、非十六进制字符、超过 64 位都返回 `None`。
fn number(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() {
        return None;
    }
    let mut n: u64 = 0;
    for &b in bytes {
        n = n.checked_mul(16)?.checked_add(digit(b)?)?;
    }
    Some(n)
}

/// 在 `bytes` 里找第一个 `b`，切成（它之前，它之后）；没有就返回 `None`。
fn cut(bytes: &[u8], b: u8) -> Option<(&[u8], &[u8])> {
    let i = bytes.iter().position(|&x| x == b)?;
    Some((&bytes[..i], &bytes[i + 1..]))
}

/// 包里的十六进制数据：每个字节写成两位十六进制。借用原包，不拷贝。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hex<'a> {
    text: &'a [u8],
}

impl<'a> Hex<'a> {
    /// 从一段文本造：位数是偶数、全是十六进制字符才成。
    pub fn new(text: &'a [u8]) -> Option<Self> {
        (text.len() % 2 == 0 && text.iter().all(|&b| digit(b).is_some())).then_some(Self { text })
    }

    /// 解出来的字节数。
    pub fn len(&self) -> usize {
        self.text.len() / 2
    }

    /// 一个字节也没有。
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// 第 `i` 个字节。
    pub fn get(&self, i: usize) -> Option<u8> {
        let hi = digit(*self.text.get(2 * i)?)? as u8;
        let lo = digit(*self.text.get(2 * i + 1)?)? as u8;
        Some(hi << 4 | lo)
    }

    /// 逐个字节。
    pub fn iter(&self) -> HexIter<'_> {
        HexIter { hex: self, i: 0 }
    }
}

/// [`Hex::iter`] 的迭代器。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HexIter<'a> {
    hex: &'a Hex<'a>,
    i: usize,
}

impl Iterator for HexIter<'_> {
    type Item = u8;

    fn next(&mut self) -> Option<u8> {
        let b = self.hex.get(self.i)?;
        self.i += 1;
        Some(b)
    }
}

impl ExactSizeIterator for HexIter<'_> {
    fn len(&self) -> usize {
        self.hex.len() - self.i
    }
}

/// 把 `data` 写成两位十六进制一字节的文本（小写），写进 `out`；返回写了的字符数，放不下
/// 报 [`Error::NoRoom`]。
pub fn put_hex(data: &[u8], out: &mut [u8]) -> Result<usize, Error> {
    let out = out.get_mut(..2 * data.len()).ok_or(Error::NoRoom)?;
    for (i, &b) in data.iter().enumerate() {
        out[2 * i] = HEX[(b >> 4) as usize];
        out[2 * i + 1] = HEX[(b & 0xf) as usize];
    }
    Ok(2 * data.len())
}

/// `qSupported` 包里 GDB 声明的特性表：冒号之后按分号切开。借用原包，不拷贝。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Features<'a> {
    list: &'a [u8],
}

impl<'a> Features<'a> {
    /// 造一个合法的特性表：空的，或者分号分隔的非空条目。
    fn new(list: &'a [u8]) -> Option<Self> {
        let ok = list.is_empty() || list.split(|&b| b == b';').all(|e| !e.is_empty());
        ok.then_some(Self { list })
    }

    /// 一条条特性。每条是 `名字+`、`名字-` 或 `名字=值`。
    pub fn iter(&self) -> impl Iterator<Item = &'a [u8]> {
        self.list.split(|&b| b == b';').filter(|e| !e.is_empty())
    }

    /// GDB 有没有声明支持 `name`：条目写成 `name+` 或 `name=值` 算支持，`name-` 不算。
    pub fn supports(&self, name: &str) -> bool {
        let n = name.as_bytes();
        self.iter().any(|e| e.len() > n.len() && e.starts_with(n) && matches!(e[n.len()], b'+' | b'='))
    }
}

/// 断点与观察点的种类：`Z`/`z` 包里的类型号。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Point {
    /// `0`：软件断点，把指令换成断点指令。
    Software,
    /// `1`：硬件执行断点。
    Hardware,
    /// `2`：写观察点。
    Write,
    /// `3`：读观察点。
    Read,
    /// `4`：读写观察点。
    Access,
}

impl Point {
    /// 包里的类型号。
    pub const fn code(self) -> u8 {
        match self {
            Point::Software => 0,
            Point::Hardware => 1,
            Point::Write => 2,
            Point::Read => 3,
            Point::Access => 4,
        }
    }

    /// 由类型号反查。
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Point::Software),
            1 => Some(Point::Hardware),
            2 => Some(Point::Write),
            3 => Some(Point::Read),
            4 => Some(Point::Access),
            _ => None,
        }
    }

    /// 观察点命中时停止应答里报它用的键；断点没有。
    const fn watch_key(self) -> Option<&'static [u8]> {
        match self {
            Point::Write => Some(b"watch:"),
            Point::Read => Some(b"rwatch:"),
            Point::Access => Some(b"awatch:"),
            _ => None,
        }
    }
}

/// 命中的数据观察点是哪一种，与 [`Point::Write`]、[`Point::Read`]、[`Point::Access`] 一一对应。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchKind {
    /// 写。
    Write,
    /// 读。
    Read,
    /// 读写。
    Access,
}

impl WatchKind {
    /// 对应的 `Z`/`z` 包类型。
    pub const fn point(self) -> Point {
        match self {
            WatchKind::Write => Point::Write,
            WatchKind::Read => Point::Read,
            WatchKind::Access => Point::Access,
        }
    }
}

/// GDB 发来的一条请求包。数据字段借用原包，不拷贝。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packet<'a> {
    /// `?`：问目标为什么停下。
    WhyHalted,
    /// `g`：读全部寄存器。
    ReadRegs,
    /// `G` 加寄存器块：写全部寄存器。
    WriteRegs {
        /// 寄存器块，按目标描述的次序。
        data: Hex<'a>,
    },
    /// `m addr,len`：读内存。
    ReadMem {
        /// 起始地址。
        addr: u64,
        /// 长度，按可寻址单元计（这里一个单元是一个字节）。
        len: u64,
    },
    /// `M addr,len:XX…`：写内存。
    WriteMem {
        /// 起始地址。
        addr: u64,
        /// 长度。
        len: u64,
        /// 要写的数据，字节数等于 `len`。
        data: Hex<'a>,
    },
    /// `c` 或 `c addr`：继续运行。
    Continue {
        /// 从哪个地址接着跑；`None` 是原地。
        addr: Option<u64>,
    },
    /// BerryOS 调试会话扩展：带线程和停止代数的继续请求。
    ///
    /// 形如 `c[地址];thread:线程;generation:代数`。线程号与代数由会话在
    /// 执行前严格核对；普通 `c` 仍使用当前停止上下文。
    ContinueContext {
        /// 从哪个地址接着跑；`None` 是原地。
        addr: Option<u64>,
        /// 请求继续的线程。
        thread: ThreadId,
        /// 请求方持有的停止代数。
        generation: u64,
    },
    /// `s` 或 `s addr`：单步。
    Step {
        /// 从哪个地址单步；`None` 是原地。
        addr: Option<u64>,
    },
    /// BerryOS 调试会话扩展：带线程和停止代数的单步请求。
    ///
    /// 形如 `s[地址];thread:线程;generation:代数`。
    StepContext {
        /// 从哪个地址单步；`None` 是原地。
        addr: Option<u64>,
        /// 请求单步的线程。
        thread: ThreadId,
        /// 请求方持有的停止代数。
        generation: u64,
    },
    /// `qXfer:features:read:target.xml:offset,length`：读取最小目标描述。
    FeaturesRead {
        /// XML 字节偏移。
        offset: u64,
        /// 本次最多读取的 XML 字节数。
        length: u64,
    },
    /// `D` 或 `D;pid`：分离。
    Detach {
        /// 只分离这一个进程；`None` 是全部分离。
        pid: Option<u64>,
    },
    /// `qSupported` 或 `qSupported:特性…`：互通有无。
    Supported {
        /// GDB 声明的特性。
        features: Features<'a>,
    },
    /// `Z 类型,地址,kind` 或 `z 类型,地址,kind`：插入或删去断点、观察点。
    Breakpoint {
        /// `true` 是插入（`Z`），`false` 是删去（`z`）。
        insert: bool,
        /// 种类。
        point: Point,
        /// 地址。
        addr: u64,
        /// 手册里的 `kind`：观察点是盯几个字节；断点由目标自己解释，通常是断点指令的字节数。
        kind: u64,
    },
}

/// 一段包数据解出来的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parsed<'a> {
    /// 认识且合规的请求。
    Packet(Packet<'a>),
    /// 桩不认识的包——包名不认识，或者 `Z`/`z` 的类型不认识。
    Unsupported,
    /// 包名认识、内容不合规：字段缺、不是十六进制、多出东西。
    Malformed,
}

impl Parsed<'_> {
    /// 这条包没法伺候时该回的应答：不认识的回空包，畸形的回 `E01`；正常的请求返回 `None`。
    pub fn reject(&self) -> Option<Reply<'static>> {
        match self {
            Parsed::Unsupported => Some(Reply::Unsupported),
            Parsed::Malformed => Some(MALFORMED),
            Parsed::Packet(_) => None,
        }
    }
}

/// 解不下去的两种原因，内部用。
enum Bad {
    Unsupported,
    Malformed,
}

fn positive(n: Option<u64>) -> Result<u64, Bad> {
    match n {
        Some(n) if n > 0 => Ok(n),
        _ => Err(Bad::Malformed),
    }
}

fn nonempty_hex(text: &[u8]) -> Result<Hex<'_>, Bad> {
    match Hex::new(text) {
        Some(h) if !h.is_empty() => Ok(h),
        _ => Err(Bad::Malformed),
    }
}

/// 解一条请求包：包名认识而内容不合规是 [`Parsed::Malformed`]，包名不认识是
/// [`Parsed::Unsupported`]。
pub fn parse(data: &[u8]) -> Parsed<'_> {
    match request(data) {
        Ok(p) => Parsed::Packet(p),
        Err(Bad::Unsupported) => Parsed::Unsupported,
        Err(Bad::Malformed) => Parsed::Malformed,
    }
}

fn request(data: &[u8]) -> Result<Packet<'_>, Bad> {
    let Some((&op, rest)) = data.split_first() else {
        return Err(Bad::Unsupported);
    };
    match op {
        b'?' => {
            if !rest.is_empty() {
                return Err(Bad::Malformed);
            }
            Ok(Packet::WhyHalted)
        }
        b'g' => {
            if !rest.is_empty() {
                return Err(Bad::Malformed);
            }
            Ok(Packet::ReadRegs)
        }
        b'G' => Ok(Packet::WriteRegs { data: nonempty_hex(rest)? }),
        b'm' => {
            let (addr, len) = cut(rest, b',').ok_or(Bad::Malformed)?;
            Ok(Packet::ReadMem {
                addr: number(addr).ok_or(Bad::Malformed)?,
                len: positive(number(len))?,
            })
        }
        b'M' => {
            let (head, text) = cut(rest, b':').ok_or(Bad::Malformed)?;
            let (addr, len) = cut(head, b',').ok_or(Bad::Malformed)?;
            let len = positive(number(len))?;
            let data = Hex::new(text).ok_or(Bad::Malformed)?;
            if data.len() as u64 != len {
                return Err(Bad::Malformed);
            }
            Ok(Packet::WriteMem { addr: number(addr).ok_or(Bad::Malformed)?, len, data })
        }
        b'c' => {
            if rest.contains(&b';') {
                let (addr, thread, generation) = tagged_execution(rest)?;
                Ok(Packet::ContinueContext { addr, thread, generation })
            } else {
                Ok(Packet::Continue { addr: optional_addr(rest)? })
            }
        }
        b's' => {
            if rest.contains(&b';') {
                let (addr, thread, generation) = tagged_execution(rest)?;
                Ok(Packet::StepContext { addr, thread, generation })
            } else {
                Ok(Packet::Step { addr: optional_addr(rest)? })
            }
        }
        b'D' => Ok(Packet::Detach {
            pid: match rest {
                [] => None,
                [b';', pid @ ..] => Some(number(pid).ok_or(Bad::Malformed)?),
                _ => return Err(Bad::Malformed),
            },
        }),
        b'q' => {
            if let Some(tail) = rest.strip_prefix(b"Supported") {
                let features = match tail {
                    [] => Features::new(&[]),
                    [b':', list @ ..] => Features::new(list),
                    _ => return Err(Bad::Malformed),
                };
                Ok(Packet::Supported { features: features.ok_or(Bad::Malformed)? })
            } else if let Some(tail) = rest.strip_prefix(b"Xfer:features:read:target.xml:") {
                let (offset, length) = cut(tail, b',').ok_or(Bad::Malformed)?;
                let offset = number(offset).ok_or(Bad::Malformed)?;
                let length = positive(number(length))?;
                Ok(Packet::FeaturesRead { offset, length })
            } else {
                Err(Bad::Unsupported)
            }
        }
        b'Z' | b'z' => {
            let (&code, rest) = rest.split_first().ok_or(Bad::Malformed)?;
            // 手册：不认识的断点、观察点类型回空串
            let point = match code {
                b'0'..=b'4' => Point::from_code(code - b'0').ok_or(Bad::Unsupported)?,
                b'0'..=b'9' => return Err(Bad::Unsupported),
                _ => return Err(Bad::Malformed),
            };
            // 类型号之后是逗号，再是地址、逗号、kind；kind 到包尾为止
            let rest = rest.strip_prefix(b",").ok_or(Bad::Malformed)?;
            let (addr, kind) = cut(rest, b',').ok_or(Bad::Malformed)?;
            Ok(Packet::Breakpoint {
                insert: op == b'Z',
                point,
                addr: number(addr).ok_or(Bad::Malformed)?,
                kind: number(kind).ok_or(Bad::Malformed)?,
            })
        }
        _ => Err(Bad::Unsupported),
    }
}

fn optional_addr(rest: &[u8]) -> Result<Option<u64>, Bad> {
    if rest.is_empty() {
        Ok(None)
    } else {
        number(rest).map(Some).ok_or(Bad::Malformed)
    }
}

/// 解析带线程/代数的继续与单步扩展。
fn tagged_execution(rest: &[u8]) -> Result<(Option<u64>, ThreadId, u64), Bad> {
    let mut fields = rest.split(|&b| b == b';');
    let first = fields.next().ok_or(Bad::Malformed)?;
    let addr = if first.is_empty() {
        None
    } else {
        Some(number(first).ok_or(Bad::Malformed)?)
    };
    let mut thread = None;
    let mut generation = None;
    for field in fields {
        let (name, value) = cut(field, b':')
            .or_else(|| cut(field, b'='))
            .ok_or(Bad::Malformed)?;
        match name {
            b"thread" => {
                if thread.is_some() {
                    return Err(Bad::Malformed);
                }
                thread = Some(parse_thread(value).ok_or(Bad::Malformed)?);
            }
            b"generation" => {
                if generation.is_some() {
                    return Err(Bad::Malformed);
                }
                let value = number(value).ok_or(Bad::Malformed)?;
                if value == 0 {
                    return Err(Bad::Malformed);
                }
                generation = Some(value);
            }
            _ => return Err(Bad::Malformed),
        }
    }
    Ok((addr, thread.ok_or(Bad::Malformed)?, generation.ok_or(Bad::Malformed)?))
}

/// 桩对一条请求的应答（包数据）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply<'a> {
    /// 空包：这条命令桩不支持。
    Unsupported,
    /// `OK`。
    Ok,
    /// `E NN`：出错了，`NN` 是两位十六进制。
    Err(u8),
    /// 调用方现成的包数据：`g`、`m` 等的应答。
    Raw(&'a [u8]),
}

impl Reply<'_> {
    /// 写成包数据放进 `out`，返回写了的字节数；放不下报 [`Error::NoRoom`]。
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Error> {
        let body: &[u8] = match self {
            Reply::Unsupported => &[],
            Reply::Ok => b"OK",
            Reply::Err(n) => {
                let out = out.get_mut(..3).ok_or(Error::NoRoom)?;
                out.copy_from_slice(&[b'E', HEX[(*n >> 4) as usize], HEX[(*n & 0xf) as usize]]);
                return Ok(3);
            }
            Reply::Raw(d) => d,
        };
        let out = out.get_mut(..body.len()).ok_or(Error::NoRoom)?;
        out.copy_from_slice(body);
        Ok(body.len())
    }
}

/// 让目标停下的一类异常——devtools 总体设计契约一条款 1 点名的四类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// 执行到了软件断点指令。
    SwBreak,
    /// 软单步完成；使用陷阱信号但不附加断点原因。
    SingleStep,
    /// 硬件执行断点命中。
    HwBreak,
    /// 数据观察点命中，`addr` 是被访问的数据地址。
    Watch {
        /// 哪一种观察点。
        kind: WatchKind,
        /// 被访问的数据地址。
        addr: u64,
    },
    /// 没人接住的页故障。
    PageFault,
}

/// GDB 在 `qSupported` 里声明了什么支持，桩据此决定停止应答里带不带 `swbreak`、`hwbreak`，
/// 线程号写不写进程号。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Negotiated {
    /// GDB 认 `swbreak` 停止原因。
    pub swbreak: bool,
    /// GDB 认 `hwbreak` 停止原因。
    pub hwbreak: bool,
    /// GDB 开了多进程扩展：线程号写成 `p 进程号.线程号`。
    pub multiprocess: bool,
}

impl Negotiated {
    /// 从 GDB 发来的 `qSupported` 特性表里读出这三样。
    pub fn from_features(features: &Features<'_>) -> Self {
        Self {
            swbreak: features.supports("swbreak"),
            hwbreak: features.supports("hwbreak"),
            multiprocess: features.supports("multiprocess"),
        }
    }
}

/// 停下来的线程。两个号都取正数——协议里 `0` 表示任意、`-1` 表示全部，这里不建模。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadId {
    /// 进程号：多进程扩展开着时才写进包。
    pub pid: Option<u64>,
    /// 线程号。十六进制写进包，不写前导零。
    pub tid: u64,
}

impl ThreadId {
    /// 不带进程号的线程号。
    pub const fn new(tid: u64) -> Self {
        Self { pid: None, tid }
    }

    /// 带进程号的线程号。
    pub const fn process(pid: u64, tid: u64) -> Self {
        Self { pid: Some(pid), tid }
    }
}

/// 停止应答的包数据放得下的字节数：最长的一条是 `T`、两位信号、`thread:`、多进程的线程号
/// （`p` 加两个 64 位数）、`awatch:` 加一个 64 位地址，共 69 字节。
pub const STOP_CAP: usize = 80;

/// 编好的停止应答。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StopReply {
    buf: [u8; STOP_CAP],
    len: usize,
}

impl StopReply {
    /// 把一类异常编成 `T` 包：`T 信号 thread:线程号;停止原因;`。
    ///
    /// 断点与观察点命中报陷阱信号，页故障报页故障的信号。`swbreak`、`hwbreak` 两个停止原因
    /// 只在 GDB 声明认它们时才带（手册：默认不发，GDB 用 `qSupported` 要了才发）；观察点的
    /// 停止原因带着数据地址，不用协商。
    pub fn new(stop: Stop, thread: ThreadId, negotiated: Negotiated) -> Self {
        let mut r = Self { buf: [0; STOP_CAP], len: 0 };
        let sig = match stop {
            Stop::PageFault => SIGSEGV,
            _ => SIGTRAP,
        };
        r.put(&[b'T', HEX[(sig >> 4) as usize], HEX[(sig & 0xf) as usize]]);
        r.put(b"thread:");
        if negotiated.multiprocess {
            if let Some(pid) = thread.pid {
                r.push(b'p');
                r.hex(pid);
                r.push(b'.');
            }
        }
        r.hex(thread.tid);
        r.push(b';');
        match stop {
            Stop::SwBreak if negotiated.swbreak => r.put(b"swbreak:;"),
            Stop::HwBreak if negotiated.hwbreak => r.put(b"hwbreak:;"),
            Stop::Watch { kind, addr } => {
                r.put(kind.point().watch_key().unwrap_or(&[]));
                r.hex(addr);
                r.push(b';');
            }
            _ => {}
        }
        r
    }

    /// 包数据。没有要转义的字符，可以直接交给 [`crate::frame::encode`]。
    pub fn data(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// 写一个字节。容量按最长的一条留足（见 [`STOP_CAP`]）。
    fn push(&mut self, b: u8) {
        self.buf[self.len] = b;
        self.len += 1;
    }

    /// 写一段。
    fn put(&mut self, s: &[u8]) {
        self.buf[self.len..self.len + s.len()].copy_from_slice(s);
        self.len += s.len();
    }

    /// 写一个十六进制数，不写前导零；零写成 `0`。
    fn hex(&mut self, n: u64) {
        let mut digits = [0u8; 16];
        let mut k = 16;
        let mut v = n;
        loop {
            k -= 1;
            digits[k] = HEX[(v & 0xf) as usize];
            v >>= 4;
            if v == 0 {
                break;
            }
        }
        self.put(&digits[k..]);
    }
}

/// 停止应答里的停止原因——`T` 包里认得的三个键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// `swbreak`：执行到了软件断点指令。
    SwBreak,
    /// `hwbreak`：硬件执行断点命中。
    HwBreak,
    /// `watch`、`rwatch`、`awatch`：观察点命中，带着被访问的数据地址。
    Watch {
        /// 哪一种观察点。
        kind: WatchKind,
        /// 被访问的数据地址。
        addr: u64,
    },
}

/// 读出来的停止应答。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StopInfo {
    /// 信号号。
    pub signal: u8,
    /// 停下来的线程；包里没写就是 `None`。
    pub thread: Option<ThreadId>,
    /// 停止原因；只报信号的应答是 `None`。
    pub reason: Option<Reason>,
}

fn watch_kind(key: &[u8]) -> Option<WatchKind> {
    match key {
        b"watch" => Some(WatchKind::Write),
        b"rwatch" => Some(WatchKind::Read),
        b"awatch" => Some(WatchKind::Access),
        _ => None,
    }
}

/// 线程号里的一个号：十六进制的正数。协议里 `0` 表示任意、`-1` 表示全部，这里不建模，读到不认。
fn thread_number(text: &[u8]) -> Option<u64> {
    match number(text) {
        Some(n) if n > 0 => Some(n),
        _ => None,
    }
}

fn parse_thread(text: &[u8]) -> Option<ThreadId> {
    match cut(text, b'.') {
        None => Some(ThreadId { pid: None, tid: thread_number(text)? }),
        Some((pid, tid)) if pid.first() == Some(&b'p') => {
            Some(ThreadId { pid: Some(thread_number(&pid[1..])?), tid: thread_number(tid)? })
        }
        Some(_) => None,
    }
}

/// 记下停止原因；已经有一个了返回 `true`。
fn set_reason(info: &mut StopInfo, reason: Reason) -> bool {
    if info.reason.is_some() {
        return true;
    }
    info.reason = Some(reason);
    false
}

/// 读一条停止应答（`S AA` 或 `T AA n:r;…`）。信号必须恰好两位十六进制；`thread:` 最多一条；
/// 认得的停止原因最多一个；`swbreak`、`hwbreak` 的值必须留空。寄存器对、`core` 与这里
/// 没建模的停止原因读的一方略过。不合规返回 `None`。
pub fn parse_stop(data: &[u8]) -> Option<StopInfo> {
    let (&kind, rest) = data.split_first()?;
    let hi = digit(*rest.first()?)? as u8;
    let lo = digit(*rest.get(1)?)? as u8;
    let mut rest = &rest[2..];
    let mut info = StopInfo { signal: hi << 4 | lo, thread: None, reason: None };
    if kind == b'S' {
        return if rest.is_empty() { Some(info) } else { None };
    }
    if kind != b'T' {
        return None;
    }
    while !rest.is_empty() {
        let (pair, tail) = match cut(rest, b';') {
            Some((pair, tail)) => (pair, tail),
            None => (rest, &[][..]),
        };
        rest = tail;
        let (key, value) = cut(pair, b':')?;
        match key {
            b"" => return None,
            b"thread" => {
                if info.thread.is_some() {
                    return None;
                }
                info.thread = Some(parse_thread(value)?);
            }
            b"swbreak" | b"hwbreak" => {
                let reason = if key == b"swbreak" { Reason::SwBreak } else { Reason::HwBreak };
                if !value.is_empty() || set_reason(&mut info, reason) {
                    return None;
                }
            }
            b"core" => {
                number(value)?;
            }
            _ => {
                if let Some(kind) = watch_kind(key) {
                    let addr = number(value)?;
                    if set_reason(&mut info, Reason::Watch { kind, addr }) {
                        return None;
                    }
                }
                // 其余的键（寄存器对、没建模的停止原因、将来扩的）略过
            }
        }
    }
    Some(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame;
    use std::string::String;
    use std::vec;
    use std::vec::Vec;

    /// 一段包数据整个过一遍帧层（只编帧）。
    fn wire(body: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; frame::CAP * 2 + 8];
        let n = frame::encode(body, &mut out).expect("放得下");
        out.truncate(n);
        out
    }

    fn reply_wire(r: Reply<'_>) -> Vec<u8> {
        let mut body = [0u8; 16];
        let n = r.encode(&mut body).expect("放得下");
        wire(&body[..n])
    }

    fn text(bytes: &[u8]) -> String {
        String::from_utf8(bytes.to_vec()).expect("都是可见字符")
    }

    fn features_of(input: &str) -> Features<'_> {
        match parse(input.as_bytes()) {
            Parsed::Packet(Packet::Supported { features }) => features,
            other => panic!("{input:?} 解成 {other:?}"),
        }
    }

    fn stop_text(stop: Stop, thread: ThreadId, negotiated: Negotiated) -> String {
        text(StopReply::new(stop, thread, negotiated).data())
    }

    /// 把一段字节流喂给收包状态机，收下每个包的数据。
    fn received(bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut d = frame::Decoder::new();
        let mut got = Vec::new();
        d.feed(bytes, |e| {
            if let frame::Event::Packet(p) = e {
                got.push(p.to_vec());
            }
        });
        got
    }

    #[test]
    fn request_packets_parse_into_their_fields() {
        // 三十四个 AArch64 寄存器的块（268 字节）写成 536 个十六进制字符
        let block: Vec<u8> = (0..268u32).map(|i| (i * 7 % 251) as u8).collect();
        let mut g = vec![b'G'];
        g.resize(1 + 536, 0);
        assert_eq!(put_hex(&block, &mut g[1..]), Ok(536));
        let cases = vec![
            (&b"?"[..], Packet::WhyHalted),
            (&b"g"[..], Packet::ReadRegs),
            (&b"m1000,40"[..], Packet::ReadMem { addr: 0x1000, len: 0x40 }),
            (&b"m0,1"[..], Packet::ReadMem { addr: 0, len: 1 }),
            (&b"mFFFFFFFFFFFFFFFF,1"[..], Packet::ReadMem { addr: u64::MAX, len: 1 }),
            (&b"M1000,4:deadbeef"[..], Packet::WriteMem { addr: 0x1000, len: 4, data: Hex::new(b"deadbeef").unwrap() }),
            (&b"M1a,2:BEef"[..], Packet::WriteMem { addr: 0x1a, len: 2, data: Hex::new(b"BEef").unwrap() }),
            (&b"c"[..], Packet::Continue { addr: None }),
            (&b"c80001000"[..], Packet::Continue { addr: Some(0x8000_1000) }),
            (&b"c;thread:2;generation:3"[..], Packet::ContinueContext { addr: None, thread: ThreadId::new(2), generation: 3 }),
            (&b"s1c;thread:p2.3;generation=4"[..], Packet::StepContext { addr: Some(0x1c), thread: ThreadId::process(2, 3), generation: 4 }),
            (&b"s"[..], Packet::Step { addr: None }),
            (&b"s1c"[..], Packet::Step { addr: Some(0x1c) }),
            (&b"D"[..], Packet::Detach { pid: None }),
            (&b"D;1a"[..], Packet::Detach { pid: Some(0x1a) }),
            (&b"Z0,400800,4"[..], Packet::Breakpoint { insert: true, point: Point::Software, addr: 0x400800, kind: 4 }),
            (&b"z0,400800,4"[..], Packet::Breakpoint { insert: false, point: Point::Software, addr: 0x400800, kind: 4 }),
            (&b"Z1,400800,4"[..], Packet::Breakpoint { insert: true, point: Point::Hardware, addr: 0x400800, kind: 4 }),
            (&b"Z2,401000,8"[..], Packet::Breakpoint { insert: true, point: Point::Write, addr: 0x401000, kind: 8 }),
            (&b"z3,401000,4"[..], Packet::Breakpoint { insert: false, point: Point::Read, addr: 0x401000, kind: 4 }),
            (&b"Z4,401000,2"[..], Packet::Breakpoint { insert: true, point: Point::Access, addr: 0x401000, kind: 2 }),
            (&b"Z0,400800,0"[..], Packet::Breakpoint { insert: true, point: Point::Software, addr: 0x400800, kind: 0 }),
            (&b"Z0,0,0"[..], Packet::Breakpoint { insert: true, point: Point::Software, addr: 0, kind: 0 }),
            (&b"qXfer:features:read:target.xml:10,20"[..], Packet::FeaturesRead { offset: 0x10, length: 0x20 }),
        ];
        for (input, want) in &cases {
            assert_eq!(parse(input), Parsed::Packet(*want), "{:?}", text(input));
            assert_eq!(parse(input).reject(), None);
        }
        let Parsed::Packet(Packet::WriteRegs { data }) = parse(&g) else { panic!("G 包要解成写寄存器") };
        assert_eq!((data.len(), data.is_empty()), (268, false));
        assert!(data.iter().eq(block.iter().copied()), "十六进制逐字节解回原块");
        assert_eq!((data.get(0), data.get(267), data.get(268)), (Some(0), Some(block[267]), None));
        // 十六进制不分大小写
        assert_eq!(parse(b"m1A,4"), Parsed::Packet(Packet::ReadMem { addr: 0x1a, len: 4 }));
        assert_eq!(
            parse(b"Z0,4a,4"),
            Parsed::Packet(Packet::Breakpoint { insert: true, point: Point::Software, addr: 0x4a, kind: 4 })
        );
        // 零拷贝：数据借用原包，不是拷贝（`M1000,4:` 是八个字符，数据从下标 8 起）
        let input = &b"M1000,4:deadbeef"[..];
        let Parsed::Packet(Packet::WriteMem { data, .. }) = parse(input) else { panic!() };
        assert_eq!(data.text.as_ptr(), input[8..].as_ptr());
        assert_eq!(text(data.text), "deadbeef");
    }

    #[test]
    fn malformed_requests_are_told_from_unsupported_ones() {
        let bad = [
            "?x", "?;", "gx", "G", "Gxyz", "Gabc", "G0", "G00z0", "m", "m1", "m1,", "m,4", "m1,4,5", "m1,0", "m1,x", "m,", "m1 4",
            "m1,10000000000000000", "m10000000000000000,4", "M1,4:deadbee", "M1,4:deadbeeff0", "M1,4", "M1,0:", "M1,2", "M1,x:beef",
            "M1,2:", "M1,2:bexf", "M:,2:beef", "cx", "s;", "c;", "s0x1", "D1", "D;", "D;x", "D;1a;1b", "D;10000000000000000", "D 1",
            "qSupported junk", "qSupported:;", "qSupported:a;;b", "qSupported:swbreak+;", "Z", "Z0", "z", "Z0junk,1,4", "Zjunk", "Z0,1",
            "Z0,1,", "Z0,1,4,9", "Z0,1,4;5:1", "Zx,1,4", "Z0,,4", "Z0,1,x", "Z0,1,10000000000000000",
        ];
        for input in bad {
            assert_eq!(parse(input.as_bytes()), Parsed::Malformed, "{input:?}");
        }
        // 不认识的包：包名不认识，或者 Z/z 的类型不认识（手册：回空串）
        let unknown = [
            "", "k", "vCont;c", "vMustReplyEmpty", "q", "qXfer:features:read:target.xml", "QStartNoAckMode", "Hg0", "p a",
            "C05", "S05", "Z5,1,4", "z9,1,4",
        ];
        for input in unknown {
            assert_eq!(parse(input.as_bytes()), Parsed::Unsupported, "{input:?}");
        }
    }

    #[test]
    fn reject_shapes_are_the_empty_packet_ok_and_an_error() {
        // 期望值手算：空包的校验和是 00；OK 是 0x4f 加 0x4b，得 9a；E01 是 0x45 加 0x30 加
        // 0x31，得 a6；E26 是 0x45 加 0x32 加 0x36，得 ad；Eff 是 0x45 加两个 0x66，得 11
        assert_eq!(reply_wire(Reply::Unsupported), b"$#00");
        assert_eq!(reply_wire(Reply::Ok), b"$OK#9a");
        assert_eq!(reply_wire(MALFORMED), b"$E01#a6");
        assert_eq!(reply_wire(Reply::Err(0x26)), b"$E26#ad");
        assert_eq!(reply_wire(Reply::Err(0xff)), b"$Eff#11");
        assert_eq!(reply_wire(Reply::Raw(b"deadbeef")), wire(b"deadbeef"));
        // 拒包形态落到解析结果上
        assert_eq!(parse(b"k").reject(), Some(Reply::Unsupported));
        assert_eq!(parse(b"Z5,1,4").reject(), Some(Reply::Unsupported));
        assert_eq!(parse(b"m1,x").reject(), Some(MALFORMED));
        assert_eq!(parse(b"?").reject(), None);
        // 两种拒包过一遍帧层，读回来还是那两段包数据
        assert_eq!(received(&reply_wire(Reply::Unsupported)), vec![vec![]]);
        assert_eq!(received(&reply_wire(MALFORMED)), vec![b"E01".to_vec()]);
        // 放不下
        assert_eq!(Reply::Err(1).encode(&mut [0u8; 2]), Err(Error::NoRoom));
        assert_eq!(Reply::Ok.encode(&mut [0u8; 1]), Err(Error::NoRoom));
        assert_eq!(Reply::Raw(b"ab").encode(&mut [0u8; 1]), Err(Error::NoRoom));
        assert_eq!(Reply::Unsupported.encode(&mut []), Ok(0));
        assert_eq!(put_hex(&[0u8; 3], &mut [0u8; 5]), Err(Error::NoRoom));
        let mut small = [0u8; 5];
        assert_eq!(put_hex(&[0xde, 0xad], &mut small), Ok(4));
        assert_eq!(&small[..4], b"dead");
        assert_eq!(put_hex(b"", &mut []), Ok(0));
    }

    #[test]
    fn supported_features_drive_the_negotiation() {
        assert_eq!(features_of("qSupported").iter().count(), 0);
        assert_eq!(features_of("qSupported:").iter().count(), 0);
        let f = features_of("qSupported:multiprocess+;xmlRegisters=i386;swbreak+");
        let names: Vec<String> = f.iter().map(text).collect();
        assert_eq!(names, ["multiprocess+", "xmlRegisters=i386", "swbreak+"]);
        assert_eq!(
            Negotiated::from_features(&f),
            Negotiated { swbreak: true, hwbreak: false, multiprocess: true }
        );
        assert_eq!(Negotiated::from_features(&features_of("qSupported")), Negotiated::default());
        // `名字-` 是不支持；值特性写 `名字=值`；名字只差后缀的不算
        let f = features_of("qSupported:hwbreak-;xmlRegisters=aarch64;swbreak+");
        assert_eq!(
            (f.supports("hwbreak"), f.supports("xmlRegisters"), f.supports("swbreak"), f.supports("swbre"), f.supports("sw")),
            (false, true, true, false, false)
        );
        let f = features_of("qSupported:swbreak+;hwbreak+");
        assert_eq!(Negotiated::from_features(&f), Negotiated { swbreak: true, hwbreak: true, multiprocess: false });
        // 光秃秃的名字不是三种写法里的任何一种，不算声明了支持
        assert!(!features_of("qSupported:swbreak").supports("swbreak"));
        assert!(!features_of("qSupported:swbreak").supports("sw"));
    }

    #[test]
    fn point_codes_are_the_manuals_type_numbers() {
        let codes = [
            (Point::Software, 0u8, "软件断点"),
            (Point::Hardware, 1, "硬件执行断点"),
            (Point::Write, 2, "写观察点"),
            (Point::Read, 3, "读观察点"),
            (Point::Access, 4, "读写观察点"),
        ];
        for (point, code, name) in codes {
            assert_eq!(point.code(), code, "{name}");
            assert_eq!(Point::from_code(code), Some(point), "{name}");
        }
        assert_eq!(Point::from_code(5), None);
        assert_eq!(WatchKind::Write.point(), Point::Write);
        assert_eq!(WatchKind::Read.point(), Point::Read);
        assert_eq!(WatchKind::Access.point(), Point::Access);
    }

    #[test]
    fn no_input_of_four_bytes_can_panic_the_parsers() {
        // 字母表里放进包名、分隔符、十六进制、线程号前缀与应答符；穷举到四字节
        const ALPHABET: &[u8] = b"?gGmMcCsDqZz019fx,:;.p-+STw";
        let mut tried = 0usize;
        let mut parsed = 0usize;
        for len in 0..=4usize {
            for mut code in 0..ALPHABET.len().pow(len as u32) {
                let mut input = [0u8; 4];
                for b in &mut input[..len] {
                    *b = ALPHABET[code % ALPHABET.len()];
                    code /= ALPHABET.len();
                }
                let input = &input[..len];
                let outcome = parse(input);
                if let Parsed::Packet(p) = outcome {
                    parsed += 1;
                    // 解得出来的每一条，它的拒包与协商都要走得通
                    if let Packet::Supported { features } = p {
                        let _ = Negotiated::from_features(&features);
                        for e in features.iter() {
                            assert!(!e.is_empty());
                        }
                    }
                }
                assert_eq!(outcome.reject().is_some(), !matches!(outcome, Parsed::Packet(_)));
                let mut body = [0u8; 4];
                let _ = outcome.reject().map(|r| r.encode(&mut body));
                let _ = parse_stop(input);
                tried += 1;
            }
        }
        assert_eq!(tried, (0..=4usize).map(|l| ALPHABET.len().pow(l as u32)).sum::<usize>());
        assert!(parsed > 100, "穷举里有够多的输入解得出来，才不是白跑：{parsed}");
    }

    #[test]
    fn stop_replies_follow_the_manuals_t_shape() {
        let t2 = ThreadId::new(2);
        let off = Negotiated::default();
        let on = Negotiated { swbreak: true, hwbreak: true, multiprocess: false };
        // 期望值照手册的模板 `T AA n:r;…` 手写
        assert_eq!(stop_text(Stop::SwBreak, t2, off), "T05thread:2;", "没协商就只报陷阱信号");
        assert_eq!(stop_text(Stop::SwBreak, t2, on), "T05thread:2;swbreak:;");
        assert_eq!(stop_text(Stop::HwBreak, t2, off), "T05thread:2;");
        assert_eq!(stop_text(Stop::HwBreak, t2, on), "T05thread:2;hwbreak:;");
        // 只协商了一半：没协商的那一种不带停止原因
        assert_eq!(stop_text(Stop::HwBreak, t2, Negotiated { swbreak: true, ..off }), "T05thread:2;");
        assert_eq!(stop_text(Stop::SwBreak, t2, Negotiated { hwbreak: true, ..off }), "T05thread:2;");
        // 观察点不用协商，三种各带数据地址（十六进制，不写前导零）
        assert_eq!(stop_text(Stop::Watch { kind: WatchKind::Write, addr: 0x8000_1234 }, t2, off), "T05thread:2;watch:80001234;");
        assert_eq!(stop_text(Stop::Watch { kind: WatchKind::Read, addr: 0x8000_1234 }, t2, off), "T05thread:2;rwatch:80001234;");
        assert_eq!(stop_text(Stop::Watch { kind: WatchKind::Access, addr: 0x8000_1234 }, t2, off), "T05thread:2;awatch:80001234;");
        assert_eq!(stop_text(Stop::Watch { kind: WatchKind::Write, addr: 0 }, t2, off), "T05thread:2;watch:0;");
        assert_eq!(
            stop_text(Stop::Watch { kind: WatchKind::Write, addr: u64::MAX }, t2, off),
            "T05thread:2;watch:ffffffffffffffff;"
        );
        // 页故障：只报信号。信号号在包里是两位十六进制，11 写出来是 0b
        assert_eq!(stop_text(Stop::PageFault, t2, on), "T0bthread:2;");
        assert_eq!(stop_text(Stop::PageFault, t2, off), "T0bthread:2;");
        // 线程号是十六进制；多进程扩展开着才写进程号
        assert_eq!(stop_text(Stop::PageFault, ThreadId::new(0x1a), off), "T0bthread:1a;");
        let pt = ThreadId::process(0x1a, 0x2b);
        assert_eq!(stop_text(Stop::PageFault, pt, Negotiated { multiprocess: true, ..off }), "T0bthread:p1a.2b;");
        assert_eq!(stop_text(Stop::PageFault, pt, off), "T0bthread:2b;", "没开多进程就不写进程号");
        // 最长的一条（多进程、两个号与地址都是 64 位）也放得下
        let longest = stop_text(
            Stop::Watch { kind: WatchKind::Access, addr: u64::MAX },
            ThreadId::process(u64::MAX, u64::MAX),
            Negotiated { multiprocess: true, ..on },
        );
        assert_eq!(longest, "T05thread:pffffffffffffffff.ffffffffffffffff;awatch:ffffffffffffffff;");
        assert_eq!(longest.len(), 69);
        assert!(longest.len() <= STOP_CAP);
    }

    #[test]
    fn stop_replies_round_trip_through_the_frame_layer_in_three_shapes() {
        let t = ThreadId::new(7);
        let on = Negotiated { swbreak: true, hwbreak: true, multiprocess: false };
        // 三类形：只报信号、带断点原因、带观察点原因；四类异常都在里面。信号号按包里的十六进制读
        let cases = [
            (Stop::PageFault, on, 0x0b, None),
            (Stop::SwBreak, Negotiated::default(), 0x05, None),
            (Stop::SwBreak, on, 0x05, Some(Reason::SwBreak)),
            (Stop::HwBreak, on, 0x05, Some(Reason::HwBreak)),
            (
                Stop::Watch { kind: WatchKind::Write, addr: 0x8000_1000 },
                on,
                0x05,
                Some(Reason::Watch { kind: WatchKind::Write, addr: 0x8000_1000 }),
            ),
            (Stop::Watch { kind: WatchKind::Read, addr: 0x1c }, on, 0x05, Some(Reason::Watch { kind: WatchKind::Read, addr: 0x1c })),
            (Stop::Watch { kind: WatchKind::Access, addr: 0 }, on, 0x05, Some(Reason::Watch { kind: WatchKind::Access, addr: 0 })),
        ];
        for (stop, negotiated, signal, reason) in cases {
            // 编成包数据，再过一遍帧层：编帧、逐字节收包
            let reply = StopReply::new(stop, t, negotiated);
            let got = received(&wire(reply.data()));
            assert_eq!(got, vec![reply.data().to_vec()], "{stop:?}：帧层原样送到");
            assert_eq!(parse_stop(&got[0]), Some(StopInfo { signal, thread: Some(t), reason }), "{stop:?}");
        }
        // 多进程的线程号也原样读回
        let pt = ThreadId::process(0x1a, 0x2b);
        let reply = StopReply::new(Stop::HwBreak, pt, Negotiated { multiprocess: true, ..on });
        assert_eq!(
            parse_stop(reply.data()),
            Some(StopInfo { signal: 0x05, thread: Some(pt), reason: Some(Reason::HwBreak) })
        );
    }

    #[test]
    fn malformed_stop_replies_are_rejected() {
        let bad = [
            "", "S", "S5", "S05x", "S005", "S05thread:1;", "X05thread:1;", "U05thread:1;", "T", "T0", "T5thread:1;",
            "T0zthread:1;", "T05thread:", "T05thread:x;", "T05thread:p1.;", "T05thread:p.;1", "T05thread:1.2;", "T05thread:0;",
            "T05thread:-1;", "T05thread:p0.1;", "T05thread:p1.0;",
            "T05thread:1;thread:2;", "T05:1;", "T05thread 1;", "T05swbreak:5;", "T05hwbreak:1;", "T05swbreak:;hwbreak:;",
            "T05swbreak:;watch:1000;", "T05watch:1;rwatch:2;", "T05watch:1;awatch:2;", "T05watch:;", "T05watch:xyz;",
            "T05watch:10000000000000000;", "T05core:zz;", "T05thread:1;07", "T05thread:1;:1;",
        ];
        for input in bad {
            assert_eq!(parse_stop(input.as_bytes()), None, "{input:?}");
        }
    }

    #[test]
    fn stop_reply_reader_skips_what_it_does_not_model() {
        let bare = StopInfo { signal: 5, thread: None, reason: None };
        // 只报信号的两种写法
        assert_eq!(parse_stop(b"S05"), Some(bare));
        assert_eq!(parse_stop(b"T05"), Some(bare));
        assert_eq!(parse_stop(b"T0A"), Some(StopInfo { signal: 10, ..bare }), "十六进制不分大小写");
        // 最后一个分号可省
        let sw = StopInfo { signal: 5, thread: Some(ThreadId::new(0x1c)), reason: Some(Reason::SwBreak) };
        assert_eq!(parse_stop(b"T05thread:1c;swbreak:;"), Some(sw));
        assert_eq!(parse_stop(b"T05thread:1c;swbreak:"), Some(sw));
        // 寄存器对、core、多进程的线程号
        assert_eq!(
            parse_stop(b"T0514:0102030405060708;thread:p1.2;core:3;swbreak:;20:0000000000000840"),
            Some(StopInfo { signal: 5, thread: Some(ThreadId::process(1, 2)), reason: Some(Reason::SwBreak) })
        );
        // 寄存器值里可以有 x：寄存器对读的一方不核值
        assert_eq!(parse_stop(b"T0514:xxxxxxxxxxxxxxxx;"), Some(bare));
        // 别处定义的停止原因与不认识的键：略过
        let t1 = StopInfo { signal: 5, thread: Some(ThreadId::new(1)), reason: None };
        assert_eq!(parse_stop(b"T05thread:1;fork:p1.4;"), Some(t1));
        assert_eq!(parse_stop(b"T05thread:1;library:;"), Some(t1));
        assert_eq!(parse_stop(b"T05thread:1;WATCH:1;"), Some(t1), "键分大小写");
        assert_eq!(parse_stop(b"T05thread:1;replaylog:begin;"), Some(t1));
    }
}
