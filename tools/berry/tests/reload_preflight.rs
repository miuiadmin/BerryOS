//! Real CLI, a valid packaged candidate, and a socket that records connections.
//! A failed preflight must not even open the guest transport.
#![cfg(unix)]

use berry::dev_loop::{
    golden_bui, APP_RELOAD_BINDING_SCHEMA, APP_RELOAD_FIXTURE_NAME, APP_RELOAD_GUEST_PATH,
    APP_RELOAD_INITRD_NAME, APP_RELOAD_TRANSPORT,
};
use serde_json::json;
use std::fs;
use std::io::{ErrorKind, Read};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::Command;

struct Run(PathBuf);
impl Drop for Run {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn record_checks_never_open_the_reload_transport() {
    // Keep the path inside the AF_UNIX limit even with a long macOS TMPDIR.
    let path = PathBuf::from(format!("/tmp/berry-preflight-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let _cleanup = Run(path.clone());
    let bytes = golden_bui(b"fresh");
    let sha = mkapp::cpio::sha256_hex(&bytes);
    let fixture = path.join(APP_RELOAD_FIXTURE_NAME);
    fs::write(&fixture, &bytes).unwrap();
    let archive = mkcpio::build_archive(&[(b"etc/APPDEMO.BUI".to_vec(), bytes)]);
    fs::write(path.join(APP_RELOAD_INITRD_NAME), archive).unwrap();
    let binding = json!({"reload_debug":true, "reload_binding":{
        "schema":APP_RELOAD_BINDING_SCHEMA, "app":"APPDEMO", "guest_path":APP_RELOAD_GUEST_PATH,
        "fixture_path":APP_RELOAD_FIXTURE_NAME, "initrd_path":APP_RELOAD_INITRD_NAME,
        "transport":APP_RELOAD_TRANSPORT, "adapter":"arm64-bsh-rootfs-cpio",
        "fixture_sha256":sha, "packed_sha256":sha, "packed":true
    }});
    fs::write(path.join("run-desktop.json"), binding.to_string()).unwrap();
    let log = path.join("serial.log");
    fs::write(&log, b"boot\n").unwrap();
    let listener = UnixListener::bind(path.join("serial.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let command = |predicate: &str, timeout: &str| {
        Command::new(env!("CARGO_BIN_EXE_berry"))
            .env("BERRY_HOME", &path)
            .args(["dev", "reload-assert", "APPDEMO", "--run"])
            .arg(&path)
            .arg("--source")
            .arg(&fixture)
            .args([
                "--timeout-ms",
                timeout,
                "--assert",
                "status=applied",
                "--assert",
                predicate,
            ])
            .output()
            .unwrap()
    };
    for predicate in [
        "label=fresh",
        "focused",
        "focus-label:fresh",
        "count=2",
        "ENTRY-COUNT=2",
    ] {
        let out = command(predicate, "50");
        match listener.accept() {
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            _ => panic!("unexpected serial connection for {predicate}"),
        }
        assert_eq!(out.status.code(), Some(7), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("needs P0 records"));
        assert_eq!(fs::read(&log).unwrap(), b"boot\n");
        assert!(!path.join("serial.sha256").exists());
    }
    let zero = command("generation=1", "0");
    assert_eq!(zero.status.code(), Some(2), "{zero:?}");
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    // Positive control: the same binding really reaches the socket. An absent
    // guest ACK is a timeout, not confirmation of the requested generation.
    let out = command("generation=1", "50");
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    let (mut socket, _) = listener.accept().unwrap();
    let mut request = String::new();
    socket.read_to_string(&mut request).unwrap();
    assert_eq!(
        request,
        "berryctl reload --app APPDEMO --from /etc/APPDEMO.BUI --expected-generation 0\n"
    );
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}
