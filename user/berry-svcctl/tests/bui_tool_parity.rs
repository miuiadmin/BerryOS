//! Compare the offline developer tool with the Rust routing policy, not a live reload.
use berry_svcctl::{authorize_reload, BuildType, ReloadDenyReason, ReloadPayloadKind, ReloadRoute};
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
