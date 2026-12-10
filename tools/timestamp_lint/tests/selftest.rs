//! 拿真正的二进制跑三个出口：临时目录里合成文件，不读仓内任何产物。

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::string::String;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("timestamp-lint-cli-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建临时目录");
        TempDir(dir)
    }

    fn put(&self, rel: &str, body: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).expect("建目录");
        std::fs::write(&p, body).expect("写合成件");
    }

    fn path(&self) -> String {
        self.0.to_str().expect("临时目录是 UTF-8 路径").to_string()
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
    Command::new(env!("CARGO_BIN_EXE_timestamp-lint")).args(args).output().expect("跑得起 timestamp-lint")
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

#[test]
fn a_clean_tree_exits_zero_with_nothing_on_stdout() {
    let dir = TempDir::new("clean");
    dir.put("a.rs", "// __DATE__ only in a comment\nconst S: &str = \"__TIME__\";\nfn f() {}\n");
    dir.put("k/b.c", "/* __DATE__ */\nchar c = '\\'';\nint x;\n");
    dir.put("k/Cargo.toml", "[dependencies]\nserde = \"1\"\n# built = \"0.7\"\n");
    let o = run([dir.path()]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), "", "零命中时标准输出上什么都没有");
    assert!(err(&o).contains("扫了 3 个源文件，零命中"), "{}", err(&o));
}

#[test]
fn hits_are_printed_with_file_line_and_column_and_the_exit_is_one() {
    let dir = TempDir::new("hits");
    dir.put("z.rs", "fn f() {\n    let d = __DATE__;\n}\n");
    dir.put("a/b/c.S", ".ascii __TIME__\n");
    dir.put("a/Cargo.toml", "[dependencies]\nbuilt = \"0.7\"\n");
    // 该跳过的目录里再有命中也不算
    dir.put("a/target/x.rs", "__DATE__\n");
    dir.put("a/cargo-target/y.c", "char *d = __DATE__;\n");
    dir.put("reference/r.rs", "__DATE__\n");
    dir.put("a/notes.txt", "__DATE__\n");
    let d = dir.path();
    let o = run([&d]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    let stdout = out(&o);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines[0], format!("{d}/a/Cargo.toml:2:1: built =（built 库会把编译时刻写进产物）"));
    assert_eq!(lines[1], format!("{d}/a/b/c.S:1:8: __TIME__（把编译日期编进了产物——可复现构建的大敌）"));
    assert_eq!(lines[2], format!("{d}/z.rs:2:13: __DATE__（把编译日期编进了产物——可复现构建的大敌）"));
    assert!(err(&o).contains("扫了 3 个源文件，3 处命中"), "{}", err(&o));
    // 同一个目录给两遍就扫两遍
    let o = run([&d, &d]);
    assert_eq!(out(&o).lines().count(), 6);
    // 几个目录一起给、次序随意：结果按带目录前缀的路径排，不是按给的先后
    let other = TempDir::new("aaa");
    other.put("q.rs", "fn q() { __TIME__ }\n");
    let d2 = other.path();
    let o = run([&d, &d2]);
    let stdout = out(&o);
    let first = stdout.lines().next().expect("有输出");
    assert!(first.starts_with(&format!("{d2}/q.rs:1:10: __TIME__")), "{first}");
    assert_eq!(stdout.lines().count(), 4);
}

#[test]
fn a_missing_directory_or_a_bad_invocation_exits_two() {
    let o = run(Vec::<String>::new());
    assert_eq!((code(&o), out(&o).as_str()), (2, ""));
    assert!(err(&o).starts_with("用法：timestamp-lint <目录>…"), "{}", err(&o));
    let dir = TempDir::new("usage");
    let d = dir.path();
    let missing = format!("{d}/not-there");
    let o = run([&missing]);
    assert_eq!((code(&o), out(&o).as_str()), (2, ""));
    assert!(err(&o).contains("not-there") && err(&o).contains("读不了"), "{}", err(&o));
    let o = run(["--help"]);
    assert_eq!((code(&o), out(&o).as_str()), (2, ""));
    // 一个目录读不了就不往下扫
    let o = run([&d, &missing, &d]);
    assert_eq!((code(&o), out(&o).as_str()), (2, ""));
    // 拿文件当目录：读不了
    dir.put("plain.rs", "__DATE__\n");
    let f = format!("{d}/plain.rs");
    let o = run([&f]);
    assert_eq!((code(&o), out(&o).as_str()), (2, ""));
}
