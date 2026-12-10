//! Op-Log：操作日志、按水位的差量与二进制编解码。布局（草案 v1、非冻结面）写在 crate
//! 头注里，这里只有编解码与日志两件事。

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use crate::{LwwSet, OrSet, ReplicaId, Stamp, TextSeq};

/// 一条消息起头的魔数（`BO`）。
pub const MAGIC: [u8; 2] = [0x42, 0x4f];

/// 消息头的版本字节。布局一改就升版，旧版本的消息按头拒。
pub const VERSION: u8 = 1;

/// 一个元素的字节数上限。
pub const MAX_ELEM: usize = 4096;

/// 一条删除操作最多带的令牌数。
pub const MAX_TOKENS: usize = 4096;

const TAG_LWW_INSERT: u8 = 0x01;
const TAG_LWW_REMOVE: u8 = 0x02;
const TAG_OR_INSERT: u8 = 0x03;
const TAG_OR_REMOVE: u8 = 0x04;
const TAG_TEXT_INSERT: u8 = 0x05;
const TAG_TEXT_REMOVE: u8 = 0x06;

/// 一笔操作。集合两型的元素是调用方自定的字节串；`stamp` 既是这枚操作的标识，也是它
/// 在发起副本内的序号（水位按它算）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op<'a> {
    /// LWW 集合加一个元素。
    LwwInsert {
        /// 这笔加的戳。
        stamp: Stamp,
        /// 元素。
        elem: &'a [u8],
    },
    /// LWW 集合删一个元素。
    LwwRemove {
        /// 这笔删的戳。
        stamp: Stamp,
        /// 元素。
        elem: &'a [u8],
    },
    /// OR-Set 加一个元素，立一枚新令牌（就是 `stamp`）。
    OrInsert {
        /// 这笔加的戳。
        stamp: Stamp,
        /// 元素。
        elem: &'a [u8],
    },
    /// OR-Set 删一个元素：`tokens` 是这笔删观察到的令牌（`OrSet::remove` 的返回值）。
    OrRemove {
        /// 这笔删自己的戳。
        stamp: Stamp,
        /// 元素。
        elem: &'a [u8],
        /// 被删的令牌。
        tokens: Tokens<'a>,
    },
    /// 文本插入一个字符：插在 `origin` 之后（`None` 是开头）。
    TextInsert {
        /// 这笔插入的戳，也是这枚原子的戳。
        stamp: Stamp,
        /// 前驱。
        origin: Option<Stamp>,
        /// 字符。
        ch: char,
    },
    /// 文本删一枚原子（打墓碑）。
    TextRemove {
        /// 这笔删自己的戳。
        stamp: Stamp,
        /// 被删原子的戳。
        target: Stamp,
    },
}

impl Op<'_> {
    /// 这笔操作的戳。
    pub fn stamp(&self) -> Stamp {
        match *self {
            Op::LwwInsert { stamp, .. }
            | Op::LwwRemove { stamp, .. }
            | Op::OrInsert { stamp, .. }
            | Op::OrRemove { stamp, .. }
            | Op::TextInsert { stamp, .. }
            | Op::TextRemove { stamp, .. } => stamp,
        }
    }
}

/// 一条 OR-Set 删除操作带的令牌：借自消息字节，逐个读出。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tokens<'a>(&'a [u8]);

impl<'a> Tokens<'a> {
    /// 令牌的个数。
    pub fn len(&self) -> usize {
        self.0.len() / 12
    }

    /// 是否没有令牌。
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 第 `i` 枚令牌。
    pub fn get(&self, i: usize) -> Option<Stamp> {
        let mut at = 0;
        read_stamp(self.0.get(i * 12..)?, &mut at)
    }

    /// 把一串令牌按线上的形写进 `out`（每枚十二字节），返回盖在刚写进去那段上的视图——
    /// 本地记一笔 OR-Set 删除时这样备好令牌。
    pub fn pack(stamps: &[Stamp], out: &'a mut Vec<u8>) -> Tokens<'a> {
        let start = out.len();
        for &t in stamps {
            put_stamp(t, out);
        }
        Tokens(&out[start..])
    }
}

impl<'a> IntoIterator for Tokens<'a> {
    type Item = Stamp;
    type IntoIter = TokenIter<'a>;

    fn into_iter(self) -> TokenIter<'a> {
        TokenIter { rest: self.0 }
    }
}

/// 令牌的迭代器。
#[derive(Clone, Debug)]
pub struct TokenIter<'a> {
    rest: &'a [u8],
}

impl<'a> Iterator for TokenIter<'a> {
    type Item = Stamp;

    fn next(&mut self) -> Option<Stamp> {
        if self.rest.len() < 12 {
            return None;
        }
        let (head, tail) = self.rest.split_at(12);
        self.rest = tail;
        read_stamp(head, &mut 0)
    }
}

/// 消息不合约时的拒因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Malformed {
    /// 消息短于消息头，或起头的魔数、版本不对。
    BadHeader,
    /// 记录在半截断了。
    Truncated,
    /// 不认识的操作类型。
    UnknownKind(u8),
    /// 元素长度或令牌数越过上限。
    TooLarge,
    /// 字符不是合法的 Unicode 码点。
    BadChar,
    /// 文本插入的「有没有前驱」一位不是 0 或 1。
    BadOrigin,
}

/// 水位：每个副本已见的最大序号（时间戳）。不在表里的副本等于一件都没见过。
pub type Watermark = BTreeMap<ReplicaId, u64>;

fn put<const N: usize>(bytes: [u8; N], out: &mut Vec<u8>) {
    out.extend_from_slice(&bytes);
}

fn put_stamp(stamp: Stamp, out: &mut Vec<u8>) {
    put(stamp.replica.0.to_le_bytes(), out);
    put(stamp.ts.to_le_bytes(), out);
}

/// 把一笔操作编成一条记录，追加到 `out`。元素或令牌越界时拒，`out` 不动。
pub fn encode_op(op: &Op<'_>, out: &mut Vec<u8>) -> Result<(), Malformed> {
    let tag = match op {
        Op::LwwInsert { .. } => TAG_LWW_INSERT,
        Op::LwwRemove { .. } => TAG_LWW_REMOVE,
        Op::OrInsert { .. } => TAG_OR_INSERT,
        Op::OrRemove { .. } => TAG_OR_REMOVE,
        Op::TextInsert { .. } => TAG_TEXT_INSERT,
        Op::TextRemove { .. } => TAG_TEXT_REMOVE,
    };
    let stamp = op.stamp();
    match op {
        Op::LwwInsert { elem, .. } | Op::LwwRemove { elem, .. } | Op::OrInsert { elem, .. } => {
            if elem.len() > MAX_ELEM {
                return Err(Malformed::TooLarge);
            }
            put([tag], out);
            put_stamp(stamp, out);
            put((elem.len() as u16).to_le_bytes(), out);
            out.extend_from_slice(elem);
        }
        Op::OrRemove { elem, tokens, .. } => {
            if elem.len() > MAX_ELEM || tokens.len() > MAX_TOKENS {
                return Err(Malformed::TooLarge);
            }
            put([tag], out);
            put_stamp(stamp, out);
            put((elem.len() as u16).to_le_bytes(), out);
            out.extend_from_slice(elem);
            put((tokens.len() as u16).to_le_bytes(), out);
            for t in *tokens {
                put_stamp(t, out);
            }
        }
        Op::TextInsert { origin, ch, .. } => {
            put([tag], out);
            put_stamp(stamp, out);
            put([u8::from(origin.is_some())], out);
            if let Some(o) = origin {
                put_stamp(*o, out);
            }
            put((*ch as u32).to_le_bytes(), out);
        }
        Op::TextRemove { target, .. } => {
            put([tag], out);
            put_stamp(stamp, out);
            put_stamp(*target, out);
        }
    }
    Ok(())
}

fn take<const N: usize>(b: &[u8], at: &mut usize) -> Result<[u8; N], Malformed> {
    let s = b.get(*at..*at + N).ok_or(Malformed::Truncated)?;
    *at += N;
    let mut a = [0u8; N];
    a.copy_from_slice(s);
    Ok(a)
}

fn take_u16(b: &[u8], at: &mut usize) -> Result<u16, Malformed> {
    Ok(u16::from_le_bytes(take::<2>(b, at)?))
}

fn take_u32(b: &[u8], at: &mut usize) -> Result<u32, Malformed> {
    Ok(u32::from_le_bytes(take::<4>(b, at)?))
}

fn take_u64(b: &[u8], at: &mut usize) -> Result<u64, Malformed> {
    Ok(u64::from_le_bytes(take::<8>(b, at)?))
}

fn read_stamp(b: &[u8], at: &mut usize) -> Option<Stamp> {
    let replica = take_u32(b, at).ok()?;
    let ts = take_u64(b, at).ok()?;
    Some(Stamp::new(ReplicaId(replica), ts))
}

fn take_elem<'a>(b: &'a [u8], at: &mut usize) -> Result<&'a [u8], Malformed> {
    let len = take_u16(b, at)? as usize;
    if len > MAX_ELEM {
        return Err(Malformed::TooLarge);
    }
    let end = *at + len;
    let s = b.get(*at..end).ok_or(Malformed::Truncated)?;
    *at = end;
    Ok(s)
}

/// 解一条记录。→（借自 `b` 的操作，这条记录用了几个字节）。
fn decode_one(b: &[u8]) -> Result<(Op<'_>, usize), Malformed> {
    let mut i = 0;
    let tag = take::<1>(b, &mut i)?[0];
    let stamp = read_stamp(b, &mut i).ok_or(Malformed::Truncated)?;
    let op = match tag {
        TAG_LWW_INSERT | TAG_LWW_REMOVE | TAG_OR_INSERT => {
            let elem = take_elem(b, &mut i)?;
            match tag {
                TAG_LWW_INSERT => Op::LwwInsert { stamp, elem },
                TAG_LWW_REMOVE => Op::LwwRemove { stamp, elem },
                _ => Op::OrInsert { stamp, elem },
            }
        }
        TAG_OR_REMOVE => {
            let elem = take_elem(b, &mut i)?;
            let n = take_u16(b, &mut i)? as usize;
            if n > MAX_TOKENS {
                return Err(Malformed::TooLarge);
            }
            let end = i + n * 12;
            let tokens = b.get(i..end).ok_or(Malformed::Truncated)?;
            i = end;
            Op::OrRemove { stamp, elem, tokens: Tokens(tokens) }
        }
        TAG_TEXT_INSERT => {
            let has_origin = match take::<1>(b, &mut i)?[0] {
                0 => false,
                1 => true,
                _ => return Err(Malformed::BadOrigin),
            };
            let origin = if has_origin { read_stamp(b, &mut i) } else { None };
            if has_origin && origin.is_none() {
                return Err(Malformed::Truncated);
            }
            let ch = char::from_u32(take_u32(b, &mut i)?).ok_or(Malformed::BadChar)?;
            Op::TextInsert { stamp, origin, ch }
        }
        TAG_TEXT_REMOVE => {
            let target = read_stamp(b, &mut i).ok_or(Malformed::Truncated)?;
            Op::TextRemove { stamp, target }
        }
        other => return Err(Malformed::UnknownKind(other)),
    };
    Ok((op, i))
}

/// 写消息头：魔数加版本。
pub fn header(out: &mut Vec<u8>) {
    out.extend_from_slice(&MAGIC);
    out.push(VERSION);
}

/// 校验消息头，得到逐条读记录的读取器。记录借自 `msg` 的字节，不拷贝。
pub fn parse(msg: &[u8]) -> Result<Records<'_>, Malformed> {
    match msg.get(..3) {
        Some([m0, m1, v]) if [*m0, *m1] == MAGIC && *v == VERSION => Ok(Records { rest: &msg[3..] }),
        _ => Err(Malformed::BadHeader),
    }
}

/// 记录的读取器：每次给出一条操作，或者第一条坏记录的拒因（出了错就停，后面的记录
/// 不可信）。
#[derive(Clone, Debug)]
pub struct Records<'a> {
    rest: &'a [u8],
}

impl<'a> Iterator for Records<'a> {
    type Item = Result<Op<'a>, Malformed>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        match decode_one(self.rest) {
            Ok((op, used)) => {
                self.rest = &self.rest[used..];
                Some(Ok(op))
            }
            Err(e) => {
                self.rest = &[];
                Some(Err(e))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    offset: u32,
    len: u32,
    stamp: Stamp,
}

/// 操作日志：三型的操作首尾相接地存着，每个副本各记一个水位。同一副本的序号要
/// 递增着来——序号不大于已见的操作（重复或迟到）不记。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpLog {
    buf: Vec<u8>,
    index: Vec<Entry>,
    mark: Watermark,
}

impl OpLog {
    /// 空日志。
    pub fn new() -> Self {
        Self::default()
    }

    /// 记一笔操作（本地的或收到的）。重复或迟到的不记，返回 `Ok(false)`；元素或令牌
    /// 越界时拒，日志不动。
    pub fn record(&mut self, op: &Op<'_>) -> Result<bool, Malformed> {
        let stamp = op.stamp();
        if !self.is_new(stamp) {
            return Ok(false);
        }
        let start = self.buf.len();
        encode_op(op, &mut self.buf)?;
        let offset = u32::try_from(start).map_err(|_| Malformed::TooLarge)?;
        let len = u32::try_from(self.buf.len() - start).map_err(|_| Malformed::TooLarge)?;
        self.index.push(Entry { offset, len, stamp });
        self.mark.insert(stamp.replica, stamp.ts);
        Ok(true)
    }

    /// 收一条消息：逐条记录，重复或迟到的不记。返回新记下的条数。消息畸形时拒并
    /// 返回拒因——拒之前已经记下的那些留在日志里。
    pub fn ingest(&mut self, msg: &[u8]) -> Result<usize, Malformed> {
        let mut n = 0;
        for item in parse(msg)? {
            n += usize::from(self.record(&item?)?);
        }
        Ok(n)
    }

    /// 给对端的差量：对端水位之外的操作，按记录次序编成一条消息。
    pub fn delta(&self, known: &Watermark) -> Vec<u8> {
        let mut out = Vec::new();
        header(&mut out);
        for e in &self.index {
            let seen = known.get(&e.stamp.replica).copied();
            if seen.map_or(true, |k| e.stamp.ts > k) {
                let (a, b) = (e.offset as usize, (e.offset + e.len) as usize);
                out.extend_from_slice(&self.buf[a..b]);
            }
        }
        out
    }

    /// 全量消息：对端一件都没见过时的差量。
    pub fn full(&self) -> Vec<u8> {
        self.delta(&Watermark::new())
    }

    /// 本日志的水位。
    pub fn watermark(&self) -> &Watermark {
        &self.mark
    }

    /// 按记录次序读本日志的操作。
    pub fn iter(&self) -> impl Iterator<Item = Op<'_>> + '_ {
        self.index.iter().map(|e| {
            let (a, b) = (e.offset as usize, (e.offset + e.len) as usize);
            decode_one(&self.buf[a..b]).expect("日志里的记录都是自己编的").0
        })
    }

    /// 记录的条数。
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// 是否没有记录。
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    fn is_new(&self, stamp: Stamp) -> bool {
        match self.mark.get(&stamp.replica) {
            None => true,
            Some(&seen) => stamp.ts > seen,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Pending {
    TextInsert { stamp: Stamp, origin: Option<Stamp>, ch: char },
    TextRemove { stamp: Stamp, target: Stamp },
}

/// 一份副本上的三型状态，外加挂起的文本操作。前驱或被删的原子还没到时，文本操作先
/// 挂着，每落成一笔操作就重试一遍——所以日志里的操作以任何次序到达都收敛。
///
/// 挂起表是一张有序集合：同一笔操作挂一份（重复送到不攒），次序不随到达先后变。挂起的
/// 操作落成了，或者已经不必做（并发的另一枚删先落成、原子已是墓碑），都算了结、摘出表外
/// ——不留永远挂着的尾巴，两份收到同一批操作的副本逐字相等。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// LWW 集合。
    pub lww: LwwSet<Vec<u8>>,
    /// OR-Set。
    pub or_set: OrSet<Vec<u8>>,
    /// 文本序列。
    pub text: TextSeq,
    pending: BTreeSet<Pending>,
}

impl State {
    /// 落一笔操作。返回状态是否变了（挂起的不算）。
    pub fn apply(&mut self, op: &Op<'_>) -> bool {
        let changed = match *op {
            Op::LwwInsert { stamp, elem } => self.lww.insert(elem.to_vec(), stamp),
            Op::LwwRemove { stamp, elem } => self.lww.remove(&elem.to_vec(), stamp),
            Op::OrInsert { stamp, elem } => self.or_set.insert(elem.to_vec(), stamp),
            Op::OrRemove { elem, tokens, .. } => {
                self.or_set.remove_tokens(&elem.to_vec(), tokens.into_iter()) > 0
            }
            Op::TextInsert { stamp, origin, ch } => {
                if self.text.has_atom(stamp) {
                    false
                } else if self.text.insert_id(origin, ch, stamp) {
                    true
                } else {
                    self.pending.insert(Pending::TextInsert { stamp, origin, ch });
                    false
                }
            }
            Op::TextRemove { stamp, target } => {
                if self.text.remove_id(target) {
                    true
                } else if self.text.has_atom(target) {
                    false
                } else {
                    self.pending.insert(Pending::TextRemove { stamp, target });
                    false
                }
            }
        };
        self.settle();
        changed
    }

    /// 还挂着的文本操作数。
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// 重试挂起的操作，直到一轮下来没有新的了结。
    fn settle(&mut self) {
        loop {
            let list: Vec<Pending> = self.pending.iter().copied().collect();
            let mut done = Vec::new();
            for p in list {
                if !matches!(self.try_pending(p), Retry::Still) {
                    done.push(p);
                }
            }
            if done.is_empty() {
                return;
            }
            for p in done {
                self.pending.remove(&p);
            }
        }
    }

    /// 重试一笔挂起的操作。
    fn try_pending(&mut self, p: Pending) -> Retry {
        match p {
            Pending::TextInsert { stamp, origin, ch } => {
                if self.text.insert_id(origin, ch, stamp) {
                    Retry::Applied
                } else {
                    Retry::Still
                }
            }
            Pending::TextRemove { stamp: _, target } => {
                if self.text.remove_id(target) {
                    Retry::Applied
                } else if self.text.has_atom(target) {
                    Retry::Moot // 原子已是墓碑：并发的另一枚删先落成了
                } else {
                    Retry::Still
                }
            }
        }
    }
}

/// 重试一笔挂起的操作的三种结果。
enum Retry {
    /// 还得等。
    Still,
    /// 已经不必做了。
    Moot,
    /// 这一下落成了。
    Applied,
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn s(replica: u32, ts: u64) -> Stamp {
        Stamp::new(ReplicaId(replica), ts)
    }

    /// 一串令牌在线上的字节。
    fn toks(stamps: &[Stamp]) -> Vec<u8> {
        let mut v = Vec::new();
        for &t in stamps {
            put_stamp(t, &mut v);
        }
        v
    }

    /// 一条消息里借出去的字节切片。
    fn borrowed<'a>(op: &Op<'a>) -> Vec<&'a [u8]> {
        match *op {
            Op::LwwInsert { elem, .. } | Op::LwwRemove { elem, .. } | Op::OrInsert { elem, .. } => vec![elem],
            Op::OrRemove { elem, tokens, .. } => vec![elem, tokens.0],
            _ => Vec::new(),
        }
    }

    fn sample<'e>(e: &'e [u8], tok: &'e [u8]) -> [Op<'e>; 7] {
        [
            Op::LwwInsert { stamp: s(1, 1), elem: e },
            Op::LwwRemove { stamp: s(1, 2), elem: e },
            Op::OrInsert { stamp: s(2, 1), elem: b"" },
            Op::OrRemove { stamp: s(2, 2), elem: b"tag/x", tokens: Tokens(tok) },
            Op::TextInsert { stamp: s(3, 1), origin: None, ch: '莓' },
            Op::TextInsert { stamp: s(3, 2), origin: Some(s(3, 1)), ch: 'a' },
            Op::TextRemove { stamp: s(3, 3), target: s(3, 1) },
        ]
    }

    /// 把一条消息整条解出来；解不干净就 panic。
    fn decoded(msg: &[u8]) -> Vec<Op<'_>> {
        parse(msg).unwrap().collect::<Result<_, _>>().unwrap()
    }

    #[test]
    fn round_trip_is_byte_identical_and_zero_copy() {
        let e = b"settings/wifi/ssid".to_vec();
        let tok = toks(&[s(1, 1), s(2, 5)]);
        let ops = sample(&e, &tok);
        let mut log = OpLog::new();
        for op in &ops {
            assert_eq!(log.record(op), Ok(true));
        }
        let msg = log.full();
        assert_eq!(&msg[..3], &[MAGIC[0], MAGIC[1], VERSION]);
        let got = decoded(&msg);
        assert_eq!(got, ops, "解出来的是同样的一串操作");
        // 再编一遍：字节相同
        let mut again = Vec::new();
        header(&mut again);
        for op in &got {
            encode_op(op, &mut again).unwrap();
        }
        assert_eq!(again, msg, "往返字节相等");
        // 零拷贝：元素与令牌都借自消息本身
        let (lo, hi) = (msg.as_ptr() as usize, msg.as_ptr() as usize + msg.len());
        for op in &got {
            for part in borrowed(op) {
                let p = part.as_ptr() as usize;
                assert!(p >= lo && p + part.len() <= hi, "切片不落在消息里");
            }
        }
        assert_eq!(log.iter().collect::<Vec<_>>(), ops, "读自己的日志得到同样的操作");
        assert_eq!(got[3].stamp(), s(2, 2));
    }

    #[test]
    fn tokens_iterate_and_random_access() {
        let mut buf = vec![9, 9];
        let packed = Tokens::pack(&[s(1, 1), s(2, 5), s(1, 9)], &mut buf);
        assert_eq!(packed.into_iter().collect::<Vec<_>>(), vec![s(1, 1), s(2, 5), s(1, 9)], "视图盖在刚写进去的那段上");
        assert_eq!(buf.len(), 2 + 36);
        let bytes = toks(&[s(1, 1), s(2, 5), s(1, 9)]);
        let t = Tokens(&bytes);
        assert_eq!((t.len(), t.is_empty(), t.get(1), t.get(3)), (3, false, Some(s(2, 5)), None));
        assert_eq!(t.into_iter().collect::<Vec<_>>(), vec![s(1, 1), s(2, 5), s(1, 9)]);
        assert_eq!(Tokens(&[]).len(), 0);
    }

    #[test]
    fn delta_excludes_what_the_peer_already_has() {
        let (x, y) = (b"x".to_vec(), b"y".to_vec());
        let ops = [
            Op::LwwInsert { stamp: s(1, 1), elem: &x },
            Op::OrInsert { stamp: s(2, 1), elem: &y },
            Op::LwwInsert { stamp: s(1, 2), elem: &y },
            Op::LwwRemove { stamp: s(1, 3), elem: &x },
            Op::OrInsert { stamp: s(2, 2), elem: &x },
        ];
        let mut log = OpLog::new();
        for op in &ops {
            log.record(op).unwrap();
        }
        let mut known = Watermark::new();
        known.insert(ReplicaId(1), 2);
        let stamps: Vec<Stamp> = decoded(&log.delta(&known)).into_iter().map(|op| op.stamp()).collect();
        assert_eq!(stamps, vec![s(2, 1), s(1, 3), s(2, 2)], "按记录次序，去掉对端已有的副本 1 的头两笔");
        assert_eq!(log.delta(log.watermark()).len(), 3, "对端全都有：只剩消息头");
        assert_eq!(decoded(&log.full()).len(), 5, "对端一件都没见过：全量");
        // 一条没记过的日志：全量也只是消息头
        assert_eq!(OpLog::new().full().len(), 3);
    }

    #[test]
    fn duplicate_and_late_operations_are_not_recorded() {
        let x = b"x".to_vec();
        let mut log = OpLog::new();
        assert_eq!(log.record(&Op::LwwInsert { stamp: s(1, 3), elem: &x }), Ok(true));
        assert_eq!(log.record(&Op::LwwInsert { stamp: s(1, 3), elem: &x }), Ok(false), "重复");
        assert_eq!(log.record(&Op::LwwRemove { stamp: s(1, 2), elem: &x }), Ok(false), "迟到");
        assert_eq!(log.record(&Op::LwwRemove { stamp: s(1, 4), elem: &x }), Ok(true));
        assert_eq!(log.watermark(), &Watermark::from([(ReplicaId(1), 4)]));
        assert_eq!(log.len(), 2);
        // 越界的元素：拒，不留半条记录；被拒的那一笔不算记过
        let big = vec![0u8; MAX_ELEM + 1];
        assert_eq!(log.record(&Op::OrInsert { stamp: s(1, 5), elem: &big }), Err(Malformed::TooLarge));
        assert_eq!(log.len(), 2);
        assert_eq!(decoded(&log.full()).len(), 2, "日志里的记录仍然都读得出来");
        assert_eq!(log.record(&Op::OrInsert { stamp: s(1, 5), elem: &x }), Ok(true));
        let many = vec![Stamp::new(ReplicaId(0), 0); MAX_TOKENS + 1];
        let bytes = toks(&many);
        assert_eq!(log.record(&Op::OrRemove { stamp: s(1, 6), elem: &x, tokens: Tokens(&bytes) }), Err(Malformed::TooLarge));
    }

    #[test]
    fn malformed_input_is_rejected_loudly() {
        let x = b"hello".to_vec();
        let mut log = OpLog::new();
        log.record(&Op::LwwInsert { stamp: s(1, 1), elem: &x }).unwrap();
        log.record(&Op::OrRemove { stamp: s(1, 2), elem: &x, tokens: Tokens(&toks(&[s(1, 1)])) }).unwrap();
        let msg = log.full();
        let first_record_end = 3 + 1 + 12 + 2 + 5;
        assert_eq!(msg.len(), first_record_end + 1 + 12 + 2 + 5 + 2 + 12);
        // 截在任何一处：要么消息头都凑不齐，要么记录断了，要么恰好是整条记录的前缀
        for cut in 0..msg.len() {
            let got = parse(&msg[..cut]).map(|it| it.collect::<Result<Vec<_>, _>>());
            match got {
                Err(Malformed::BadHeader) if cut < 3 => {}
                Ok(Err(Malformed::Truncated)) if cut > 3 && cut != first_record_end => {}
                Ok(Ok(ops)) if cut == 3 || cut == first_record_end => {
                    assert_eq!(ops.len(), usize::from(cut == first_record_end));
                }
                other => panic!("截到 {cut} 字节：{other:?}"),
            }
        }
        assert_eq!(decoded(&msg).len(), 2, "整条消息读出两条");
        // 不认识的操作类型；出错即停——坏记录之后读取器就完了，不会反复给出同一条拒因
        let mut bad = msg.clone();
        bad[3] = 0x07;
        let mut it = parse(&bad).unwrap();
        assert_eq!(it.next(), Some(Err(Malformed::UnknownKind(0x07))));
        assert!(it.next().is_none(), "出错即停，后面的记录不可信也不再读");
        // 版本不对
        let mut bad = msg.clone();
        bad[2] = 2;
        assert_eq!(parse(&bad).unwrap_err(), Malformed::BadHeader);
        assert_eq!(parse(&[]).unwrap_err(), Malformed::BadHeader);
        // 元素长度越过上限（长度字段在第一条记录的第 16、17 字节）
        let mut bad = msg.clone();
        bad[16..18].copy_from_slice(&((MAX_ELEM + 1) as u16).to_le_bytes());
        assert_eq!(parse(&bad).unwrap().next(), Some(Err(Malformed::TooLarge)));
        // 前驱标志不是 0 或 1
        let mut l2 = OpLog::new();
        l2.record(&Op::TextInsert { stamp: s(1, 1), origin: None, ch: 'a' }).unwrap();
        let mut bad = l2.full();
        bad[16] = 7;
        assert_eq!(parse(&bad).unwrap().next(), Some(Err(Malformed::BadOrigin)));
        // 字符不是合法的码点
        let mut bad = l2.full();
        let n = bad.len();
        bad[n - 4..].copy_from_slice(&0xD800u32.to_le_bytes());
        assert_eq!(parse(&bad).unwrap().next(), Some(Err(Malformed::BadChar)));
        // 两条里第二条坏了：第一条留下，拒因照报
        let mut two = OpLog::new();
        two.record(&Op::LwwInsert { stamp: s(1, 1), elem: &x }).unwrap();
        two.record(&Op::LwwInsert { stamp: s(1, 2), elem: &x }).unwrap();
        let mut bad = two.full();
        bad.truncate(bad.len() - 1);
        let mut sink = OpLog::new();
        assert_eq!(sink.ingest(&bad), Err(Malformed::Truncated));
        assert_eq!(sink.len(), 1);
        assert_eq!(sink.ingest(&two.full()), Ok(1), "补上完整的一条：只新记第二条");
    }

    #[test]
    fn text_operations_wait_for_their_origin() {
        let mut st = State::default();
        // 对端的两笔插入：第二笔的前驱是第一笔；第二笔先到
        assert!(!st.apply(&Op::TextInsert { stamp: s(1, 2), origin: Some(s(1, 1)), ch: 'b' }));
        assert_eq!((st.text.text().as_str(), st.pending()), ("", 1));
        assert!(st.apply(&Op::TextInsert { stamp: s(1, 1), origin: None, ch: 'a' }));
        assert_eq!((st.text.text().as_str(), st.pending()), ("ab", 0));
        assert!(!st.apply(&Op::TextInsert { stamp: s(1, 1), origin: None, ch: 'a' }), "重复的插入不改状态");
        assert_eq!(st.text.text(), "ab");
        // 删一个还没到的原子：挂起，等原子到了再删
        assert!(!st.apply(&Op::TextRemove { stamp: s(2, 1), target: s(1, 3) }));
        assert_eq!(st.pending(), 1);
        assert!(st.apply(&Op::TextInsert { stamp: s(1, 3), origin: Some(s(1, 2)), ch: 'c' }));
        assert_eq!((st.text.text().as_str(), st.pending()), ("ab", 0));
        assert!(!st.apply(&Op::TextRemove { stamp: s(2, 2), target: s(1, 3) }), "重复的删");
        assert_eq!(st.pending(), 0);
    }
    /// 挂起的插入重复送到两次：挂起表只记一份；前驱到了之后落成一份，另一份不必再做，
    /// 不留尾巴——送了重复的那份副本与没送的逐字相等。
    #[test]
    fn a_pending_insert_delivered_twice_leaves_nothing_behind() {
        let child = Op::TextInsert { stamp: s(1, 2), origin: Some(s(1, 1)), ch: 'b' };
        let parent = Op::TextInsert { stamp: s(1, 1), origin: None, ch: 'a' };
        let mut twice = State::default();
        assert!(!twice.apply(&child) && !twice.apply(&child));
        assert_eq!(twice.pending(), 1, "同一笔操作挂一份，不攒");
        assert!(twice.apply(&parent));
        assert_eq!((twice.text.text().as_str(), twice.pending()), ("ab", 0));
        let mut once = State::default();
        once.apply(&child);
        once.apply(&parent);
        assert_eq!(twice, once);
    }

    /// 两枚并发的删先于被删的原子到达：原子到了之后一枚落成、另一枚不必再做，两枚都出挂起表。
    #[test]
    fn concurrent_removes_pending_before_the_atom_both_settle() {
        let mut st = State::default();
        assert!(!st.apply(&Op::TextRemove { stamp: s(2, 1), target: s(1, 5) }));
        assert!(!st.apply(&Op::TextRemove { stamp: s(3, 1), target: s(1, 5) }));
        assert_eq!(st.pending(), 2);
        assert!(st.apply(&Op::TextInsert { stamp: s(1, 5), origin: None, ch: 'x' }));
        assert_eq!((st.text.text().as_str(), st.pending()), ("", 0));
    }

    /// 挂起表里两笔的到达先后不同，也不让两份副本不等：互为倒序收到两笔挂起的插入，
    /// 前驱到齐之前两份就相等。
    #[test]
    fn pending_order_does_not_follow_arrival_order() {
        let b = Op::TextInsert { stamp: s(1, 2), origin: Some(s(1, 1)), ch: 'b' };
        let c = Op::TextInsert { stamp: s(2, 1), origin: Some(s(1, 1)), ch: 'c' };
        let (mut x, mut y) = (State::default(), State::default());
        x.apply(&b);
        x.apply(&c);
        y.apply(&c);
        y.apply(&b);
        assert_eq!((x.pending(), y.pending()), (2, 2));
        assert_eq!(x, y, "同一批挂起、不同次序：挂起表按操作自身的序排");
    }

    /// 字典序的下一个排列；已是最后一个排列回 false。
    fn next_permutation(order: &mut [usize]) -> bool {
        let n = order.len();
        let mut i = n;
        while i > 1 && order[i - 2] >= order[i - 1] {
            i -= 1;
        }
        if i == 1 {
            return false;
        }
        let mut j = n;
        while order[j - 1] <= order[i - 2] {
            j -= 1;
        }
        order.swap(i - 2, j - 1);
        order[i - 1..].reverse();
        true
    }

    /// 同一批八笔（含两笔重复送到）的全部 40320 种到达次序：落成的状态逐字相等，
    /// 挂起表都清空。文本是 a、d、c——b 被两枚并发的删拿掉，d 与 b 同戳不同副本、副本号
    /// 大的排前。
    #[test]
    fn every_arrival_order_of_one_batch_with_duplicates_converges() {
        let ops = [
            Op::TextInsert { stamp: s(1, 1), origin: None, ch: 'a' },
            Op::TextInsert { stamp: s(1, 2), origin: Some(s(1, 1)), ch: 'b' },
            Op::TextInsert { stamp: s(1, 3), origin: Some(s(1, 2)), ch: 'c' },
            Op::TextRemove { stamp: s(2, 1), target: s(1, 2) },
            Op::TextRemove { stamp: s(3, 1), target: s(1, 2) },
            Op::TextInsert { stamp: s(2, 2), origin: Some(s(1, 1)), ch: 'd' },
            Op::TextInsert { stamp: s(1, 2), origin: Some(s(1, 1)), ch: 'b' },
            Op::TextRemove { stamp: s(3, 1), target: s(1, 2) },
        ];
        let mut order: Vec<usize> = (0..ops.len()).collect();
        let (mut seen, mut want) = (0u64, State::default());
        loop {
            let mut st = State::default();
            for &i in &order {
                st.apply(&ops[i]);
            }
            assert_eq!((st.text.text().as_str(), st.pending()), ("adc", 0), "次序 {order:?}");
            if seen == 0 {
                want = st;
            } else {
                assert_eq!(st, want, "次序 {order:?}");
            }
            seen += 1;
            if !next_permutation(&mut order) {
                break;
            }
        }
        assert_eq!(seen, 40320, "8 的阶乘：重复的两笔也各占一位");
    }


    #[test]
    fn set_operations_apply_through_the_log() {
        let mut a = State::default();
        let x = b"x".to_vec();
        let one = toks(&[s(1, 3)]);
        assert!(a.apply(&Op::LwwInsert { stamp: s(1, 1), elem: &x }));
        assert!(a.apply(&Op::LwwRemove { stamp: s(1, 2), elem: &x }));
        assert_eq!(a.lww.iter().count(), 0);
        assert!(a.apply(&Op::OrInsert { stamp: s(1, 3), elem: &x }));
        assert!(a.apply(&Op::OrRemove { stamp: s(1, 4), elem: &x, tokens: Tokens(&one) }));
        assert!(!a.or_set.contains(&x));
        assert!(!a.apply(&Op::OrRemove { stamp: s(1, 5), elem: &x, tokens: Tokens(&one) }), "同样的令牌再删一遍不改状态");
        assert_eq!(a.pending(), 0);
    }
}
