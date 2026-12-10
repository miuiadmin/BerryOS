//! berry-crypto 信任账本与策略件的对抗边界 host 测试（2026-12-07 车道自主查漏
//! Wave 3）。`src/ledger.rs` / `src/admit.rs` 的内联测试钉的是规范形与逐点拒面；
//! 本文件只走公开 API，补三样：
//!
//! - **单一解释**：条目与记录内的键各至多一次、策略件的 `tier` 至多一次——重复即
//!   拒。此前标量键是「后者胜」：同一份文件在别的解析器手里是另一种读法（TOML
//!   里同表重复键本就非法），信任根与档位面上不能留。
//! - **注释不伤形**：多行 `anchors = […]` 值窗里，中间行的行尾注释带孤立括号
//!   曾把值窗一路延到文尽（合法账本被判坏）；注释里的括号、引号、整行注释都不
//!   得改变解析结果。
//! - **属性**：合法账本 + 随机突变只给两种结局——拒（理由在闭集词表内）或收下
//!   且重发射是规范形、再解析幂等；每个前缀同理；三张帽与源长帽的两侧。

use berry_crypto::{
    admit::{parse_policy, Policy, PolicyFileErr, POLICY_SRC_MAX},
    ledger::{
        bump_gen, bump_ver, check_gen, check_ver, AnchorType, AppSource, LedgerErr, TrustLedger,
        ANCHORS_MAX, APPS_MAX, LEDGER_SRC_MAX, LINEAGES_MAX, PK_HEX_LEN,
    },
};

const WORDS: &[&str] = &[
    "too-large",
    "bad-line",
    "unknown-section",
    "unknown-key",
    "dup-key",
    "missing-key",
    "bad-schema",
    "bad-lineage",
    "bad-num",
    "bad-anchors",
    "bad-pk",
    "unknown-anchor-type",
    "v4-non-empty",
    "dup-lineage",
    "dup-anchor",
    "too-many-lineages",
    "no-lineage",
    "bad-out-len",
    "gen-rollback",
    "ver-rollback",
    "unknown-source",
    "dup-app",
    "too-many-apps",
];

fn hex32(byte: u8) -> String {
    format!("{byte:02x}").repeat(32)
}

/// 一条 lineage 条目的规范形文本（与 `emit` 逐字节同形）。
fn lineage(id: &str, pks: &[u8], ty: &str, gen_max: u32) -> String {
    let mut s = format!("\n[[lineage]]\nid = \"{id}\"\nanchors = [\n");
    for b in pks {
        s += &format!("  {{ pk = \"{}\", type = \"{ty}\" }},\n", hex32(*b));
    }
    s += &format!(
        "]\ngen_max = {gen_max}\nver_max = 0\nkind = \"\"\nissued_by = \"\"\ncert_status = \"\"\nlast_revision = 0\n"
    );
    s
}

/// 一条 `[[app]]` 记录的规范形文本。
fn app(id: &str, pk_byte: u8, source: &str, boots: u32, ver_max: u32) -> String {
    format!(
        "\n[[app]]\nid = \"{id}\"\npk = \"{}\"\nsource = \"{source}\"\nboots = {boots}\nver_max = {ver_max}\n",
        hex32(pk_byte)
    )
}

fn ledger_text(parts: &[String]) -> String {
    let mut s = String::from("schema = 1\n");
    for p in parts {
        s += p;
    }
    s
}

fn emit_of(text: &[u8]) -> Vec<u8> {
    let l = TrustLedger::parse(text).expect("应收");
    let mut out = vec![0xEE; 4 * LEDGER_SRC_MAX];
    let n = l.emit(&mut out).expect("发得出");
    out.truncate(n);
    out
}

// ---- 独立随机源（splitmix64）----

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// 敌意字节：偏置到结构字符与边界值。
    fn byte(&mut self) -> u8 {
        match self.next() % 3 {
            0 => {
                const STRUCT: &[u8] = b"\n=\" #[]{}0a9z._-,\t\r";
                STRUCT[self.next() as usize % STRUCT.len()]
            }
            1 => [0u8, 0xFF, 0x7F, 0x80, 0xC3, 0xE4, b'[', b']', b'"', b'#'][self.next() as usize % 10],
            _ => self.next() as u8,
        }
    }
}

// ─── 1. 单一解释：重复键 ───

#[test]
fn duplicate_keys_inside_an_entry_or_record_are_rejected() {
    let other = hex32(0x22);
    // 条目九键各重复一次（同值 / 换值两种）。
    let dups: [(&str, String, String); 8] = [
        ("id", "id = \"root\"".into(), "id = \"other\"".into()),
        ("anchors", format!("anchors = [ {{ pk = \"{}\", type = \"system\" }} ]", hex32(0x11)), format!("anchors = [ {{ pk = \"{other}\", type = \"tofu\" }} ]")),
        ("gen_max", "gen_max = 0".into(), "gen_max = 7".into()),
        ("ver_max", "ver_max = 0".into(), "ver_max = 7".into()),
        ("kind", "kind = \"\"".into(), "kind = \"odm\"".into()),
        ("issued_by", "issued_by = \"\"".into(), "issued_by = \"x\"".into()),
        ("cert_status", "cert_status = \"\"".into(), "cert_status = \"x\"".into()),
        ("last_revision", "last_revision = 0".into(), "last_revision = 1".into()),
    ];
    let base = ledger_text(&[lineage("root", &[0x11], "system", 0)]);
    assert_eq!(TrustLedger::parse(base.as_bytes()).err(), None, "基线合法");
    for (key, same, changed) in dups {
        for line in [&same, &changed] {
            // 重复行追加在条目尾：重复检查先于值校验——换值的那行也报 DupKey。
            let t = format!("{base}{line}\n");
            assert_eq!(TrustLedger::parse(t.as_bytes()).err(), Some(LedgerErr::DupKey), "{key}（尾部）：{line}");
        }
        // 同值重复行插在条目中部（anchors 之前）：后到的原行报 DupKey。
        let t = base.replacen("anchors = [", &format!("{same}\nanchors = ["), 1);
        assert_eq!(TrustLedger::parse(t.as_bytes()).err(), Some(LedgerErr::DupKey), "{key}（中部）");
        // 对照：换值的那行插在前头就是「首次出现」——理由随值走（非重复键面）。
        let t = base.replacen("anchors = [", &format!("{changed}\nanchors = ["), 1);
        let got = TrustLedger::parse(t.as_bytes()).err();
        let first_is_value_error = matches!(got, Some(LedgerErr::V4NonEmpty) if key != "id");
        let second_is_dup = got == Some(LedgerErr::DupKey);
        assert!(first_is_value_error || second_is_dup, "{key}（换值在前）：{got:?}");
    }
    // 记录五键同理。
    let base = ledger_text(&[lineage("root", &[0x11], "system", 0), app("APPDEMO", 0x33, "builtin", 1, 5)]);
    let dups: [(&str, String); 5] = [
        ("id", "id = \"APPDEMO\"".into()),
        ("pk", format!("pk = \"{}\"", hex32(0x44)).into()),
        ("source", "source = \"sideload\"".into()),
        ("boots", "boots = 9".into()),
        ("ver_max", "ver_max = 9".into()),
    ];
    for (key, line) in dups {
        let t = format!("{base}{line}\n");
        assert_eq!(TrustLedger::parse(t.as_bytes()).err(), Some(LedgerErr::DupKey), "app {key}");
    }
    // 对照：同名键出现在不同条目 / 不同节里不是重复。
    let two = ledger_text(&[lineage("root", &[0x11], "system", 0), lineage("oem", &[0x22], "tofu", 3), app("root", 0x33, "builtin", 0, 0)]);
    let l = TrustLedger::parse(two.as_bytes()).expect("不同条目的同名键合法");
    assert_eq!(l.lineages().len(), 2);
    assert_eq!(l.apps().len(), 1);
    assert_eq!(l.find_lineage(b"root").map(|e| e.gen_max), Some(0));
    assert_eq!(l.find_lineage(b"oem").map(|e| e.gen_max), Some(3));
    // schema 重复沿用既有理由。
    let t = format!("schema = 1\n{base}");
    assert_eq!(TrustLedger::parse(t.as_bytes()).err(), Some(LedgerErr::BadSchema));
}

// ─── 2. 注释不伤形 ───

#[test]
fn comments_inside_a_multiline_anchors_array_do_not_change_the_parse() {
    let pk = hex32(0x11);
    let pk2 = hex32(0x22);
    let canonical = ledger_text(&[lineage("root", &[0x11, 0x22], "system", 5)]);
    let want = emit_of(canonical.as_bytes());
    assert_eq!(want, canonical.as_bytes(), "夹具本身即规范形");
    let head = "schema = 1\n\n[[lineage]]\nid = \"root\"\n";
    let tail = "gen_max = 5\nver_max = 0\nkind = \"\"\nissued_by = \"\"\ncert_status = \"\"\nlast_revision = 0\n";
    // (说明, anchors 块)。
    let forms: [(&str, String); 9] = [
        ("中间行尾注带孤立 [", format!("anchors = [\n  {{ pk = \"{pk}\", type = \"system\" }}, # primary [root\n  {{ pk = \"{pk2}\", type = \"system\" }},\n]\n")),
        ("中间行尾注带孤立 {", format!("anchors = [\n  {{ pk = \"{pk}\", type = \"system\" }}, # {{\n  {{ pk = \"{pk2}\", type = \"system\" }},\n]\n")),
        ("中间行尾注带孤立的 } 与 ]", format!("anchors = [\n  {{ pk = \"{pk}\", type = \"system\" }}, # }} ]\n  {{ pk = \"{pk2}\", type = \"system\" }},\n]\n")),
        ("锚间整行注释带括号与引号", format!("anchors = [\n  {{ pk = \"{pk}\", type = \"system\" }},\n  # it's [the \"root\" key {{\n  {{ pk = \"{pk2}\", type = \"system\" }},\n]\n")),
        ("末行尾注带 [", format!("anchors = [\n  {{ pk = \"{pk}\", type = \"system\" }},\n  {{ pk = \"{pk2}\", type = \"system\" }},\n] # closes the array [\n")),
        ("首行尾注带 ]", format!("anchors = [ # array {{\n  {{ pk = \"{pk}\", type = \"system\" }},\n  {{ pk = \"{pk2}\", type = \"system\" }},\n]\n")),
        ("多行注释连排", format!("anchors = [\n  {{ pk = \"{pk}\", type = \"system\" }},\n  # [1\n  # ]2\n  # {{{{ 3\n  {{ pk = \"{pk2}\", type = \"system\" }},\n  # ]\n]\n")),
        ("头注与键后注", format!("# ledger\nanchors = [ # open\n  {{ pk = \"{pk}\", type = \"system\" }}, # one\n  {{ pk = \"{pk2}\", type = \"system\" }}, # two\n]\n# after\n")),
        ("不带尾逗号 + 行尾注", format!("anchors = [\n  {{ pk = \"{pk}\", type = \"system\" }}, # a\n  {{ pk = \"{pk2}\", type = \"system\" }} # b\n]\n")),
    ];
    for (name, block) in forms {
        let t = format!("{head}{block}{tail}");
        let got = emit_of(t.as_bytes());
        assert_eq!(got, want, "{name}");
    }
    // 注释藏不住结构伤：未闭合仍然拒（注释行一路吃到文尽）、串内 # 拒、
    // 注释里的括号也不能替真括号收口。
    let open = format!("{head}anchors = [\n  {{ pk = \"{pk}\", type = \"system\" }},\n  # ]\n{tail}");
    assert_eq!(TrustLedger::parse(open.as_bytes()).err(), Some(LedgerErr::BadAnchors), "注释里的 ] 不算收口");
    let hash_in_str = format!("{head}anchors = [\n  {{ pk = \"{pk}#\", type = \"system\" }},\n]\n{tail}");
    assert!(TrustLedger::parse(hash_in_str.as_bytes()).is_err(), "串内 #");
    let junk_after = format!("{head}anchors = [\n  {{ pk = \"{pk}\", type = \"system\" }},\n] trailing\n{tail}");
    assert!(TrustLedger::parse(junk_after.as_bytes()).is_err(), "收口后的裸词");
}

// ─── 3. 属性 ───

#[test]
fn mutation_storm_only_yields_a_closed_vocabulary_or_a_canonical_reparse() {
    let base = ledger_text(&[
        lineage("root", &[0x11], "system", 4),
        lineage("oem-main", &[0x22, 0x33], "oem-system", 9),
        app("APPDEMO", 0x44, "builtin", 3, 1002001),
        app("HELLO", 0x55, "sideload", 0, 0),
    ]);
    let digits: Vec<usize> = base.bytes().enumerate().filter(|(_, b)| b.is_ascii_digit()).map(|(i, _)| i).collect();
    assert!(digits.len() >= 8);
    let mut r = Rng(0x1ED6E5);
    let (mut ok_n, mut err_n, mut benign_ok) = (0usize, 0usize, 0usize);
    for step in 0..6000 {
        let benign = step % 4 != 3;
        let mut m = base.clone().into_bytes();
        match step % 4 {
            0 => {} // 原样
            1 => {
                // 良性：换一个数字字节（水位 / 计数变值——不产生前导零）。
                let at = digits[(r.next() as usize) % digits.len()];
                m[at] = b'1' + (r.next() % 9) as u8;
            }
            2 => {
                // 良性：尾随一行注释（剥后零语义；含 CR / tab 的按全文级拒）。
                let n = 1 + r.next() % 24;
                m.push(b'#');
                m.extend((0..n).map(|_| r.byte()));
                m.push(b'\n');
            }
            _ => {
                // 敌意：1 到 6 处随机字节替换。
                for _ in 0..1 + r.next() % 6 {
                    let at = (r.next() as usize) % m.len();
                    m[at] = r.byte();
                }
            }
        }
        match TrustLedger::parse(&m) {
            Err(e) => {
                err_n += 1;
                assert!(WORDS.contains(&e.word()), "词表外拒因 {}", e.word());
            }
            Ok(l) => {
                ok_n += 1;
                if benign {
                    benign_ok += 1;
                }
                let mut out = vec![0xEE; 4 * LEDGER_SRC_MAX];
                let n = l.emit(&mut out).expect("收下的必发得出");
                let again = TrustLedger::parse(&out[..n]).expect("重发射必再解析");
                let mut out2 = vec![0xEE; 4 * LEDGER_SRC_MAX];
                let n2 = again.emit(&mut out2).expect("再发射");
                assert_eq!(n2, n);
                assert_eq!(out2[..n2], out[..n], "emit∘parse 幂等");
                assert!(l.lineages().len() >= 1 && l.lineages().len() <= LINEAGES_MAX);
                assert!(l.apps().len() <= APPS_MAX);
                for e in l.lineages() {
                    assert!((1..=16).contains(&e.id().len()));
                    assert!((1..=ANCHORS_MAX).contains(&e.anchors().len()));
                    for a in e.anchors() {
                        assert!(matches!(
                            a.ty,
                            AnchorType::Tofu | AnchorType::System | AnchorType::Ca | AnchorType::OemSystem
                        ));
                    }
                }
                for a in l.apps() {
                    assert!(matches!(a.source, AppSource::Builtin | AppSource::Sideload));
                }
            }
        }
    }
    // 原样 1500 恒收；换数字与加注释各有 1500，绝大多数照收——良性变体的收下
    // 数有下界，敌意变体收下的必是规范形。
    assert!(benign_ok >= 3300, "良性变体收下 {benign_ok}");
    assert!(ok_n > 3500 && err_n >= 1200, "风暴不是空转：收 {ok_n} 拒 {err_n}");
}

#[test]
fn every_prefix_of_a_canonical_ledger_is_rejected_or_is_its_own_canonical_prefix() {
    let base = ledger_text(&[
        lineage("root", &[0x11, 0x22], "system", 4),
        lineage("oem", &[0x33], "tofu", 0),
        app("APPDEMO", 0x44, "builtin", 3, 7),
    ]);
    assert_eq!(emit_of(base.as_bytes()), base.as_bytes(), "夹具本身即规范形");
    let n = base.len();
    let mut ok_n = 0usize;
    for cut in 0..n {
        match TrustLedger::parse(base[..cut].as_bytes()) {
            Err(e) => assert!(WORDS.contains(&e.word())),
            Ok(l) => {
                ok_n += 1;
                let mut out = vec![0xEE; 4 * LEDGER_SRC_MAX];
                let m = l.emit(&mut out).expect("发得出");
                assert_eq!(&out[..m], &base.as_bytes()[..m], "前缀 {cut}：收下的恰是规范前缀");
                // 前缀尾上多出的只能是被忽略的字节（换行、空行）；去尾换行的
                // 那一档反过来比重发射少一字节。
                assert!(m <= cut + 1, "前缀 {cut}：重发射长 {m}");
                assert!(m + 1 >= cut, "前缀 {cut}：重发射 {m}——前缀尾上有非忽略字节却被吞了");
            }
        }
    }
    // 只有停在三条目边界的前缀收得下：带尾换行、去尾换行、连同下一节前的
    // 空行各一档（第一档只在后两条目前有）。
    assert!(ok_n >= 6 && ok_n <= 9, "收下的前缀数 {ok_n}");
    assert_eq!(TrustLedger::parse(base[..n - 1].as_bytes()).err(), None, "无尾换行照收");
}

#[test]
fn caps_and_source_length_have_both_sides_pinned() {
    let eight: Vec<u8> = (1..=8).collect();
    let ok = ledger_text(&[lineage("root", &eight, "system", 0)]);
    assert_eq!(TrustLedger::parse(ok.as_bytes()).err(), None, "8 锚");
    let mut nine = eight.clone();
    nine.push(9);
    let over = ledger_text(&[lineage("root", &nine, "system", 0)]);
    assert_eq!(TrustLedger::parse(over.as_bytes()).err(), Some(LedgerErr::BadAnchors), "9 锚");

    let ids = ["aaaa", "bbbb", "cccc", "dddd", "eeee", "ffff", "gggg", "hhhh"];
    let eight_lin: Vec<String> = ids.iter().map(|id| lineage(id, &[0x11], "system", 0)).collect();
    let ok = ledger_text(&eight_lin);
    assert_eq!(TrustLedger::parse(ok.as_bytes()).err(), None, "8 条目");
    let mut over = eight_lin.clone();
    over.push(lineage("iiii", &[0x11], "system", 0));
    assert_eq!(TrustLedger::parse(ledger_text(&over).as_bytes()).err(), Some(LedgerErr::TooManyLineages), "9 条目");

    let apps: Vec<String> = (0..APPS_MAX).map(|i| app(&format!("APP{i:02}"), 0x11, "builtin", 0, 0)).collect();
    let mut parts = vec![lineage("root", &[0x11], "system", 0)];
    parts.extend(apps.clone());
    let ok = ledger_text(&parts);
    assert_eq!(TrustLedger::parse(ok.as_bytes()).err(), None, "{APPS_MAX} 条记录");
    parts.push(app("APPMORE", 0x11, "builtin", 0, 0));
    assert_eq!(TrustLedger::parse(ledger_text(&parts).as_bytes()).err(), Some(LedgerErr::TooManyApps));

    // 源长帽：尾注补到恰 LEDGER_SRC_MAX 收、多一字节 TooLarge（帽在一切之前）。
    let tiny = ledger_text(&[lineage("root", &[0x11], "system", 0)]);
    let mut padded = tiny.clone();
    padded.push('#');
    while padded.len() < LEDGER_SRC_MAX {
        padded.push('x');
    }
    assert_eq!(padded.len(), LEDGER_SRC_MAX);
    assert_eq!(TrustLedger::parse(padded.as_bytes()).err(), None, "恰 #{LEDGER_SRC_MAX}");
    padded.push('x');
    assert_eq!(TrustLedger::parse(padded.as_bytes()).err(), Some(LedgerErr::TooLarge));
    let mut junk = vec![b'x'; LEDGER_SRC_MAX + 1];
    junk[0] = b'\r';
    assert_eq!(TrustLedger::parse(&junk).err(), Some(LedgerErr::TooLarge), "超长先于 CR");
    junk.truncate(LEDGER_SRC_MAX);
    assert_eq!(TrustLedger::parse(&junk).err(), Some(LedgerErr::BadLine), "帽内看 CR");
    // 发射缓冲：恰长收、少一字节 BadOutLen。
    let l = TrustLedger::parse(tiny.as_bytes()).unwrap();
    let mut tight = vec![0xEE; tiny.len()];
    assert_eq!(l.emit(&mut tight), Ok(tiny.len()));
    let mut short = vec![0xEE; tiny.len() - 1];
    assert_eq!(l.emit(&mut short), Err(LedgerErr::BadOutLen));
    let mut empty = vec![0xEE; 0];
    assert_eq!(l.emit(&mut empty), Err(LedgerErr::BadOutLen));
}

#[test]
fn literal_boundary_rows() {
    let one = |anchors: &str| -> String {
        format!("schema = 1\n\n[[lineage]]\nid = \"root\"\nanchors = {anchors}\ngen_max = 0\nver_max = 0\nkind = \"\"\nissued_by = \"\"\ncert_status = \"\"\nlast_revision = 0\n")
    };
    let good = hex32(0xab);
    let mut rows: Vec<(String, Option<LedgerErr>)> = vec![
        (one(&format!("[ {{ pk = \"{good}\", type = \"system\" }} ]")), None),
        (one(&format!("[ {{ type = \"system\", pk = \"{good}\" }} ]")), None, ), // 键序两可
        (one(&format!("[ {{ pk = \"{}\", type = \"system\" }} ]", good.to_uppercase())), Some(LedgerErr::BadPk)),
        (one(&format!("[ {{ pk = \"{}\", type = \"system\" }} ]", &good[..PK_HEX_LEN - 1])), Some(LedgerErr::BadPk)),
        (one(&format!("[ {{ pk = \"{}0\", type = \"system\" }} ]", good)), Some(LedgerErr::BadPk)),
        (one(&format!("[ {{ pk = \"{}\", type = \"root\" }} ]", good.replace('a', "g"))), Some(LedgerErr::BadPk)),
        (one(&format!("[ {{ pk = \"{good}\", type = \"root\" }} ]")), Some(LedgerErr::UnknownAnchorType)),
        (one(&format!("[ {{ pk = \"{good}\" }} ]")), Some(LedgerErr::MissingKey)),
        (one(&format!("[ {{ pk = \"{good}\", type = \"system\", pk = \"{good}\" }} ]")), Some(LedgerErr::DupKey)),
        (one(&format!("[ {{ pk = \"{good}\", type = \"system\" }}, {{ pk = \"{good}\", type = \"system\" }} ]")), Some(LedgerErr::DupAnchor)),
        (one(&format!("[ {{ pk = \"{good}\", extra = \"x\", type = \"system\" }} ]")), Some(LedgerErr::UnknownKey)),
        (one(&format!("[ {{ pk = \"{good}\", type = \"system\" }} ] ]")), Some(LedgerErr::BadAnchors)),
        (one("[]"), Some(LedgerErr::BadAnchors)),
        (one("[]"), Some(LedgerErr::BadAnchors)),
        ("schema = 1\n\n[[lineage]]\nid = \"root\"\nanchors =\n".to_string(), Some(LedgerErr::BadLine)),
    ];
    for num in ["0", "4294967295"] {
        rows.push((one(&format!("[ {{ pk = \"{good}\", type = \"system\" }} ]")).replace("gen_max = 0", &format!("gen_max = {num}")), None));
    }
    for num in ["01", "4294967296", "-1", "+1", "1_0", "0x1", "1.0", "1e3"] {
        let t = one(&format!("[ {{ pk = \"{good}\", type = \"system\" }} ]")).replace("gen_max = 0", &format!("gen_max ={num}"));
        rows.push((t, Some(LedgerErr::BadNum)));
    }
    // 值两侧空格是容忍集（= 两侧与值域外沿），不是坏数。
    let spaced = one(&format!("[ {{ pk = \"{good}\", type = \"system\" }} ]")).replace("gen_max = 0", "gen_max =   1   ");
    rows.push((spaced, None));
    for (t, want) in rows {
        assert_eq!(TrustLedger::parse(t.as_bytes()).err(), want, "{t:?}");
    }
}

#[test]
fn watermark_comparators_boundary_table() {
    let rows: [(u32, u32, bool); 8] = [
        (0, 0, true),
        (0, 1, false),
        (1, 0, true),
        (1, 1, true),
        (u32::MAX, u32::MAX, true),
        (u32::MAX, 0, true),
        (0, u32::MAX, false),
        (u32::MAX, u32::MAX - 1, true),
    ];
    for (g, m, ok) in rows {
        assert_eq!(check_gen(g, m).is_ok(), ok, "gen {g} vs {m}");
        assert_eq!(check_ver(g, m).is_ok(), ok, "ver {g} vs {m}");
        assert_eq!(bump_gen(m, g), m.max(g), "bump_gen {m} {g}");
        assert_eq!(bump_ver(m, g), m.max(g), "bump_ver {m} {g}");
    }
    assert_eq!(check_gen(0, 1), Err(LedgerErr::GenRollback));
    assert_eq!(check_ver(0, 1), Err(LedgerErr::VerRollback));
}

// ─── 4. 策略件 ───

#[test]
fn policy_file_adversarial_table() {
    let p = |t: &str| parse_policy(t.as_bytes());
    for (w, want) in [
        ("dev", Policy::Dev),
        ("product-open", Policy::ProductOpen),
        ("product-locked", Policy::ProductLocked),
    ] {
        assert_eq!(p(&format!("schema = 1\ntier = \"{w}\"\n")), Ok(want));
        assert_eq!(p(&format!("tier = \"{w}\"\nschema = 1")), Ok(want), "键序无关、无尾换行");
        assert_eq!(p(&format!("  schema = 1 # c [\n  tier = \"{w}\"  # it's \"x\" {{\n")), Ok(want), "缩进与注释");
        // tier 重复：同词、换词、夹在 schema 两侧——一律拒。
        assert_eq!(p(&format!("schema = 1\ntier = \"{w}\"\ntier = \"{w}\"\n")).err(), Some(PolicyFileErr::DupKey));
        assert_eq!(p(&format!("schema = 1\ntier = \"{w}\"\ntier = \"product-locked\"\n")).err(), Some(PolicyFileErr::DupKey));
        assert_eq!(p(&format!("schema = 1\ntier = \"dev\"\ntier = \"{w}\"\n")).err(), Some(PolicyFileErr::DupKey));
        assert_eq!(p(&format!("tier = \"{w}\"\nschema = 1\ntier = \"dev\"\n")).err(), Some(PolicyFileErr::DupKey));
        assert_eq!(p(&format!("tier = \"{w}\"\ntier = \"{w}\"\nschema = 1\n")).err(), Some(PolicyFileErr::DupKey));
        // 注释掉的那行不算重复。
        assert_eq!(p(&format!("schema = 1\ntier = \"{w}\"\n# tier = \"dev\"\n")), Ok(want));
    }
    assert_eq!(p("schema = 1\nschema = 1\ntier = \"dev\"\n").err(), Some(PolicyFileErr::BadSchema));
    // 两个 tier 行里后一个坏引号：先撞重复键（重复键检查在词法之前）。
    assert_eq!(p("schema = 1\ntier = \"dev\"\ntier = \"product-locked\n").err(), Some(PolicyFileErr::DupKey));
    // 每个前缀：只有完整件与去尾换行两档收。
    let full = "schema = 1\ntier = \"product-locked\"\n";
    let n = full.len();
    for cut in 0..=n {
        let got = p(&full[..cut]);
        assert_eq!(got.is_ok(), cut == n || cut == n - 1, "前缀 {cut}");
    }
    // tier 词逐字节 256 值：只有原词收。
    let mut ok_n = 0usize;
    for at in 0.."product-locked".len() {
        for v in 0..=255u8 {
            let mut w = b"product-locked".to_vec();
            w[at] = v;
            let mut t = b"schema = 1\ntier = \"".to_vec();
            t.extend_from_slice(&w);
            t.extend_from_slice(b"\"\n");
            if parse_policy(&t).is_ok() {
                ok_n += 1;
                assert_eq!(parse_policy(&t), Ok(Policy::ProductLocked));
            }
        }
    }
    assert_eq!(ok_n, "product-locked".len(), "每个位置只有原字节收");
    // 源长帽两侧：尾注补到恰 POLICY_SRC_MAX 收，多一字节 TooLarge。
    let mut t = String::from("schema = 1\ntier = \"dev\"\n#");
    while t.len() < POLICY_SRC_MAX {
        t.push('x');
    }
    assert_eq!(t.len(), POLICY_SRC_MAX);
    assert_eq!(p(&t), Ok(Policy::Dev));
    t.push('x');
    assert_eq!(p(&t).err(), Some(PolicyFileErr::TooLarge));
    assert_eq!(parse_policy(&[]).err(), Some(PolicyFileErr::BadSchema), "空件 = 缺 schema");
}
