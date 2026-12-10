//! 读面与检查核的测试。读面的样板包是手搭的——不经构建器，同时把头注的布局钉成字节。

use super::*;

/// 手搭的最小包：语言 `en`（默认）与 `zh`；键 `a` 与 `b`；占位符名 `n` 与 `who`。
/// `en` 有两条消息，`zh` 缺 `b`。`entries` 每项是（在不在，模板记录）；在不在用 1 与 0。
pub(crate) fn pack_with(en: &[(u8, &[u8])], zh: &[(u8, &[u8])]) -> Vec<u8> {
    let page = |index: u16, entries: &[(u8, &[u8])]| -> Vec<u8> {
        let dir_end = PAGE_HEADER_LEN + entries.len() * TEMPLATE_ENTRY;
        let mut dir = Vec::new();
        let mut blobs = Vec::new();
        for &(present, blob) in entries {
            let at = if present == 0 { 0 } else { dir_end + blobs.len() };
            dir.extend_from_slice(&(at as u32).to_le_bytes());
            dir.extend_from_slice(&(if present == 0 { 0 } else { blob.len() } as u16).to_le_bytes());
            blobs.extend_from_slice(blob);
        }
        let mut page = Vec::new();
        page.extend_from_slice(b"BLPG");
        page.extend_from_slice(&index.to_le_bytes());
        page.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        page.extend_from_slice(&((dir_end + blobs.len()) as u32).to_le_bytes());
        page.extend_from_slice(&0u32.to_le_bytes());
        page.extend(dir);
        page.extend(blobs);
        page.resize(PAGE, 0);
        page
    };
    let mut v = Vec::new();
    // 文件头：魔数、版本 1、flags 0、页 4096、整包 3 页、首页在第 1 页、2 种语言、2 个键、2 个占位符名、池 6 字节。
    v.extend_from_slice(b"BLP1");
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&0u16.to_le_bytes());
    v.extend_from_slice(&(PAGE as u32).to_le_bytes());
    v.extend_from_slice(&(3 * PAGE as u32).to_le_bytes());
    v.extend_from_slice(&(PAGE as u32).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&0u16.to_le_bytes());
    v.extend_from_slice(&6u32.to_le_bytes());
    // 语言表。
    v.extend_from_slice(b"en\0\0\0\0\0\0");
    v.extend_from_slice(&(PAGE as u32).to_le_bytes());
    v.extend_from_slice(&(PAGE as u32).to_le_bytes());
    v.extend_from_slice(b"zh\0\0\0\0\0\0");
    v.extend_from_slice(&(2 * PAGE as u32).to_le_bytes());
    v.extend_from_slice(&(PAGE as u32).to_le_bytes());
    // 键目录（池里 a、b、n、who 依次排）与占位符名目录。
    for (off, len) in [(0u32, 1u16), (1, 1), (2, 1), (3, 3)] {
        v.extend_from_slice(&off.to_le_bytes());
        v.extend_from_slice(&len.to_le_bytes());
        v.extend_from_slice(&0u16.to_le_bytes());
    }
    v.extend_from_slice(b"abnwho");
    v.resize(PAGE, 0);
    v.extend(page(0, en));
    v.extend(page(1, zh));
    v
}

/// `en`：`a` 是「Hi {who:s}」（11 字节记录），`b` 是「{n:n} items」（13 字节记录）；`zh`：`a` 是「你 {who:s}」（11 字节），`b` 缺。
pub(crate) fn hand_pack() -> Vec<u8> {
    let en_a: &[u8] = &[1, 3, 0, b'H', b'i', b' ', 2, 1, 0, 2];
    let en_b: &[u8] = &[2, 0, 0, 1, 1, 6, 0, b' ', b'i', b't', b'e', b'm', b's'];
    let zh_a: &[u8] = &[1, 4, 0, 0xe4, 0xbd, 0xa0, b' ', 2, 1, 0, 2];
    pack_with(&[(1, en_a), (1, en_b)], &[(1, zh_a), (0, &[])])
}

/// 同一批字节、换一下缺消息的位置：这回 `en` 缺 `b`，`zh` 有。
fn reversed_pack() -> Vec<u8> {
    let en_a: &[u8] = &[1, 3, 0, b'H', b'i', b' ', 2, 1, 0, 2];
    let en_b: &[u8] = &[2, 0, 0, 1, 1, 6, 0, b' ', b'i', b't', b'e', b'm', b's'];
    let zh_a: &[u8] = &[1, 4, 0, 0xe4, 0xbd, 0xa0, b' ', 2, 1, 0, 2];
    pack_with(&[(1, en_a), (0, &[])], &[(1, zh_a), (1, en_b)])
}

// 中文模板做成常量：`"…".as_bytes()` 在常量里才是 'static 的。
const NONE_ZH: &[u8] = "无".as_bytes();
const TOTAL_ZH: &[u8] = "共 {total:n}，已有 {n:n}".as_bytes();
const HELLO_ZH: &[u8] = "你好 {name:s}".as_bytes();
const EXTRA_ZH: &[u8] = "多出来的消息".as_bytes();
const TWICE_ZH: &[u8] = "{n:s} 和 {n:s}".as_bytes();

fn tokens(text: &[u8]) -> Vec<Token<'_>> {
    all(text).unwrap_or_else(|e| panic!("{text:?} 分词出错：{e:?}"))
}

/// 整份文本分到底：出错返第一个错。
fn all(text: &[u8]) -> Result<Vec<Token<'_>>, Error> {
    TextTokens::new(text).collect()
}

fn t(bytes: &[u8]) -> Token<'_> {
    Token::Text(bytes)
}

#[test]
fn the_hand_built_pack_parses_and_reads_its_tables_back() {
    let bytes = hand_pack();
    let pack = Pack::parse(&bytes).unwrap();
    assert_eq!(pack.language_count(), 2);
    assert_eq!((pack.language(0), pack.language(1), pack.language(2)), (Some(&b"en"[..]), Some(&b"zh"[..]), None));
    assert_eq!(pack.default_language(), b"en");
    assert_eq!(pack.key_count(), 2);
    assert_eq!((pack.key(0), pack.key(1), pack.key(2)), (Some(&b"a"[..]), Some(&b"b"[..]), None));
    let en = pack.page(b"en").unwrap();
    let zh = pack.page(b"zh").unwrap();
    assert_eq!((en.language(), en.message_count()), (&b"en"[..], 2));
    assert_eq!((zh.language(), zh.message_count()), (&b"zh"[..], 1));
    assert!(en.has(b"a") && en.has(b"b") && zh.has(b"a") && !zh.has(b"b"));
    assert_eq!(en.template(b"a").unwrap().tokens().collect::<Vec<_>>(), vec![t(b"Hi "), Token::Slot { name: b"who", ty: Ty::Text }]);
    assert_eq!(en.template(b"b").unwrap().tokens().collect::<Vec<_>>(), vec![Token::Slot { name: b"n", ty: Ty::Num }, t(b" items")]);
    assert_eq!((en.template(b"b").unwrap().slot_count(), en.template(b"b").unwrap().slots().collect::<Vec<_>>()), (1, vec![Slot { name: b"n", ty: Ty::Num }]));
    assert_eq!(zh.template(b"a").unwrap().tokens().collect::<Vec<_>>(), vec![t("你 ".as_bytes()), Token::Slot { name: b"who", ty: Ty::Text }]);
    assert!(zh.template(b"b").is_none() && zh.template(b"zz").is_none());
    assert!(pack.page(b"fr").is_none());
    assert_eq!(pack.page_for(b"fr").language(), b"en");
    assert_eq!(pack.page_for(b"zh").language(), b"zh");
}

#[test]
fn render_binds_arguments_by_name_and_falls_back_to_the_default_page() {
    let bytes = hand_pack();
    let pack = Pack::parse(&bytes).unwrap();
    let mut out = [0u8; 64];
    let ada = [Argument::text(b"who", b"Ada")];
    assert_eq!(pack.render(b"en", b"a", &ada, &mut out).unwrap(), 6);
    assert_eq!(&out[..6], b"Hi Ada");
    assert_eq!(pack.render(b"zh", b"a", &ada, &mut out).unwrap(), 7);
    assert_eq!(&out[..7], "你 Ada".as_bytes());
    assert_eq!(pack.render(b"en", b"b", &[Argument::num(b"n", 42)], &mut out).unwrap(), 8);
    assert_eq!(&out[..8], b"42 items");
    // zh 缺 b：回落默认页 en 的那条。
    assert_eq!(pack.render(b"zh", b"b", &[Argument::num(b"n", 7)], &mut out).unwrap(), 7);
    assert_eq!(&out[..7], b"7 items");
    // 系统语言连页都没有：整页回落 en。
    assert_eq!(pack.render(b"fr", b"a", &[Argument::text(b"who", b"Bo")], &mut out).unwrap(), 5);
    assert_eq!(&out[..5], b"Hi Bo");
    // 参数的次序无关，多出来的参数不用，同名参数取第一个。
    let extras = [Argument::num(b"n", 9), Argument::text(b"who", b"x"), Argument::num(b"n", 1)];
    assert_eq!(pack.render(b"en", b"b", &extras, &mut out).unwrap(), 7);
    assert_eq!(&out[..7], b"9 items");
    assert_eq!(pack.page(b"en").unwrap().render(b"a", &[Argument::text(b"who", b"Zo")], &mut out).unwrap(), 5);
}

#[test]
fn type_mismatch_missing_argument_and_missing_key_are_errors_not_panics() {
    let bytes = hand_pack();
    let pack = Pack::parse(&bytes).unwrap();
    let mut out = [0xEEu8; 64];
    assert_eq!(pack.render(b"en", b"a", &[Argument::num(b"who", 1)], &mut out), Err(Error::TypeMismatch));
    assert_eq!(pack.render(b"en", b"b", &[Argument::text(b"n", b"x")], &mut out), Err(Error::TypeMismatch));
    assert_eq!(pack.render(b"en", b"a", &[], &mut out), Err(Error::MissingArgument));
    assert_eq!(pack.render(b"en", b"a", &[Argument::text(b"Who", b"A")], &mut out), Err(Error::MissingArgument), "名字分大小写");
    assert_eq!(pack.render(b"en", b"nope", &[], &mut out), Err(Error::MissingKey));
    assert_eq!(out, [0xEE; 64], "出错的那几次，输出缓冲一字不动");
    assert_eq!(pack.render(b"en", b"a", &[Argument::text(b"who", b"A"), Argument::num(b"other", 1)], &mut out).unwrap(), 4);
    assert_eq!(&out[..4], b"Hi A");
    // 默认页也缺的消息才是错；别的语言有就照那个语言的来。
    let bytes = reversed_pack();
    let reversed = Pack::parse(&bytes).unwrap();
    assert_eq!(reversed.render(b"en", b"b", &[Argument::num(b"n", 1)], &mut out), Err(Error::MissingKey));
    assert_eq!(reversed.render(b"fr", b"b", &[Argument::num(b"n", 1)], &mut out), Err(Error::MissingKey));
    assert_eq!(reversed.render(b"zh", b"b", &[Argument::num(b"n", 5)], &mut out).unwrap(), 7);
}

#[test]
fn a_buffer_that_is_too_short_is_refused_without_being_touched() {
    let bytes = hand_pack();
    let pack = Pack::parse(&bytes).unwrap();
    let ada = [Argument::text(b"who", b"Ada")];
    let mut exact = [0u8; 6];
    assert_eq!(pack.render(b"en", b"a", &ada, &mut exact).unwrap(), 6);
    assert_eq!(&exact, b"Hi Ada");
    let mut short = [0xEEu8; 5];
    assert_eq!(pack.render(b"en", b"a", &ada, &mut short), Err(Error::BufferTooSmall));
    assert_eq!(short, [0xEE; 5]);
    assert_eq!(pack.render(b"en", b"a", &ada, &mut []), Err(Error::BufferTooSmall));
    // 数也一样：量的是写出来的宽度，负号算在内。
    let n = [Argument::num(b"n", -12345)];
    let mut exact = [0u8; 12];
    assert_eq!(pack.render(b"en", b"b", &n, &mut exact).unwrap(), 12);
    assert_eq!(&exact, b"-12345 items");
    let mut short = [0u8; 11];
    assert_eq!(pack.render(b"en", b"b", &n, &mut short), Err(Error::BufferTooSmall));
    assert_eq!(short, [0; 11]);
}

#[test]
fn numbers_render_as_decimal_including_the_extremes() {
    let bytes = hand_pack();
    let pack = Pack::parse(&bytes).unwrap();
    for (n, text) in [
        (0i64, "0 items"),
        (7, "7 items"),
        (-1, "-1 items"),
        (10, "10 items"),
        (i64::MAX, "9223372036854775807 items"),
        (i64::MIN, "-9223372036854775808 items"),
    ] {
        let mut out = [0u8; 40];
        let written = pack.render(b"en", b"b", &[Argument::num(b"n", n)], &mut out).unwrap();
        assert_eq!(core::str::from_utf8(&out[..written]).unwrap(), text);
    }
}

#[test]
fn text_templates_tokenize_into_text_and_slots() {
    assert_eq!(tokens(b""), vec![]);
    assert_eq!(tokens(b"plain"), vec![t(b"plain")]);
    assert_eq!(tokens(b"{n:n} of {total:s}"), vec![Token::Slot { name: b"n", ty: Ty::Num }, t(b" of "), Token::Slot { name: b"total", ty: Ty::Text }]);
    assert_eq!(tokens("你".as_bytes()), vec![t("你".as_bytes())]);
    assert_eq!(tokens(b"a } b{nine_9:n} "), vec![t(b"a } b"), Token::Slot { name: b"nine_9", ty: Ty::Num }, t(b" ")]);
    // 占位符的名字与类型两头不许有空白。
    assert_eq!(all(b"{ nine_9:n }"), Err(Error::BadTemplate));
    assert_eq!(all(b"{nine_9:n }"), Err(Error::BadTemplate));
    // 写法不对的都是 BadTemplate。
    for bad in ["Hi {name", "Hi {name}", "Hi {name:x}", "Hi {name:ss}", "Hi {:s}", "Hi {}", "Hi {na me:s}", "Hi {na-me:n}"] {
        assert_eq!(all(bad.as_bytes()), Err(Error::BadTemplate), "{bad:?}");
    }
    assert_eq!(all(b"{a:n}{b:s}").map(|tokens| tokens.len()), Ok(2), "首尾相接的两个占位符");
    let underscores = "_".repeat(255);
    let longest = ["{", underscores.as_str(), ":n}"].concat();
    assert!(all(longest.as_bytes()).is_ok(), "255 字节的名字还行");
    let too_long = format!("{{{}:n}}", "_".repeat(256));
    assert_eq!(all(too_long.as_bytes()), Err(Error::BadTemplate));
}

#[test]
fn every_truncation_and_every_single_byte_change_is_handled_without_panicking() {
    let bytes = hand_pack();
    for cut in 0..bytes.len() {
        assert_eq!(Pack::parse(&bytes[..cut]).err(), Some(Error::Truncated), "截到 {cut} 字节");
    }
    let (mut accepted, mut rejected) = (0usize, 0usize);
    for at in 0..bytes.len() {
        for value in [0x00u8, 0xFF, bytes[at] ^ 0x01] {
            if value == bytes[at] {
                continue; // 改成原值不算改
            }
            let mut changed = bytes.clone();
            changed[at] = value;
            match Pack::parse(&changed) {
                Err(_) => rejected += 1,
                Ok(pack) => {
                    accepted += 1;
                    // 还认的包必须自洽可用：逐个语言逐个键套参，不许 panic。
                    for language in [b"en".as_slice(), b"zh", b"fr"] {
                        for key in [b"a".as_slice(), b"b", b"zz"] {
                            let mut out = [0u8; 64];
                            let _ = pack.render(language, key, &[Argument::text(b"who", b"X"), Argument::num(b"n", 1)], &mut out);
                        }
                    }
                }
            }
        }
    }
    // 解释区是三段：目录到第 102 字节（32 + 32 + 16 + 16 + 6）、en 页到页内第 52 字节、zh 页到页内第 39 字节。
    // 改在它们之外（零填充）一定还认；改在它们里面，只有纯数据的字节（标签、名字、字面文本）才可能还认。
    let uninterpreted = (PAGE - 102) + (PAGE - 52) + (PAGE - 39);
    assert!(accepted >= 2 * uninterpreted, "还认的改动比不解释区还少：{accepted}");
    assert!(rejected >= 2 * (102 + 52 + 39) - 60, "解释区里的改动大半都拒了：{rejected}");
}

#[test]
fn misaligned_pages_bad_headers_and_inconsistent_tables_are_refused() {
    let good = hand_pack();
    assert_eq!(Pack::parse(&good).map(|_| ()), Ok(()));
    let en = PAGE;
    let zh = 2 * PAGE;
    // (改哪里、改成什么、期望的错)。样板包的每个字节都有数：
    // 头 0..32；语言表 32..64（en 的页偏移在 40、页长在 44；zh 的在 56、60）；
    // 键目录 64..80（a 在 64，b 在 72）；占位符名目录 80..96（n 在 80，who 在 88）；池 96..102「abnwho」；
    // en 页：条目 a 在 +16（偏移 28、长 11）、b 在 +22（偏移 39、长 13），记录从 +28 起，used 是 52；
    // zh 页：条目 a 在 +16（偏移 28、长 11），b 在 +22（空位），used 是 39。
    let cases: &[(usize, &[u8], Error)] = &[
        (0, b"X", Error::BadMagic),
        (4, &[2], Error::BadVersion),
        (6, &[1], Error::BadTable),
        (9, &[0], Error::BadTable),
        (12, &[1], Error::Truncated),
        (16, &[1], Error::NotPageAligned),
        (20, &[1], Error::BadTable),
        (20, &[3], Error::BadTable),
        (22, &[1], Error::BadTable),
        (22, &[3], Error::BadTable),
        (24, &[1], Error::BadTable),
        (24, &[3], Error::BadTable),
        (26, &[1], Error::BadTable),
        (28, &[7], Error::BadTable),
        (28, &[9], Error::BadTable),
        // 标签中间夹 NUL、NUL 之后又有字：不是「NUL 补齐」。
        (33, &[0, b'n'], Error::BadTable),
        (49, &[0, b'h'], Error::BadTable),
        (40, &[1], Error::NotPageAligned),
        (45, &[0], Error::NotPageAligned),
        // en 的页长成两页：压到 zh 的页上。
        (45, &[0x20], Error::BadTable),
        (56, &[1], Error::NotPageAligned),
        // zh 的页长成两页：伸出包外。
        (61, &[0x20], Error::BadTable),
        // 键目录：乱序、伸进池外、空名、重复。
        (64, &[2], Error::BadTable),
        (64, &[8], Error::BadTable),
        (68, &[0], Error::BadTable),
        (72, &[0], Error::BadTable),
        // 占位符名目录：乱序、不是名字、空名、长度对不上池长。
        (88, &[0], Error::BadTable),
        (88, &[4], Error::BadTable),
        (92, &[0], Error::BadTable),
        (92, &[2], Error::BadTable),
        // 池里的字：键重名。
        (96, &[b'b'], Error::BadTable),
        // en 页：页头与条目目录。
        (en, b"X", Error::BadMagic),
        (en + 4, &[1], Error::BadTable),
        (en + 6, &[1], Error::BadTable),
        (en + 6, &[3], Error::BadTable),
        (en + 8, &[0], Error::BadTable),
        (en + 8, &[49], Error::BadTable),
        (en + 12, &[1], Error::BadTable),
        (en + 16, &[27], Error::BadTable),
        (en + 16, &[0], Error::BadTable),
        (en + 22, &[41], Error::BadTable),
        (en + 22, &[0], Error::BadTable),
        // en 页：模板记录——不认识的记录、长度伸出模板、占位符名字下标越界、类型不认识。
        (en + 28, &[3], Error::BadTemplate),
        (en + 29, &[200], Error::BadTemplate),
        (en + 34, &[3], Error::BadTemplate),
        (en + 35, &[2], Error::BadTemplate),
        (en + 42, &[3], Error::BadTemplate),
        (en + 43, &[5], Error::BadTemplate),
        // zh 页。
        (zh, b"X", Error::BadMagic),
        (zh + 4, &[0], Error::BadTable),
        (zh + 8, &[38], Error::BadTable),
        (zh + 9, &[0x10], Error::BadTable),
        (zh + 22, &[3], Error::BadTable),
    ];
    for &(at, value, expected) in cases {
        let mut changed = good.clone();
        changed[at..at + value.len()].copy_from_slice(value);
        assert_eq!(Pack::parse(&changed).err(), Some(expected), "把第 {at} 字节改成 {value:?}");
    }
    // 包后面还跟着字节。
    let mut longer = good.clone();
    longer.extend_from_slice(&[0u8; PAGE]);
    assert_eq!(Pack::parse(&longer).err(), Some(Error::BadTable));
    // 两种语言的页重叠：zh 的页挪到 en 的页上。
    let mut overlap = good.clone();
    overlap[56..60].copy_from_slice(&(PAGE as u32).to_le_bytes());
    assert_eq!(Pack::parse(&overlap).err(), Some(Error::BadTable));
}

fn messages(language: &'static [u8], list: &'static [(&'static [u8], &'static [u8])]) -> Messages<'static> {
    Messages { language, messages: list }
}

#[test]
fn consistent_languages_pass_and_a_single_language_always_passes() {
    let en = messages(b"en", &[(b"k1", b"Hello {name:s}"), (b"k2", b"{n:n} of {total:n}"), (b"k3", b"No slots")]);
    let zh = messages(b"zh", &[(b"k3", NONE_ZH), (b"k2", TOTAL_ZH), (b"k1", HELLO_ZH), (b"k4", EXTRA_ZH)]);
    let mut out = [Problem { kind: ProblemKind::MissingMessage, language: 0, key: 0, name: b"" }; 8];
    assert_eq!(check(&[en, zh], &mut out), 0, "占位符次序不同、别的语言多出消息都不算问题：{:?}", &out[..4]);
    assert_eq!(check(&[en], &mut out), 0);
    // 只有一种语言时模板写得再离谱也恒过——没有可比的对象。
    assert_eq!(check(&[messages(b"en", &[(b"k", b"Hi {name")])], &mut out), 0);
    assert_eq!(check(&[], &mut out), 0);
}

#[test]
fn a_missing_message_a_missing_placeholder_and_a_type_mismatch_are_each_reported() {
    let en = messages(b"en", &[(b"k1", b"{a:n} {b:s}"), (b"k2", b"x")]);
    let zh = messages(b"zh", &[(b"k1", b"{a:s}")]);
    let fr = messages(b"fr", &[(b"k1", b"{a:n} {b:s} {c:n}"), (b"k2", b"y")]);
    let mut out = [Problem { kind: ProblemKind::MissingMessage, language: 0, key: 0, name: b"" }; 8];
    assert_eq!(check(&[en, zh, fr], &mut out), 4, "zh：a 同名异型、b 缺；fr：c 多出来；k2：zh 缺消息");
    let p = |kind, language, key, name| Problem { kind, language, key, name };
    assert_eq!(
        out[..4],
        [
            p(ProblemKind::PlaceholderType, 1, 0, b"a"),
            p(ProblemKind::PlaceholderSet, 1, 0, b"b"),
            p(ProblemKind::PlaceholderSet, 2, 0, b"c"),
            p(ProblemKind::MissingMessage, 1, 1, b""),
        ]
    );
    // 两边都有、只差名字：互报缺失。
    let en = messages(b"en", &[(b"k", b"{a:n}")]);
    let zh = messages(b"zh", &[(b"k", b"{b:n}")]);
    assert_eq!(check(&[en, zh], &mut out), 2);
    assert_eq!(out[..2], [p(ProblemKind::PlaceholderSet, 1, 0, b"a"), p(ProblemKind::PlaceholderSet, 1, 0, b"b")]);
}

#[test]
fn bad_templates_and_repeated_placeholders_are_reported_once() {
    let p = |kind, language, key, name| Problem { kind, language, key, name };
    let mut out = [p(ProblemKind::MissingMessage, 0, 0, b""); 8];
    let en = messages(b"en", &[(b"k1", b"Hi {name")]);
    let zh = messages(b"zh", &[(b"k1", b"x")]);
    assert_eq!(check(&[en, zh], &mut out), 1, "参照模板写坏了：报一次，归语言 0");
    assert_eq!(out[0], p(ProblemKind::BadTemplate, 0, 0, b""));
    let en = messages(b"en", &[(b"k1", b"{a:n} fine")]);
    let zh = messages(b"zh", &[(b"k1", b"{a:n")]);
    assert_eq!(check(&[en, zh], &mut out), 1);
    assert_eq!(out[0], p(ProblemKind::BadTemplate, 1, 0, b""));
    // 同一个占位符出现两次：只报一次。
    let en = messages(b"en", &[(b"k1", b"{n:n} and {n:n}")]);
    let zh = messages(b"zh", &[(b"k1", TWICE_ZH)]);
    assert_eq!(check(&[en, zh], &mut out), 1);
    assert_eq!(out[0], p(ProblemKind::PlaceholderType, 1, 0, b"n"));
    assert_eq!(check(&[en, messages(b"zh", &[(b"k1", b"{n:n} und {n:n}")])], &mut out), 0);
}

#[test]
fn the_report_buffer_is_bounded_and_the_count_is_still_true() {
    let keys: Vec<(&'static [u8], &'static [u8])> = (0..50u32).map(|i| (leak(format!("k{i:02}")), b"{a:n}" as &[u8])).collect();
    let en = Messages { language: b"en", messages: &keys };
    let zh = messages(b"zh", &[]);
    let mut out = [Problem { kind: ProblemKind::MissingMessage, language: 0, key: 0, name: b"" }; 4];
    assert_eq!(check(&[en, zh], &mut out), 50, "总数照实报");
    assert_eq!(
        out.iter().map(|p| (p.kind, p.language, p.key)).collect::<Vec<_>>(),
        (0..4).map(|k| (ProblemKind::MissingMessage, 1usize, k)).collect::<Vec<_>>(),
        "缓冲里是最先找到的几条",
    );
    assert_eq!(check(&[en, zh], &mut []), 50, "缓冲为零也不丢总数");
}

fn leak(s: String) -> &'static [u8] {
    Box::leak(s.into_bytes().into_boxed_slice())
}
