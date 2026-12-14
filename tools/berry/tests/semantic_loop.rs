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

#[test]
fn stable_requires_each_numbered_capture_to_match_the_entire_golden() {
    let root = std::env::temp_dir().join(format!("berry-semantic-stable-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let temp = Temp(root);
    let root = &temp.0;
    let inputs = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/semantic-loop");
    let wire = root.join("ui.p0");
    let built = call(
        "semantic-fixture",
        &inputs.join("author.json"),
        "--output",
        &wire,
    );
    assert!(built.status.success());
    let bytes = fs::read(wire).unwrap();
    fs::copy(inputs.join("golden.json"), root.join("gold.json")).unwrap();
    let frame = |name: &str, id: u64, payload: &[u8]| {
        fs::write(root.join(name), [&id.to_le_bytes()[..], payload].concat()).unwrap();
    };
    let run = |names: &[&str], code| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_berry"));
        cmd.current_dir(root)
            .env("BERRY_HOME", root.join("unused"))
            .args(["semantic-stable", "--json", "--expect", "gold.json"]);
        for name in names {
            cmd.args(["--frame", name]);
        }
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{cmd:?}: {out:?}");
        let event = report(&out);
        if code != 0 {
            assert_eq!(event["t"], "error");
            assert_eq!(event["code"], code);
            assert!(event.get("status").is_none());
        }
        event
    };
    frame("a", 1, &bytes);
    frame("b", 2, &bytes);
    frame("c", 3, &bytes);
    assert_eq!(
        run(&["a", "b", "c"], 0),
        serde_json::json!({
            "v": 1, "t": "semantic_stable", "schema": "berry.semantic-stable.v1",
            "source": "offline-file", "status": "stable", "frame_ids": [1,2,3],
            "frames": 3, "guest_confirmed": false
        })
    );
    run(&["a", "b"], 0);
    run(&["a", "c"], 7); // matching endpoints with a missing sample are not stable
    frame("high", u64::MAX - 1, &bytes);
    frame("last", u64::MAX, &bytes);
    run(&["high", "last"], 0);
    run(&["last", "a"], 7);
    run(&["a"], 7);
    run(&["missing"; 33], 7); // limit before opening anything
    run(&["a", "."], 6);
    run(&["a", "a"], 7);
    fs::copy(root.join("a"), root.join("copy")).unwrap();
    run(&["a", "copy"], 7);
    run(&["b", "a"], 7);
    run(&["a", "b", "a"], 7);
    frame("zero", 0, &bytes);
    run(&["zero", "b"], 7);
    for payload in [&[][..], &bytes[..51], &bytes[..52], &vec![0; 65537]] {
        frame("b", 2, payload);
        run(&["a", "b", "c"], 7);
    }
    let mut swapped = bytes.clone();
    swapped.rotate_left(52);
    frame("b", 2, &swapped);
    run(&["a", "b", "c"], 7);
    for action in [1, 0x80] {
        // valid drift vs unknown P0 bit on the second node
        let mut changed = bytes.clone();
        changed[52 + 17] = action;
        frame("b", 2, &changed);
        let error = run(&["a", "b", "c"], 7);
        assert!(error["message"].as_str().unwrap().starts_with("sample 2:"));
    }
    fs::write(root.join("gold.json"), "{}").unwrap();
    run(&["a", "b"], 7);
    assert!(!root.join("unused").exists());
}
