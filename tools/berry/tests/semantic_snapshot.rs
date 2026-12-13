use berry_ui::sem::{encode_a11y_region, A11yRegion, A11Y_REGION_LEN};
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn fixture() -> [u8; A11Y_REGION_LEN] {
    let mut label = [0; 32];
    label[..6].copy_from_slice("开始".as_bytes());
    let mut out = [0; A11Y_REGION_LEN];
    encode_a11y_region(
        &mut out,
        &A11yRegion {
            node_id: 0x0102_0304,
            parent_id: 80,
            x: 90,
            y: 20,
            w: 30,
            h: 40,
            role: 1,
            actions: 2,
            state: 1,
            label_len: 6,
            label,
        },
    )
    .unwrap();
    out
}

fn snapshot(path: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_berry"))
        .args(["semantic-snapshot", "--json", "--input"])
        .arg(path)
        .output()
        .unwrap()
}

fn json_line(out: &Output) -> Value {
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::str::from_utf8(&out.stdout).unwrap().lines().count(), 1);
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn offline_snapshot_accepts_complete_records_and_rejects_partial_success() {
    let dir = std::env::temp_dir().join(format!("berry-semantic-snapshot-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _guard = Cleanup(dir.clone());
    let path = dir.join("regions.p0");
    let missing = snapshot(&path);
    assert_eq!(missing.status.code(), Some(6));
    assert_eq!(json_line(&missing)["t"], "error");

    fs::write(&path, []).unwrap();
    let empty = snapshot(&path);
    assert!(empty.status.success());
    assert_eq!(json_line(&empty)["regions"], serde_json::json!([]));

    let mut records = fixture().to_vec();
    let mut second = fixture();
    second[0] = 8;
    records.extend(second);
    fs::write(&path, &records).unwrap();
    let out = snapshot(&path);
    assert!(out.status.success());
    let j = json_line(&out);
    assert_eq!(j["schema"], "berry.semantic-snapshot.v1");
    assert_eq!(j["source"], "offline-file");
    assert_eq!(j["regions"][0]["label"], "开始");
    assert_eq!(j["regions"][0]["node_id"], 0x0102_0304);
    assert_eq!(j["regions"][1]["node_id"], 0x0102_0308);

    let mut invalid = records.clone();
    *invalid.last_mut().unwrap() = 1; // Nonzero padding in the second record.
    for malformed in [
        &records[..records.len() - 1],
        &invalid,
        &vec![0; 64 * 1024 + 1],
    ] {
        fs::write(&path, malformed).unwrap();
        let bad = snapshot(&path);
        assert_eq!(bad.status.code(), Some(7));
        let error = json_line(&bad);
        assert_eq!(error["t"], "error");
        assert!(error.get("regions").is_none());
    }
}
