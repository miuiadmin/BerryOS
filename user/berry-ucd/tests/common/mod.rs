//! 测试挂具：从入库原包 `UCD-18.0.0.zip` 里取成员，加几条解析原包文本的小工具。取不到就红，不跳过——
//! 基准缺席记未验，不记过。经 python3 的 `zipfile` 取成员（python3 是仓规的地板件）。
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

/// 原包在仓里的位置（相对本 crate）。
pub fn ucd_zip() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("UCD-18.0.0.zip")
}

/// 起 `python3 -I -c <脚本> <原包> <成员名>`，取标准输出；失败就红。
fn python(script: &str, member: &str) -> Vec<u8> {
    let out = Command::new("python3")
        .args(["-I", "-c", script])
        .arg(ucd_zip())
        .arg(member)
        .output()
        .unwrap_or_else(|e| panic!("起不了 python3（仓规的地板件）：{e}"));
    assert!(out.status.success(), "python3 没跑成：{}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// 原包的 sha256（十六进制小写），经 python3 的 hashlib 算。
pub fn ucd_zip_sha256() -> String {
    const PY: &str = "import hashlib, sys\nprint(hashlib.sha256(open(sys.argv[1], 'rb').read()).hexdigest())\n";
    String::from_utf8(python(PY, "")).unwrap().trim().to_string()
}

/// 从原包里取一个成员，取过一次就记住。
pub fn member(name: &str) -> Arc<Vec<u8>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Arc<Vec<u8>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(data) = cache.get(name) {
        return Arc::clone(data);
    }
    const PY: &str = "import sys, zipfile\nsys.stdout.buffer.write(zipfile.ZipFile(sys.argv[1]).read(sys.argv[2]))\n";
    let data = Arc::new(python(PY, name));
    assert!(!data.is_empty(), "原包成员 {name} 取出来是空的");
    cache.insert(name.to_string(), Arc::clone(&data));
    data
}

/// 原包成员的文本。
pub fn text_of(name: &str) -> String {
    String::from_utf8(member(name).to_vec()).expect("原包成员须是 UTF-8")
}

/// 去注释、去空行后的分号字段。
pub fn fields(line: &str) -> Option<Vec<&str>> {
    let body = line.split('#').next().unwrap().trim();
    (!body.is_empty()).then(|| body.split(';').map(str::trim).collect())
}

/// `起(..止)` 形的字段。
pub fn cp_range(field: &str) -> (u32, u32) {
    let cp = |s: &str| u32::from_str_radix(s, 16).unwrap();
    match field.split_once("..") {
        Some((a, b)) => (cp(a), cp(b)),
        None => (cp(field), cp(field)),
    }
}
