//! 对抗边界：拿一份独立写的递归下降参照（RFC 8259 记法子集、容器深度 ≤ 16、顶层恰一个值）
//! 对拍自动机——合法文档必收且每个前缀都喂得进、判决与参照逐例相同、按 mask 采样出来的串必合法；
//! 另钉拒绝不改态与深度帽。参照只按文法写，不读被测的自动机。

use berry_jsonmask::{Masker, MAX_DEPTH};

/// 参照判定：递归下降。`i` 是读到的位置，`depth` 是围住当前值的容器数。
struct Ref<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Ref<'a> {
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn lit(&mut self, w: &[u8]) -> bool {
        if self.s[self.i..].starts_with(w) {
            self.i += w.len();
            true
        } else {
            false
        }
    }
    fn digits(&mut self) -> bool {
        let start = self.i;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
        }
        self.i > start
    }
    /// number = [ minus ] int [ frac ] [ exp ]
    fn number(&mut self) -> bool {
        self.eat(b'-');
        match self.peek() {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return false,
        }
        if self.eat(b'.') && !self.digits() {
            return false;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if !self.digits() {
                return false;
            }
        }
        true
    }
    /// string = quotation-mark *char quotation-mark
    fn string(&mut self) -> bool {
        if !self.eat(b'"') {
            return false;
        }
        loop {
            match self.peek() {
                None => return false,
                Some(b'"') => {
                    self.i += 1;
                    return true;
                }
                Some(b'\\') => {
                    self.i += 1;
                    match self.peek() {
                        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => self.i += 1,
                        Some(b'u') => {
                            self.i += 1;
                            for _ in 0..4 {
                                if !matches!(self.peek(), Some(b'0'..=b'9' | b'a'..=b'f' | b'A'..=b'F')) {
                                    return false;
                                }
                                self.i += 1;
                            }
                        }
                        _ => return false,
                    }
                }
                Some(0..=0x1f) => return false,
                Some(_) => self.i += 1,
            }
        }
    }
    /// 这一层容器是第 depth + 1 层；超过 16 层拒。
    fn value(&mut self, depth: usize) -> bool {
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string(),
            Some(b't') => self.lit(b"true"),
            Some(b'f') => self.lit(b"false"),
            Some(b'n') => self.lit(b"null"),
            Some(b'-') | Some(b'0'..=b'9') => self.number(),
            _ => false,
        }
    }
    fn array(&mut self, depth: usize) -> bool {
        if depth >= MAX_DEPTH {
            return false;
        }
        self.i += 1;
        self.ws();
        if self.eat(b']') {
            return true;
        }
        loop {
            if !self.value(depth + 1) {
                return false;
            }
            self.ws();
            if self.eat(b',') {
                self.ws();
                continue;
            }
            return self.eat(b']');
        }
    }
    fn object(&mut self, depth: usize) -> bool {
        if depth >= MAX_DEPTH {
            return false;
        }
        self.i += 1;
        self.ws();
        if self.eat(b'}') {
            return true;
        }
        loop {
            if !self.string() {
                return false;
            }
            self.ws();
            if !self.eat(b':') {
                return false;
            }
            self.ws();
            if !self.value(depth + 1) {
                return false;
            }
            self.ws();
            if self.eat(b',') {
                self.ws();
                continue;
            }
            return self.eat(b'}');
        }
    }
}

/// 整份文档合不合法：前导空白、一个值、到此为止。
fn valid_doc(s: &[u8]) -> bool {
    let mut r = Ref { s, i: 0 };
    r.ws();
    r.value(0) && r.i == s.len()
}

/// 自动机的判决：整串喂得进、且此刻可完成（顶层数字是「可完」不是终态）。
fn masker_accepts(s: &[u8]) -> bool {
    let mut m = Masker::new();
    m.feed(s) && m.can_finish()
}

fn show(s: &[u8]) -> String {
    String::from_utf8_lossy(s).into_owned()
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn ws(rng: &mut Rng, out: &mut Vec<u8>) {
    if rng.below(3) == 0 {
        out.push(b" \t\n\r"[rng.below(4) as usize]);
    }
}

fn gen_string(rng: &mut Rng, out: &mut Vec<u8>) {
    out.push(b'"');
    for _ in 0..rng.below(6) {
        match rng.below(7) {
            0 => out.extend_from_slice(b"\\u00e9"),
            1 => out.extend_from_slice(b"\\\""),
            2 => out.extend_from_slice(b"\\\\"),
            3 => out.extend_from_slice(b"\\n\\t\\/"),
            4 => out.push(b'a' + rng.below(26) as u8),
            5 => out.extend_from_slice("汉\u{1F600}".as_bytes()),
            _ => loop {
                let c = b' ' + rng.below(95) as u8;
                if c != b'"' && c != b'\\' {
                    out.push(c);
                    break;
                }
            },
        }
    }
    out.push(b'"');
}

fn gen_number(rng: &mut Rng, out: &mut Vec<u8>) {
    if rng.below(3) == 0 {
        out.push(b'-');
    }
    if rng.below(4) == 0 {
        out.push(b'0');
    } else {
        out.push(b'1' + rng.below(9) as u8);
        for _ in 0..rng.below(4) {
            out.push(b'0' + rng.below(10) as u8);
        }
    }
    if rng.below(2) == 0 {
        out.push(b'.');
        for _ in 0..1 + rng.below(4) {
            out.push(b'0' + rng.below(10) as u8);
        }
    }
    if rng.below(3) == 0 {
        out.push(b"eE"[rng.below(2) as usize]);
        if rng.below(2) == 0 {
            out.push(b"+-"[rng.below(2) as usize]);
        }
        out.push(b'1' + rng.below(9) as u8);
    }
}

fn gen_value(rng: &mut Rng, out: &mut Vec<u8>, depth: usize) {
    // 到了深度帽就不再开容器。
    match rng.below(if depth < MAX_DEPTH { 7 } else { 5 }) {
        0 => out.extend_from_slice(b"true"),
        1 => out.extend_from_slice(b"false"),
        2 => out.extend_from_slice(b"null"),
        3 => gen_string(rng, out),
        4 => gen_number(rng, out),
        5 => {
            out.push(b'[');
            for k in 0..rng.below(4) {
                if k > 0 {
                    out.push(b',');
                }
                ws(rng, out);
                gen_value(rng, out, depth + 1);
            }
            ws(rng, out);
            out.push(b']');
        }
        _ => {
            out.push(b'{');
            for k in 0..rng.below(4) {
                if k > 0 {
                    out.push(b',');
                }
                ws(rng, out);
                gen_string(rng, out);
                ws(rng, out);
                out.push(b':');
                ws(rng, out);
                gen_value(rng, out, depth + 1);
            }
            ws(rng, out);
            out.push(b'}');
        }
    }
}

fn gen_doc(rng: &mut Rng) -> Vec<u8> {
    let mut out = Vec::new();
    ws(rng, &mut out);
    gen_value(rng, &mut out, 0);
    out
}

#[test]
fn every_valid_document_is_accepted_and_every_prefix_of_it_feeds_in() {
    let mut rng = Rng(0x243F_6A88);
    for _ in 0..4000 {
        let doc = gen_doc(&mut rng);
        assert!(valid_doc(&doc), "参照自己都不认的文档：{}", show(&doc));
        assert!(masker_accepts(&doc), "合法文档被拒：{}", show(&doc));
        for k in 0..=doc.len() {
            let mut m = Masker::new();
            assert!(m.feed(&doc[..k]), "合法文档的前缀被拒：{}（前 {k} 字节）", show(&doc));
        }
    }
}

#[test]
fn the_verdict_matches_the_reference_on_random_soup_and_on_mutated_documents() {
    let alphabet: &[u8] = b" \t\n,:\"\\u[]{}09-+.eEtrufalsn\x1f\x7f\xc3\xa9";
    let pick = |rng: &mut Rng| alphabet[rng.below(alphabet.len() as u64) as usize];
    let mut rng = Rng(0xB7E1_5164);
    for round in 0..60_000u32 {
        let s: Vec<u8> = if round % 3 == 0 {
            // 变异：拿一份合法文档改一到三处（换一个字节、插一个字节、删一个字节）。
            let mut d = gen_doc(&mut rng);
            for _ in 0..1 + rng.below(3) {
                if d.is_empty() {
                    d.push(pick(&mut rng));
                } else {
                    let (len, byte) = (d.len(), pick(&mut rng));
                    match rng.below(3) {
                        0 => d[rng.below(len as u64) as usize] = byte,
                        1 => d.insert(rng.below(len as u64 + 1) as usize, byte),
                        _ => {
                            d.remove(rng.below(len as u64) as usize);
                        }
                    }
                }
            }
            d
        } else {
            (0..rng.below(13)).map(|_| pick(&mut rng)).collect()
        };
        let want = valid_doc(&s);
        let got = masker_accepts(&s);
        assert_eq!(got, want, "判决与参照不同：{:?} 自动机={got} 参照={want}", show(&s));
    }
}

#[test]
fn sampling_only_masked_bytes_never_leaves_the_grammar() {
    let mut rng = Rng(0x1319_8A2E);
    let mut rollouts = 0;
    for _ in 0..4000 {
        let mut m = Masker::new();
        let mut out: Vec<u8> = Vec::new();
        loop {
            if m.can_finish() {
                // 掩蔽器说「此刻可完」：这一串就必须是一份合法文档。
                assert!(valid_doc(&out), "可完而不合法：{:?}", show(&out));
                // 硬终态只能停；顶层数字是「可完未完」，随时可以停，也可以接着写数字。
                if m.finished() || out.len() > 300 || rng.below(4) == 0 {
                    break;
                }
            }
            let mask = m.mask();
            let choices: Vec<u8> = (0u16..256).map(|b| b as u8).filter(|b| mask[*b as usize]).collect();
            assert!(!choices.is_empty(), "还没可完就没有合法字节可走了（死路）：{:?}", show(&out));
            let b = if out.len() > 300 {
                // 收尾偏置：优先闭引号、闭括号，其次取一个非空白字节（冒号位、数字位只剩非空白可走）——
                // 否则会在数组里一直加元素、在冒号位一直堆空白。
                choices
                    .iter()
                    .copied()
                    .find(|b| matches!(b, b'"' | b']' | b'}'))
                    .or_else(|| choices.iter().copied().find(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r')))
                    .unwrap_or(choices[0])
            } else {
                choices[rng.below(choices.len() as u64) as usize]
            };
            assert!(m.step(b), "mask 放行的字节被 step 拒了：{:?} 之后是 {b:02x}", show(&out));
            out.push(b);
            assert!(out.len() < 4096, "收不住：{:?}", show(&out));
        }
        rollouts += 1;
    }
    assert_eq!(rollouts, 4000);
}

#[test]
fn a_rejected_delimiter_does_not_seal_the_number() {
    // 数组里的数字后面来了一个失配的闭括：拒，且数字没有被定值——还能续写。
    let mut m = Masker::new();
    m.feed(b"[1");
    let before = m.mask();
    assert!(!m.step(b'}'));
    assert_eq!(m.mask(), before, "拒绝不改态：还停在数字态");
    assert!(m.step(b'2'));
    assert!(m.feed(b", 3]"));
    assert!(m.finished());
    // 对象里的数字后面来了逗号以外的分隔符：同样拒且不改态。
    let mut m = Masker::new();
    m.feed(b"{\"k\":12");
    let before = m.mask();
    assert!(!m.step(b']'));
    assert_eq!(m.mask(), before);
    assert!(m.feed(b"34}"));
    assert!(m.finished());
    // 顶层裸数字后的尾随空白：拒；数字是「可完未完」，不是终态。
    let mut m = Masker::new();
    m.feed(b"7");
    assert!(!m.step(b' '));
    assert!(!m.finished());
    assert!(m.can_finish());
    assert!(m.step(b'5'), "拒绝之后数字还能续写");
    assert!(m.can_finish() && !m.finished());
}

#[test]
fn rejection_leaves_the_masker_exactly_where_it_was() {
    let (prefix, bad): (&[u8], &[u8]) = (b"[1, \"ab", b"\x01");
    let mut m = Masker::new();
    m.feed(prefix);
    let before = m.mask();
    assert!(!m.feed(bad));
    assert_eq!(m.mask(), before);
    assert!(!m.can_finish());
    // 被拒的字节不占位：从下一个字节接着走。
    assert!(m.feed(b"cd\", true]"));
    assert!(m.finished());
    // 终态之后一切拒，且仍是终态。
    assert!(!m.feed(b" \n"));
    assert!(m.finished());
}

#[test]
fn the_depth_cap_holds_for_mixed_containers_and_a_refused_open_changes_nothing() {
    let open = |k: usize| if k % 2 == 0 { b'[' } else { b'{' };
    let close = |k: usize| if k % 2 == 0 { b']' } else { b'}' };
    // 16 层：每层要么直接闭，要么（对象）带一个键再往下。
    let mut doc: Vec<u8> = Vec::new();
    for k in 0..MAX_DEPTH {
        doc.push(open(k));
        if k % 2 == 1 {
            doc.extend_from_slice(b"\"k\":");
        }
    }
    doc.push(b'0');
    for k in (0..MAX_DEPTH).rev() {
        doc.push(close(k));
    }
    assert!(valid_doc(&doc), "参照不认 16 层：{}", show(&doc));
    assert!(masker_accepts(&doc), "16 层该过：{}", show(&doc));
    // 第 17 层：拒，不改态；随后照常收尾。
    let mut m = Masker::new();
    let head = doc.len() - MAX_DEPTH - 1; // 最内层容器刚开括号之后
    assert!(m.feed(&doc[..head]), "前缀喂不进：{}", show(&doc));
    let before = m.mask();
    assert!(!m.step(b'['));
    assert!(!m.step(b'{'));
    assert_eq!(m.mask(), before, "深度帽的拒绝不改态");
    assert!(m.feed(&doc[head..]));
    assert!(m.finished());
    // 同形多一层：整份拒（参照也拒）。
    // 同形多一层：最内层的值从 0 换成 [0]——第 17 层。
    let mut over = doc[..head].to_vec();
    over.extend_from_slice(b"[0]");
    over.extend_from_slice(&doc[head + 1..]);
    assert!(!valid_doc(&over));
    assert!(!masker_accepts(&over));
}
