//! svcmgr's minimal APP_RELOAD debug gift/ACK policy.
//!
//! The actual channel endpoint is supplied by the appd/reload caller.  This
//! module owns the fail-closed admission predicate and the wire hand-off so a
//! production boot cannot accidentally expose the debug lane.

use berry_guiproto::app_reload::{self, AppReloadAck, AppReloadStatus};
use berry_svcctl::{AppReloadDebugGift, BuildType};

/// Dedicated svcctl debug-channel label; it is not an app domain op and does
/// not consume a berry-psproto or syscall number.
pub const DEBUG_CHANNEL_LABEL: &[u8] = b"svcctl:app-reload-debug";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DebugGiftPolicy {
    pub build: BuildType,
    pub debuggable: bool,
    pub production_form: bool,
    pub explicit_gift: bool,
}

impl DebugGiftPolicy {
    pub const fn admits(&self) -> bool {
        !self.production_form
            && self.explicit_gift
            && self.debuggable
            && matches!(self.build, BuildType::UserDebug | BuildType::Eng)
    }
}

pub fn debug_gift_allowed(policy: DebugGiftPolicy) -> bool {
    policy.admits()
}

/// Build an ACK for a rejected route without leaking a debug marker into the
/// production console.  The caller sends the returned bytes on the dedicated
/// endpoint only; no fallback to APP_SVC is permitted.
pub fn reject_ack(
    out: &mut [u8],
    request_id: u64,
    generation: u64,
    diagnostic: &[u8],
) -> Option<usize> {
    app_reload::encode_app_reload_ack(
        out,
        &AppReloadAck {
            request_id,
            status: AppReloadStatus::Unauthorized,
            generation,
            committed_frame: 0,
            diagnostic,
        },
    )
}

/// Validate a gift against the policy and app identity before handing it to a
/// `GuestAppReloadSession`.  This is intentionally a pure preflight so the
/// session's old tree/capability set remains untouched on every failure.
pub fn admit_gift(policy: DebugGiftPolicy, gift: AppReloadDebugGift, app_id: &[u8]) -> bool {
    policy.admits() && gift.admits_route() && gift.app_id_bytes() == app_id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_and_user_builds_have_no_debug_route() {
        let base = DebugGiftPolicy {
            build: BuildType::UserDebug,
            debuggable: true,
            production_form: false,
            explicit_gift: true,
        };
        assert!(base.admits());
        assert!(!DebugGiftPolicy {
            production_form: true,
            ..base
        }
        .admits());
        assert!(!DebugGiftPolicy {
            explicit_gift: false,
            ..base
        }
        .admits());
        assert!(!DebugGiftPolicy {
            build: BuildType::User,
            ..base
        }
        .admits());
        assert!(!DebugGiftPolicy {
            debuggable: false,
            ..base
        }
        .admits());
    }

    #[test]
    fn reject_ack_is_versioned_and_bounded() {
        let mut out = [0u8; 128];
        let n = reject_ack(&mut out, 7, 3, b"debug gift required").unwrap();
        let ack = app_reload::parse_app_reload_ack(&out[..n]).unwrap();
        assert_eq!(
            (ack.request_id, ack.status, ack.generation),
            (7, AppReloadStatus::Unauthorized, 3)
        );
    }
}
