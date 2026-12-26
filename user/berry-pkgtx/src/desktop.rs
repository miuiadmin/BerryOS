//! Desktop environment package verification and bounded online transactions.
//!
//! This is the ledger-only half of the desktop online install slice.  It has
//! no filesystem, handle, or process access: `svcmgr` supplies the package
//! proof and resource snapshots, then executes the ordered decisions here.
//! The package proof deliberately has the same two-admission bits as the app
//! verifier (`signed` and `verified`); a layer without both bits never reaches
//! staging.

#![forbid(unsafe_code)]

/// Stable package identity for the desktop environment layer.
pub const DESKTOP_LAYER_PACKAGE_ID: &str = "desktop-env";
/// Number of files/assets in the desktop layer manifest.
pub const DESKTOP_LAYER_ASSET_COUNT: u8 = 6;
/// Exact layer members.  The order is part of the receipt contract.
pub const DESKTOP_LAYER_ASSETS: [&str; 6] = [
    "bin/guifbd",
    "bin/gui-wmd",
    "bin/gui-inputd",
    "bin/berry-launcher",
    "font/BerrySansSC-Regular.otf",
    "symbols/BerrySymbols-Regular.bin",
];

/// Host-side proof handed to the transaction ledger after the app-style
/// verifier has checked the package envelope and signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopLayerPackage<'a> {
    /// Package id from the signed manifest.
    pub package_id: &'a str,
    /// The package carried a signature companion.
    pub signed: bool,
    /// The existing app verification path accepted that signature.
    pub verified: bool,
    /// Number of exact layer members in the manifest.
    pub asset_count: u8,
}

/// Package admission errors.  All are fail-closed and leave the pre-state
/// untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerVerifyError {
    /// The signed manifest identified another package.
    WrongPackage,
    /// No signature companion was present.
    Unsigned,
    /// The app-style verifier rejected the signature or digest.
    Unverified,
    /// The layer manifest was incomplete or had extra members.
    AssetCount,
}

/// Verify the desktop layer proof before any files are staged.
pub fn verify_desktop_layer_package(
    package: &DesktopLayerPackage<'_>,
) -> Result<(), LayerVerifyError> {
    if package.package_id != DESKTOP_LAYER_PACKAGE_ID {
        return Err(LayerVerifyError::WrongPackage);
    }
    if !package.signed {
        return Err(LayerVerifyError::Unsigned);
    }
    if !package.verified {
        return Err(LayerVerifyError::Unverified);
    }
    if package.asset_count != DESKTOP_LAYER_ASSET_COUNT {
        return Err(LayerVerifyError::AssetCount);
    }
    Ok(())
}

/// Resource counters used by the explicit zero-residue receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DesktopResidue {
    /// Layer files left in the rootfs overlay.
    pub layer_files: u32,
    /// Layer mounts still attached.
    pub mounts: u32,
    /// Font-cache entries still registered.
    pub font_cache_entries: u32,
    /// Font-cache bytes still retained.
    pub font_cache_bytes: u64,
    /// Desktop child processes still alive.
    pub gui_processes: u32,
    /// GUI/a11y slots still registered.
    pub slots: u32,
    /// Handles retained by the layer transaction.
    pub handles: u32,
    /// Gift handles retained by the layer transaction.
    pub gifts: u32,
}

impl DesktopResidue {
    /// The all-zero post-uninstall target.
    pub const fn zero() -> Self {
        Self {
            layer_files: 0,
            mounts: 0,
            font_cache_entries: 0,
            font_cache_bytes: 0,
            gui_processes: 0,
            slots: 0,
            handles: 0,
            gifts: 0,
        }
    }

    /// True only when every tracked resource is gone.
    pub const fn is_zero(self) -> bool {
        self.layer_files == 0
            && self.mounts == 0
            && self.font_cache_entries == 0
            && self.font_cache_bytes == 0
            && self.gui_processes == 0
            && self.slots == 0
            && self.handles == 0
            && self.gifts == 0
    }
}

/// Ownership ledger for layer-owned handles.  A reap/DETACH path marks a
/// handle closed exactly once; later cleanup observes `AlreadyClosed` instead
/// of issuing a second kernel close and trapping the supervisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopHandleLedger {
    owned_mask: u8,
    closed_mask: u8,
}

/// Errors from the handle ownership ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandleLedgerError {
    /// The close bit was not part of the transaction's owned set.
    NotOwned,
    /// Reap/DETACH already marked this handle closed.
    AlreadyClosed,
}

impl DesktopHandleLedger {
    /// Begin a ledger with the owned handle bitmask.
    pub const fn begin(owned_mask: u8) -> Self {
        Self { owned_mask, closed_mask: 0 }
    }

    /// Return the bits already marked closed.
    pub const fn closed_mask(self) -> u8 { self.closed_mask }

    /// True when every owned handle has been closed exactly once.
    pub const fn all_closed(self) -> bool { self.closed_mask == self.owned_mask }

    /// Mark one owned handle closed, rejecting unknown or repeated bits.
    pub fn mark_closed(&mut self, bit: u8) -> Result<(), HandleLedgerError> {
        if bit == 0 || self.owned_mask & bit == 0 {
            return Err(HandleLedgerError::NotOwned);
        }
        if self.closed_mask & bit != 0 {
            return Err(HandleLedgerError::AlreadyClosed);
        }
        self.closed_mask |= bit;
        Ok(())
    }
}

/// A receipt emitted after uninstall resource accounting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopResidueReceipt {
    /// Pre-install/headless baseline.
    pub baseline: DesktopResidue,
    /// Snapshot after all removal steps.
    pub after: DesktopResidue,
    /// Whether the receipt passed the zero-residue predicate.
    pub residue_zero: bool,
}

/// The first resource that kept a receipt from being zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResidueError {
    /// A tracked field still has a non-zero value.
    NonZero,
    /// The post-transaction state differs from its pre-transaction baseline.
    BaselineMismatch,
}

/// Build an explicit receipt.  A successful receipt requires both exact
/// baseline restoration and all tracked post-state fields to be zero.
pub fn verify_zero_residue(
    baseline: DesktopResidue,
    after: DesktopResidue,
) -> Result<DesktopResidueReceipt, ResidueError> {
    if after != baseline {
        return Err(ResidueError::BaselineMismatch);
    }
    if !after.is_zero() {
        return Err(ResidueError::NonZero);
    }
    Ok(DesktopResidueReceipt { baseline, after, residue_zero: true })
}

/// Install transaction phases.  Staging and starting are separate so the
/// caller can reuse the 4.3 `StartTxn` path while retaining atomic rollback.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallPhase {
    /// Transaction has been opened but not verified.
    Begun,
    /// Signature and layer manifest were accepted.
    Verified,
    /// Layer files/mount metadata were staged.
    Staged,
    /// The 4.3 runtime start path completed.
    Started,
    /// Install was committed.
    Committed,
    /// Install was rolled back to its pre-state.
    RolledBack,
}

/// Errors from the desktop transaction ledgers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopTxnError {
    /// A method was called in the wrong phase.
    OutOfOrder,
    /// A package proof failed verification.
    Verify(LayerVerifyError),
    /// A rollback/receipt did not restore the baseline.
    Residue(ResidueError),
    /// A client reference remained after the bounded drain window.
    InUse,
    /// The bounded drain budget was exhausted.
    DrainBound,
}

/// Install ledger.  `before` is restored when `fail` is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstallTxn {
    phase: InstallPhase,
    before: DesktopResidue,
    current: DesktopResidue,
}

impl InstallTxn {
    /// Begin from a captured pre-transaction snapshot.
    pub const fn begin(before: DesktopResidue) -> Self {
        Self { phase: InstallPhase::Begun, before, current: before }
    }

    /// Current phase.
    pub const fn phase(&self) -> InstallPhase { self.phase }

    /// Verify a signed desktop layer using the shared app-style proof bits.
    pub fn verify(&mut self, package: &DesktopLayerPackage<'_>) -> Result<(), DesktopTxnError> {
        if self.phase != InstallPhase::Begun {
            return Err(DesktopTxnError::OutOfOrder);
        }
        verify_desktop_layer_package(package).map_err(DesktopTxnError::Verify)?;
        self.phase = InstallPhase::Verified;
        Ok(())
    }

    /// Stage files/mount metadata.  The caller supplies the staged snapshot.
    pub fn stage(&mut self, staged: DesktopResidue) -> Result<(), DesktopTxnError> {
        if self.phase != InstallPhase::Verified {
            return Err(DesktopTxnError::OutOfOrder);
        }
        self.current = staged;
        self.phase = InstallPhase::Staged;
        Ok(())
    }

    /// Mark the 4.3 staged start path successful.
    pub fn start(&mut self, started: DesktopResidue) -> Result<(), DesktopTxnError> {
        if self.phase != InstallPhase::Staged {
            return Err(DesktopTxnError::OutOfOrder);
        }
        self.current = started;
        self.phase = InstallPhase::Started;
        Ok(())
    }

    /// Commit only after the runtime snapshot is present.
    pub fn commit(&mut self) -> Result<DesktopResidue, DesktopTxnError> {
        if self.phase != InstallPhase::Started {
            return Err(DesktopTxnError::OutOfOrder);
        }
        self.phase = InstallPhase::Committed;
        Ok(self.current)
    }

    /// Roll back to the captured pre-transaction state.
    pub fn fail(&mut self) -> DesktopResidue {
        self.current = self.before;
        self.phase = InstallPhase::RolledBack;
        self.current
    }

    /// Captured pre-transaction state.
    pub const fn before(&self) -> DesktopResidue { self.before }
}

/// Bounded uninstall ledger.  Existing references are drained one at a time;
/// a live client makes the transaction return `InUse` before any teardown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UninstallTxn {
    baseline: DesktopResidue,
    refs_remaining: u16,
    drained: u16,
    budget: u16,
    stopped: bool,
    removed: bool,
}

impl UninstallTxn {
    /// Maximum number of reference-drain observations in one transaction.
    pub const DEFAULT_DRAIN_BUDGET: u16 = 8;

    /// Begin with a baseline and current reference count.
    pub const fn begin(baseline: DesktopResidue, refs: u16) -> Self {
        Self {
            baseline,
            refs_remaining: refs,
            drained: 0,
            budget: Self::DEFAULT_DRAIN_BUDGET,
            stopped: false,
            removed: false,
        }
    }

    /// Override the bounded drain budget (zero is rejected by `drain`).
    pub const fn with_budget(mut self, budget: u16) -> Self {
        self.budget = budget;
        self
    }

    /// Drain one old reference.  New references are never admitted by this
    /// ledger; callers must stop admission before entering this phase.
    pub fn drain_one(&mut self) -> Result<u16, DesktopTxnError> {
        if self.stopped || self.removed {
            return Err(DesktopTxnError::OutOfOrder);
        }
        if self.refs_remaining == 0 {
            return Ok(0);
        }
        if self.drained >= self.budget {
            return Err(DesktopTxnError::DrainBound);
        }
        self.refs_remaining -= 1;
        self.drained += 1;
        Ok(self.refs_remaining)
    }

    /// Reject while a client remains attached.
    pub const fn ensure_drained(&self) -> Result<(), DesktopTxnError> {
        if self.refs_remaining == 0 { Ok(()) } else { Err(DesktopTxnError::InUse) }
    }

    /// Record reverse-order process stop after drain has completed.
    pub fn stop_reverse(&mut self) -> Result<(), DesktopTxnError> {
        self.ensure_drained()?;
        if self.removed { return Err(DesktopTxnError::OutOfOrder); }
        self.stopped = true;
        Ok(())
    }

    /// Record layer files/mounts/font-cache removal.
    pub fn remove_layer(&mut self, after: DesktopResidue) -> Result<DesktopResidueReceipt, DesktopTxnError> {
        if !self.stopped || self.removed {
            return Err(DesktopTxnError::OutOfOrder);
        }
        let receipt = verify_zero_residue(self.baseline, after).map_err(DesktopTxnError::Residue)?;
        self.removed = true;
        Ok(receipt)
    }

    /// Remaining references, for status/receipt diagnostics.
    pub const fn refs_remaining(&self) -> u16 { self.refs_remaining }
    /// Number of references drained in this transaction.
    pub const fn drained(&self) -> u16 { self.drained }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZERO: DesktopResidue = DesktopResidue::zero();
    const STAGED: DesktopResidue = DesktopResidue {
        layer_files: 6, mounts: 1, font_cache_entries: 1, font_cache_bytes: 4096,
        gui_processes: 0, slots: 0, handles: 2, gifts: 2,
    };

    #[test]
    fn signed_verified_layer_is_the_only_install_input() {
        let good = DesktopLayerPackage { package_id: DESKTOP_LAYER_PACKAGE_ID, signed: true, verified: true, asset_count: 6 };
        assert_eq!(verify_desktop_layer_package(&good), Ok(()));
        for bad in [
            DesktopLayerPackage { signed: false, ..good },
            DesktopLayerPackage { verified: false, ..good },
            DesktopLayerPackage { asset_count: 5, ..good },
            DesktopLayerPackage { package_id: "desktop-env-unsigned", ..good },
        ] {
            assert!(verify_desktop_layer_package(&bad).is_err());
        }
    }

    #[test]
    fn install_rolls_back_to_pre_transaction_state_on_failure() {
        let good = DesktopLayerPackage { package_id: DESKTOP_LAYER_PACKAGE_ID, signed: true, verified: true, asset_count: 6 };
        let mut tx = InstallTxn::begin(ZERO);
        tx.verify(&good).unwrap();
        tx.stage(STAGED).unwrap();
        assert_eq!(tx.fail(), ZERO);
        assert_eq!(tx.phase(), InstallPhase::RolledBack);
    }

    #[test]
    fn uninstall_refuses_live_clients_and_emits_zero_receipt_after_drain() {
        let mut tx = UninstallTxn::begin(ZERO, 2);
        assert_eq!(tx.stop_reverse(), Err(DesktopTxnError::InUse));
        assert_eq!(tx.drain_one(), Ok(1));
        assert_eq!(tx.drain_one(), Ok(0));
        tx.stop_reverse().unwrap();
        let receipt = tx.remove_layer(ZERO).unwrap();
        assert!(receipt.residue_zero);
        assert_eq!(tx.drained(), 2);
    }

    #[test]
    fn residue_receipt_rejects_any_nonzero_field() {
        let mut leak = ZERO;
        leak.font_cache_entries = 1;
        assert_eq!(verify_zero_residue(ZERO, leak), Err(ResidueError::BaselineMismatch));
    }

    #[test]
    fn handle_ledger_rejects_reap_then_release_double_close() {
        let mut ledger = DesktopHandleLedger::begin(0b1111);
        ledger.mark_closed(0b1000).unwrap(); // launcher reap/DETACH owns closure
        assert_eq!(ledger.mark_closed(0b1000), Err(HandleLedgerError::AlreadyClosed));
        ledger.mark_closed(0b0100).unwrap();
        ledger.mark_closed(0b0010).unwrap();
        ledger.mark_closed(0b0001).unwrap();
        assert_eq!(ledger.closed_mask(), 0b1111);
        assert!(ledger.all_closed());
    }
}
