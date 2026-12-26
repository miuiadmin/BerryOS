//! Pure desktop control gates and transaction contracts.
//!
//! This module deliberately has no guest handles, filesystem access, or side
//! effects.  `svcmgr` supplies the read-only boot facts (form, sentinel and
//! endpoint ownership) and uses the resulting mode to decide which desktop
//! protocol is exposed.  Keeping the decision here prevents the model-only
//! plug path from accidentally becoming a runtime control path.

/// The only desktop control modes.  `Disabled` is the normal boot mode.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopControlMode {
    Disabled = 0,
    PlugModel = 1,
    RtBoot = 2,
    Steady = 3,
}

/// Boot form as observed from the read-only boot flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopBootForm {
    Headless,
    Graphical,
}

/// Read-only cpio sentinel selection.  Multiple sentinels are rejected rather
/// than choosing an arbitrary endpoint (the desktop-rt path must never be
/// stacked to make steady pass).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopSentinel {
    None,
    Plug,
    Rt,
    Steady,
    Multiple,
}

impl DesktopSentinel {
    pub const fn from_flags(plug: bool, rt: bool, steady: bool) -> Self {
        match (plug as u8) + (rt as u8) + (steady as u8) {
            0 => Self::None,
            1 if plug => Self::Plug,
            1 if rt => Self::Rt,
            1 => Self::Steady,
            _ => Self::Multiple,
        }
    }
}

/// Inputs to the mode selector.  Every field is a read-only fact; in
/// particular `endpoint_owned` is supplied by the caller that owns the
/// dedicated query channel, not by a request frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopControlFacts {
    pub production: bool,
    pub form: DesktopBootForm,
    pub sentinel: DesktopSentinel,
    pub endpoint_owned: bool,
}

/// Select the one permitted control mode.  Production boots, ordinary boots,
/// form/sentinel mismatches, shared/unowned endpoints, and stacked sentinels
/// all remain disabled.
pub const fn select_mode(facts: DesktopControlFacts) -> DesktopControlMode {
    if facts.production || !facts.endpoint_owned {
        return DesktopControlMode::Disabled;
    }
    match (facts.form, facts.sentinel) {
        (DesktopBootForm::Headless, DesktopSentinel::Plug) => DesktopControlMode::PlugModel,
        (DesktopBootForm::Graphical, DesktopSentinel::Rt) => DesktopControlMode::RtBoot,
        (DesktopBootForm::Graphical, DesktopSentinel::Steady) => DesktopControlMode::Steady,
        _ => DesktopControlMode::Disabled,
    }
}

/// A steady endpoint is armed only after the four existing desktop children
/// are alive, a frame source is present, and no GUI client is active.
pub const fn steady_arm_ready(
    running_mask: u8,
    frame_source: bool,
    active_gui_clients: u16,
) -> bool {
    running_mask == 0x0f && frame_source && active_gui_clients == 0
}

/// Steady's transaction is intentionally explicit and ordered.  The caller
/// may render the action reply as accepted, but only the following five
/// requests are the protocol transaction; status frames carry the observed
/// state and are never written back to the model.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteadyAction {
    Status,
    Stop,
    StatusAfterStop,
    Start,
    StatusAfterStart,
}

pub const STEADY_TRANSACTION: [SteadyAction; 5] = [
    SteadyAction::Status,
    SteadyAction::Stop,
    SteadyAction::StatusAfterStop,
    SteadyAction::Start,
    SteadyAction::StatusAfterStart,
];

/// Validate a transaction transcript by action labels.  This is used by host
/// tests and keeps the guest driver from silently dropping the DOWN status.
pub const fn steady_sequence_valid(actions: &[SteadyAction]) -> bool {
    if actions.len() != STEADY_TRANSACTION.len() {
        return false;
    }
    let mut i = 0;
    while i < STEADY_TRANSACTION.len() {
        if actions[i] as u8 != STEADY_TRANSACTION[i] as u8 {
            return false;
        }
        i += 1;
    }
    true
}

/// The action reply is exactly one byte.  `ST_OK` for start means accepted,
/// not that the four processes are already running; the following status is
/// the only completion observation.
pub const fn accepted_action_reply(reply: &[u8], status_ok: u8) -> bool {
    reply.len() == 1 && reply[0] == status_ok
}

/// The DOWN status must retain the installed protocol model and expose no
/// running child bits.  This is deliberately strict and cannot be weakened by
/// a status-copy merge.
pub const fn down_status(installed: bool, running_mask: u8, assets: u8) -> bool {
    installed && running_mask == 0 && assets == 3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_gate_requires_exact_form_sentinel_and_owned_endpoint() {
        assert_eq!(
            select_mode(DesktopControlFacts {
                production: false,
                form: DesktopBootForm::Headless,
                sentinel: DesktopSentinel::Plug,
                endpoint_owned: true,
            }),
            DesktopControlMode::PlugModel
        );
        assert_eq!(
            select_mode(DesktopControlFacts {
                production: false,
                form: DesktopBootForm::Graphical,
                sentinel: DesktopSentinel::Steady,
                endpoint_owned: true,
            }),
            DesktopControlMode::Steady
        );
        for facts in [
            DesktopControlFacts {
                production: true,
                form: DesktopBootForm::Graphical,
                sentinel: DesktopSentinel::Steady,
                endpoint_owned: true,
            },
            DesktopControlFacts {
                production: false,
                form: DesktopBootForm::Headless,
                sentinel: DesktopSentinel::Steady,
                endpoint_owned: true,
            },
            DesktopControlFacts {
                production: false,
                form: DesktopBootForm::Graphical,
                sentinel: DesktopSentinel::Plug,
                endpoint_owned: true,
            },
            DesktopControlFacts {
                production: false,
                form: DesktopBootForm::Graphical,
                sentinel: DesktopSentinel::Multiple,
                endpoint_owned: true,
            },
            DesktopControlFacts {
                production: false,
                form: DesktopBootForm::Graphical,
                sentinel: DesktopSentinel::Steady,
                endpoint_owned: false,
            },
        ] {
            assert_eq!(select_mode(facts), DesktopControlMode::Disabled);
        }
    }

    #[test]
    fn sentinel_flags_reject_stacking() {
        assert_eq!(
            DesktopSentinel::from_flags(false, false, false),
            DesktopSentinel::None
        );
        assert_eq!(
            DesktopSentinel::from_flags(true, false, false),
            DesktopSentinel::Plug
        );
        assert_eq!(
            DesktopSentinel::from_flags(false, true, false),
            DesktopSentinel::Rt
        );
        assert_eq!(
            DesktopSentinel::from_flags(false, false, true),
            DesktopSentinel::Steady
        );
        assert_eq!(
            DesktopSentinel::from_flags(false, true, true),
            DesktopSentinel::Multiple
        );
    }

    #[test]
    fn steady_arm_and_sequence_are_strict() {
        assert!(steady_arm_ready(0x0f, true, 0));
        assert!(!steady_arm_ready(0x07, true, 0));
        assert!(!steady_arm_ready(0x0f, false, 0));
        assert!(!steady_arm_ready(0x0f, true, 1));
        assert!(steady_sequence_valid(&STEADY_TRANSACTION));
        assert!(!steady_sequence_valid(&[
            SteadyAction::Status,
            SteadyAction::Stop,
            SteadyAction::Start,
            SteadyAction::StatusAfterStop,
            SteadyAction::StatusAfterStart,
        ]));
    }

    #[test]
    fn accepted_reply_and_down_frame_are_not_completion_aliases() {
        assert!(accepted_action_reply(&[0], 0));
        assert!(!accepted_action_reply(&[0, 0], 0));
        assert!(!accepted_action_reply(&[1], 0));
        assert!(down_status(true, 0, 3));
        assert!(!down_status(true, 1, 3));
        assert!(!down_status(false, 0, 0));
    }
}
