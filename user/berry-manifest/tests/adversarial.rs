//! berry-manifest 畸形清单对抗边界 host 测试（不可信清单巡检，2026-12-07 P0 急单）。
//!
//! `src/lib.rs` 的内联测试钉的是「规范形七形态 + 逐点拒面 + 恰满边界」；本文件
//! 只走公开 API，把清单字节流当作**敌意输入**补三类面——
//!
//! 1. **任意字节不 panic、不半收**：控制字节落在每一个词法位置（注释 / 节名 / 键 /
//!    等号两侧 / 串内 / 闭引号之后 / 整数 / 布尔 / 数组）、引号奇偶与 `#` 的藏键
//!    技俩、BOM 与串外多字节 / 非法 UTF-8、贴帽的各向异性形状；
//! 2. **收下的必合契约**：属性 Storm（splitmix64 定种、零依赖）对「合法清单 +
//!    1 到 4 处随机突变」与「纯结构噪声」各跑数万例——凡 `Ok`，产物逐字段满足
//!    头注写明的值域与帽（期望值在本文**独立写死**，不取 crate 常量），切片必须
//!    指进输入缓冲（零拷贝契约）；凡 `Err`，理由必属闭集词表；
//! 3. **词法面的硬边界**：节名与键大小写敏感、全文级拒（CR/tab/超长）先于一切值级
//!    判定、无尾换行照收、路径型取值逐字节原样不归一化。
//!
//! 期望值一律按 `src/lib.rs` 头注（schema v0/v1 冻结面）手写；帽值用字面量（24 /
//! 16 / 32 / 64 / 16 条 …），与 crate 常量互为独立锚——单侧改帽即红。

use berry_manifest::{parse, Manifest};

/// 最小合法清单（规范形 F0 同形）。
const BASE: &str = "[app]\nid = \"X\"\nversion = \"0.1.0\"\nentry = \"bin/x\"\ntype = \"app\"\
                   \nintent = \"utility\"\n\n[capabilities]\nconsole = true\n";

/// 理由闭集词表（头注「定长内联理由」的全部现役值——appd 降级行只会带这些词）。
const VOCAB: &[&str] = &[
    "too big",
    "CRLF",
    "tab",
    "bad section",
    "unknown section",
    "dup section",
    "bad line",
    "key before section",
    "unknown key",
    "dup key",
    "bad value",
    "bad intent",
    "bad int",
    "range",
    "missing [app]",
    "missing [capabilities]",
    "missing id",
    "bad id",
    "missing version",
    "bad version",
    "missing entry",
    "bad entry",
    "missing type",
    "bad type",
    "missing intent",
    "missing console",
    "bad compat",
    "bad scope",
    "bad security",
    "bad ui",
    "bad agent-actions",
    "bad blob",
];

// ---- 定种随机源（splitmix64；零依赖、可复现）----

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `[0, n)`；调用方保证 n ≥ 1。
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

// ---- 小工具 ----

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    let mut v = Vec::new();
    for p in parts {
        v.extend_from_slice(p);
    }
    v
}

/// 断言被拒且理由恰为 `want`。
fn expect_err(bytes: &[u8], want: &str, ctx: &str) {
    match parse(bytes) {
        Ok(m) => panic!("{ctx}：应拒（{want}）却收下了，id={:?}", m.id),
        Err(e) => assert_eq!(e.reason_str(), want, "{ctx}"),
    }
}

/// 断言收下并交出产物。
fn expect_ok<'a>(bytes: &'a [u8], ctx: &str) -> Manifest<'a> {
    match parse(bytes) {
        Ok(m) => m,
        Err(e) => panic!("{ctx}：应收却被拒（{}）", e.reason_str()),
    }
}

/// 把 `pat`（必须在 `s` 中恰出现一次）换成 `rep`。
fn patched(s: &str, pat: &str, rep: &str) -> String {
    assert_eq!(s.matches(pat).count(), 1, "补丁锚 {pat:?} 必须恰出现一次");
    s.replace(pat, rep)
}

fn printable(s: &str) -> bool {
    s.bytes().all(|b| (0x20..=0x7E).contains(&b))
}

fn lower_word(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

// ─── 1. 控制字节逐词法位置 ───

#[test]
fn control_bytes_in_every_lexical_position() {
    // 0x00..=0x1F（LF 是行分隔符，单列一例）加 DEL。
    let ctrls: Vec<u8> = (0u8..=0x1F).filter(|&b| b != b'\n').chain([0x7F]).collect();
    let b = BASE.as_bytes();
    let head = &b[..b.len() - 1]; // 去掉尾换行
    for &c in &ctrls {
        let ch = [c];
        // (位置, 输入, 非 CR/tab 时的期望；空串 = 应收)
        let cases: Vec<(&str, Vec<u8>, &str)> = vec![
            ("整行注释内", cat(&[b, b"# ", &ch, b"\n"]), ""),
            ("行尾注释内", cat(&[head, b" # ", &ch, b"\n"]), ""),
            ("文件首字节", cat(&[&ch, b]), "bad line"),
            ("节名内", cat(&[b"[", &ch, b"app]\nid = \"X\"\n"]), "unknown section"),
            ("节头之后", cat(&[b"[app]", &ch, b"\nid = \"X\"\n"]), "bad section"),
            ("开括号之后", cat(&[b"[", &ch, b"]\n"]), "unknown section"),
            ("键首", cat(&[b"[app]\n", &ch, b"id = \"X\"\n"]), "unknown key"),
            ("键尾", cat(&[b"[app]\nid", &ch, b" = \"X\"\n"]), "unknown key"),
            ("键与等号之间", cat(&[b"[app]\nid ", &ch, b"= \"X\"\n"]), "unknown key"),
            ("等号之后", cat(&[b"[app]\nid = ", &ch, b"\"X\"\n"]), "bad value"),
            ("字符串内", cat(&[b"[app]\nid = \"A", &ch, b"B\"\n"]), "bad value"),
            ("闭引号之后", cat(&[b"[app]\nid = \"X\"", &ch, b"\n"]), "bad value"),
            ("整数值", cat(&[b"[runtime]\nstack_pages = ", &ch, b"8\n"]), "bad int"),
            ("布尔值", cat(&[b"[capabilities]\nconsole = ", &ch, b"true\n"]), "bad value"),
            ("数组内", cat(&[b"[capabilities]\nfs = [", &ch, b"\"rootfs\"]\n"]), "bad scope"),
            ("独占一行", cat(&[b, &ch, b"\n"]), "bad line"),
            ("文件末字节", cat(&[head, &ch]), "bad value"),
        ];
        for (name, bytes, want) in cases {
            let ctx = format!("U+{c:04X} {name}");
            // 全文级拒先于一切：CR / tab 落在哪里都是同一个理由（含注释内）。
            let want = match c {
                b'\r' => "CRLF",
                b'\t' => "tab",
                _ => want,
            };
            if want.is_empty() {
                // 注释是零语义面：内容任意字节。
                assert_eq!(expect_ok(&bytes, &ctx).id, "X", "{ctx}");
            } else {
                expect_err(&bytes, want, &ctx);
            }
        }
    }
    // LF 不能进字符串：行在那儿断开，前半截成了未闭合串。
    expect_err(b"[app]\nid = \"A\nB\"\n", "bad value", "LF 串内");
}

// ─── 2. 引号奇偶与 `#` 的藏键技俩 ───

#[test]
fn quote_parity_and_comment_tricks_never_hide_text() {
    // (说明, 清单, 期望：Err(理由) 或 Ok)
    let cases: Vec<(&str, String, Result<&str, &str>)> = vec![
        ("闭引号后拖尾引号", patched(BASE, "id = \"X\"", "id = \"X\"junk\""), Err("bad value")),
        ("拖尾引号把 # 关进串里", patched(BASE, "id = \"X\"", "id = \"X\"junk\" # c"), Err("bad value")),
        ("串后多一个引号再接注释", patched(BASE, "id = \"X\"\n", "id = \"X\" \" # \n"), Err("bad value")),
        ("布尔后拖尾引号", patched(BASE, "console = true", "console = true\""), Err("bad value")),
        ("布尔后引号把 # 关进串里", patched(BASE, "console = true", "console = true\" # a"), Err("bad value")),
        ("串里夹引号", patched(BASE, "id = \"X\"", "id = \"\"X\"\""), Err("bad value")),
        ("EOF 未闭合串", patched(BASE, "id = \"X\"\n", "id = \"X\n"), Err("bad value")),
        ("三引号多行串首行", patched(BASE, "id = \"X\"\n", "id = \"\"\"\nX\"\"\"\n"), Err("bad value")),
        ("键里带引号", patched(BASE, "id = \"X\"", "\"id\" = \"X\""), Err("unknown key")),
        ("键里带串", patched(BASE, "id = \"X\"", "id \"x\" = \"X\""), Err("unknown key")),
        ("双等号", patched(BASE, "id = \"X\"", "id== \"X\""), Err("bad value")),
        ("等号后等号", patched(BASE, "id = \"X\"", "id ==  \"X\""), Err("bad value")),
        ("孤引号行", format!("{BASE}\"\n"), Err("bad line")),
        ("空串行", format!("{BASE}\"\"\n"), Err("bad line")),
        ("孤等号行", format!("{BASE}=\n"), Err("bad line")),
        ("空键行", format!("{BASE}=\"\"\n"), Err("bad line")),
        ("节头后拖字", patched(BASE, "[app]\n", "[app] extra\n"), Err("bad section")),
        ("双闭括号节头", patched(BASE, "[app]\n", "[app]]\n"), Err("unknown section")),
        ("注释里有引号", patched(BASE, "console = true", "console = true # a\"b"), Ok("true")),
        ("串里的 # 是数据", patched(BASE, "[capabilities]", "[ui]\nlabel = \"a#b\"\n[capabilities]"), Ok("a#b")),
        ("串里的 # 与空格", patched(BASE, "[capabilities]", "[ui]\nlabel = \"a # b\" # c\n[capabilities]"), Ok("a # b")),
    ];
    for (name, s, want) in cases {
        let bytes = s.as_bytes();
        match want {
            Err(reason) => expect_err(bytes, reason, name),
            Ok(field) => {
                let m = expect_ok(bytes, name);
                if field == "true" {
                    assert!(m.console, "{name}");
                } else {
                    assert_eq!(m.ui.expect("ui").label, Some(field), "{name}");
                }
            }
        }
    }
}

// ─── 3. BOM、串外多字节与非法 UTF-8 ───

#[test]
fn bom_and_multibyte_outside_comments_rejected() {
    expect_err(&cat(&[&[0xEF, 0xBB, 0xBF], BASE.as_bytes()]), "bad line", "UTF-8 BOM 打头");
    let cases: Vec<(&str, String, &str)> = vec![
        ("串内 CJK", patched(BASE, "\"X\"", "\"应用\""), "bad value"),
        ("键名 CJK", patched(BASE, "id = ", "应用 = "), "unknown key"),
        ("节名 CJK", patched(BASE, "[capabilities]", "[能力]"), "unknown section"),
        ("布尔 CJK", patched(BASE, "console = true", "console = 真"), "bad value"),
        ("整数全角数字", patched(BASE, "[capabilities]", "[runtime]\nstack_pages = ８\n[capabilities]"), "bad int"),
        ("显示名 CJK", patched(BASE, "[capabilities]", "[ui]\nlabel = \"应用\"\n[capabilities]"), "bad ui"),
        ("布尔后拖 CJK", patched(BASE, "console = true", "console = true真"), "bad value"),
        ("串内 0xFF", patched(BASE, "\"X\"", "\"A\u{FF}\""), "bad value"),
        ("串内过长编码", patched(BASE, "\"X\"", "\"A\u{C0}\u{AF}\""), "bad value"),
        ("键名非法 UTF-8", patched(BASE, "id = ", "\u{FF} = "), "unknown key"),
        ("节名非法 UTF-8", patched(BASE, "[capabilities]", "[\u{FF}]"), "unknown section"),
    ];
    for (name, s, want) in cases {
        expect_err(s.as_bytes(), want, name);
    }
    // 注释吃任意字节（含 NUL、C0 控制符与非法 UTF-8）——零语义面。
    for tail in ["# \u{0}\u{1B}[31m\n", "# \u{FF}\u{80}\u{C0}\u{AF}\n", "# 应用 😀\n"] {
        assert_eq!(expect_ok(format!("{BASE}{tail}").as_bytes(), "注释任意字节").id, "X");
    }
}

// ─── 4. 帽上沿的恰满正例（`<` 与 `<=` 漂移防线）────

#[test]
fn upper_bounds_exact_fit_through_the_manifest() {
    let compat = |body: &str| patched(BASE, "\n[capabilities]", &format!("\n[compat]\n{body}\n[capabilities]"));
    // u16 事实位：65535 恰满收、65536 拒。
    let full = "min = \"0.1.0\"\ntarget = \"0.1.0\"\ncompile = \"0.1.0\"";
    assert_eq!(expect_ok(compat(&format!("{full}\nabi_revision = 65535")).as_bytes(), "abi 65535").abi_revision, Some(65535));
    expect_err(compat(&format!("{full}\nabi_revision = 65536")).as_bytes(), "bad compat", "abi 65536");
    // u32 平台级：4294967295 恰满收、4294967296 拒。
    assert_eq!(
        expect_ok(compat(&format!("{full}\nmin_level = 4294967295")).as_bytes(), "level max").compat.expect("compat").min_level,
        4294967295
    );
    expect_err(compat(&format!("{full}\nmin_level = 4294967296")).as_bytes(), "bad compat", "level 溢出");
    // 版本段文法上沿 999.999.999 经清单路径同样收。
    let top = compat("min = \"0.0.0\"\ntarget = \"500.500.500\"\ncompile = \"999.999.999\"");
    let m = expect_ok(top.as_bytes(), "ver max");
    let c = m.compat.expect("compat");
    assert_eq!((c.compile.major, c.compile.minor, c.compile.patch), (999, 999, 999));
}

// ─── 5. 尺寸帽的各向异性形状 ───

#[test]
fn size_cap_adversarial_shapes() {
    // 「too big」先于一切：全是注释、或同时带 CR 与 tab 的超长输入。
    expect_err(&vec![b'#'; 1025], "too big", "1025 字节注释");
    expect_err(&vec![b'\t'; 1025], "too big", "1025 字节 tab");
    expect_err(&vec![b'\n'; 1024], "missing [app]", "1024 个换行");
    for (fill, want, name) in [
        (b'#', "missing [app]", "1024 字节注释"),
        (b'[', "bad section", "1024 个开括号"),
        (b'=', "bad line", "1024 个等号"),
        (b'"', "bad line", "1024 个引号"),
        (b']', "bad line", "1024 个闭括号"),
        (b' ', "missing [app]", "1024 个空格"),
        (0x00, "bad line", "1024 个 NUL"),
        (0xFF, "bad line", "1024 个 0xFF"),
    ] {
        expect_err(&vec![fill; 1024], want, name);
    }
    expect_err("#\n".repeat(512).as_bytes(), "missing [app]", "512 行注释");
    expect_err("[a]\n".repeat(204).as_bytes(), "unknown section", "204 个未知节");
    expect_err(cat(&[b"[", &vec![b'a'; 1022], b"]"]).as_slice(), "unknown section", "1024 字节节名");
    // 合法前缀 + 贴帽垃圾：垃圾落在末行值上 / 自成一行，两种都拒。
    let b = BASE.as_bytes();
    let head = &b[..b.len() - 1]; // 去掉尾换行，让垃圾接在末行值后面
    let pad = 1024 - b.len();
    expect_err(&cat(&[head, &vec![b'x'; pad + 1]]), "bad value", "末行值后贴帽拖字");
    expect_err(&cat(&[b, &vec![b'z'; pad - 1], b"\n"]), "bad line", "尾随贴帽垃圾行");
    // 同样贴帽、但尾随的是注释：注释是零语义面，前缀照收（对照臂——
    // 「贴帽尾随一律拒」是误读）。
    assert_eq!(expect_ok(&cat(&[b, &vec![b'#'; pad - 1], b"\n"]), "贴帽注释").id, "X");
}

// ─── 6. 全文级拒的优先级与无尾换行 ───

#[test]
fn global_rejects_precede_value_level_and_eof_without_newline() {
    let m = expect_ok(BASE.trim_end_matches('\n').as_bytes(), "无尾换行");
    assert_eq!((m.id.as_ref(), m.entry, m.stack_pages), ("X", "bin/x", 8));
    // 同一行里既有 tab 又有反斜杠值 → tab（全文级先）。
    expect_err(patched(BASE, "id = \"X\"", "id = \"A\\B\"\t").as_bytes(), "tab", "tab 先于 bad value");
    // 同一行里既有 CR 又有 tab → CRLF（检查次序钉板）。
    expect_err(patched(BASE, "id = \"X\"", "id = \"X\"\t\r").as_bytes(), "CRLF", "CRLF 先于 tab");
    expect_err(patched(BASE, "id = \"X\"", "id = \"X\"\r\t").as_bytes(), "CRLF", "CRLF 先于 tab（反序）");
    // 注释不豁免全文级拒。
    expect_err(format!("{BASE}# a\rb\n").as_bytes(), "CRLF", "注释内 CR");
    expect_err(format!("{BASE}# a\tb\n").as_bytes(), "tab", "注释内 tab");
}

// ─── 7. 节名与键大小写敏感；间距容忍集 ───

#[test]
fn section_and_key_names_are_case_sensitive() {
    let sections = ["app", "capabilities", "runtime", "compat", "security", "ui", "agent-actions", "blob"];
    for s in sections {
        let upper = s.to_uppercase();
        let cap = format!("{}{}", s[..1].to_uppercase(), &s[1..]);
        for v in [upper.as_str(), cap.as_str()] {
            expect_err(patched(BASE, "[capabilities]", &format!("[{v}]")).as_bytes(), "unknown section", &format!("节 [{v}]"));
        }
    }
    let keys = [
        ("app", "id"), ("app", "version"), ("app", "entry"), ("app", "type"), ("app", "intent"),
        ("capabilities", "console"), ("capabilities", "fs"), ("capabilities", "net"),
        ("runtime", "stack_pages"),
        ("compat", "min"), ("compat", "target"), ("compat", "compile"), ("compat", "min_level"), ("compat", "abi_revision"),
        ("security", "profile"), ("security", "key_lineage"), ("security", "integrator"),
        ("ui", "icon"), ("ui", "label"), ("ui", "views"),
        ("blob", "license"), ("blob", "origin"), ("blob", "sha256"), ("blob", "size"), ("blob", "usage"),
    ];
    // 八节俱全的全形清单：每个在册键的大写 / 首字母大写变体都是未知键。
    for (sec, key) in keys {
        for v in [key.to_uppercase(), format!("{}{}", key[..1].to_uppercase(), &key[1..])] {
            let s = patched(SINK, &format!("[{sec}]\n"), &format!("[{sec}]\n{v} = \"a\"\n"));
            expect_err(s.as_bytes(), "unknown key", &format!("[{sec}] {v}"));
        }
    }
    // [agent-actions] 键是开放词表：大写键走该节自己的单一化理由。
    let s = patched(SINK, "[agent-actions]\n", "[agent-actions]\nOpen = \"routine\"\n");
    expect_err(s.as_bytes(), "bad agent-actions", "[agent-actions] Open");
    // 间距容忍集：等号两侧与行首行尾的空格可省可多。
    for form in ["id = \"X\"", "id= \"X\"", "id =\"X\"", "id=\"X\"", "id   =   \"X\"", "  id = \"X\"  "] {
        let s = patched(BASE, "id = \"X\"", form);
        assert_eq!(expect_ok(s.as_bytes(), &format!("间距 {form:?}")).id, "X");
    }
    // 串内空格不被 trim 吃掉（trim 只在值域外沿）。
    let s = patched(BASE, "[capabilities]", "[ui]\nlabel = \" X \"\n[capabilities]");
    assert_eq!(expect_ok(s.as_bytes(), "串内空格").ui.unwrap().label, Some(" X "));
}

// ─── 8. 路径型取值逐字节原样（头注：无路径语义，消费端按整串比对 cpio 条目名）───

#[test]
fn path_like_values_are_verbatim_never_normalized() {
    // 本测只钉「不归一化、不截断」；路径形的准入不在本层——svcmgr 以
    // `man.entry.as_bytes()` 与 cpio 条目名整串比对（双守卫），归一化反而破比对。
    for e in ["bin/../etc/x", "bin/./x", "bin//x", "bin/a/b/c", "bin/x/..", "bin/.."] {
        let s = patched(BASE, "\"bin/x\"", &format!("\"{e}\""));
        assert_eq!(expect_ok(s.as_bytes(), &format!("entry {e:?}")).entry, e);
    }
    for (k, v) in [("icon", "icons/../x.byi"), ("views", "views/./a/../b")] {
        let s = patched(BASE, "[capabilities]", &format!("[ui]\n{k} = \"{v}\"\n[capabilities]"));
        let u = expect_ok(s.as_bytes(), &format!("{k} {v:?}")).ui.unwrap();
        assert_eq!(if k == "icon" { u.icon } else { u.views }, Some(v));
    }
}

// ─── 9. 结构噪声突发不改语义 ───

#[test]
fn structural_noise_burst_preserves_semantics() {
    // 每个键行 / 节头行之间塞五行噪声（含控制字节的行尾注释、整行注释、空行、
    // 纯空格行、再一个空行）——仍在帽内。
    let mut noise = String::new();
    for line in BASE.lines() {
        noise.push_str(line);
        noise.push_str("   # 尾注\u{0}\u{1B}\n\n#\n   \n\n");
    }
    assert!(noise.len() <= 1024, "夹具须在帽内：{}", noise.len());
    let m = expect_ok(noise.as_bytes(), "噪声穿插");
    let want = expect_ok(BASE.as_bytes(), "基准");
    assert_eq!(format!("{m:?}"), format!("{want:?}"));
    // 键序颠倒、节序颠倒：节序无关 + 节内键序无关。
    let reordered = "[capabilities]\nconsole = true\n\n[app]\nintent = \"utility\"\ntype = \"app\"\
                     \nentry = \"bin/x\"\nversion = \"0.1.0\"\nid = \"X\"\n";
    let m = expect_ok(reordered.as_bytes(), "乱序");
    assert_eq!(format!("{m:?}"), format!("{want:?}"));
}

// ─── 10. 属性 Storm：合法清单 + 随机突变 / 纯噪声 ───

/// 八节俱全、贴各帽的合法清单（突变的起点之一）。
const SINK: &str = "[app]\nid = \"KITCHEN\"\nversion = \"0.1.0\"\nentry = \"bin/kitchen\"\n\
                    type = \"driver\"\nintent = \"maintenance\"\n\n[compat]\nmin = \"0.0.1\"\n\
                    target = \"0.1.0\"\ncompile = \"999.999.999\"\nmin_level = 4294967295\n\
                    abi_revision = 65535\n\n[capabilities]\nconsole = false\nfs = [\"rootfs\"]\n\
                    net = [\"client\"]\n\n[runtime]\nstack_pages = 64\n\n[security]\n\
                    profile = \"ed25519-main\"\nkey_lineage = \"root-2026\"\nintegrator = \"oem-main\"\n\
                    \n[ui]\nicon = \"icons/icon.byi\"\nlabel = \"Kitchen Sink\"\nviews = \"views/main.bui\"\n\
                    \n[agent-actions]\nopen = \"routine\"\nsave = \"sensitive\"\n\
                    empty-trash = \"destructive\"\n\n[blob]\nlicense = \"Apache-2.0\"\n\
                    origin = \"soc-vendor-a\"\nsha256 = \"0123abcd\"\nsize = \"65536\"\n\
                    usage = \"gpu-microcode\"\n";

/// 结构性字节（偏置主体）。
const ALPHA: &[u8] = b"[]=\"#\n \\.,'{}()-_/:01249aAfFzZxX";
/// 稀有字节：控制符、DEL、非法 / 多字节 UTF-8 首字节。
const ODD: &[u8] = &[0x00, 0x09, 0x0D, 0x1B, 0x7F, 0x80, 0xC3, 0xE4, 0xFF];

fn pick_byte(r: &mut Rng) -> u8 {
    if r.below(8) == 0 {
        ODD[r.below(ODD.len() as u64) as usize]
    } else {
        ALPHA[r.below(ALPHA.len() as u64) as usize]
    }
}

/// 原地突变一处：替换 / 插入 / 删除 / 复制一小段。
fn mutate(r: &mut Rng, v: &mut Vec<u8>) {
    if v.is_empty() {
        v.push(pick_byte(r));
        return;
    }
    match r.below(4) {
        0 => {
            let i = r.below(v.len() as u64) as usize;
            v[i] = pick_byte(r);
        }
        1 => v.insert(r.below(v.len() as u64 + 1) as usize, pick_byte(r)),
        2 => {
            let i = r.below(v.len() as u64) as usize;
            v.remove(i);
        }
        _ => {
            let i = r.below(v.len() as u64) as usize;
            let end = (i + r.below(24) as usize).min(v.len());
            let chunk = v[i..end].to_vec();
            v.extend_from_slice(&chunk);
        }
    }
}

/// `Ok` 产物的契约不变量（帽与值域取头注，字面量独立写死）。
fn check_ok(buf: &[u8], m: &Manifest<'_>, ctx: &str) -> usize {
    // 零拷贝：三个必填串切进输入缓冲。
    let lo = buf.as_ptr() as usize;
    let hi = lo + buf.len();
    for f in [m.id, m.version, m.entry] {
        let p = f.as_ptr() as usize;
        assert!(lo <= p && p + f.len() <= hi, "{ctx}：切片不在输入缓冲内");
    }
    let mut fields = 3;
    assert!(buf.len() <= 1024, "{ctx}");
    // [app]
    assert!(!m.id.is_empty() && m.id.len() <= 24, "{ctx}：id 长度 {:?}", m.id);
    assert!(m.id.as_bytes()[0].is_ascii_alphanumeric(), "{ctx}：id 首字符 {:?}", m.id);
    assert!(
        m.id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')),
        "{ctx}：id 字符集 {:?}",
        m.id
    );
    assert!(!m.version.is_empty() && m.version.len() <= 16 && printable(m.version), "{ctx}：version");
    assert!(m.entry.starts_with("bin/") && m.entry.len() > 4 && m.entry.len() <= 32 && printable(m.entry), "{ctx}：entry");
    assert!(m.stack_pages >= 1 && m.stack_pages <= 64, "{ctx}：stack_pages {}", m.stack_pages);
    // [compat]
    assert!(m.abi_revision.map_or(true, |r| r >= 1), "{ctx}：abi_revision");
    // [capabilities]
    assert!(matches!(m.fs, None | Some("rootfs")), "{ctx}：fs");
    assert!(matches!(m.net, None | Some("client")), "{ctx}：net");
    // [security]
    if let Some(s) = m.security {
        for f in [s.profile, s.key_lineage, s.integrator] {
            assert!(lower_word(f, 16), "{ctx}：[security] {:?}", f);
            fields += 1;
        }
    }
    // [ui]
    if let Some(u) = m.ui {
        for (f, prefix) in [(u.icon, "icons/"), (u.views, "views/")] {
            if let Some(p) = f {
                assert!(p.starts_with(prefix) && p.len() > prefix.len() && p.len() <= 32 && printable(p), "{ctx}：[ui] 路径 {p:?}");
                fields += 1;
            }
        }
        if let Some(l) = u.label {
            assert!(!l.is_empty() && l.len() <= 32 && printable(l), "{ctx}：label {l:?}");
            fields += 1;
        }
    }
    // [agent-actions]：条数帽、键词、键唯一。
    let names: Vec<&str> = m.agent_actions.iter().map(|(n, _)| n).collect();
    assert!(names.len() <= 16, "{ctx}：动作条数 {}", names.len());
    let mut sorted = names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), names.len(), "{ctx}：重复动作名");
    for (n, _) in m.agent_actions.iter() {
        assert!(lower_word(n, 24) && n.as_bytes()[0].is_ascii_lowercase(), "{ctx}：动作名 {n:?}");
    }
    // [blob]
    if let Some(b) = m.blob {
        for f in [b.license, b.origin, b.sha256, b.size, b.usage] {
            assert!(!f.is_empty() && f.len() <= 64 && printable(f), "{ctx}：[blob] {f:?}");
            fields += 1;
        }
    }
    fields
}

#[test]
fn storm_small_mutations_and_noise_hold_contract() {
    // 起点先过：红夹具会让其后全是假杀。
    let seeds: Vec<&[u8]> = vec![BASE.as_bytes(), SINK.as_bytes()];
    for s in &seeds {
        assert!(parse(s).is_ok(), "起点夹具必须合法");
    }
    let mut ok_n = 0usize;
    let mut err_n = 0usize;
    let mut rich_n = 0usize; // 带可选节字段的 Ok——证明风暴够到了增量面
    for seed in 1..=12u64 {
        let mut r = Rng(seed * 0x9E37_79B9);
        // (a) 合法清单 + 1 到 4 处突变。
        for _ in 0..5000 {
            let mut v = seeds[r.below(seeds.len() as u64) as usize].to_vec();
            for _ in 0..1 + r.below(4) {
                mutate(&mut r, &mut v);
            }
            let ctx = format!("突变 seed={seed}");
            match parse(&v) {
                Ok(m) => {
                    ok_n += 1;
                    if check_ok(&v, &m, &ctx) > 3 {
                        rich_n += 1;
                    }
                }
                Err(e) => {
                    err_n += 1;
                    assert!(VOCAB.contains(&e.reason_str()), "{ctx}：词表外理由 {:?}", e.reason_str());
                    assert!(e.reason_str().len() <= 24, "{ctx}：理由超长");
                }
            }
        }
        // (b) 纯结构噪声（≤ 96 字节）。
        for _ in 0..3000 {
            let n = r.below(97) as usize;
            let v: Vec<u8> = (0..n).map(|_| pick_byte(&mut r)).collect();
            let ctx = format!("噪声 seed={seed}");
            match parse(&v) {
                Ok(m) => {
                    ok_n += 1;
                    check_ok(&v, &m, &ctx);
                }
                Err(e) => {
                    err_n += 1;
                    assert!(VOCAB.contains(&e.reason_str()), "{ctx}：词表外理由 {:?}", e.reason_str());
                }
            }
        }
    }
    // 风暴不是空转：收下的与拒掉的都成规模，且够到了增量节。
    assert!(ok_n > 1_500, "收下数 {ok_n}");
    assert!(err_n > 20_000, "拒下数 {err_n}");
    assert!(rich_n > 200, "带增量字段的收下数 {rich_n}");
}
