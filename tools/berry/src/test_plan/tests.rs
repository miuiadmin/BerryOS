use super::*;

const PASS: &str = include_str!("../../../fixtures/test-plans/desktop-smoke.v1.yaml");
const FAIL: &str = include_str!("../../../fixtures/test-plans/desktop-fail.v1.yaml");
const NONCE: &str = "0123456789abcdef";

fn gate() -> Gate {
    Gate {
        nonce: NONCE.into(),
        line: format!("bsh: {SCHEMA} debug {NONCE}"),
        screen: Some((800, 600)),
    }
}

fn reject(s: String) {
    assert!(Plan::parse(s.as_bytes()).is_err(), "accepted {s}");
}

#[test]
fn schema_and_mutations() {
    Plan::parse(PASS.as_bytes()).unwrap();
    Plan::parse(FAIL.as_bytes()).unwrap();
    for (from, to) in [
        (SCHEMA, "berry.test-plan.v2"),
        ("kind: tree", "kind: exec"),
        ("id: home", "id: desktop"),
        ("assert: {stable: true}", ""),
        ("assert: {stable: true}", "assert: {}"),
        ("timeout_ms: 5000", "timeout_ms: 0"),
        ("60000", "60001"),
        ("stable: true", "stable: false"),
        ("^appdemo:", "["),
        ("target: uname", "target: uname;echo"),
        ("kind: shell", "kind: shell\n    args: ['$(cmd)']"),
        ("kind: tree", "kind: tree\n    x: 45"),
        ("kind: tree", "kind: tree\n    kind: tree"),
        ("kind: tree", "kind: &a tree"),
        ("target_id: SEMTARGET", ""),
        ("target_id: SEMTARGET", "target_id: 0"),
        ("target: desktop", "target: missing"),
    ] {
        assert!(PASS.contains(from));
        reject(PASS.replace(from, to));
    }
    reject(format!("{PASS}\n---\n{FAIL}"));
}

fn shot(sample: u32, byte: char) -> Shot {
    Shot {
        sample,
        sha256: byte.to_string().repeat(64),
    }
}

fn tree() -> Vec<String> {
    let mut record = [0u8; 52];
    record[0] = 7;
    record[12] = 48;
    record[14] = 44;
    record[16..27].copy_from_slice(b"\x01\x02\x01\x07Gallery");
    let hex: String = record.iter().map(|n| format!("{n:02x}")).collect();
    vec![
        format!("launcher: SEMTREE 0 {hex}"),
        "launcher: SEMTREE end n=1 p=9".into(),
        format!("launcher: SEMTARGET 9 {hex}"),
        READY.into(),
    ]
}

fn capture(step: &Step, _: &State) -> Result<Evidence> {
    let mut e = Evidence::default();
    match step.kind {
        Kind::Tree => {
            e.lines = tree();
            e.target_id = Some(7);
        }
        Kind::Tap => {
            e.lines = CLICK.map(String::from).to_vec();
            e.lines
                .push("appdemo: window wid=4 eff=800x493+0+40".into());
            e.frames = vec![shot(2, 'a'), shot(3, 'b')];
            e.target_id = Some(7);
        }
        Kind::Snapshot => {
            e.frames = if step.assert.stable.is_some() {
                e.elapsed_ms = 120;
                vec![shot(4, 'b'), shot(5, 'b')]
            } else {
                vec![shot(1, 'a')]
            };
            e.lines = e.frames.iter().map(Shot::line).collect();
        }
        Kind::Shell => {
            let (start, end) = envelope(NONCE, &step.id);
            e.lines = vec![
                start,
                if step.target.as_deref() == Some("uptime") {
                    "up 2s"
                } else {
                    "BerryOS aarch64 0.2.1-beta.17"
                }
                .into(),
                format!("{end}0"),
            ];
            e.exit_code = Some(0);
        }
        _ => panic!("unexpected step"),
    }
    Ok(e)
}

#[test]
fn runner_order_and_replay() {
    let receipt = evaluate(Plan::parse(PASS.as_bytes()).unwrap(), gate(), capture).unwrap();
    assert_eq!(receipt.status, "PASS", "{receipt:?}");
    assert_eq!(
        receipt
            .steps
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        [
            "desktop",
            "home",
            "open-gallery",
            "gallery-stable",
            "identity",
            "device-clock"
        ]
    );
    assert_eq!(receipt.steps[2].evidence.target_id, Some(7));
    assert_eq!(receipt.steps[4].evidence.exit_code, Some(0));
    let bytes = serde_json::to_vec(&receipt).unwrap();
    verify(&bytes).unwrap();
    assert!(verify(&bytes[..bytes.len() - 1]).is_err());
    // Re-seal mutated evidence: offline checking must actually redo the work.
    for mutation in 0..15 {
        let mut bad: Receipt = serde_json::from_slice(&bytes).unwrap();
        match mutation {
            0 => {
                bad.steps.pop();
            }
            1 => bad.steps.swap(0, 1),
            2 => bad.steps[2].evidence.target_id = Some(99),
            3 => bad.steps[2].evidence.lines.clear(),
            4 => {
                let stable = &mut bad.steps[3].evidence;
                stable.frames[1] = shot(5, 'c');
                stable.lines[1] = stable.frames[1].line();
            }
            5 => bad.steps[4].evidence.lines[1] = "uname".into(),
            6 => bad.steps[0].evidence.lines[2] = "launcher: SEMTARGET 8".into(),
            7 => bad.gate.line.clear(),
            8 => bad.steps[2].evidence.frames[1] = shot(3, 'a'),
            9 => bad.steps[2].evidence.frames[0] = shot(2, 'c'),
            10 => bad.steps[4].evidence.exit_code = Some(1),
            11 => bad.steps[4].evidence.lines[0] = "echo start".into(),
            12 => bad.steps[1].evidence.elapsed_ms = 20_000,
            13 => bad.steps[3].evidence.elapsed_ms = 0,
            _ => bad.steps[3].evidence.elapsed_ms = 119,
        }
        bad.sha256.clear();
        bad.sha256 = sha256_hex(&serde_json::to_vec(&bad).unwrap());
        assert!(
            verify(&serde_json::to_vec(&bad).unwrap()).is_err(),
            "accepted mutation {mutation}"
        );
    }
}

#[test]
fn first_failure_is_terminal_and_named() {
    let plan = Plan::parse(FAIL.as_bytes()).unwrap();
    let result = evaluate(plan, gate(), |step, state| {
        assert_eq!(step.id, "wrong-architecture");
        capture(step, state)
    })
    .unwrap();
    assert_eq!(result.steps.len(), 1);
    assert_eq!(result.status, "FAIL");
    assert_eq!(result.failed_step.as_deref(), Some("wrong-architecture"));
    verify(&serde_json::to_vec(&result).unwrap()).unwrap();
}

#[test]
fn no_coordinate_fallback_or_stale_action() {
    let plan = Plan::parse(
        PASS.replace("target_id: SEMTARGET", "target_id: 8")
            .as_bytes(),
    )
    .unwrap();
    let export = Export::decode(&tree(), (800, 600)).unwrap();
    assert!(export.action(&plan.steps[2], (800, 600)).is_err());
    assert!(Export::decode(&tree()[1..], (800, 600)).is_err());
    let tap =
        &PASS[PASS.find("  - id: open-gallery").unwrap()..PASS.find("  - id: gallery").unwrap()];
    reject(format!("{PASS}{}", tap.replace("open-gallery", "again")));
}

#[test]
fn gesture_input_and_delay_boundaries() {
    for (kind, args) in [("swipe", "args: [left]"), ("input", "text: hello")] {
        let text = PASS
            .replace("kind: tap", &format!("kind: {kind}\n    {args}"))
            .replace("target_id: SEMTARGET", "target_id: 7");
        let plan = Plan::parse(text.as_bytes()).unwrap();
        let export = Export::decode(&tree(), (800, 600)).unwrap();
        assert!(export.action(&plan.steps[2], (800, 600)).is_err());
        reject(text.replace(args, "args: [12, 45]"));
    }
    let sleep = PASS.replace(
        "kind: snapshot\n    assert",
        "kind: sleep\n    args: [100]\n    assert",
    );
    let plan = Plan::parse(sleep.as_bytes()).unwrap();
    assert_eq!(plan.steps[3].stable_delay_ms(), Some(100));
    reject(sleep.replace("args: [100]", "args: [5001]"));
}

#[test]
fn stable_snapshot_reserves_time_for_both_captures_before_any_action() {
    let budget = |ms| {
        PASS.replace(
            "stable: true}\n    timeout_ms: 10000",
            &format!("stable: true}}\n    timeout_ms: {ms}"),
        )
    };
    for ms in [1, 119, 120] {
        reject(budget(ms));
    }
    let plan = Plan::parse(budget(121).as_bytes()).unwrap();
    assert_eq!(plan.steps[1].stable_delay_ms(), None);
    assert_eq!(plan.steps[3].stable_delay_ms(), Some(120));
    let mut calls = 0;
    let result = evaluate(plan, gate(), |step, state| {
        calls += 1;
        let mut e = capture(step, state)?;
        if step.id == "gallery-stable" {
            e.elapsed_ms = 119;
        }
        Ok(e)
    })
    .unwrap();
    assert_eq!(calls, 4);
    assert_eq!(result.failed_step.as_deref(), Some("gallery-stable"));
    verify(&serde_json::to_vec(&result).unwrap()).unwrap();
}
