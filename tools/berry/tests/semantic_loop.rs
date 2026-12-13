//! End-to-end host test. Does not start a device or authorize semantic actions.
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn call(subcommand: &str, input: &Path, flag: &str, path: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_berry"))
        .args([subcommand, "--json", "--input"])
        .arg(input)
        .arg(flag)
        .arg(path)
        .output()
        .unwrap()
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

#[test]
fn author_to_wire_to_independent_assertion() {
    let path = std::env::temp_dir().join(format!("berry-semantic-loop-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let temp = Temp(path);
    let inputs = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/semantic-loop");
    let authored = inputs.join("author.json");
    let expected = inputs.join("golden.json");
    let original: Value = serde_json::from_slice(&fs::read(&expected).unwrap()).unwrap();
    let mut first = None;
    for i in 0..2 {
        let wire = temp.0.join(format!("{i}.p0"));
        let built = call("semantic-fixture", &authored, "--output", &wire);
        assert_eq!(built.status.code(), Some(0));
        assert_eq!(report(&built)["bytes"], 104);
        let read = call("semantic-snapshot", &wire, "--expect", &expected);
        assert_eq!(read.status.code(), Some(0));
        assert_eq!(report(&read), original);
        let bytes = (fs::read(&wire).unwrap(), read.stdout);
        if let Some(previous) = &first {
            assert_eq!(&bytes, previous);
        } else {
            first = Some(bytes);
        }
    }

    let wrong = temp.0.join("wrong.json");
    for (variant, mut changed) in [original.clone(), original].into_iter().enumerate() {
        let rows = changed["regions"].as_array_mut().unwrap();
        if variant == 0 {
            rows.swap(0, 1);
        } else {
            rows[1]["actions"] = 1.into();
        }
        fs::write(&wrong, serde_json::to_vec(&changed).unwrap()).unwrap();
        let rejected = call(
            "semantic-snapshot",
            &temp.0.join("0.p0"),
            "--expect",
            &wrong,
        );
        assert_eq!(rejected.status.code(), Some(7));
        let error = report(&rejected);
        assert_eq!(error["t"], "error");
        assert!(error.get("regions").is_none());
    }
}
