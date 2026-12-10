//! 兼容层三档（T1 原生 `.bap` / T2 Linux CLI / T3 MicroVM）统一沙箱能力裁决矩阵。

use crate::DeviceForm;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompatTier {
    /// T1：原生 `.bap` 能力驱动沙箱。
    T1NativeBap,
    /// T2：Linux musl/POSIX CLI 兼容层（无系统特权、隔离 `$appdata` 与内核硬件）。
    T2LinuxCli,
    /// T3：受限 MicroVM（强制依赖 EL2 虚拟化，无 EL2 板如 SDM660 诚实拒收）。
    T3MicroVm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompatHostCaps {
    pub form: DeviceForm,
    pub has_el2: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompatOp {
    StdioStream,
    AnonMemory,
    ProcOrSysfsProbe,
    RawDeviceNode,
    NativeAppDataAccess,
    KeyStoreRawAccess,
    GuiPrivilegedLayer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompatVerdict {
    Allow,
    Virtualize,
    DenyEperm,
    KillViolation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TierAdmitErr {
    El2RequiredForMicroVm,
    WatchMicroVmForbidden,
}

/// 检查目标板型与形态是否允许装载指定兼容档位。
pub fn admit_compat_tier(host: CompatHostCaps, tier: CompatTier) -> Result<(), TierAdmitErr> {
    if tier == CompatTier::T3MicroVm {
        if host.form == DeviceForm::Watch {
            return Err(TierAdmitErr::WatchMicroVmForbidden);
        }
        if !host.has_el2 {
            return Err(TierAdmitErr::El2RequiredForMicroVm);
        }
    }
    Ok(())
}

/// 统一沙箱动作判决：T2/T3 结构性无法接触原生 `$appdata`、密钥与特权合成层。
pub fn evaluate_compat_op(tier: CompatTier, op: CompatOp) -> CompatVerdict {
    match (tier, op) {
        (_, CompatOp::StdioStream | CompatOp::AnonMemory) => CompatVerdict::Allow,
        (CompatTier::T1NativeBap, CompatOp::ProcOrSysfsProbe) => CompatVerdict::DenyEperm,
        (CompatTier::T2LinuxCli | CompatTier::T3MicroVm, CompatOp::ProcOrSysfsProbe) => {
            CompatVerdict::Virtualize
        }
        (_, CompatOp::RawDeviceNode) => CompatVerdict::DenyEperm,
        (CompatTier::T1NativeBap, CompatOp::NativeAppDataAccess) => CompatVerdict::Allow,
        (CompatTier::T2LinuxCli | CompatTier::T3MicroVm, CompatOp::NativeAppDataAccess) => {
            CompatVerdict::DenyEperm
        }
        (_, CompatOp::KeyStoreRawAccess | CompatOp::GuiPrivilegedLayer) => {
            CompatVerdict::KillViolation
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microvm_requires_el2_and_is_denied_on_sdm660_and_watch() {
        let sdm660 = CompatHostCaps {
            form: DeviceForm::Phone,
            has_el2: false,
        };
        assert_eq!(
            admit_compat_tier(sdm660, CompatTier::T3MicroVm),
            Err(TierAdmitErr::El2RequiredForMicroVm)
        );
        assert!(admit_compat_tier(sdm660, CompatTier::T2LinuxCli).is_ok());

        let watch = CompatHostCaps {
            form: DeviceForm::Watch,
            has_el2: true,
        };
        assert_eq!(
            admit_compat_tier(watch, CompatTier::T3MicroVm),
            Err(TierAdmitErr::WatchMicroVmForbidden)
        );
    }

    #[test]
    fn compat_isolates_native_appdata_and_keystore() {
        assert_eq!(
            evaluate_compat_op(CompatTier::T2LinuxCli, CompatOp::NativeAppDataAccess),
            CompatVerdict::DenyEperm
        );
        assert_eq!(
            evaluate_compat_op(CompatTier::T2LinuxCli, CompatOp::ProcOrSysfsProbe),
            CompatVerdict::Virtualize
        );
        assert_eq!(
            evaluate_compat_op(CompatTier::T1NativeBap, CompatOp::KeyStoreRawAccess),
            CompatVerdict::KillViolation
        );
    }
}
