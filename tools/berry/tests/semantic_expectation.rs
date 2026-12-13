use berry_ui::sem::{encode_a11y_region, A11yRegion, A11Y_REGION_LEN};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(input: &Path, expected: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_berry"))
        .args(["semantic-snapshot", "--json", "--input"])
        .arg(input)
        .arg("--expect")
        .arg(expected)
        .output()
        .unwrap()
}

#[test]
fn exact_offline_expectation_is_deterministic_and_fail_closed() {
    let dir = std::env::temp_dir().join(format!("berry-semantic-expect-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let fixture = Fixture(dir);
    let input = fixture.0.join("fixture.p0");
    let expected = fixture.0.join("expect.json");
    let mut wire = [0; 2 * A11Y_REGION_LEN];
    let mut label = [0; 32];
    label[..6].copy_from_slice("开始".as_bytes());
    for (slot, id) in wire.chunks_exact_mut(A11Y_REGION_LEN).zip([9, 2]) {
        encode_a11y_region(
            slot,
            &A11yRegion {
                node_id: id,
                parent_id: 3,
                x: 2,
                y: 4,
                w: 16,
                h: 24,
                role: 1,
                actions: 2,
                state: 1,
                label_len: 6,
                label,
            },
        )
        .unwrap();
    }
    fs::write(&input, wire).unwrap();
    let regions = [9, 2].map(|node_id| {
        serde_json::json!({
            "node_id": node_id, "parent_id": 3, "x": 2, "y": 4, "w": 16, "h": 24,
            "role": 1, "actions": 2, "state": 1, "label": "开始",
        })
    });
    let gold = serde_json::json!({
        "v": 1, "t": "semantic_snapshot", "source": "offline-file",
        "schema": "berry.semantic-snapshot.v1", "regions": regions,
    });
    fs::write(&expected, serde_json::to_vec_pretty(&gold).unwrap()).unwrap();
    let first = run(&input, &expected);
    assert_eq!(first.status.code(), Some(0));
    assert!(first.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&first.stdout).unwrap(),
        gold
    );
    assert_eq!(first.stdout, run(&input, &expected).stdout);

    let mut changed = gold.clone();
    changed["regions"].as_array_mut().unwrap().swap(0, 1);
    let mut wrong_action = gold.clone();
    wrong_action["regions"][0]["actions"] = 1.into();
    for bad in [
        serde_json::to_vec(&changed).unwrap(),
        serde_json::to_vec(&wrong_action).unwrap(),
        b"{broken".to_vec(),
        vec![b' '; 1024 * 1024 + 1],
    ] {
        fs::write(&expected, bad).unwrap();
        let out = run(&input, &expected);
        assert_eq!(out.status.code(), Some(7));
        assert!(out.stderr.is_empty());
        assert_eq!(std::str::from_utf8(&out.stdout).unwrap().lines().count(), 1);
        let err: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(err["t"], "error");
        assert!(err.get("regions").is_none());
    }
    fs::remove_file(&expected).unwrap();
    assert_eq!(run(&input, &expected).status.code(), Some(6));
}
