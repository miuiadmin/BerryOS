//! Compare the offline developer tool with the Rust routing policy, not a live reload.
use berry_svcctl::{
    authorize_reload, BuildType, BuiReloadContext, BuiReloadError, BuiReloadSession,
    ReloadDenyReason, ReloadPayloadKind, ReloadRoute,
};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn call_tool(args: &[&str]) -> Output {
    Command::new("python3")
        .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/mkbui.py"))
        .args(args)
        .output()
        .expect("run the repository mkbui tool")
}

#[test]
fn actual_bui_tool_and_reload_policy_agree() {
    let dir = std::env::temp_dir().join(format!("berry-bui-parity-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let fixture = Fixture(dir);
    let source = fixture.0.join("input.toml");
    let payload = fixture.0.join("payload.bui");
    fs::write(
        &source,
        "[[node]]\nkind='root'\nlabel='设置'\n[[node]]\nkind='text'\nlabel='Ready'\n",
    )
    .unwrap();
    let path = payload.to_str().unwrap();
    let output = call_tool(&["pack", source.to_str().unwrap(), "-o", path]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let original = fs::read(&payload).unwrap();
    let verify = |blob: &[u8], label: &str, build, debuggable, expected| {
        fs::write(&payload, blob).unwrap();
        let mut args = vec!["verify", path, "--build-type", label];
        if debuggable {
            args.push("--debuggable");
        }
        let output = call_tool(&args);
        assert_eq!(
            output.status.code(),
            Some(if expected == ReloadRoute::HotReloadInPlace {
                0
            } else {
                1
            }),
            "{label} debuggable={debuggable}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            authorize_reload(build, debuggable, ReloadPayloadKind::PureBuiTlv, blob),
            expected
        );
    };
    for (label, build) in [
        ("user", BuildType::User),
        ("userdebug", BuildType::UserDebug),
        ("eng", BuildType::Eng),
    ] {
        for debuggable in [false, true] {
            let expected = match (label, debuggable) {
                ("user", _) => ReloadRoute::Denied(ReloadDenyReason::UserBuildForbidden),
                (_, false) => ReloadRoute::Denied(ReloadDenyReason::DebuggableRequired),
                _ => ReloadRoute::HotReloadInPlace,
            };
            verify(&original, label, build, debuggable, expected);
        }
    }
    let mut count = original.clone();
    count[6] = 1;
    let mut trailing = original.clone();
    trailing.push(0);
    for bad in [&original[..original.len() - 1], &count, &trailing] {
        verify(
            bad,
            "userdebug",
            BuildType::UserDebug,
            true,
            ReloadRoute::Denied(ReloadDenyReason::InvalidBuiTlv),
        );
    }
}

#[test]
fn actual_bui_tool_packs_twice_into_one_session_and_rejections_keep_old_snapshot() {
    let dir = std::env::temp_dir().join(format!("berry-bui-session-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let fixture = Fixture(dir);
    let source = fixture.0.join("persistent.toml");
    let payload = fixture.0.join("persistent.bui");

    fs::write(
        &source,
        "[[node]]\nkind='root'\nlabel='Settings v1'\n[[node]]\nkind='text'\nlabel='Ready v1'\n",
    )
    .unwrap();
    let source_path = source.to_str().unwrap();
    let payload_path = payload.to_str().unwrap();
    const CAPACITY: usize = 256;
    let mut active = [0u8; CAPACITY];
    let mut staging = [0u8; CAPACITY];
    let mut session = BuiReloadSession::new_empty(&mut active, &mut staging);
    let context = BuiReloadContext { build: BuildType::UserDebug, debuggable: true, trusted: true, permission_granted: true };
    assert_eq!(session.snapshot().generation, 0);

    let first_pack = call_tool(&["pack", source_path, "-o", payload_path]);
    assert!(
        first_pack.status.success(),
        "first pack failed: {}",
        String::from_utf8_lossy(&first_pack.stderr)
    );
    let first = fs::read(&payload).unwrap();
    let first_applied = session
        .apply(context, 0, &first, |_| true)
        .expect("first packed snapshot should apply");
    assert_eq!(first_applied.generation, 1);
    assert!(first_applied.changed);
    assert_eq!(session.snapshot().bytes, first.as_slice());

    // 同一 source/output 路径的第二次真实 pack，期间 Rust 会话保持存活。
    fs::write(
        &source,
        "[[node]]\nkind='root'\nlabel='Settings v2'\n[[node]]\nkind='text'\nlabel='Updated v2'\n",
    )
    .unwrap();
    let second_pack = call_tool(&["pack", source_path, "-o", payload_path]);
    assert!(
        second_pack.status.success(),
        "second pack failed: {}",
        String::from_utf8_lossy(&second_pack.stderr)
    );
    let second = fs::read(&payload).unwrap();
    assert_ne!(first, second, "the target text must change between packs");
    assert!(second.windows(b"Updated v2".len()).any(|w| w == b"Updated v2"));

    let applied = session
        .apply(context, 1, &second, |_| true)
        .expect("second packed snapshot should apply");
    assert_eq!(applied.generation, 2);
    assert!(applied.changed);
    assert_eq!(session.snapshot().bytes, second.as_slice());

    let stable_generation = session.snapshot().generation;
    let stable = session.snapshot().bytes.to_owned();
    let unchanged = |s: &BuiReloadSession<'_>| {
        assert_eq!(s.snapshot().generation, stable_generation);
        assert_eq!(s.snapshot().bytes, stable.as_slice());
    };

    // 同内容同代数幂等，不产生第三代。
    let duplicate = session.apply(context, 2, &second, |_| true).unwrap();
    assert_eq!(duplicate.generation, stable_generation);
    assert!(!duplicate.changed);
    unchanged(&session);

    // 损坏负例：严格 BUI1 校验拒绝，旧快照不动。
    assert_eq!(
        session.apply(context, 2, &second[..second.len() - 1], |_| true),
        Err(BuiReloadError::RouteDenied(ReloadDenyReason::InvalidBuiTlv))
    );
    unchanged(&session);

    // 应用纯校验闭包拒绝，旧快照不动。
    assert_eq!(
        session.apply(context, 2, &second, |_| false),
        Err(BuiReloadError::AppRejected)
    );
    unchanged(&session);

    // 撤权、陈旧代数、发布构建均在同一会话上拒绝。
    assert_eq!(
        session.apply(BuiReloadContext { permission_granted: false, ..context }, 2, &second, |_| true),
        Err(BuiReloadError::PermissionDenied)
    );
    unchanged(&session);
    assert_eq!(
        session.apply(context, 0, &second, |_| true),
        Err(BuiReloadError::StaleGeneration { expected: 0, current: 2 })
    );
    unchanged(&session);
    assert_eq!(
        session.apply(
            BuiReloadContext { build: BuildType::User, ..context },
            2,
            &second,
            |_| true,
        ),
        Err(BuiReloadError::RouteDenied(ReloadDenyReason::UserBuildForbidden))
    );
    unchanged(&session);

    // Compiler errors are not revisions: neither overwrite the last good file nor
    // publish a fresh output. Check the real CLI status and diagnostic location.
    let fresh = fixture.0.join("missing.bui");
    for (text, reason) in [
        ("[[node]]\nkind='forbidden'", "kind"),
        ("action='go'\n[[node]]\nkind='root'", "top-level field 'action'"),
        ("[[node]]\nkind='root'\n[[node]]\nkind='button'\nsemantic_id='save'", "node[2] unknown field 'semantic_id'"),
        ("[[node]]\nkind='button'\naction='go'", "node[1] unknown field 'action'"),
        ("[[node]]\nkind='text'\nlable='typo'", "node[1] unknown field 'lable'"),
        ("[[node]]\nkind='button'\n[node.event]\nname='go'", "node[1] unknown field 'event'"),
        ("[[node]]\nkind=", "mkbui: FAIL:"),
    ] {
        fs::write(&source, text).unwrap();
        for dst in [payload_path, fresh.to_str().unwrap()] {
            let failed = call_tool(&["pack", source_path, "-o", dst]);
            let err = String::from_utf8_lossy(&failed.stderr);
            assert_eq!(failed.status.code(), Some(1), "{text}: {err}");
            assert!(err.contains(reason) && !err.contains("Traceback"), "{err}");
            assert!(failed.stdout.is_empty());
            assert!(!fresh.exists());
            assert_eq!(fs::read(&payload).unwrap(), second);
            unchanged(&session);
        }
    }

    // 有效但超出两个固定缓冲预算的第三份 pack 也不改会话。
    fs::write(
        &source,
        format!(
            "[[node]]\nkind='text'\nlabel='{}'\n",
            "x".repeat(300)
        ),
    )
    .unwrap();
    let large_pack = call_tool(&["pack", source_path, "-o", payload_path]);
    assert!(large_pack.status.success());
    let oversized = fs::read(&payload).unwrap();
    assert!(oversized.len() > CAPACITY);
    assert_eq!(
        session.apply(context, 2, &oversized, |_| true),
        Err(BuiReloadError::BufferTooSmall {
            required: oversized.len(),
            capacity: CAPACITY,
        })
    );
    unchanged(&session);
}
