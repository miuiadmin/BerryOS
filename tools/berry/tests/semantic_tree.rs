//! Real CLI processes only: offline P0 files, no device, no session, no network.
//! Pins the `berry.semantic-tree.v1` contract: external parent references kept
//! verbatim, multiple roots, input-order children, and the shared P0 decode.

use berry_ui::sem::{encode_a11y_region, A11yRegion, A11Y_LABEL_MAX, A11Y_REGION_LEN};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const MAX_RECORDS: usize = 64 * 1024 / A11Y_REGION_LEN;

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn temp(tag: &str) -> Temp {
    let dir =
        std::env::temp_dir().join(format!("berry-semantic-tree-{}-{tag}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    Temp(dir)
}

// Geometry, role, actions and state are derived from node_id so the expected
// reports below stay hand-checkable while still pinning every field.
fn region(node_id: u32, parent_id: u32, label: &str) -> A11yRegion {
    let mut buffer = [0u8; A11Y_LABEL_MAX];
    buffer[..label.len()].copy_from_slice(label.as_bytes());
    A11yRegion {
        node_id,
        parent_id,
        x: (node_id as u16) * 3,
        y: (node_id as u16) + 7,
        w: (node_id as u16) + 1,
        h: (node_id as u16) + 2,
        role: (node_id % 7) as u8,
        actions: (node_id % 16) as u8,
        state: (node_id % 32) as u8,
        label_len: label.len() as u8,
        label: buffer,
    }
}

fn node_json(node_id: u32, parent_id: u32, label: &str, children: &[u32]) -> Value {
    json!({
        "node_id": node_id, "parent_id": parent_id,
        "x": (node_id as u16) * 3, "y": (node_id as u16) + 7,
        "w": (node_id as u16) + 1, "h": (node_id as u16) + 2,
        "role": node_id % 7, "actions": node_id % 16, "state": node_id % 32,
        "label": label, "children": children,
    })
}

fn wire(records: &[A11yRegion]) -> Vec<u8> {
    let mut out = vec![0u8; records.len() * A11Y_REGION_LEN];
    for (slot, record) in out.chunks_exact_mut(A11Y_REGION_LEN).zip(records) {
        encode_a11y_region(slot, record).unwrap();
    }
    out
}

fn tree(dir: &Path, input: &str, extra: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_berry"));
    cmd.current_dir(dir)
        .env("BERRY_HOME", dir.join("unused"))
        .args(["semantic-tree", "--json", "--input", input])
        .args(extra);
    cmd.output().unwrap()
}

fn line(out: &Output) -> Value {
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::str::from_utf8(&out.stdout).unwrap().lines().count(), 1);
    serde_json::from_slice(&out.stdout).unwrap()
}

fn ok(out: &Output) -> Value {
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    line(out)
}

fn fail(out: &Output, code: i32) -> Value {
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    let value = line(out);
    assert_eq!(value["t"], "error");
    assert_eq!(value["code"], code);
    assert!(value.get("nodes").is_none() && value.get("roots").is_none());
    value
}

#[test]
fn partial_forest_keeps_external_parents_and_multiple_roots() {
    let t = temp("forest");
    // Node 2 references parent 12 before it appears (forward reference);
    // 77 is referenced twice but never declared: it stays an external parent.
    let records = [
        region(2, 12, "开始"),
        region(9, 0, "表盘"),
        region(10, 77, "外挂"),
        region(11, 77, "第二"),
        region(12, 0, "副根"),
    ];
    fs::write(t.0.join("forest.p0"), wire(&records)).unwrap();
    let expected = json!({
        "v": 1, "t": "semantic_tree", "schema": "berry.semantic-tree.v1",
        "source": "offline-file", "mode": "partial",
        "nodes": [
            node_json(2, 12, "开始", &[]),
            node_json(9, 0, "表盘", &[]),
            node_json(10, 77, "外挂", &[]),
            node_json(11, 77, "第二", &[]),
            node_json(12, 0, "副根", &[2]),
        ],
        "roots": [9, 12],
        "missing_parents": [77],
    });
    let first = tree(&t.0, "forest.p0", &[]);
    assert_eq!(ok(&first), expected);
    let second = tree(&t.0, "forest.p0", &[]);
    assert_eq!(first.stdout, second.stdout, "same input, same bytes");
    assert!(!t.0.join("unused").exists(), "no device state may appear");
}

#[test]
fn whole_tree_rejects_external_parents_only() {
    let t = temp("whole");
    let records = [
        region(9, 0, "表盘"),
        region(2, 9, "开始"),
        region(30, 9, "中间"),
        region(5, 9, "末位"),
        region(40, 2, "深一"),
    ];
    fs::write(t.0.join("tree.p0"), wire(&records)).unwrap();
    // Children keep input order ([2, 30, 5]), not numeric order.
    let expected = json!({
        "v": 1, "t": "semantic_tree", "schema": "berry.semantic-tree.v1",
        "source": "offline-file", "mode": "whole-tree",
        "nodes": [
            node_json(9, 0, "表盘", &[2, 30, 5]),
            node_json(2, 9, "开始", &[40]),
            node_json(30, 9, "中间", &[]),
            node_json(5, 9, "末位", &[]),
            node_json(40, 2, "深一", &[]),
        ],
        "roots": [9],
        "missing_parents": [],
    });
    assert_eq!(ok(&tree(&t.0, "tree.p0", &["--whole-tree"])), expected);

    let external = [
        region(9, 0, "表盘"),
        region(2, 77, "开始"),
        region(30, 9, "中间"),
    ];
    fs::write(t.0.join("external.p0"), wire(&external)).unwrap();
    let partial = ok(&tree(&t.0, "external.p0", &[]));
    assert_eq!(partial["missing_parents"], json!([77]));
    assert_eq!(partial["roots"], json!([9]));
    let error = fail(&tree(&t.0, "external.p0", &["--whole-tree"]), 7);
    assert!(error["message"]
        .as_str()
        .unwrap()
        .contains("missing parent 77"));
}

#[test]
fn duplicate_ids_cycles_and_self_parents_never_form_trees() {
    let t = temp("bad");
    for extra in [&[][..], &["--whole-tree"][..]] {
        let duplicate = [region(3, 0, "甲"), region(3, 9, "乙")];
        fs::write(t.0.join("dup.p0"), wire(&duplicate)).unwrap();
        let error = fail(&tree(&t.0, "dup.p0", extra), 7);
        assert!(error["message"]
            .as_str()
            .unwrap()
            .contains("duplicate P0 node 3"));

        let two = [region(5, 6, "环一"), region(6, 5, "环二")];
        fs::write(t.0.join("cycle.p0"), wire(&two)).unwrap();
        let error = fail(&tree(&t.0, "cycle.p0", extra), 7);
        assert!(error["message"].as_str().unwrap().contains("parent cycle"));

        let three = [region(1, 2, "甲"), region(2, 3, "乙"), region(3, 1, "丙")];
        fs::write(t.0.join("ring.p0"), wire(&three)).unwrap();
        let error = fail(&tree(&t.0, "ring.p0", extra), 7);
        assert!(error["message"].as_str().unwrap().contains("parent cycle"));
    }
    // Self-parent records never reach the tree: the shared P0 decode rejects them.
    let mut bytes = wire(&[region(4, 0, "自")]);
    bytes[4..8].copy_from_slice(&4u32.to_le_bytes());
    fs::write(t.0.join("self.p0"), bytes).unwrap();
    let error = fail(&tree(&t.0, "self.p0", &[]), 7);
    assert!(error["message"]
        .as_str()
        .unwrap()
        .contains("invalid P0 region"));
}

#[test]
fn full_budget_deep_chain_stays_iterative_and_bounded() {
    let t = temp("stress");
    let mut chain = Vec::with_capacity(MAX_RECORDS);
    for id in 1..=(MAX_RECORDS as u32) {
        chain.push(region(id, id - 1, ""));
    }
    let path = t.0.join("chain.p0");
    fs::write(&path, wire(&chain)).unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().len() as usize,
        MAX_RECORDS * A11Y_REGION_LEN
    );
    let report = ok(&tree(&t.0, "chain.p0", &["--whole-tree"]));
    assert_eq!(report["nodes"].as_array().unwrap().len(), MAX_RECORDS);
    assert_eq!(report["roots"], json!([1]));
    assert_eq!(report["missing_parents"], json!([]));
    // Walk the reported children iteratively: every node is reachable exactly once.
    let mut by_id = HashMap::new();
    for node in report["nodes"].as_array().unwrap() {
        by_id.insert(node["node_id"].as_u64().unwrap(), node);
    }
    let mut current = 1u64;
    let mut visited = 0u64;
    while let Some(node) = by_id.get(&current) {
        visited += 1;
        let children = node["children"].as_array().unwrap();
        assert!(children.len() <= 1);
        match children.first() {
            Some(next) => current = next.as_u64().unwrap(),
            None => break,
        }
    }
    assert_eq!(visited, MAX_RECORDS as u64);

    // One record past the 64 KiB budget is refused before decoding.
    let mut over = chain.clone();
    over.push(region(MAX_RECORDS as u32 + 1, 1, ""));
    fs::write(&path, wire(&over)).unwrap();
    let error = fail(&tree(&t.0, "chain.p0", &[]), 7);
    assert!(error["message"].as_str().unwrap().contains("exceeds"));

    // The same budget as one root with maximum fan-out stays flat and bounded.
    let mut wide = vec![region(1, 0, "")];
    for id in 2..=(MAX_RECORDS as u32) {
        wide.push(region(id, 1, ""));
    }
    fs::write(&path, wire(&wide)).unwrap();
    let report = ok(&tree(&t.0, "chain.p0", &["--whole-tree"]));
    assert_eq!(
        report["nodes"][0]["children"].as_array().unwrap().len(),
        MAX_RECORDS - 1
    );
    assert_eq!(report["roots"], json!([1]));
    assert_eq!(report["missing_parents"], json!([]));
}

#[test]
fn expectation_compares_the_complete_tree_report() {
    let t = temp("expect");
    let records = [
        region(9, 0, "表盘"),
        region(2, 9, "开始"),
        region(5, 77, "深"),
    ];
    fs::write(t.0.join("tree.p0"), wire(&records)).unwrap();
    let expected = json!({
        "v": 1, "t": "semantic_tree", "schema": "berry.semantic-tree.v1",
        "source": "offline-file", "mode": "partial",
        "nodes": [
            node_json(9, 0, "表盘", &[2]),
            node_json(2, 9, "开始", &[]),
            node_json(5, 77, "深", &[]),
        ],
        "roots": [9],
        "missing_parents": [77],
    });
    fs::write(
        t.0.join("gold.json"),
        serde_json::to_vec(&expected).unwrap(),
    )
    .unwrap();
    ok(&tree(&t.0, "tree.p0", &["--expect", "gold.json"]));

    let mutations: [fn(&mut Value); 7] = [
        |g| g["nodes"][1]["label"] = "漂移".into(),
        |g| g["roots"] = json!([9, 2]),
        |g| g["missing_parents"] = json!([]),
        |g| g["mode"] = "whole-tree".into(),
        |g| g["nodes"][0]["children"] = json!([2, 5]),
        |g| g["nodes"][2]["parent_id"] = 9.into(),
        |g| g["nodes"].as_array_mut().unwrap().swap(0, 1),
    ];
    for mutation in mutations {
        let mut changed = expected.clone();
        mutation(&mut changed);
        fs::write(t.0.join("gold.json"), serde_json::to_vec(&changed).unwrap()).unwrap();
        let error = fail(&tree(&t.0, "tree.p0", &["--expect", "gold.json"]), 7);
        assert!(error["message"].as_str().unwrap().contains("differs"));
    }
    for bad in ["{", " ", "null", "1"] {
        fs::write(t.0.join("gold.json"), bad).unwrap();
        fail(&tree(&t.0, "tree.p0", &["--expect", "gold.json"]), 7);
    }
    fs::write(t.0.join("gold.json"), " ".repeat(1024 * 1024 + 1)).unwrap();
    fail(&tree(&t.0, "tree.p0", &["--expect", "gold.json"]), 7);
    fs::remove_file(t.0.join("gold.json")).unwrap();
    fail(&tree(&t.0, "tree.p0", &["--expect", "gold.json"]), 6);

    let whole = [region(9, 0, "表盘"), region(2, 9, "开始")];
    fs::write(t.0.join("whole.p0"), wire(&whole)).unwrap();
    let mut gold = expected.clone();
    gold["mode"] = "whole-tree".into();
    gold["nodes"] = json!([node_json(9, 0, "表盘", &[2]), node_json(2, 9, "开始", &[]),]);
    gold["missing_parents"] = json!([]);
    fs::write(t.0.join("gold.json"), serde_json::to_vec(&gold).unwrap()).unwrap();
    ok(&tree(
        &t.0,
        "whole.p0",
        &["--whole-tree", "--expect", "gold.json"],
    ));
}

#[test]
fn file_errors_empty_input_and_neighbor_surfaces_unchanged() {
    let t = temp("edges");
    fail(&tree(&t.0, "absent.p0", &[]), 6);
    fs::create_dir(t.0.join("adir")).unwrap();
    fail(&tree(&t.0, "adir", &[]), 6);

    fs::write(t.0.join("empty.p0"), b"").unwrap();
    let empty = json!({
        "v": 1, "t": "semantic_tree", "schema": "berry.semantic-tree.v1",
        "source": "offline-file", "mode": "partial",
        "nodes": [], "roots": [], "missing_parents": [],
    });
    assert_eq!(ok(&tree(&t.0, "empty.p0", &[])), empty);
    let mut whole = empty.clone();
    whole["mode"] = "whole-tree".into();
    assert_eq!(ok(&tree(&t.0, "empty.p0", &["--whole-tree"])), whole);

    let records = [region(9, 0, "表盘"), region(2, 9, "开始")];
    let bytes = wire(&records);
    for bad in [
        bytes[..A11Y_REGION_LEN - 1].to_vec(),
        bytes[..bytes.len() - 1].to_vec(),
        {
            let mut dirty = bytes.clone();
            dirty[52 + 40] = 1; // nonzero padding inside the second label
            dirty
        },
    ] {
        fs::write(t.0.join("bad.p0"), bad).unwrap();
        fail(&tree(&t.0, "bad.p0", &[]), 7);
    }

    // The existing offline surfaces keep working on the same valid input.
    fs::write(t.0.join("ok.p0"), &bytes).unwrap();
    let snapshot = Command::new(env!("CARGO_BIN_EXE_berry"))
        .current_dir(&t.0)
        .env("BERRY_HOME", t.0.join("unused"))
        .args(["semantic-snapshot", "--json", "--input", "ok.p0"])
        .output()
        .unwrap();
    assert_eq!(snapshot.status.code(), Some(0), "{snapshot:?}");
    let regions: Value = serde_json::from_slice(&snapshot.stdout).unwrap();
    assert_eq!(regions["schema"], "berry.semantic-snapshot.v1");
    assert_eq!(regions["regions"].as_array().unwrap().len(), 2);

    let tap = Command::new(env!("CARGO_BIN_EXE_berry"))
        .current_dir(&t.0)
        .env("BERRY_HOME", t.0.join("unused"))
        .args([
            "semantic-tap",
            "--run",
            "no-such-run",
            "--input",
            "ok.p0",
            "--expect",
            "ok.p0",
            "--node-id",
            "9",
            "--dry-run",
        ])
        .output()
        .unwrap();
    assert_eq!(tap.status.code(), Some(3), "{tap:?}");
    assert!(!t.0.join("unused").exists(), "no device state may appear");
}
