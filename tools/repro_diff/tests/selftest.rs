//! 拿真正的二进制跑两个出口：临时目录里合成文件，不读仓内任何产物、不碰环境里的别的路径。

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::string::String;
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT: AtomicU32 = AtomicU32::new(0);

/// 一个测试专用的临时目录，出了作用域就删。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("repro-diff-selftest-{}-{tag}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        TempDir(dir)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> String {
        let p = self.0.join(name);
        std::fs::write(&p, bytes).expect("写合成件");
        p.to_str().expect("临时目录是 UTF-8 路径").to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run<I, S>(args: I) -> Output
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Command::new(env!("CARGO_BIN_EXE_repro-diff"))
        .args(args)
        .output()
        .expect("跑得起 repro-diff")
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

fn text(s: &str) -> String {
    s.to_string()
}

/// 一份够长的合成镜像：每个字节跟着位置变。
fn image(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i.wrapping_mul(37) ^ (i >> 3) ^ 0x5a) as u8).collect()
}

/// 照 `tools/mkimage` 的冻结列宽拼一份 manifest.txt v1。
fn manifest(entries: &[(&str, &str, usize)]) -> String {
    let mut s = format!("berryos-manifest v1 format_frozen=2026-11-10 entries={:02}\n", entries.len());
    for (p, sha, size) in entries {
        s.push_str(&format!(
            "item path={p:<24} sha256={sha} size={size:012} rollback_index={:020} platform_revision={:010}\n",
            0, 1
        ));
    }
    s.push_str("key_hash=none\n");
    s
}

const H_A: &str = "f541874101876255b4baf3a739778d04cb9cba25ffa38b30bc1fb8b0701f2a45";
const H_B: &str = "785594f64f783cfaac356d9f75ba42d369e414e316ad1e8649b41090e6787526";
const H_X: &str = "1e92fd98f113aba0a78e0830ca06e2775912370feab112dfc57bf3258b810595";

/// 形上说得出这是一个 JSON 值：括号配平、字符串的引号配平、值后面没有别的东西。不替代 JSON 解析器，
/// 只钉住「一段、配平、字符串里的字符不算数」。
fn json_shape_ok(s: &str) -> bool {
    let mut depth = 0i64;
    let mut in_string = false;
    let mut escaped = false;
    let mut seen_value = false;
    for c in s.trim().chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' | '[' => {
                depth += 1;
                seen_value = true;
            }
            '}' | ']' => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return false;
        }
    }
    depth == 0 && seen_value && !in_string
}

#[test]
fn identical_files_exit_zero_and_print_pass() {
    let dir = TempDir::new("equal");
    let (a, b) = (dir.write("a.img", &image(64 * 1024)), dir.write("b.img", &image(64 * 1024)));
    let o = run([&a, &b]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), "PASS\n", "全等的出口印 PASS");
    assert_eq!(err(&o), "", "标准错误上什么都没有");
    // 空文件也是相等；只有一侧是空的就不等
    let (e, f, g) = (dir.write("empty.a", b""), dir.write("empty.b", b""), dir.write("one.byte", b"\0"));
    let o = run([&e, &f]);
    assert_eq!((code(&o), out(&o).as_str()), (0, "PASS\n"));
    let o = run([&e, &g]);
    assert_eq!((code(&o), out(&o).contains("len_a=0 len_b=1 differing=1")), (1, true), "{}", out(&o));
}

#[test]
fn a_single_byte_difference_exits_one_and_the_report_names_the_first_offset() {
    let dir = TempDir::new("byte");
    let (mut x, mut y) = (image(64 * 1024), image(64 * 1024));
    x[0x100] ^= 0x01;
    y[0x200] = y[0x200].wrapping_add(1);
    let (a, b) = (dir.write("a.img", &x), dir.write("b.img", &y));
    let o = run([&a, &b]);
    assert_eq!(code(&o), 1, "不等的出口退 1");
    assert_eq!(err(&o), "");
    let report = out(&o);
    assert!(report.starts_with("bytes: DIFFER\n"), "{report}");
    assert!(report.contains("differing=2\n"), "{report}");
    assert!(report.contains("first_diff=0x00000100\n"), "报告点名首差偏移：{report}");
    assert!(report.contains("0x00000100-0x00000101 (1)\n0x00000200-0x00000201 (1)\n"), "{report}");
    // 顺序反过来首差与区间不变
    let o = run([&b, &a]);
    assert_eq!((code(&o), out(&o).contains("first_diff=0x00000100\n"), out(&o).contains("len_a=65536 len_b=65536")), (1, true, true));
    // 长度不等：a 在 0x100 处翻过一位（落在与短文件共有的部分里），加上多出的 64536 个字节
    let c = dir.write("short.img", &image(1000));
    let o = run([&a, &c]);
    assert_eq!(code(&o), 1);
    let report = out(&o);
    assert!(report.contains("len_a=65536 len_b=1000 differing=64537\n"), "{report}");
    assert!(report.contains("0x000003e8-0x00010000 (64536)\n"), "多出的尾巴自成一段：{report}");
    // 旗标放在两个路径前面也认
    let o = run(["--json", &a, &c]);
    assert_eq!((code(&o), out(&o).starts_with("{\"equal\":false")), (1, true));
}

#[test]
fn the_manifests_flag_compares_entries_instead_of_bytes() {
    let dir = TempDir::new("manifests");
    let entries = [("/EFI/BOOT/BOOTAA64.EFI", H_A, 3000), ("/HELLO.TXT", H_B, 20), ("/KERNEL.ELF", H_X, 5000)];
    let same = manifest(&entries);
    let (a, b) = (dir.write("a.txt", same.as_bytes()), dir.write("b.txt", same.as_bytes()));
    let o = run([&a, &b, "--manifests"]);
    assert_eq!((code(&o), out(&o).as_str(), err(&o).as_str()), (0, "PASS\n", ""));
    // 一条的哈希换了：退 1，报告点名那一条与两侧的哈希
    let mut other = entries;
    other[2].1 = H_B;
    let c = dir.write("c.txt", manifest(&other).as_bytes());
    let o = run([&a, &c, "--manifests"]);
    assert_eq!(code(&o), 1);
    let report = out(&o);
    assert!(report.starts_with("manifest: DIFFER\n"), "{report}");
    assert!(report.contains("items_a=3 items_b=3\n"), "{report}");
    assert!(
        report.contains(&format!("path=/KERNEL.ELF sha256_a={H_X} sha256_b={H_B} size_a=000000005000 size_b=000000005000 rest_differs=false\n")),
        "{report}"
    );
    // 少一条：退 1，报告点名缺席的那条
    let d = dir.write("d.txt", manifest(&entries[..2]).as_bytes());
    let o = run([&a, &d, "--manifests"]);
    assert_eq!(code(&o), 1);
    let report = out(&o);
    assert!(report.contains("only_a=1\npath=/KERNEL.ELF\n") && report.contains("mismatch=0\n"), "{report}");
    // 不带旗标时同样的两份按字节比：次序或内容差一个字节都是不等，报告是字节报告
    let o = run([&a, &c]);
    assert_eq!((code(&o), out(&o).starts_with("bytes: DIFFER\n")), (1, true));
}

#[test]
fn the_json_flag_writes_one_object_for_both_exits() {
    let dir = TempDir::new("json");
    let (mut x, mut y) = (image(4096), image(4096));
    x[256] ^= 0x80;
    y[257] ^= 0x80;
    let (a, b) = (dir.write("a.img", &x), dir.write("b.img", &y));
    let o = run([&a, &b, "--json"]);
    assert_eq!((code(&o), err(&o).as_str()), (1, ""));
    assert_eq!(
        out(&o),
        "{\"equal\":false,\"len_a\":4096,\"len_b\":4096,\"differing\":2,\"first_diff\":256,\"ranges_total\":1,\"ranges_truncated\":false,\"ranges\":[{\"start\":256,\"end\":258}]}\n"
    );
    assert!(json_shape_ok(out(&o).trim_end()));
    // 全等的出口也写一个对象，不是 PASS
    let o = run([&a, &a, "--json"]);
    assert_eq!((code(&o), out(&o).starts_with("{\"equal\":true,\"len_a\":4096,\"len_b\":4096,\"differing\":0,\"first_diff\":null")), (0, true));
    assert!(json_shape_ok(out(&o).trim_end()));
    // manifest 的 JSON：缺席的条目是一个数组，没有的尾行是 null
    let m = manifest(&[("/A", H_A, 1), ("/B", H_B, 2)]);
    let (p, q) = (dir.write("p.txt", m.as_bytes()), dir.write("q.txt", manifest(&[("/A", H_A, 1)]).as_bytes()));
    let o = run([&p, &q, "--manifests", "--json"]);
    assert_eq!(code(&o), 1);
    let t = out(&o);
    assert!(t.contains("\"items_a\":2,\"items_b\":1,\"reordered\":0,"), "{t}");
    assert!(t.contains("\"only_a\":[\"/B\"],\"only_b\":[],\"mismatch\":[],"), "{t}");
    assert!(json_shape_ok(t.trim_end()), "{t}");
    // 路径里有引号与反斜杠：转义之后还是配平的
    let tricky = "item path=\"/x\\y\"              sha256=0000000000000000000000000000000000000000000000000000000000000000 size=000000000001 x\n";
    let full = format!("berryos-manifest v1 entries=01\n{tricky}key_hash=none\n");
    let (r, s) = (dir.write("r.txt", full.as_bytes()), dir.write("s.txt", b"berryos-manifest v1 entries=01\nkey_hash=none\n"));
    let o = run([&r, &s, "--manifests", "--json"]);
    assert_eq!(code(&o), 1);
    let t = out(&o);
    // JSON 文本里是 "\"/x\\y\""
    assert!(t.contains("\"only_a\":[\"\\\"/x\\\\y\\\"\"],"), "{t}");
    assert!(json_shape_ok(t.trim_end()), "{t}");
}

#[test]
fn a_missing_file_or_a_bad_flag_exits_two_without_a_verdict() {
    let dir = TempDir::new("fault");
    let a = dir.write("a.img", &image(16));
    let missing = dir.0.join("not-there.img");
    let missing = missing.to_str().unwrap().to_string();
    let o = run([&a, &missing]);
    assert_eq!(code(&o), 2, "读不了文件退 2");
    assert_eq!(out(&o), "", "没有判词就没有标准输出");
    assert!(err(&o).contains("not-there.img") && err(&o).contains("读不了"), "{}", err(&o));
    let o = run([&missing, &a]);
    assert_eq!((code(&o), out(&o).as_str()), (2, ""));
    for args in [vec![text("--manifets"), a.clone(), a.clone()], vec![text("--json"), text("--x"), a.clone(), a.clone()], vec![a.clone()], vec![a.clone(), a.clone(), a.clone()]] {
        let o = run(args);
        assert_eq!(code(&o), 2, "用法错退 2：{}", err(&o));
        assert_eq!(out(&o), "");
        assert!(err(&o).contains("用法：repro-diff <a> <b>"), "{}", err(&o));
    }
    let o = run(Vec::<String>::new());
    assert_eq!((code(&o), out(&o).as_str()), (2, ""));
    assert!(err(&o).contains("没给要比的两个路径"), "{}", err(&o));
    // 拿目录当文件：也是读不了
    let o = run([&a, dir.0.to_str().unwrap()]);
    assert_eq!((code(&o), out(&o).as_str()), (2, ""));
}
