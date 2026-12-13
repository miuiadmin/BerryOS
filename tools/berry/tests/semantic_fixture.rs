use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct FixtureDir(PathBuf);
impl FixtureDir {
    fn new(case: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("berry-fixture-{case}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn command(input: &Path, output: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_berry"));
    cmd.args(["semantic-fixture", "--json", "--input"])
        .arg(input)
        .arg("--output")
        .arg(output);
    cmd
}

fn report(out: &Output) -> Value {
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::str::from_utf8(&out.stdout).unwrap().lines().count(), 1);
    serde_json::from_slice(&out.stdout).unwrap()
}

fn region(label: &str) -> Value {
    json!({"node_id": 0x01020304, "parent_id": 0x05060708, "x": 0x0102, "y": 0x0304,
           "w": 0x0506, "h": 0x0708, "role": 5, "actions": 10, "state": 17, "label": label})
}
fn source(regions: Vec<Value>) -> Vec<u8> {
    serde_json::to_vec(&json!({"schema":"berry.semantic-fixture.v1", "regions":regions})).unwrap()
}

#[test]
fn fixture_matches_p0_bytes_and_current_decoder() {
    let dir = FixtureDir::new("roundtrip");
    let input = dir.0.join("source.json");
    let wire = dir.0.join("first.p0");
    let second = dir.0.join("second.p0");
    let mut next = region("表盘");
    next["node_id"] = 2.into();
    fs::write(&input, source(vec![region("莓"), next.clone()])).unwrap();
    let out = command(&input, &wire).output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        report(&out),
        json!({"v":1,"t":"semantic_fixture","records":2,"bytes":104})
    );
    let bytes = fs::read(&wire).unwrap();
    let mut golden = [0; 52];
    golden[..23].copy_from_slice(&[
        4, 3, 2, 1, 8, 7, 6, 5, 2, 1, 4, 3, 6, 5, 8, 7, 5, 10, 17, 3, 0xe8, 0x8e, 0x93,
    ]);
    assert_eq!(&bytes[..52], &golden);
    assert!(command(&input, &second).output().unwrap().status.success());
    assert_eq!(bytes, fs::read(&second).unwrap());
    let parsed = Command::new(env!("CARGO_BIN_EXE_berry"))
        .args(["semantic-snapshot", "--json", "--input"])
        .arg(&wire)
        .output()
        .unwrap();
    assert!(parsed.status.success());
    let parsed = report(&parsed);
    assert_eq!(parsed["regions"], json!([region("莓"), next]));
}

#[test]
fn limits_fail_before_publication_and_paths_are_never_replaced() {
    let dir = FixtureDir::new("limits");
    let input = dir.0.join("source.json");
    let wire = dir.0.join("wire.p0");
    for (index, (data, length)) in [
        (source(vec![]), 0),
        (source(vec![region(&"a".repeat(32)); 1260]), 65_520),
    ]
    .into_iter()
    .enumerate()
    {
        let output = dir.0.join(format!("good-{index}.p0"));
        fs::write(&input, data).unwrap();
        assert!(command(&input, &output).output().unwrap().status.success());
        assert_eq!(fs::metadata(output).unwrap().len(), length);
    }
    let mut unknown = region("ok");
    unknown["extra"] = 0.into();
    for data in [
        source(vec![region("ok"), region(&"a".repeat(33))]),
        source(vec![region("x"); 1261]),
        source(vec![unknown]),
        br#"{"schema":"berry.semantic-fixture.v1","regions":[],"regions":[]}"#.to_vec(),
        vec![b' '; 1024 * 1024 + 1],
    ] {
        fs::write(&input, data).unwrap();
        let out = command(&input, &wire).output().unwrap();
        assert_eq!(out.status.code(), Some(7));
        assert_eq!(report(&out)["t"], "error");
        assert!(!wire.exists());
    }
    let src = source(vec![region("race")]);
    fs::write(&input, &src).unwrap();
    let mut a = command(&input, &wire)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut b = command(&input, &wire)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut codes = [a.wait().unwrap().code(), b.wait().unwrap().code()];
    codes.sort();
    assert_eq!(codes, [Some(0), Some(6)]);
    let bytes = fs::read(&wire).unwrap();
    assert_eq!(bytes.len(), 52);
    assert_eq!(
        command(&input, &wire).output().unwrap().status.code(),
        Some(6)
    );
    assert_eq!(fs::read(&wire).unwrap(), bytes);
    assert_eq!(
        command(&input, &input).output().unwrap().status.code(),
        Some(6)
    );
    assert_eq!(fs::read(&input).unwrap(), src);
    assert_eq!(
        fs::read_dir(&dir.0).unwrap().count(),
        4,
        "no private staging files remain"
    );
}
