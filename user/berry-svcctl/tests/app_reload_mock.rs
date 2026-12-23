//! Host-only APP_RELOAD control fixture.
//! This is a request/ACK model over BuiReloadSession; it does not start guest processes.
use berry_svcctl::{
    BuildType, BuiApplyReceipt, BuiReloadContext, BuiReloadError, BuiReloadSession,
    ReloadDenyReason,
};

const OLD: &[u8] = b"BUI1\x01\0\x02\0\x04\x04\0Idle\x04\x03\0Mid";
const NEXT: &[u8] = b"BUI1\x01\0\x02\0\x04\x05\0Ready\x04\x03\0Max";

enum AppReloadRequest<'a> {
    Apply {
        expected_generation: u64,
        candidate: &'a [u8],
        context: BuiReloadContext,
    },
}

#[derive(Debug, PartialEq, Eq)]
enum AppReloadAck {
    Applied { generation: u64, changed: bool },
    Rejected(BuiReloadError),
}

fn control_apply(
    session: &mut BuiReloadSession<'_>,
    request: AppReloadRequest<'_>,
) -> AppReloadAck {
    let AppReloadRequest::Apply {
        expected_generation,
        candidate,
        context,
    } = request;
    match session.apply(context, expected_generation, candidate, |blob| {
        blob.starts_with(b"BUI1")
    }) {
        Ok(BuiApplyReceipt { generation, changed, .. }) => {
            AppReloadAck::Applied { generation, changed }
        }
        Err(error) => AppReloadAck::Rejected(error),
    }
}

fn context() -> BuiReloadContext {
    BuiReloadContext {
        build: BuildType::UserDebug,
        debuggable: true,
        trusted: true,
        permission_granted: true,
    }
}

#[test]
fn app_reload_ack_commit_duplicate_and_reject_preserve_snapshot() {
    let (mut active, mut staging) = ([0u8; 128], [0u8; 128]);
    let mut session = BuiReloadSession::new_empty(&mut active, &mut staging);

    assert_eq!(
        control_apply(
            &mut session,
            AppReloadRequest::Apply {
                expected_generation: 0,
                candidate: OLD,
                context: context(),
            },
        ),
        AppReloadAck::Applied {
            generation: 1,
            changed: true,
        }
    );
    assert_eq!(session.snapshot().bytes, OLD);

    let duplicate = control_apply(
        &mut session,
        AppReloadRequest::Apply {
            expected_generation: 1,
            candidate: OLD,
            context: context(),
        },
    );
    assert_eq!(duplicate, AppReloadAck::Applied { generation: 1, changed: false });
    assert_eq!(session.snapshot().bytes, OLD);

    let before = (session.snapshot().generation, session.snapshot().bytes.to_vec());
    for (request, expected) in [
        (
            AppReloadRequest::Apply {
                expected_generation: 0,
                candidate: NEXT,
                context: context(),
            },
            BuiReloadError::StaleGeneration { expected: 0, current: 1 },
        ),
        (
            AppReloadRequest::Apply {
                expected_generation: 1,
                candidate: b"BUI1\x01\0\x01\0\x04\x04",
                context: context(),
            },
            BuiReloadError::RouteDenied(ReloadDenyReason::InvalidBuiTlv),
        ),
        (
            AppReloadRequest::Apply {
                expected_generation: 1,
                candidate: NEXT,
                context: BuiReloadContext {
                    permission_granted: false,
                    ..context()
                },
            },
            BuiReloadError::PermissionDenied,
        ),
        (
            AppReloadRequest::Apply {
                expected_generation: 1,
                candidate: NEXT,
                context: BuiReloadContext {
                    build: BuildType::User,
                    ..context()
                },
            },
            BuiReloadError::RouteDenied(ReloadDenyReason::UserBuildForbidden),
        ),
    ] {
        assert_eq!(control_apply(&mut session, request), AppReloadAck::Rejected(expected));
        assert_eq!(session.snapshot().generation, before.0);
        assert_eq!(session.snapshot().bytes, before.1.as_slice());
    }

    assert_eq!(
        control_apply(
            &mut session,
            AppReloadRequest::Apply {
                expected_generation: 1,
                candidate: NEXT,
                context: context(),
            },
        ),
        AppReloadAck::Applied {
            generation: 2,
            changed: true,
        }
    );
    assert_eq!(session.snapshot().bytes, NEXT);
}

#[test]
fn app_reload_app_validation_rejects_without_ack_commit() {
    let (mut active, mut staging) = ([0u8; 128], [0u8; 128]);
    let mut session = BuiReloadSession::new_empty(&mut active, &mut staging);
    assert!(matches!(
        session.apply(context(), 0, OLD, |_| true),
        Ok(BuiApplyReceipt { generation: 1, changed: true, .. })
    ));
    let before = session.snapshot().bytes.to_vec();
    let rejected = session.apply(context(), 1, NEXT, |_| false);
    assert_eq!(rejected, Err(BuiReloadError::AppRejected));
    assert_eq!(session.snapshot().generation, 1);
    assert_eq!(session.snapshot().bytes, before.as_slice());
}
