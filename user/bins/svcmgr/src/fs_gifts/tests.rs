use super::*;
use Call::*;
use FsGrant::*;

const ROOT: Handle = 1;
const FS: Handle = 2;
const SOURCE: Handle = 3;
const VMO: Handle = 4;
const MAIN: Handle = 5;
const PRIVATE: Handle = 6;

#[test]
fn sandbox_wire_and_manifest_agree_at_every_id_position() {
    let mut bytes = [b'X'; berry_manifest::ID_MAX + 1];
    for n in 0..=bytes.len() {
        let id = &mut bytes[..n];
        let compare = |s: &[u8]| {
            assert_eq!(berry_fsproto::sandbox_app_id_valid(s), berry_manifest::valid_app_id(s), "{s:?}");
        };
        compare(id);
        for i in 0..n {
            for byte in 0..=u8::MAX {
                id[i] = byte;
                compare(id);
            }
            id[i] = b'X';
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Call {
    Create(u64, u32),
    Commit(Handle, u64, u64),
    Dup(Handle, Rights),
    Close(Handle),
    Fork(Handle),
}

#[derive(Default)]
struct Mock {
    calls: Vec<Call>,
    fail: Option<Call>,
    zero: Option<Call>,
    partial: bool,
    txid: Option<u32>,
    fork_handle: Option<Handle>,
}

impl Mock {
    fn record(&mut self, call: Call) -> Status {
        self.calls.push(call);
        if self.fail == Some(call) {
            -12
        } else {
            0
        }
    }
    fn produce(&mut self, call: Call, out: &mut Handle, h: Handle) -> Status {
        let rc = self.record(call);
        if (rc == 0 || self.partial) && self.zero != Some(call) {
            *out = h;
        }
        rc
    }
    fn run(&mut self, grant: FsGrant) -> Gifts {
        assemble(self, grant, ROOT, FS, b"PRIVATE")
    }
}

impl Ops for Mock {
    fn create(&mut self, size: u64, options: u32, out: &mut Handle) -> Status {
        self.produce(Create(size, options), out, SOURCE)
    }
    fn commit(&mut self, h: Handle, offset: u64, size: u64) -> Status {
        self.record(Commit(h, offset, size))
    }
    fn duplicate(&mut self, h: Handle, rights: Rights, out: &mut Handle) -> Status {
        self.produce(Dup(h, rights), out, if h == FS { MAIN } else { VMO })
    }
    fn close(&mut self, h: Handle) -> Status {
        self.record(Close(h))
    }
    fn fork(&mut self, fs: Handle, id: &[u8]) -> Option<(Handle, u32)> {
        assert_eq!(id, b"PRIVATE");
        let call = Fork(fs);
        (self.record(call) == 0).then_some(if self.zero == Some(call) {
            (0, self.txid.unwrap_or(1))
        } else {
            (self.fork_handle.unwrap_or(PRIVATE), self.txid.unwrap_or(1))
        })
    }
}

const NEW: Call = Create(4096, 0);
const ZERO_PAGE: Call = Commit(SOURCE, 0, 4096);
const REDUCE: Call = Dup(SOURCE, RIGHT_READ | RIGHT_TRANSFER);
const ROOT_DUP: Call = Dup(ROOT, RIGHT_READ | RIGHT_TRANSFER | RIGHT_DUPLICATE);
const FS_DUP: Call = Dup(
    FS,
    RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER | RIGHT_DUPLICATE,
);

#[test]
fn headless_sandbox_gets_a_fresh_pair_per_launch() {
    let mut m = Mock::default();
    for _ in 0..2 {
        assert_eq!(m.run(Sandbox), Ok(Some(([VMO, PRIVATE], 1))));
        assert_eq!(m.calls, [NEW, ZERO_PAGE, REDUCE, Close(SOURCE), Fork(FS)]);
        m.calls.clear();
    }
}

#[test]
fn sandbox_stops_and_releases_owned_handles_without_fallback() {
    for (fail, expected) in [
        (NEW, vec![NEW]),
        (ZERO_PAGE, vec![NEW, ZERO_PAGE, Close(SOURCE)]),
        (REDUCE, vec![NEW, ZERO_PAGE, REDUCE, Close(SOURCE)]),
        (
            Close(SOURCE),
            vec![NEW, ZERO_PAGE, REDUCE, Close(SOURCE), Close(VMO)],
        ),
        (
            Fork(FS),
            vec![NEW, ZERO_PAGE, REDUCE, Close(SOURCE), Fork(FS), Close(VMO)],
        ),
    ] {
        let mut m = Mock {
            fail: Some(fail),
            ..Mock::default()
        };
        assert_eq!(m.run(Sandbox), Err(&b"fs sb"[..]));
        assert_eq!(m.calls, expected);
        if matches!(fail, Create(..) | Dup(..) | Fork(..)) {
            let mut m = Mock {
                zero: Some(fail),
                ..Mock::default()
            };
            assert!(m.run(Sandbox).is_err());
            assert_eq!(m.calls, expected);
        }
    }
}

#[test]
fn main_grants_retain_original_masks_and_cleanup() {
    for grant in [Main, TerminalMain] {
        let mut m = Mock::default();
        assert_eq!(m.run(grant), Ok(Some(([VMO, MAIN], 0))));
        assert_eq!(m.calls, [ROOT_DUP, FS_DUP]);
        for (fail, expected) in [
            (ROOT_DUP, vec![ROOT_DUP]),
            (FS_DUP, vec![ROOT_DUP, FS_DUP, Close(VMO)]),
        ] {
            let mut m = Mock {
                fail: Some(fail),
                ..Mock::default()
            };
            assert_eq!(m.run(grant), Err(&b"fs dup"[..]));
            assert_eq!(m.calls, expected);
        }
    }
}

#[test]
fn partial_outputs_are_also_closed() {
    for (grant, fail, expected) in [
        (Sandbox, NEW, vec![NEW, Close(SOURCE)]),
        (
            Sandbox,
            REDUCE,
            vec![NEW, ZERO_PAGE, REDUCE, Close(SOURCE), Close(VMO)],
        ),
        (
            Main,
            FS_DUP,
            vec![ROOT_DUP, FS_DUP, Close(MAIN), Close(VMO)],
        ),
    ] {
        let mut m = Mock {
            fail: Some(fail),
            partial: true,
            ..Mock::default()
        };
        assert!(m.run(grant).is_err());
        assert_eq!(m.calls, expected);
    }
}

#[test]
fn zero_fork_generation_is_rejected_and_closes_vmo() {
    let mut m = Mock {
        txid: Some(0),
        ..Mock::default()
    };
    assert_eq!(m.run(Sandbox), Err(&b"fs sb"[..]));
    assert_eq!(
        m.calls,
        [
            NEW,
            ZERO_PAGE,
            REDUCE,
            Close(SOURCE),
            Fork(FS),
            Close(PRIVATE),
            Close(VMO)
        ]
    );
}

#[test]
fn malformed_fork_results_close_only_a_nonzero_endpoint() {
    for (endpoint, txid, expected_close) in [
        (PRIVATE, 0, true),
        (0, 1, false),
        (0, 0, false),
    ] {
        let mut m = Mock {
            txid: Some(txid),
            fork_handle: Some(endpoint),
            ..Mock::default()
        };
        let result = m.run(Sandbox);
        assert!(result.is_err());
        let close_endpoint = m.calls.iter().any(|call| *call == Close(endpoint));
        assert_eq!(close_endpoint, expected_close, "endpoint={endpoint}, txid={txid}");
    }
}

#[test]
fn absent_and_missing_service_make_no_calls() {
    let mut m = Mock::default();
    assert_eq!(m.run(Absent), Ok(None));
    for grant in [Sandbox, Main, TerminalMain] {
        assert_eq!(
            assemble(&mut m, grant, ROOT, 0, b"PRIVATE"),
            Err(&b"fs none"[..])
        );
    }
    assert!(m.calls.is_empty());
}
