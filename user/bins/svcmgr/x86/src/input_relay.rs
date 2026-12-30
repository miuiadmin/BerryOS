//! Host-testable ownership state for the x86 inputd relay.
//!
//! Links are single-slot request/reply pairs.  This state machine is the
//! small piece that keeps the launcher pair and init fallback pair distinct:
//! exactly one owner may have an inputd request in flight, and an inputd reply
//! can only be delivered to that owner.  The orphaned-launcher state consumes a
//! late inputd reply without handing it to a later fallback request.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Owner {
    Launcher,
    Fallback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReplyAction {
    Deliver(Owner),
    DropOrphanedLauncher,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RelayError {
    Closed,
    Pending,
    LauncherGone,
    NoPending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    Owner(Owner),
    OrphanedLauncher,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InputRelay {
    pending: Option<Pending>,
    launcher_live: bool,
    closed: bool,
}

impl InputRelay {
    pub(crate) const fn new() -> Self {
        Self { pending: None, launcher_live: true, closed: false }
    }

    #[cfg(test)]
    pub(crate) const fn pending_owner(self) -> Option<Owner> {
        match self.pending {
            Some(Pending::Owner(owner)) => Some(owner),
            Some(Pending::OrphanedLauncher) | None => None,
        }
    }

    pub(crate) const fn waiting(self) -> bool {
        self.pending.is_some()
    }

    #[cfg(test)]
    pub(crate) const fn is_empty(self) -> bool {
        self.pending.is_none() && self.closed
    }

    pub(crate) fn begin(&mut self, owner: Owner) -> Result<(), RelayError> {
        if self.closed {
            return Err(RelayError::Closed);
        }
        if self.pending.is_some() {
            return Err(RelayError::Pending);
        }
        if owner == Owner::Launcher && !self.launcher_live {
            return Err(RelayError::LauncherGone);
        }
        self.pending = Some(Pending::Owner(owner));
        Ok(())
    }

    pub(crate) fn reply(&mut self) -> Result<ReplyAction, RelayError> {
        if self.closed {
            return Err(RelayError::Closed);
        }
        match self.pending.take() {
            Some(Pending::Owner(owner)) => Ok(ReplyAction::Deliver(owner)),
            Some(Pending::OrphanedLauncher) => Ok(ReplyAction::DropOrphanedLauncher),
            None => Err(RelayError::NoPending),
        }
    }

    /// Mark launcher teardown without retargeting its in-flight reply to init.
    /// The next inputd reply is consumed as stale and fallback may then issue a
    /// fresh request on the original input endpoint.
    pub(crate) fn launcher_exit(&mut self) {
        self.launcher_live = false;
        if self.pending == Some(Pending::Owner(Owner::Launcher)) {
            self.pending = Some(Pending::OrphanedLauncher);
        }
    }

    pub(crate) fn teardown(&mut self) {
        self.launcher_live = false;
        self.pending = None;
        self.closed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::{InputRelay, Owner, RelayError, ReplyAction};

    #[test]
    fn launcher_reply_returns_to_launcher_only() {
        let mut relay = InputRelay::new();
        relay.begin(Owner::Launcher).unwrap();
        assert!(relay.waiting());
        assert_eq!(relay.pending_owner(), Some(Owner::Launcher));
        assert_eq!(relay.reply(), Ok(ReplyAction::Deliver(Owner::Launcher)));
        assert_eq!(relay.pending_owner(), None);
    }

    #[test]
    fn fallback_reply_returns_to_fallback_only() {
        let mut relay = InputRelay::new();
        relay.launcher_exit();
        relay.begin(Owner::Fallback).unwrap();
        assert_eq!(relay.reply(), Ok(ReplyAction::Deliver(Owner::Fallback)));
    }

    #[test]
    fn launcher_exit_consumes_late_reply_without_cross_routing() {
        let mut relay = InputRelay::new();
        relay.begin(Owner::Launcher).unwrap();
        relay.launcher_exit();
        assert_eq!(relay.pending_owner(), None);
        assert_eq!(relay.reply(), Ok(ReplyAction::DropOrphanedLauncher));
        relay.begin(Owner::Fallback).unwrap();
        assert_eq!(relay.reply(), Ok(ReplyAction::Deliver(Owner::Fallback)));
    }

    #[test]
    fn pending_owner_is_exclusive() {
        let mut relay = InputRelay::new();
        relay.begin(Owner::Launcher).unwrap();
        assert_eq!(relay.begin(Owner::Fallback), Err(RelayError::Pending));
        assert_eq!(relay.reply(), Ok(ReplyAction::Deliver(Owner::Launcher)));
    }

    #[test]
    fn teardown_closes_pair_and_leaves_no_pending_owner() {
        let mut relay = InputRelay::new();
        relay.begin(Owner::Launcher).unwrap();
        relay.teardown();
        assert!(relay.is_empty());
        assert_eq!(relay.begin(Owner::Fallback), Err(RelayError::Closed));
        assert_eq!(relay.reply(), Err(RelayError::Closed));
    }
}
