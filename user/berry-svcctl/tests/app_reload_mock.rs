//! Host-only APP_RELOAD control fixture and ACK lifecycle.
//! This is a request/ACK model over BuiReloadSession; it does not start guest processes.
use berry_svcctl::{
    AppReloadAck, AppReloadDispatch, AppReloadHost, BuildType, BuiApplyReceipt,
    AppReloadDebugGift, GuestAppReloadSession, BuiReloadContext, BuiReloadError,
    BuiReloadSession, ReloadDenyReason,
};
use berry_guiproto::app_reload::{
    encode_app_reload_request, parse_app_reload_ack, AppReloadRequest, AppReloadStatus,
};

const OLD: &[u8] = b"BUI1\x01\0\x02\0\x04\x04\0Idle\x04\x03\0Mid";
const NEXT: &[u8] = b"BUI1\x01\0\x02\0\x04\x05\0Ready\x04\x03\0Max";

fn context() -> BuiReloadContext {
    BuiReloadContext {
        build: BuildType::UserDebug,
        debuggable: true,
        trusted: true,
        permission_granted: true,
    }
}

fn apply(
    host: &mut AppReloadHost,
    session: &mut BuiReloadSession<'_>,
    id: u64,
    generation: u64,
    candidate: &[u8],
    context: BuiReloadContext,
) -> AppReloadDispatch {
    host.dispatch(session, id, generation, candidate, context, |blob| {
        blob.starts_with(b"BUI1")
    })
}

#[test]
fn app_reload_ack_commit_duplicate_and_reject_preserve_snapshot() {
    let (mut active, mut staging) = ([0u8; 128], [0u8; 128]);
    let mut session = BuiReloadSession::new_empty(&mut active, &mut staging);
    let mut host = AppReloadHost::new();

    assert_eq!(apply(&mut host, &mut session, 1, 0, OLD, context()), AppReloadDispatch::Accepted);
    assert_eq!(host.peek_ack().map(|(_, ack)| ack), Some(&AppReloadAck::Applied { generation: 1, changed: true }));
    assert_eq!(session.snapshot().bytes, OLD);

    assert_eq!(apply(&mut host, &mut session, 1, 0, NEXT, context()),
               AppReloadDispatch::Duplicate(AppReloadAck::Applied { generation: 1, changed: true }));
    assert_eq!(apply(&mut host, &mut session, 2, 1, NEXT, context()), AppReloadDispatch::Busy);
    let consumed = host.take_ack().unwrap();
    assert_eq!(consumed.0, 1);
    assert!(host.take_ack().is_none());

    // After one-shot ACK consumption, replaying the same id is stale and does not apply.
    assert_eq!(apply(&mut host, &mut session, 1, 1, NEXT, context()), AppReloadDispatch::StaleRequestId);
    assert_eq!(session.snapshot().generation, 1);

    for (id, generation, candidate, ctx, expected) in [
        (2, 0, NEXT, context(), BuiReloadError::StaleGeneration { expected: 0, current: 1 }),
        (3, 1, b"BUI1\x01\0\x01\0\x04\x04".as_slice(), context(), BuiReloadError::RouteDenied(ReloadDenyReason::InvalidBuiTlv)),
        (4, 1, NEXT, BuiReloadContext { permission_granted: false, ..context() }, BuiReloadError::PermissionDenied),
        (5, 1, NEXT, BuiReloadContext { build: BuildType::User, ..context() }, BuiReloadError::RouteDenied(ReloadDenyReason::UserBuildForbidden)),
    ] {
        assert_eq!(apply(&mut host, &mut session, id, generation, candidate, ctx), AppReloadDispatch::Accepted);
        assert_eq!(host.take_ack(), Some((id, AppReloadAck::Rejected(expected))));
        assert_eq!(session.snapshot().generation, 1);
        assert_eq!(session.snapshot().bytes, OLD);
    }

    assert_eq!(apply(&mut host, &mut session, 6, 1, NEXT, context()), AppReloadDispatch::Accepted);
    assert_eq!(host.take_ack(), Some((6, AppReloadAck::Applied { generation: 2, changed: true })));
    assert_eq!(session.snapshot().bytes, NEXT);
}

#[test]
fn app_reload_app_validation_rejects_without_ack_commit() {
    let (mut active, mut staging) = ([0u8; 128], [0u8; 128]);
    let mut session = BuiReloadSession::new_empty(&mut active, &mut staging);
    let mut host = AppReloadHost::new();
    assert!(matches!(
        session.apply(context(), 0, OLD, |_| true),
        Ok(BuiApplyReceipt { generation: 1, changed: true, .. })
    ));
    let before = session.snapshot().bytes.to_vec();
    assert_eq!(
        host.dispatch(&mut session, 1, 1, NEXT, context(), |_| false),
        AppReloadDispatch::Accepted
    );
    assert_eq!(host.take_ack(), Some((1, AppReloadAck::Rejected(BuiReloadError::AppRejected))));
    assert_eq!(session.snapshot().generation, 1);
    assert_eq!(session.snapshot().bytes, before.as_slice());
}

#[test]
fn guest_wire_debug_gift_and_atomic_tree_matrix() {
    let (mut active, mut staging) = ([0u8; 256], [0u8; 256]);
    let mut guest = GuestAppReloadSession::new(&mut active, &mut staging, b"APPDEMO", 7).unwrap();
    let gift = AppReloadDebugGift::new(BuildType::UserDebug, true, b"APPDEMO", 7).unwrap();
    let mut req = [0u8; 256];
    let mut ack = [0u8; 128];
    let n = encode_app_reload_request(&mut req, &AppReloadRequest {
        request_id: 1, expected_generation: 0, app_id: b"APPDEMO", payload: NEXT,
    }).unwrap();
    let an = guest.handle_wire(gift, &req[..n], 1, &mut ack, |_| true, |_| true).unwrap();
    let parsed = parse_app_reload_ack(&ack[..an]).unwrap();
    assert_eq!((parsed.status, parsed.generation, parsed.committed_frame),
               (AppReloadStatus::Applied, 1, 1));
    assert_eq!(guest.snapshot().bytes, NEXT);

    let user_gift = AppReloadDebugGift::new(BuildType::User, true, b"APPDEMO", 7).unwrap();
    let n = encode_app_reload_request(&mut req, &AppReloadRequest {
        request_id: 2, expected_generation: 1, app_id: b"APPDEMO", payload: OLD,
    }).unwrap();
    let an = guest.handle_wire(user_gift, &req[..n], 2, &mut ack, |_| true, |_| true).unwrap();
    let parsed = parse_app_reload_ack(&ack[..an]).unwrap();
    assert_eq!(parsed.status, AppReloadStatus::Unauthorized);
    assert_eq!(guest.snapshot().generation, 1);
    assert_eq!(guest.snapshot().bytes, NEXT);
}
