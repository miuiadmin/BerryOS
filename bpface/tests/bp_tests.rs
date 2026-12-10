//! host 钉板（W3-Q140）：boot-params 纯函数面表驱动测试——ktest
//! `test_bootparams`（QEMU 面）同源覆盖在 host 复现 + host-only 钉板
//! （hex8 全域/几何恰界/魔数与 namesize 拒面/循环防护）。语义锚 =
//! kernel 侧原实现（抽离即唯一事实源，本测试钉「抽离未漂移」）。

use berry_bpface::{
    entry_geometry, find_in, hex8, intent_code, parse, parse_bool, parse_u32, trim, ByteSource,
    EntryGeometry, Outcome, HDR, INTENT_WORDS, NAME, NAME_MAX,
};
use berry_intface::{
    INTENT_BACKGROUND, INTENT_INTERACTIVE, INTENT_LATENCY_CRITICAL, INTENT_MAINTENANCE,
    INTENT_UNSPECIFIED, INTENT_UTILITY,
};

// ---- 测试装备：合成 newc 归档（ktest bp_entry 同构——mkcpio entry()
// 垫 4096 契约镜像）。----

fn hex8_mut(v: usize, out: &mut [u8; 8]) {
    for i in 0..8 {
        let d = (v >> ((7 - i) * 4)) & 0xF;
        out[i] = if d < 10 { b'0' + d as u8 } else { b'A' + d as u8 - 10 };
    }
}

fn entry(name: &[u8], data: &[u8], ino: usize, out: &mut Vec<u8>) {
    let mut e = Vec::new();
    e.extend_from_slice(b"070701");
    let mut f = [0u8; 8];
    for v in [ino, 0o100755, 0, 0, 1, 0, data.len(), 0, 0, 0, 0, name.len() + 1, 0] {
        hex8_mut(v, &mut f);
        e.extend_from_slice(&f);
    }
    e.extend_from_slice(name);
    e.push(0);
    while e.len() % 4096 != 0 {
        e.push(0);
    }
    e.extend_from_slice(data);
    while e.len() % 4096 != 0 {
        e.push(0);
    }
    out.extend_from_slice(&e);
}

const PARAMS_TXT: &[u8] = b"schema = 1\nsched_slice_hz = 250\nintent_default = \"interactive\"\ntimer_slack = 50000000\n";

fn archive() -> Vec<u8> {
    let mut arc = Vec::new();
    entry(b"bin/aa", b"XX", 1, &mut arc);
    entry(NAME, PARAMS_TXT, 2, &mut arc);
    entry(b"zz", b"", 3, &mut arc);
    entry(b"TRAILER!!!", b"", 4, &mut arc);
    arc
}

// ---- hex8：大小写/非 hex/域面 ----

#[test]
fn hex8_roundtrip_both_cases() {
    assert_eq!(hex8(b"00000000"), Some(0));
    assert_eq!(hex8(b"0000000A"), Some(10));
    assert_eq!(hex8(b"0000000a"), Some(10));
    assert_eq!(hex8(b"FFFFFFFF"), Some(0xFFFF_FFFF));
    assert_eq!(hex8(b"ffffffff"), Some(0xFFFF_FFFF));
    assert_eq!(hex8(b"00001000"), Some(4096));
    // mkcpio 域锚：namesize 21（etc/boot-params.toml + NUL）。
    assert_eq!(hex8(b"00000015"), Some(21));
}

#[test]
fn hex8_rejects_non_hex() {
    for bad in [b"g".as_ref(), b"0000000g".as_ref(), b"0000000G".as_ref(), b"/".as_ref(), b" ".as_ref(), b"0000000:".as_ref()] {
        if bad.len() == 8 {
            assert_eq!(hex8(bad), None, "hex8 拒 {:?}", bad);
        }
    }
    // 边界字符恰在闭域外。
    assert_eq!(hex8(b"0000000/"), None); // '0'-1
    assert_eq!(hex8(b"0000000:"), None); // '9'+1
    assert_eq!(hex8(b"0000000`"), None); // 'a'-1
    assert_eq!(hex8(b"0000000g"), None); // 'f'+1
    assert_eq!(hex8(b"0000000@"), None); // 'A'-1
    assert_eq!(hex8(b"0000000G"), None); // 'F'+1
    // 长度面：非 8 恒 None。
    assert_eq!(hex8(b""), None);
    assert_eq!(hex8(b"1234567"), None);
    assert_eq!(hex8(b"123456789"), None);
}

// ---- parse：正例/词表/域执法/schema 门/容忍面/帽 ----

#[test]
fn parse_positive_two_and_three_keys() {
    let ok = parse(b"schema = 1\nintent_default = \"interactive\"\nsched_slice_hz = 250\n");
    assert_eq!(ok.slice_hz, Some(250));
    assert_eq!(ok.intent, Some(INTENT_INTERACTIVE));
    assert_eq!(ok.timer_slack, None);
    assert!(ok.diag.is_none());

    let ok3 = parse(b"schema = 1\nintent_default = \"utility\"\nsched_slice_hz = 64\ntimer_slack = 50000000\n");
    assert_eq!(ok3.slice_hz, Some(64));
    assert_eq!(ok3.intent, Some(INTENT_UTILITY));
    assert_eq!(ok3.timer_slack, Some(50_000_000));
    assert!(ok3.diag.is_none());
}

#[test]
fn parse_intent_six_word_vocabulary() {
    let expect = [
        (b"unspecified".as_ref(), INTENT_UNSPECIFIED),
        (b"latency_critical".as_ref(), INTENT_LATENCY_CRITICAL),
        (b"interactive".as_ref(), INTENT_INTERACTIVE),
        (b"utility".as_ref(), INTENT_UTILITY),
        (b"background".as_ref(), INTENT_BACKGROUND),
        (b"maintenance".as_ref(), INTENT_MAINTENANCE),
    ];
    // 词表常量自锚：六档全在、码恰为 intface 冻结值。
    assert_eq!(INTENT_WORDS.len(), 6);
    for (i, (w, c)) in expect.iter().enumerate() {
        assert_eq!(&INTENT_WORDS[i].0, w, "词表序 {} 词面", i);
        assert_eq!(INTENT_WORDS[i].1, *c, "词表序 {} 码值", i);
        let c2 = format!("schema = 1\nintent_default = \"{}\"\n", String::from_utf8(w.to_vec()).unwrap());
        let o = parse(c2.as_bytes());
        assert_eq!(o.intent, Some(*c), "档 {} 解析", i);
        assert!(o.diag.is_none());
    }
    // 词 → 码 → 词全往返（eco 行反查同源）。
    for (w, c) in INTENT_WORDS {
        assert_eq!(intent_code(&format!("\"{}\"", String::from_utf8(w.to_vec()).unwrap()).into_bytes()), Some(c));
    }
}

#[test]
fn parse_intent_reject_shapes() {
    // 无引号 / 单引号 / 半引号 / 六档外词 / 空串。
    for bad in [
        &b"schema = 1\nintent_default = interactive\n"[..],
        b"schema = 1\nintent_default = 'interactive'\n",
        b"schema = 1\nintent_default = \"interactive\n",
        b"schema = 1\nintent_default = interactive\"\n",
        b"schema = 1\nintent_default = \"turbo\"\n",
        b"schema = 1\nintent_default = \"\"\n",
    ] {
        let o = parse(bad);
        assert_eq!(o.intent, None, "拒 {:?}", String::from_utf8_lossy(bad));
        assert!(o.diag.is_some(), "loud {:?}", String::from_utf8_lossy(bad));
    }
    assert_eq!(intent_code(b"\""), None);
    assert_eq!(intent_code(b"\"\""), None, "引号内空词不在词表");
}

#[test]
fn parse_slice_hz_domain() {
    for good in ["16", "1024"] {
        let c = format!("schema = 1\nsched_slice_hz = {}\n", good);
        let o = parse(c.as_bytes());
        assert_eq!(o.slice_hz, Some(good.parse().unwrap()), "域界 {} 过", good);
        assert!(o.diag.is_none());
    }
    for bad in ["15", "1025", "0", "999999", "abc", "-1", "1e3", "0x10"] {
        let c = format!("schema = 1\nsched_slice_hz = {}\n", bad);
        let o = parse(c.as_bytes());
        assert_eq!(o.slice_hz, None, "坏值 {} 拒", bad);
        assert!(o.diag.is_some(), "坏值 {} loud", bad);
    }
}

#[test]
fn parse_timer_slack_domain() {
    // 0（显式无松弛）/ 50000000 / 上界 999999999 过。
    for good in ["0", "50000000", "999999999"] {
        let c = format!("schema = 1\ntimer_slack = {}\n", good);
        let o = parse(c.as_bytes());
        assert_eq!(o.timer_slack, Some(good.parse().unwrap()), "slack {} 过", good);
        assert!(o.diag.is_none());
    }
    // 越九位（10 亿）落 parse_u32 None → 「range」。
    for bad in ["abc", "-1", "1000000000"] {
        let c = format!("schema = 1\ntimer_slack = {}\n", bad);
        let o = parse(c.as_bytes());
        assert_eq!(o.timer_slack, None, "slack {} 拒", bad);
        assert!(o.diag.is_some(), "slack {} loud", bad);
    }
}

#[test]
fn parse_gui_bool_key() {
    // 裸 true/false 过；缺席 None（与 true 同义——现行为零漂移）。
    for (txt, want) in [("false", Some(false)), ("true", Some(true))] {
        let c = format!("schema = 1\ngui = {}\n", txt);
        let o = parse(c.as_bytes());
        assert_eq!(o.gui, want, "gui {} 过", txt);
        assert!(o.diag.is_none());
    }
    assert_eq!(parse(b"schema = 1\n").gui, None, "缺席 = None");
    // 带引号/简写/大小写变体/空值一律拒（TOML 布尔字面量只此两形）+「gui」
    // 诊断；不连坐其余键。
    for bad in ["\"false\"", "0", "1", "off", "on", "False", "TRUE", ""] {
        let c = format!("schema = 1\ntimer_slack = 50000000\ngui = {}\n", bad);
        let o = parse(c.as_bytes());
        assert_eq!(o.gui, None, "gui {} 拒", bad);
        assert_eq!(o.diag, Some("gui"), "gui {} loud", bad);
        assert_eq!(o.timer_slack, Some(50_000_000), "gui 坏值不连坐");
    }
    // 四键全谱 + 重复键后者胜。
    let all = parse(
        b"schema = 1\ngui = false\nsched_slice_hz = 64\nintent_default = \"utility\"\ntimer_slack = 50000000\n",
    );
    assert_eq!(all.gui, Some(false));
    assert_eq!(all.slice_hz, Some(64));
    assert_eq!(all.intent, Some(INTENT_UTILITY));
    assert_eq!(all.timer_slack, Some(50_000_000));
    assert!(all.diag.is_none());
    assert_eq!(parse(b"schema = 1\ngui = false\ngui = true\n").gui, Some(true), "重复键后者胜");
}

#[test]
fn parse_schema_gate_discards_segment() {
    let no_schema = parse(b"sched_slice_hz = 250\n");
    assert!(no_schema.slice_hz.is_none() && no_schema.diag == Some("schema"));
    let v2 = parse(b"schema = 2\nsched_slice_hz = 250\n");
    assert!(v2.slice_hz.is_none() && v2.diag == Some("schema"));
    // 坏值 schema 同弃（非数字）。
    let bad = parse(b"schema = one\nsched_slice_hz = 250\n");
    assert!(bad.slice_hz.is_none() && bad.diag == Some("schema"));
    // 已拾键后到 schema 拒也全弃（判序锚：schema 终判在循环后）。
    let later = parse(b"sched_slice_hz = 250\nschema = 2\n");
    assert!(later.slice_hz.is_none() && later.diag == Some("schema"));
}

#[test]
fn parse_unknown_key_skips_but_loud() {
    let mixed = parse(
        b"schema = 1\nthermal_cap_c = 1\nsched_slice_hz = 250\nintent_default = \"turbo\"\n",
    );
    assert_eq!(mixed.slice_hz, Some(250), "未知键不连坐");
    assert_eq!(mixed.intent, None, "六档外词须拒");
    assert!(mixed.diag.is_some(), "坏键须 loud");
}

#[test]
fn parse_tolerates_comments_blank_crlf() {
    let messy = parse(b"# oem override\r\nschema = 1\r\nsched_slice_hz = 250\r\n");
    assert_eq!(messy.slice_hz, Some(250));
    assert!(messy.diag.is_none());
    // 空行 + 多注释 + 键内空白。
    let spaced = parse(b"\n\n# a\n# b\n  schema = 1  \n  sched_slice_hz = 64  \n");
    assert_eq!(spaced.slice_hz, Some(64));
    assert!(spaced.diag.is_none());
    // Tab 空白同剥。
    let tabbed = parse(b"\tschema = 1\t\n\tsched_slice_hz = 64\t\n");
    assert_eq!(tabbed.slice_hz, Some(64));
}

#[test]
fn parse_line_caps() {
    // 行数帽 64：超帽弃 + loud（首错 = lines）。
    let mut many = b"schema = 1\nsched_slice_hz = 250\n".to_vec();
    for _ in 0..80 {
        many.push(b'\n');
    }
    let capped = parse(&many);
    assert_eq!(capped.diag, Some("lines"));

    // 恰 64 元素（63 个换行）不触帽——split 尾元素也计行。
    let mut exact = b"schema = 1\nsched_slice_hz = 250\n".to_vec();
    while exact.iter().filter(|&&b| b == b'\n').count() < 63 {
        exact.push(b'\n');
    }
    let ok = parse(&exact);
    assert_eq!(ok.slice_hz, Some(250), "恰 64 行零帽");
    assert!(ok.diag.is_none());

    // 单行超 128B = syntax loud，好键并存不连坐。
    let mut longline = b"schema = 1\nsched_slice_hz = 250\n# ".to_vec();
    for _ in 0..200 {
        longline.push(b'x');
    }
    longline.extend_from_slice(b"\n");
    let o = parse(&longline);
    assert_eq!(o.slice_hz, Some(250), "超长行不连坐好键");
    assert_eq!(o.diag, Some("syntax"));
}

#[test]
fn parse_u32_pure_digit_law() {
    assert_eq!(parse_u32(b"0"), Some(0));
    assert_eq!(parse_u32(b"999999999"), Some(999_999_999));
    assert_eq!(parse_u32(b"1234567890"), None, "十位拒（九位帽）");
    assert_eq!(parse_u32(b""), None);
    assert_eq!(parse_u32(b"12a4"), None);
    assert_eq!(parse_u32(b"+1"), None);
    assert_eq!(parse_u32(b"-1"), None);
    assert_eq!(parse_u32(b"1_0"), None);
    assert_eq!(parse_u32(b"1.0"), None);
    assert_eq!(parse_u32(b" 1"), None, "空白不剥（trim 已在行面）");
}

#[test]
fn parse_repeat_key_last_wins() {
    let rep = parse(b"schema = 1\nsched_slice_hz = 64\nsched_slice_hz = 250\n");
    assert_eq!(rep.slice_hz, Some(250), "后者胜（投放面键序确定性兜底）");
}

#[test]
fn trim_law() {
    assert_eq!(trim(b"  a  "), b"a");
    assert_eq!(trim(b"\ta\t"), b"a");
    assert_eq!(trim(b"  "), b"");
    assert_eq!(trim(b""), b"");
    assert_eq!(trim(b"a\r"), b"a", "尾 CR 剥");
    assert_eq!(trim(b"a \r"), b"a ", "CR 停空白剥离（kernel 同序——不回环）");
    assert_eq!(trim(b"\ra"), b"\ra", "首 CR 不剥（产链不产此形——kernel 侧同形钉板）");
}

// ---- find_in：定址查找状态机 ----

#[test]
fn find_hits_target_with_byte_exact_data() {
    let arc = archive();
    let src = arc.as_slice();
    let full = find_in(src, NAME).expect("命中定址件");
    assert_eq!(full.1, PARAMS_TXT.len(), "filesize 恰数据长");
    let mut back = vec![0u8; full.1];
    assert!(src.read_at(full.0, &mut back));
    assert_eq!(&back[..], PARAMS_TXT, "数据区逐字节对账");
    // 他名不命中。
    assert!(find_in(src, b"etc/other.toml").is_none());
    // 前缀/后缀名不误命中（bin/aa vs bin/a）。
    assert!(find_in(src, b"bin/a").is_none());
    assert!(find_in(src, b"a").is_none());
}

#[test]
fn find_empty_archive_and_trailer_only() {
    assert!(find_in([].as_slice(), NAME).is_none(), "空档 None");
    let mut empty = Vec::new();
    entry(b"TRAILER!!!", b"", 1, &mut empty);
    assert!(find_in(empty.as_slice(), NAME).is_none(), "件缺 None（TRAILER 自终止）");
}

#[test]
fn find_rejects_bad_magic_and_geometry() {
    // 首四字节坏魔数 = 停走 None。
    let mut bad = archive();
    bad[0] = b'9';
    assert!(find_in(bad.as_slice(), NAME).is_none());
    // 070703 拒（第三字节域外——只收 1/2）。
    let mut bad2 = archive();
    bad2[5] = b'3';
    assert!(find_in(bad2.as_slice(), NAME).is_none());
    // 截断（尾部不足一头）= None。
    let arc = archive();
    assert!(find_in(&arc[..50], NAME).is_none());
    assert!(find_in(&arc[..110], NAME).is_none());
    // 敌意巨 filesize（hex 全 F）→ next > total 拒。
    let mut hostile = Vec::new();
    entry(b"a", b"data", 1, &mut hostile);
    // 伪造第二条头：pos 恰在 entry a 的 next（4096*2 处），写魔数 + 全 F filesize。
    let next = 4096 * 2;
    hostile.resize(next + 110 + 21 + 64, 0);
    hostile[next..next + 6].copy_from_slice(b"070701");
    let mut f = [0u8; 8];
    hex8_mut(usize::MAX, &mut f);
    hostile[next + 6..next + 14].copy_from_slice(&f); // filesize = 全 F
    hex8_mut(21, &mut f);
    hostile[next + 6 + 8 * 11..next + 6 + 8 * 11 + 8].copy_from_slice(&f); // namesize = 21
    hostile[next + 110..next + 110 + 21].copy_from_slice(b"etc/boot-params.toml\0");
    assert!(find_in(hostile.as_slice(), NAME).is_none(), "敌意巨 filesize 拒");
}

#[test]
fn find_rejects_bad_namesize() {
    // namesize = 0 → None。
    let mut z = Vec::new();
    z.extend_from_slice(b"070701");
    let mut f = [0u8; 8];
    for v in [1usize, 0o100755, 0, 0, 1, 0, 4, 0, 0, 0, 0, 0, 0] {
        hex8_mut(v, &mut f);
        z.extend_from_slice(&f);
    }
    z.resize(4096, 0);
    z.extend_from_slice(b"data");
    z.resize(8192, 0);
    assert!(find_in(z.as_slice(), b"a").is_none(), "namesize=0 拒");

    // namesize > NAME_MAX（301）→ None。
    let mut big = Vec::new();
    big.extend_from_slice(b"070701");
    for v in [1usize, 0o100755, 0, 0, 1, 0, 4, 0, 0, 0, 0, NAME_MAX + 1, 0] {
        hex8_mut(v, &mut f);
        big.extend_from_slice(&f);
    }
    big.resize(4096, 0);
    big.extend_from_slice(b"data");
    big.resize(8192, 0);
    assert!(find_in(big.as_slice(), b"a").is_none(), "namesize 超帽拒");

    // 名尾非 NUL → None。
    let mut nonul = Vec::new();
    nonul.extend_from_slice(b"070701");
    for v in [1usize, 0o100755, 0, 0, 1, 0, 4, 0, 0, 0, 0, 3, 0] {
        hex8_mut(v, &mut f);
        nonul.extend_from_slice(&f);
    }
    nonul.resize(4096, 0);
    nonul.extend_from_slice(b"abX"); // 第三字节应为 NUL
    nonul.resize(8192, 0);
    assert!(find_in(nonul.as_slice(), b"ab").is_none(), "非 NUL 名尾拒");
}

#[test]
fn find_zero_length_entry_loop_guard() {
    // 零长条目 + 零 namesize 已拒；构造 next==0 需 pos 回卷——垫几何下
    // 不可达，防御面钉「pos==0 → None」常量行为（敌意全零域 + 魔数于
    // pos=0、filesize=0、namesize 最小时 next 至少 8192，不可达 = 钉
    // 防御分支存在性以回归计数器替代：此处钉非 reachable 说明）。
    // —— 用 070702 魔数变体过门（070702 同收）。
    let mut alt = Vec::new();
    alt.extend_from_slice(b"070702");
    let mut f = [0u8; 8];
    for v in [1usize, 0o100755, 0, 0, 1, 0, 2, 0, 0, 0, 0, 3, 0] {
        hex8_mut(v, &mut f);
        alt.extend_from_slice(&f);
    }
    alt.resize(8192, 0);
    alt[110..113].copy_from_slice(b"hi\0");
    // 首条目名非目标 → 继续推进，尾部不足一头 → None。
    assert!(find_in(alt.as_slice(), b"zz").is_none());
    // 070702 魔数合法路径：目标可命中。
    assert_eq!(find_in(alt.as_slice(), b"hi"), Some((4096, 2)), "070702 同收");
}

#[test]
fn geometry_double_pad_law() {
    // 垫 4096 契约：名字段后与数据段后均垫页；跨多条目推进恰落在页界。
    let arc = archive();
    let src = arc.as_slice();
    let (off, len) = find_in(src, NAME).unwrap();
    assert_eq!(off % 4096, 0, "data_off 页对齐（垫几何）");
    assert!(len > 0 && len <= 4096);
    // 逐条目推进核验：三个真条目 + TRAILER 的 next 链全页对齐。
    // （entry() 合成器自身即契约镜像——此测钉「walker 消费同一几何」。）
    for (name, expect_hit) in [(b"bin/aa".as_ref(), true), (b"zz".as_ref(), true), (b"TRAILER!!!".as_ref(), false)] {
        let r = find_in(src, name);
        if expect_hit {
            let (o, l) = r.unwrap();
            assert_eq!(o % 4096, 0);
            if name == b"zz" {
                assert_eq!(l, 0, "空数据条目 filesize=0 合法");
            }
        } else {
            assert!(r.is_none(), "TRAILER 自终止");
        }
    }
}

/// 归一 `&[u8]` 直读臂（lib 已出 `impl ByteSource for &[u8]`；本别名
/// 便于 `&Vec<u8>` 直接传参——kernel `Src::Bytes` 同构）。
fn b<'a>(v: &'a Vec<u8>) -> &'a [u8] {
    v.as_slice()
}

// ---- P0 巡检（URG-20261207-040514）：不可信输入的对抗边界 ----
//
// 三族补钉：① `entry_geometry` 直表（此前只经 find_in 间接覆盖；`pos + HDR`
// 与 `name_off + namesize` 两处裸加的回卷点未钉——旧形 debug 面 panic）；
// ② `ByteSource::read_at` 恰界与「失败不写」；③ find_in / parse 的敌意形
// （数据区走私头 / 逐长度截断 / 首头逐位逐值突变 / 256 字节值全域 / 行帽与
// 行长帽恰界）。期望值全部手算（不从被测物反推）。

/// 任意 namesize 的合成条目（名区内容原样给、不足处零垫——敌意名形用）。
fn raw_entry(namesize: usize, name_bytes: &[u8], data: &[u8], out: &mut Vec<u8>) {
    assert!(name_bytes.len() <= namesize && 110 + namesize <= 4096);
    let mut e = Vec::new();
    e.extend_from_slice(b"070701");
    let mut f = [0u8; 8];
    for v in [1usize, 0o100755, 0, 0, 1, 0, data.len(), 0, 0, 0, 0, namesize, 0] {
        hex8_mut(v, &mut f);
        e.extend_from_slice(&f);
    }
    e.extend_from_slice(name_bytes);
    while e.len() % 4096 != 0 {
        e.push(0);
    }
    e.extend_from_slice(data);
    while e.len() % 4096 != 0 {
        e.push(0);
    }
    out.extend_from_slice(&e);
}

/// 说谎源（`total` 与 `read_at` 不一致——`ByteSource` 实现方违约形）。
/// mode 0 = read 恒败；1 = 恒给零；2 = 处处「合法头 + 空名」（无限归档幻觉）。
struct LyingSrc {
    total: usize,
    mode: u8,
}

impl ByteSource for LyingSrc {
    fn total(&self) -> usize {
        self.total
    }
    fn read_at(&self, _off: usize, out: &mut [u8]) -> bool {
        if self.mode == 0 {
            return false;
        }
        out.fill(0);
        if self.mode == 2 && out.len() >= HDR {
            out[..6].copy_from_slice(b"070701");
            out[94..102].copy_from_slice(b"00000001"); // namesize = 1
        }
        true
    }
}

/// 确定性字节汤（LCG 高位；非周期、非全零）。
fn soup(len: usize) -> Vec<u8> {
    let mut s = 0x2545_F491_4F6C_DD1Du64;
    (0..len)
        .map(|_| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (s >> 33) as u8
        })
        .collect()
}

#[test]
fn geometry_table_exact_boundaries_and_wrap_points() {
    assert_eq!(HDR, 110);
    let g = |name_off, data_off, data_end, next| Some(EntryGeometry { name_off, data_off, data_end, next });
    // 最小条目（namesize=1 仅 NUL、filesize=0）：头 + 名共一页，next = 4096。
    assert_eq!(entry_geometry(0, 0, 1), g(110, 4096, 4096, 4096));
    // 名恰填满首页（110 + 3986 = 4096）不多占页；多 1 字节 → 数据区推到 8192。
    assert_eq!(entry_geometry(0, 0, 3986), g(110, 4096, 4096, 4096));
    assert_eq!(entry_geometry(0, 0, 3987), g(110, 8192, 8192, 8192));
    // 数据恰整页（4096）尾垫不多占页；4097 → next 推到 12288。
    assert_eq!(entry_geometry(0, 1, 1), g(110, 4096, 4097, 8192));
    assert_eq!(entry_geometry(0, 4096, 1), g(110, 4096, 8192, 8192));
    assert_eq!(entry_geometry(0, 4097, 1), g(110, 4096, 8193, 12288));
    // 非对齐 pos：几何对任意 pos 成立（pos=100 → 名 @210；数据仍页对齐）。
    assert_eq!(entry_geometry(100, 5, 1), g(210, 4096, 4101, 8192));
    // 回卷点①：pos + HDR。pos = u64::MAX - 109 恰不溢出（名 @u64::MAX）但
    // 名长 ≥ 0 都垫不动；pos 再大 → None。旧形此处 debug panic / release
    // 回卷出 name_off = 109 的「合法」几何。
    assert_eq!(entry_geometry(u64::MAX - 109, 0, 0), None);
    assert_eq!(entry_geometry(u64::MAX - 109, 0, 1), None);
    assert_eq!(entry_geometry(u64::MAX - 108, 0, 1), None);
    assert_eq!(entry_geometry(u64::MAX, u64::MAX, u64::MAX), None);
    // 回卷点②：name_off + namesize + 4095。namesize = u64::MAX - 110 - 4095
    // 恰使三者之和 = u64::MAX（数据区 @0xFFFF…F000）；再 +1 → None。
    let ns = u64::MAX - 110 - 4095;
    assert_eq!(entry_geometry(0, 0, ns), g(110, 0xFFFF_FFFF_FFFF_F000, 0xFFFF_FFFF_FFFF_F000, 0xFFFF_FFFF_FFFF_F000));
    assert_eq!(entry_geometry(0, 0, ns + 1), None);
    // 回卷点③：data_off + filesize 与尾垫。filesize = u64::MAX - 8191 使
    // data_end = u64::MAX - 4095、尾垫恰吃满到 0xFFFF…F000；再 +1 字节 → None。
    assert_eq!(entry_geometry(0, u64::MAX - 8191, 1), g(110, 4096, u64::MAX - 4095, 0xFFFF_FFFF_FFFF_F000));
    assert_eq!(entry_geometry(0, u64::MAX - 8190, 1), None);
    assert_eq!(entry_geometry(0, u64::MAX, 1), None);
}

#[test]
fn byte_source_read_at_boundaries() {
    let src = [10u8, 20, 30, 40];
    assert_eq!(src.total(), 4);
    let mut out = [0xFFu8; 4];
    // 恰界：末窗 [2,4) 读全（下标 2、3）。
    assert!(src.read_at(2, &mut out[..2]));
    assert_eq!(&out[..2], &[30, 40]);
    assert!(src.read_at(3, &mut [0u8; 1]));
    assert!(src.read_at(0, &mut [0u8; 4]));
    // 空读恒真（off 可 = len）。
    assert!(src.read_at(0, &mut []));
    assert!(src.read_at(4, &mut []));
    // 差 1 越界：off = len 带非空 out / off = len+1 / out 比 src 长 / 窗跨尾。
    let mut probe = [0xFFu8; 1];
    assert!(!src.read_at(4, &mut probe));
    assert_eq!(probe, [0xFF], "失败不写 out（调用方按未找到降级，不得见半写）");
    assert!(!src.read_at(5, &mut probe));
    assert!(!src.read_at(5, &mut []));
    assert!(!src.read_at(0, &mut [0u8; 5]));
    assert!(!src.read_at(3, &mut [0u8; 2]));
    // 回卷点：off = usize::MAX 系（`len - off` 不得下溢、`off + n` 不得回卷）。
    for off in [usize::MAX - 1, usize::MAX] {
        assert!(!src.read_at(off, &mut probe), "off={:#x}", off);
        assert!(!src.read_at(off, &mut []), "off={:#x}", off);
        assert_eq!(probe, [0xFF]);
    }
    // 空源：空读真、其余假。
    let empty: [u8; 0] = [];
    assert!(empty.read_at(0, &mut []));
    assert!(!empty.read_at(0, &mut [0u8; 1]));
    assert!(!empty.read_at(1, &mut []));
}

#[test]
fn find_rejects_smuggled_header_inside_data_region() {
    // 数据区里藏一份完整合法条目（头 + 目标名 + 垫 + 数据）：走查按外层
    // filesize 整段跳过——数据区里的「头」不是条目。
    let payload = b"schema = 1\nsched_slice_hz = 9999\n";
    let mut inner = Vec::new();
    entry(NAME, payload, 9, &mut inner);
    assert_eq!(inner.len(), 8192);
    let mut arc = Vec::new();
    entry(b"bin/aa", &inner, 1, &mut arc);
    entry(b"TRAILER!!!", b"", 2, &mut arc);
    assert_eq!(arc.len(), 16384);
    assert!(find_in(b(&arc), NAME).is_none(), "数据区内走私头不认");
    // 对照：外层条目名换成目标 → 命中，返回的是外层几何（数据长 = 内层整长）。
    let mut outer = Vec::new();
    entry(NAME, &inner, 1, &mut outer);
    assert_eq!(find_in(b(&outer), NAME), Some((4096, 8192)));
}

#[test]
fn find_trailer_terminates_and_lookalike_names_dont() {
    // 目标在 TRAILER 之后 → 不可达（自终止先于名比对）。
    let mut after = Vec::new();
    entry(b"TRAILER!!!", b"", 1, &mut after);
    entry(NAME, PARAMS_TXT, 2, &mut after);
    assert!(find_in(b(&after), NAME).is_none(), "TRAILER 后的目标不可达");
    // 形似名（多一字符）不是 TRAILER：走查继续，后续目标可达。
    let mut look = Vec::new();
    entry(b"TRAILER!!!!", b"", 1, &mut look);
    entry(NAME, PARAMS_TXT, 2, &mut look);
    assert_eq!(find_in(b(&look), NAME), Some((8192, PARAMS_TXT.len())));
}

#[test]
fn find_name_length_is_part_of_the_compare() {
    // namesize 多计（名后多一个 NUL）：nm = "etc/boot-params.toml\0" ≠ 目标。
    let mut padded = Vec::new();
    raw_entry(22, b"etc/boot-params.toml\0", b"d", &mut padded);
    assert!(find_in(b(&padded), NAME).is_none(), "名比对含长度——多一个 NUL 即不中");
    // 标准形（namesize=21、名后 NUL 由零垫提供）→ 命中。
    let mut std = Vec::new();
    raw_entry(21, b"etc/boot-params.toml", b"d", &mut std);
    assert_eq!(find_in(b(&std), NAME), Some((4096, 1)));
    // 空名条目（namesize=1，仅 NUL）：合法、跳过。
    let mut emp = Vec::new();
    raw_entry(1, b"", b"", &mut emp);
    entry(NAME, PARAMS_TXT, 2, &mut emp);
    assert_eq!(find_in(b(&emp), NAME), Some((8192, PARAMS_TXT.len())));
    // namesize 恰 = NAME_MAX（300）：299 字节名 + NUL 合法可命中。
    let long = vec![b'x'; NAME_MAX - 1];
    let mut big = Vec::new();
    entry(&long, b"d", 1, &mut big);
    assert_eq!(find_in(b(&big), &long), Some((4096, 1)));
    // 目标是空文件（filesize=0）：命中 (4096, 0)——长度判定归 kernel scan。
    let mut zero = Vec::new();
    entry(NAME, b"", 1, &mut zero);
    assert_eq!(find_in(b(&zero), NAME), Some((4096, 0)));
}

#[test]
fn find_truncation_sweep_every_length() {
    // 四条目档（8192 + 8192 + 4096 + 4096）：逐长度截断 0..=24576。目标条目
    // 占 [8192,16384)——头 + 名一页、数据一页 @12288。命中当且仅当长度 ≥
    // 16384（目标条目的 next——尾垫截一字节即按未找到降级）。
    let arc = archive();
    assert_eq!(arc.len(), 24576);
    let want_hit = Some((12288, PARAMS_TXT.len()));
    for end in 0..=arc.len() {
        let want = if end >= 16384 { want_hit } else { None };
        assert_eq!(find_in(&arc[..end], NAME), want, "end={}", end);
    }
}

#[test]
fn find_first_header_mutation_sweep_never_panics_and_never_relocates() {
    // 敌意激励：对非目标首条目的头 110 字节逐位逐值突变（110 × 256）。
    // 不变量：零 panic；命中必在原位（数据页 @12288、长 = 目标件长）且数据
    // 逐字节对账——非目标条目的头怎么改都不得把命中挪到别处。
    let mut m = archive();
    let orig = m.clone();
    let (mut hits, mut miss) = (0usize, 0usize);
    for i in 0..HDR {
        for v in 0..=255u8 {
            m[i] = v;
            match find_in(m.as_slice(), NAME) {
                Some((off, len)) => {
                    hits += 1;
                    assert_eq!((off, len), (12288, PARAMS_TXT.len()), "头字节 {} = {:#x}", i, v);
                    assert_eq!(&m[off..off + len], PARAMS_TXT, "头字节 {} = {:#x}", i, v);
                }
                None => miss += 1,
            }
        }
        m[i] = orig[i];
    }
    // 两类都在场——防「恒 None」与「恒命中」两种走私。
    assert!(hits > 0 && miss > 0, "hits={} miss={}", hits, miss);
    // 未检字段（ino）改值不影响命中；魔数与 namesize/filesize 字段改坏即拒。
    let mut ino = archive();
    ino[6] = b'F';
    assert_eq!(find_in(b(&ino), NAME), Some((12288, PARAMS_TXT.len())));
    let mut nm = archive();
    nm[94] = b'2'; // namesize "00000007" → "20000007"（> NAME_MAX）→ 拒
    assert!(find_in(b(&nm), NAME).is_none());
}

#[test]
fn find_hostile_prefixes_and_soup_never_panic() {
    // 「只有魔数」的前缀 × 零 / 全 1 / 字节汤：各长度下 None、不 panic。
    for fill in 0..3u8 {
        for len in [6usize, 109, 110, 111, 4096, 8192, 16384] {
            let mut c = Vec::new();
            if len >= 6 {
                c.extend_from_slice(b"070701");
            }
            match fill {
                0 => c.resize(len, 0),
                1 => c.resize(len, 0xFF),
                _ => {
                    let s = soup(len);
                    c.extend_from_slice(&s[6..]);
                }
            }
            assert_eq!(c.len(), len);
            assert!(find_in(c.as_slice(), NAME).is_none(), "fill={} len={}", fill, len);
        }
    }
    // 字节汤直喂（含头长两侧与页界）：命中必页对齐且落档内。
    for len in [0usize, 1, 109, 110, 111, 4095, 4096, 4097, 8191, 8192, 9000, 12288] {
        let c = soup(len);
        if let Some((off, n)) = find_in(c.as_slice(), NAME) {
            assert_eq!(off % 4096, 0, "len={}", len);
            assert!(off + n <= len, "len={}", len);
        }
    }
    // 说谎源（total 与 read 不一致）：None、不 panic。
    assert!(find_in(&LyingSrc { total: usize::MAX, mode: 0 }, NAME).is_none(), "read 恒败");
    assert!(find_in(&LyingSrc { total: usize::MAX, mode: 1 }, NAME).is_none(), "零字节流魔数不中");
    // 有界 total 的无限归档幻觉（处处合法头 + 空名）：按几何推进到尾 → None
    // （步数 = total / 4096 有界）。total 无界的同形不测——那是实现方违约
    // （kernel `Src::Vmo` 的逻辑长是内核自算），走查本身没有步数帽。
    assert!(find_in(&LyingSrc { total: 65536, mode: 2 }, NAME).is_none());
}

#[test]
fn parse_adversarial_shapes_fail_closed() {
    // 空件 / 纯换行 / 纯注释 / 纯空白 / 纯 CR / 裸等号：schema 缺 → 全段弃。
    let bare: &[&[u8]] = &[&b""[..], b"\n", b"# only a comment\n", b"   \n\t\n", b"\r\n\r\n", b"="];
    for c in bare {
        assert_eq!(parse(c), Outcome::DISCARD_SCHEMA, "{:?}", c);
    }
    // 键大小写敏感：`Schema` 是未知键 → schema 缺 → 全段弃。
    assert_eq!(parse(b"Schema = 1\nsched_slice_hz = 250\n"), Outcome::DISCARD_SCHEMA);
    assert_eq!(parse(b"schema = 1\nSched_Slice_Hz = 250\n").slice_hz, None);
    // UTF-8 BOM 前缀：首行键变 "\xEF\xBB\xBFschema" → 未知键 → 全段弃。
    assert_eq!(parse(b"\xEF\xBB\xBFschema = 1\nsched_slice_hz = 250\n"), Outcome::DISCARD_SCHEMA);
    // 无尾换行的末行照解析（split 末元素）。
    let no_nl = parse(b"schema = 1\nsched_slice_hz = 250");
    assert_eq!((no_nl.slice_hz, no_nl.diag), (Some(250), None));
    // 等号形：行首等号 / 键内空格 / 多等号 → 无 panic；坏键回缺省、好键不连坐。
    let multi = parse(b"schema = 1\nsched_slice_hz = 64 = 1\na b = 1\n= 5\ntimer_slack = 7\n");
    assert_eq!((multi.slice_hz, multi.timer_slack), (None, Some(7)));
    assert_eq!(multi.diag, Some("range"));
    // 首错诊断律：两处坏键 → 诊断 = 先出现者的码。
    assert_eq!(parse(b"schema = 1\nnope = 1\ngui = maybe\n").diag, Some("key"));
    assert_eq!(parse(b"schema = 1\ngui = maybe\nnope = 1\n").diag, Some("gui"));
    // 重复 schema 键后者胜：终值 1 → 收；终值 2 → 弃。
    let flip = parse(b"schema = 2\nschema = 1\nsched_slice_hz = 250\n");
    assert_eq!((flip.slice_hz, flip.diag), (Some(250), None));
    assert_eq!(parse(b"schema = 1\nschema = 2\nsched_slice_hz = 250\n"), Outcome::DISCARD_SCHEMA);
    // schema 行排在坏键之后也照收（schema 终判在循环后）。
    let late = parse(b"gui = maybe\nschema = 1\ntimer_slack = 9\n");
    assert_eq!((late.timer_slack, late.diag), (Some(9), Some("gui")));
    // 非 ASCII 数字（全角 / 上标 / 阿拉伯-印度）与二进制垃圾：纯数字执法拒。
    for bad in ["２５０", "²⁵⁰", "٢٥٠", "250\x00", "\x00", "\u{FF}"] {
        let c = format!("schema = 1\nsched_slice_hz = {}\n", bad);
        let o = parse(c.as_bytes());
        assert_eq!((o.slice_hz, o.diag), (None, Some("range")), "{:?}", bad);
    }
}

#[test]
fn parse_every_byte_value_in_value_position_is_total() {
    // 256 个字节值逐个当四键的「值」：零 panic，且产物恒在值域内。
    for v in 0..=255u8 {
        let mut c = b"schema = 1\nsched_slice_hz = ".to_vec();
        c.push(v);
        c.extend_from_slice(b"\nintent_default = \"");
        c.push(v);
        c.extend_from_slice(b"\"\ngui = ");
        c.push(v);
        c.extend_from_slice(b"\ntimer_slack = ");
        c.push(v);
        c.push(b'\n');
        let o = parse(&c);
        assert!(o.slice_hz.map_or(true, |x| (16..=1024).contains(&x)), "v={:#x}", v);
        assert!(o.intent.map_or(true, |x| INTENT_WORDS.iter().any(|&(_, w)| w == x)), "v={:#x}", v);
        assert!(o.timer_slack.map_or(true, |x| x <= 999_999_999), "v={:#x}", v);
        assert!(
            matches!(o.diag, None | Some("key" | "range" | "intent" | "gui" | "syntax" | "lines" | "schema")),
            "v={:#x} diag={:?}",
            v,
            o.diag
        );
    }
    // 定点对照（手算）：ASCII '1'..'9' 是合法十进制——落 timer_slack；'0' 同；
    // 个位数不落 slice 域 [16,1024]。
    let nine = parse(b"schema = 1\nsched_slice_hz = 9\ntimer_slack = 9\n");
    assert_eq!((nine.slice_hz, nine.timer_slack, nine.diag), (None, Some(9), Some("range")));
    let digit = parse(b"schema = 1\ngui = 1\n");
    assert_eq!((digit.gui, digit.diag), (None, Some("gui")));
}

#[test]
fn parse_line_and_length_caps_exact_edges() {
    // 单行帽恰界：`sched_slice_hz = 250` 20 字节 + 108 空格 = 128 收（尾空白
    // trim 掉）；129 → syntax loud、该行不连坐。
    let mk = |pad: usize| -> Vec<u8> {
        let mut c = b"schema = 1\nsched_slice_hz = 250".to_vec();
        c.extend(std::iter::repeat(b' ').take(pad));
        c.push(b'\n');
        c
    };
    assert_eq!(mk(108).len(), 140); // "schema = 1\n" 11 + 行 128 + 换行 1
    let ok = parse(&mk(108));
    assert_eq!((ok.slice_hz, ok.diag), (Some(250), None));
    let bad = parse(&mk(109));
    assert_eq!((bad.slice_hz, bad.diag), (None, Some("syntax")));
    // 行帽 DoS：空白行灌到帽外 → 帽后的键不解析（break）、loud「lines」；
    // 帽内键照收。
    let mut pad = b"schema = 1\nsched_slice_hz = 250\n".to_vec();
    pad.extend(vec![b'\n'; 70]);
    pad.extend_from_slice(b"timer_slack = 5\n");
    let o = parse(&pad);
    assert_eq!((o.slice_hz, o.timer_slack, o.diag), (Some(250), None, Some("lines")));
    // schema 排在帽后 → 没读到 → 全段弃（fail-closed）。
    let mut late = vec![b'\n'; 70];
    late.extend_from_slice(b"schema = 1\nsched_slice_hz = 250\n");
    assert_eq!(parse(&late), Outcome::DISCARD_SCHEMA);
    // FILE_MAX（4096）整页件：帽内合法键 + 短注释行铺满 → 干净收（长度帽
    // 归 kernel scan；行数 43 + 尾空元素 = 44 < 64）。
    let mut full = b"schema = 1\nsched_slice_hz = 250\n".to_vec();
    let long_line = { let mut l = vec![b'#']; l.extend(vec![b'x'; 98]); l.push(b'\n'); l };
    assert_eq!(long_line.len(), 100);
    for _ in 0..40 {
        full.extend_from_slice(&long_line);
    }
    let mut last = vec![b'#'];
    last.extend(vec![b'x'; 62]);
    last.push(b'\n');
    assert_eq!(last.len(), 64);
    full.extend_from_slice(&last);
    assert_eq!(full.len(), 32 + 40 * 100 + 64);
    assert_eq!(full.len(), 4096);
    let o = parse(&full);
    assert_eq!((o.slice_hz, o.diag), (Some(250), None));
}

#[test]
fn intent_and_bool_adversarial_literals() {
    // 引号词：大小写 / 内外空白 / 内嵌引号 / 三引号 / 同形西里尔字母 → 全拒。
    for bad in [
        "\"Interactive\"",
        "\"INTERACTIVE\"",
        "\"interactive \"",
        "\" interactive\"",
        "\"in\\\"teractive\"",
        "\"utility\"\"",
        "\"\\\"utility\"",
        "\"interactiv\u{435}\"",
        "\"\"\"",
    ] {
        assert_eq!(intent_code(bad.as_bytes()), None, "{:?}", bad);
    }
    // 词表首尾两档对照（手算码值 = berry-intface 冻结值）。
    assert_eq!(intent_code(b"\"maintenance\""), Some(INTENT_MAINTENANCE));
    assert_eq!(intent_code(b"\"latency_critical\""), Some(INTENT_LATENCY_CRITICAL));
    // 布尔：值内空白 / 大小写 / 截断 / 全角 / NUL → None（parse 不剥值内形）。
    for bad in [" true", "true ", "True", "FALSE", "tru", "falsee", "\u{FF54}rue", "true\x00", "\x00"] {
        assert_eq!(parse_bool(bad.as_bytes()), None, "{:?}", bad);
    }
    assert_eq!(parse_bool(b"true"), Some(true));
    assert_eq!(parse_bool(b"false"), Some(false));
}

#[test]
fn intent_code_degenerate_lengths_are_total() {
    // 突变对拍实抓（2026-12-09）：值长 0 / 1 的形此前没钉——守卫三个子式的短路序一乱就越界。
    assert_eq!(intent_code(b""), None);
    assert_eq!(intent_code(b"\""), None);
    assert_eq!(intent_code(b"x"), None);
    assert_eq!(intent_code(b"\t"), None);
    // 单边缺引号、里头恰是合法词：只查一边或把 || 写成 && 时会剥掉外侧野字节误收成合法码。
    assert_eq!(intent_code(b"xutility\""), None);
    assert_eq!(intent_code(b"\"utilityx"), None);
    // 经 parse 的同形（值位置只有一个引号）：坏键回缺省 + 「intent」诊断，不 panic。
    let o = parse(b"schema = 1\nintent_default = \"\n");
    assert_eq!((o.intent, o.diag), (None, Some("intent")));
}

#[test]
fn parse_line_cap_exact_edges() {
    // 突变对拍实抓（2026-12-09）：行帽按 split 元素数计——N 行各带尾换行的件拆出 N + 1 个
    // 元素（末元素是空串）。前 64 个元素照走；第 65 个元素一到就停、记「lines」。
    // 63 行：64 个元素，全走，无诊断。
    let mut c = b"schema = 1\n".to_vec();
    c.extend(std::iter::repeat(b"#\n".as_slice()).take(62).flatten());
    assert_eq!(c.split(|&b| b == b'\n').count(), 64);
    let o = parse(&c);
    assert_eq!((o.slice_hz, o.diag), (None, None));
    // 键在第 64 行（第 64 个元素）：照收；随后的尾空元素是第 65 个 → 停、记「lines」。
    let mut c = b"schema = 1\n".to_vec();
    c.extend(std::iter::repeat(b"#\n".as_slice()).take(62).flatten());
    c.extend_from_slice(b"timer_slack = 5\n");
    assert_eq!(c.split(|&b| b == b'\n').count(), 65);
    let o = parse(&c);
    assert_eq!((o.timer_slack, o.diag), (Some(5), Some("lines")));
    // 键在第 65 行（第 65 个元素）：帽外，不解析。
    let mut c = b"schema = 1\n".to_vec();
    c.extend(std::iter::repeat(b"#\n".as_slice()).take(63).flatten());
    c.extend_from_slice(b"timer_slack = 5\n");
    assert_eq!(c.split(|&b| b == b'\n').count(), 66);
    let o = parse(&c);
    assert_eq!((o.timer_slack, o.diag), (None, Some("lines")));
}
