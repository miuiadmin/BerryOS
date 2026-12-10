//! RSP 帧层：编码、校验和与逐字节的收包状态机。

/// 一个包去掉帧与转义之后的数据上限（字节数）。超帽的包整包拒收。
pub const CAP: usize = 1024;

/// `}` 之后的字节与它异或的值。
pub const ESCAPE_XOR: u8 = 0x20;

/// 包数据里要转义的四个字符。
pub const ESCAPED: [u8; 4] = [b'}', b'#', b'$', b'*'];

/// 编码时的错。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// 数据超过 [`CAP`]。
    TooLong,
    /// 输出缓冲放不下这一帧。
    NoRoom,
}

/// 收到一个包但拒收的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    /// 校验和不对。
    Checksum,
    /// 数据超过 [`CAP`]。
    TooLong,
    /// 包尾之前又来了一个 `$`：前一个包没发完就被放弃。
    Aborted,
    /// 校验和不是两位十六进制。
    BadDigits,
}

/// 切出的一件事。空包（`$#00`）是协议规定的「这条命令不支持」应答，照常切成 `Packet`，数据是空的。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event<'a> {
    /// 一个校验无误的包，数据已去转义。
    Packet(&'a [u8]),
    /// 一个包被拒收，数据不可信、已丢弃。
    Rejected(Reject),
    /// 对端对上一帧的应答：`true` 是 `+`，`false` 是 `-`。
    Ack(bool),
}

/// 对一个事件该回的应答字节：包（无论收下还是拒收）回 `+` 或 `-`，应答本身不用再回。
pub fn ack_for(event: &Event<'_>) -> Option<u8> {
    match event {
        Event::Packet(_) => Some(b'+'),
        Event::Rejected(_) => Some(b'-'),
        Event::Ack(_) => None,
    }
}

pub(crate) const HEX: [u8; 16] = *b"0123456789abcdef";

/// 包数据的校验和：各字节之和取低八位（按未转义的数据算）。
pub fn checksum(data: &[u8]) -> u8 {
    data.iter().fold(0, |s, &b| s.wrapping_add(b))
}

/// 把 `data` 编成一帧 `$…#cs` 写进 `out`，返回写了的字节数。数据可以是空的——`$#00` 是
/// 「这条命令不支持」的应答。数据超帽或 `out` 放不下时报错（此时 `out` 里可能已有半帧，
/// 调用方不要把它发出去）。
pub fn encode(data: &[u8], out: &mut [u8]) -> Result<usize, Error> {
    if data.len() > CAP {
        return Err(Error::TooLong);
    }
    let mut n = 0;
    let mut put = |b: u8| {
        if n < out.len() {
            out[n] = b;
            n += 1;
            true
        } else {
            false
        }
    };
    if !put(b'$') {
        return Err(Error::NoRoom);
    }
    for &b in data {
        if ESCAPED.contains(&b) && !put(b'}') {
            return Err(Error::NoRoom);
        }
        let c = if ESCAPED.contains(&b) { b ^ ESCAPE_XOR } else { b };
        if !put(c) {
            return Err(Error::NoRoom);
        }
    }
    let sum = checksum(data);
    if !put(b'#') || !put(HEX[(sum >> 4) as usize]) || !put(HEX[(sum & 0xf) as usize]) {
        return Err(Error::NoRoom);
    }
    Ok(n)
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// 两个包之间：等 `$`，认 `+` 与 `-`，其余丢弃。
    Idle,
    /// 包数据里。
    Body,
    /// 等校验和的高位。
    SumHi,
    /// 等校验和的低位。
    SumLo,
    /// 超帽的包：余下的全丢，直到下一个 `$`。
    Discard,
}

/// 收包状态机：逐段喂入字节流，切出完整的包。半包留在状态机里，等下一段接上；
/// 两个包之间的应答与杂字节各归各。
#[derive(Clone, Debug)]
pub struct Decoder {
    state: State,
    buf: [u8; CAP],
    len: usize,
    escaped: bool,
    sum: u8,
    hi: u8,
}

impl Default for Decoder {
    fn default() -> Self {
        Self { state: State::Idle, buf: [0; CAP], len: 0, escaped: false, sum: 0, hi: 0 }
    }
}

impl Decoder {
    /// 新的状态机，等第一个包。
    pub fn new() -> Self {
        Self::default()
    }

    /// 喂一段字节流，每切出一件事就调一次 `sink`。返回这段里切出了几件事。
    pub fn feed<F: FnMut(Event<'_>)>(&mut self, bytes: &[u8], mut sink: F) -> usize {
        let mut n = 0;
        for &b in bytes {
            if let Some(e) = self.push(b) {
                sink(e);
                n += 1;
            }
        }
        n
    }

    /// 推进一个字节。包完成（或被拒）、收到应答时返回那件事。
    pub fn push(&mut self, byte: u8) -> Option<Event<'_>> {
        match self.state {
            State::Idle => match byte {
                b'$' => {
                    self.start();
                    None
                }
                b'+' => Some(Event::Ack(true)),
                b'-' => Some(Event::Ack(false)),
                _ => None,
            },
            State::Body => {
                if self.escaped {
                    self.escaped = false;
                    return self.data(byte ^ ESCAPE_XOR);
                }
                match byte {
                    b'}' => {
                        self.escaped = true;
                        None
                    }
                    b'#' => {
                        self.state = State::SumHi;
                        None
                    }
                    b'$' => {
                        self.start();
                        Some(Event::Rejected(Reject::Aborted))
                    }
                    _ => self.data(byte),
                }
            }
            State::SumHi => match hex(byte) {
                Some(h) => {
                    self.hi = h;
                    self.state = State::SumLo;
                    None
                }
                None => {
                    self.state = State::Idle;
                    Some(Event::Rejected(Reject::BadDigits))
                }
            },
            State::SumLo => {
                self.state = State::Idle;
                match hex(byte) {
                    Some(lo) if (self.hi << 4 | lo) == self.sum => {
                        Some(Event::Packet(&self.buf[..self.len]))
                    }
                    Some(_) => Some(Event::Rejected(Reject::Checksum)),
                    None => Some(Event::Rejected(Reject::BadDigits)),
                }
            }
            State::Discard => {
                if byte == b'$' {
                    self.start();
                }
                None
            }
        }
    }

    /// 放一个去转义之后的数据字节；放不下就转入丢弃态并报超帽。
    fn data(&mut self, b: u8) -> Option<Event<'_>> {
        if self.len == CAP {
            self.state = State::Discard;
            return Some(Event::Rejected(Reject::TooLong));
        }
        self.buf[self.len] = b;
        self.len += 1;
        self.sum = self.sum.wrapping_add(b);
        None
    }

    fn start(&mut self) {
        self.state = State::Body;
        self.len = 0;
        self.escaped = false;
        self.sum = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;
    use std::vec::Vec;

    /// 手工组一帧（不走 `encode`、不做转义），用来造畸形与特制的帧。
    fn raw(data: &[u8], sum: u8) -> Vec<u8> {
        let mut v = vec![b'$'];
        v.extend_from_slice(data);
        v.extend_from_slice(&[b'#', HEX[(sum >> 4) as usize], HEX[(sum & 0xf) as usize]]);
        v
    }

    fn frame(data: &[u8]) -> Vec<u8> {
        let mut out = [0u8; CAP * 2 + 8];
        let n = encode(data, &mut out).expect("放得下");
        out[..n].to_vec()
    }

    /// 事件的持有形（事件本身借用状态机内部的缓冲，存不下来）。
    #[derive(Debug, PartialEq, Eq)]
    enum Owned {
        Packet(Vec<u8>),
        Rejected(Reject),
        Ack(bool),
    }

    fn run(bytes: &[u8]) -> Vec<Owned> {
        let mut d = Decoder::new();
        let mut out = Vec::new();
        d.feed(bytes, |e| {
            out.push(match e {
                Event::Packet(p) => Owned::Packet(p.to_vec()),
                Event::Rejected(r) => Owned::Rejected(r),
                Event::Ack(a) => Owned::Ack(a),
            })
        });
        out
    }

    fn packets(bytes: &[u8]) -> Vec<Vec<u8>> {
        run(bytes).into_iter().filter_map(|e| if let Owned::Packet(p) = e { Some(p) } else { None }).collect()
    }

    fn pkt(s: &[u8]) -> Owned {
        Owned::Packet(s.to_vec())
    }

    #[test]
    fn known_vector_from_the_protocol_text() {
        // GDB 手册里的例子：`$?#3f`——`?` 是 0x3f，校验和就是 3f
        let mut out = [0u8; 8];
        assert_eq!(encode(b"?", &mut out), Ok(5));
        assert_eq!(&out[..5], b"$?#3f");
        assert_eq!(run(b"$?#3f"), vec![pkt(b"?")]);
    }

    #[test]
    fn round_trip() {
        let all: Vec<u8> = (0..=255u8).collect();
        let full = vec![0x5au8; CAP];
        for data in [
            &b"qSupported:multiprocess+;xmlRegisters=i386"[..],
            &b"m1000,40"[..],
            &b"T05thread:1;core:0;"[..],
            &all[..],
            &full[..],
        ] {
            assert_eq!(packets(&frame(data)), vec![data.to_vec()], "往返编解码，数据逐字节相同");
        }
    }

    #[test]
    fn checksum_error_is_rejected_and_answered_with_minus() {
        assert_eq!(run(b"$?#3e"), vec![Owned::Rejected(Reject::Checksum)]);
        assert_eq!(run(b"$g#67"), vec![pkt(b"g")], "`g` 是 0x67，校验和就是 67：收下");
        assert_eq!(ack_for(&Event::Packet(b"")), Some(b'+'), "收下的包回 +");
        assert_eq!(ack_for(&Event::Rejected(Reject::Checksum)), Some(b'-'), "校验和错回 -");
        assert_eq!(ack_for(&Event::Ack(true)), None, "应答不用再回");
        assert_eq!(run(b"$?#3F"), vec![pkt(b"?")], "校验和的十六进制不分大小写");
    }

    #[test]
    fn escaping_covers_every_byte_value() {
        // 发送一侧：只有 `}`、`#`、`$`、`*` 四个字符转义成「`}` 加上原字节异或 0x20」。
        // 期望值在这里独立写死，不拿被测的常量自己算
        assert_eq!(ESCAPED, [b'}', b'#', b'$', b'*']);
        let must_escape = |b: u8| matches!(b, b'}' | b'#' | b'$' | b'*');
        for b in 0..=255u8 {
            let mut want = vec![b'$'];
            if must_escape(b) {
                want.extend_from_slice(&[b'}', b ^ ESCAPE_XOR]);
            } else {
                want.push(b);
            }
            let sum = checksum(&[b]);
            want.extend_from_slice(&[b'#', HEX[(sum >> 4) as usize], HEX[(sum & 0xf) as usize]]);
            assert_eq!(frame(&[b]), want, "字节 {b:#04x} 的帧");
            assert_eq!(packets(&want), vec![vec![b]], "去转义得到原字节 {b:#04x}");
        }
        // 接收一侧：`}` 之后跟任何字节都异或 0x20，不限于那四个字符
        for x in 0..=255u8 {
            let un = x ^ ESCAPE_XOR;
            assert_eq!(packets(&raw(&[b'}', x], checksum(&[un]))), vec![vec![un]], "转义符之后跟 {x:#04x}");
        }
    }

    #[test]
    fn half_packets_are_stitched_at_every_split() {
        // 在帧里的任何一处断开（转义中间、校验和两位之间都算），两段拼起来仍是那个包
        let all: Vec<u8> = (0..=255u8).collect();
        for data in [&b"qSupported"[..], &b"$#}*"[..], &all[..]] {
            let f = frame(data);
            for k in 0..=f.len() {
                let mut d = Decoder::new();
                let (mut got, mut second) = (Vec::new(), 0);
                let first = d.feed(&f[..k], |e| {
                    if let Event::Packet(p) = e {
                        got = p.to_vec();
                    }
                });
                d.feed(&f[k..], |e| {
                    second += 1;
                    if let Event::Packet(p) = e {
                        got = p.to_vec();
                    }
                });
                let want = if k == f.len() { (1, 0) } else { (0, 1) };
                assert_eq!((first, second), want, "在 {k} 处断开：整帧只切出一个包");
                assert_eq!(got, data, "在 {k} 处断开：数据逐字节相同");
            }
        }
        // 一段一段喂 `?` 的帧：五个字节里只有最后一个字节切出包
        let f = frame(b"?");
        let mut d = Decoder::new();
        let mut seen = Vec::new();
        for &b in f.iter() {
            seen.push(d.feed(&[b], |_| {}));
        }
        assert_eq!(seen, vec![0, 0, 0, 0, 1]);
    }

    #[test]
    fn sticky_packets_are_split_and_acks_and_junk_are_told_apart() {
        let mut stream = Vec::new();
        stream.extend_from_slice(&frame(b"?"));
        stream.push(b'+');
        stream.extend_from_slice(b"\x00garbage noise");
        stream.extend_from_slice(&frame(b"m1000,4"));
        stream.push(b'-');
        // 空包夹在中间：它也是一件事
        stream.extend_from_slice(b"$#00");
        stream.extend_from_slice(&frame(b"g"));
        assert_eq!(
            run(&stream),
            vec![
                pkt(b"?"),
                Owned::Ack(true),
                pkt(b"m1000,4"),
                Owned::Ack(false),
                pkt(b""),
                pkt(b"g")
            ]
        );
        let mut d = Decoder::new();
        assert_eq!(d.feed(&stream, |_| {}), 6, "喂一段返回这段里切出的事件数");
    }

    #[test]
    fn the_empty_packet_is_cut_out_and_can_be_encoded() {
        // 手册 Standard Replies 一节：空应答（原始字符序列 `$#00`）表示桩不支持这条命令
        assert_eq!(run(b"$#00"), vec![pkt(b"")]);
        assert_eq!(run(b"$#00$#00"), vec![pkt(b""), pkt(b"")]);
        let mut out = [0xffu8; 8];
        assert_eq!(encode(b"", &mut out), Ok(4));
        assert_eq!(&out[..4], b"$#00");
        assert_eq!(encode(b"", &mut [0u8; 3]), Err(Error::NoRoom), "空包的帧是四个字节");
        assert_eq!(ack_for(&Event::Packet(b"")), Some(b'+'), "空包也是收下的包，回 +");
    }

    #[test]
    fn oversized_packets_are_rejected() {
        // 恰好到帽的包收下；多一个字节整包拒，余下丢到下一个 `$`，下一个包照收
        let mut over = vec![0x41u8; CAP + 1];
        let mut stream = raw(&over, checksum(&over));
        stream.extend_from_slice(&frame(b"?"));
        assert_eq!(run(&stream), vec![Owned::Rejected(Reject::TooLong), pkt(b"?")]);
        over.truncate(CAP);
        assert_eq!(packets(&raw(&over, checksum(&over))), vec![over.clone()]);
        assert_eq!(encode(&vec![0u8; CAP + 1], &mut [0u8; CAP * 2 + 8]), Err(Error::TooLong));
        assert!(encode(&over, &mut [0u8; CAP * 2 + 8]).is_ok());
        // 帽按去转义之后的数据字节数算：线上的转义字节不占帽，数据第 CAP 加 1 个字节才拒
        let mut f = vec![b'$'];
        for _ in 0..CAP + 1 {
            f.extend_from_slice(&[b'}', b'$' ^ ESCAPE_XOR]);
        }
        f.extend_from_slice(b"#00");
        assert_eq!(run(&f), vec![Owned::Rejected(Reject::TooLong)]);
        f.truncate(1 + CAP * 2);
        f.extend_from_slice(&[b'#', b'0', b'0']);
        // 到帽为止收齐：恰好到帽的包收下（1024 个 0x24 之和取低八位是 0，校验和正是 00）
        assert_eq!(run(&f), vec![Owned::Packet(vec![b'$'; CAP])]);
    }

    #[test]
    fn bad_checksum_digits_are_rejected_and_the_next_packet_still_arrives() {
        assert_eq!(run(b"$?#zz"), vec![Owned::Rejected(Reject::BadDigits)]);
        // 高位不是十六进制而低位是：仍然按「不是两位十六进制」拒，不当成校验和错
        assert_eq!(run(b"$?#zf"), vec![Owned::Rejected(Reject::BadDigits)]);
        let mut s = b"$?#3z".to_vec();
        s.extend_from_slice(&frame(b"?"));
        assert_eq!(run(&s), vec![Owned::Rejected(Reject::BadDigits), pkt(b"?")]);
    }

    #[test]
    fn dollar_inside_the_body_aborts_the_old_packet() {
        let mut s = b"$abc".to_vec();
        s.extend_from_slice(&frame(b"?"));
        assert_eq!(run(&s), vec![Owned::Rejected(Reject::Aborted), pkt(b"?")]);
    }

    #[test]
    fn no_byte_stream_of_six_bytes_can_panic_the_decoder() {
        // 字母表里放进帧界符、校验和的位、应答符、转义符与杂字节；穷举到六字节
        const ALPHABET: &[u8] = b"$#0f+*}x?";
        let mut streams = 0usize;
        for len in 0..=6usize {
            for mut code in 0..ALPHABET.len().pow(len as u32) {
                let mut stream = [0u8; 6];
                for b in &mut stream[..len] {
                    *b = ALPHABET[code % ALPHABET.len()];
                    code /= ALPHABET.len();
                }
                // 每件事至少占一个字节：切出的事件数不超过字节数
                assert!(run(&stream[..len]).len() <= len);
                streams += 1;
            }
        }
        assert_eq!(streams, (0..=6usize).map(|l| ALPHABET.len().pow(l as u32)).sum::<usize>());
    }

    #[test]
    fn encode_needs_room() {
        let f = frame(b"m1000,4");
        let mut tight = vec![0u8; f.len()];
        assert_eq!(encode(b"m1000,4", &mut tight), Ok(f.len()));
        assert_eq!(tight, f);
        let mut small = vec![0u8; f.len() - 1];
        assert_eq!(encode(b"m1000,4", &mut small), Err(Error::NoRoom));
        assert_eq!(encode(b"x", &mut []), Err(Error::NoRoom));
    }
}
