use std::path::Path;

use berry::crash_receipt::{parse_raw, Meta};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/fixtures/crash").join(name))
        .unwrap()
}

#[test]
fn adapters_emit_one_receipt_for_each_single_event_fixture() {
    for name in ["x86-pf", "aarch64-el0", "cbox"] {
        let raw = fixture(name);
        let rs = parse_raw(&raw, Meta::default(), None, Some(COMMIT), None).unwrap();
        assert_eq!(rs.len(), 1, "{name}");
        assert_eq!(rs[0].schema, "berry.crash-receipt.v1");
        assert!(!rs[0].raw_sha256.is_empty());
        assert!(!rs[0].registers.is_empty());
        assert_eq!(rs[0].symbols.status, "NOT_PROVEN");
    }
}

#[test]
fn aarch64_exnsite_mapping_is_collected_but_never_claims_complete_walk() {
    let raw = fixture("aarch64-el0");
    let r = &parse_raw(&raw, Meta::default(), None, Some(COMMIT), None).unwrap()[0];
    assert_eq!(r.mapping.status, "COLLECTED");
    assert!(!r.mapping.complete);
    assert_eq!(r.mapping.source, "aarch64-exnsite");
    assert_eq!(r.status, "COLLECTED");
}

#[test]
fn cbox_is_an_event_stream_and_not_an_aggregate_receipt() {
    let raw = fixture("cbox");
    let r = &parse_raw(&raw, Meta::default(), None, Some(COMMIT), None).unwrap()[0];
    assert_eq!(r.kind, "cbox");
    assert_eq!(r.boot_id, "7");
    assert_eq!(r.mapping.status, "NOT_COLLECTED");
}

#[test]
fn dstp_stays_debug_stop() {
    let raw = fixture("dstp");
    let meta = Meta {
        arch: Some("aarch64".into()),
        boot_id: Some("boot-dstp-1".into()),
        commit: Some(COMMIT.into()),
        task: None,
    };
    let rs = parse_raw(&raw, meta, Some("aarch64"), Some(COMMIT), None).unwrap();
    assert_eq!(rs.len(), 1);
    assert_eq!(rs[0].kind, "debug-stop");
    assert_ne!(rs[0].kind, "crash");
}

#[test]
fn truncation_unknown_ec_and_arch_mismatch_are_red() {
    let raw = fixture("aarch64-el0");
    let truncated = raw
        .split(|b| *b == b'\n')
        .take_while(|line| !line.starts_with(b"  x30="))
        .flat_map(|line| line.iter().copied().chain(std::iter::once(b'\n')))
        .collect::<Vec<_>>();
    assert!(parse_raw(&truncated, Meta::default(), None, Some(COMMIT), None).is_err());
    let unknown = String::from_utf8(raw.clone()).unwrap().replace("EC=0x24", "EC=0x2a");
    assert!(parse_raw(unknown.as_bytes(), Meta::default(), None, Some(COMMIT), None).is_err());
    assert!(parse_raw(&raw, Meta::default(), Some("x86_64"), Some(COMMIT), None).is_err());
}
