//! 运行期压力聚合与 op=8/op=10 对账纯函数面。
//!
//! `PressureInputs` 是 berry-power 的 host-side producer contract：每一拍只有
//! thermal、battery、memory、display power mode、wake-flood、GPU fault 与 a11y
//! authority 全部齐备，才会形成 `tierface::RuntimePressure`。缺字段、传感器停报
//! 或 syscall/receipt 失败都走 `hold_outputs`，保留上一拍安全帽，不构造零值。

use berry_pwproto::{
    BatterySnapshot, Snapshot, ThermalSnapshot, THERMAL_LEVEL_MAX, THERMAL_SENSORS_MAX,
};
use berry_sys::{RuntimePressureAbi, Status, TierReceipt};
use berry_tierface::{RuntimePressure, CRITICAL_SHUTDOWN_PCT, POWER_MODE_OFF};

/// 一拍压力来源是否齐备。`None` 表示本拍缺席，不能提交 op=8。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PressureInputs {
    pub thermal_level: Option<u8>,
    pub battery_pct: Option<u8>,
    pub on_ac_power: Option<bool>,
    pub power_reserve: Option<bool>,
    pub mem_pressure: Option<u8>,
    pub power_mode: Option<u8>,
    pub wake_flood_active: Option<bool>,
    pub gpu_fault_fallback: Option<bool>,
    pub reduce_motion: Option<bool>,
    pub reduce_transparency: Option<bool>,
}

impl PressureInputs {
    /// 空输入：所有权威字段缺席，严格保持上一拍输出。
    pub const fn empty() -> Self {
        Self {
            thermal_level: None,
            battery_pct: None,
            on_ac_power: None,
            power_reserve: None,
            mem_pressure: None,
            power_mode: None,
            wake_flood_active: None,
            gpu_fault_fallback: None,
            reduce_motion: None,
            reduce_transparency: None,
        }
    }

    /// 测试与无压力基线夹具：显式填满全部字段，避免把缺席误当 nominal。
    pub const fn nominal() -> Self {
        Self {
            thermal_level: Some(berry_tierface::THERMAL_NOMINAL),
            battery_pct: Some(100),
            on_ac_power: Some(true),
            power_reserve: Some(false),
            mem_pressure: Some(berry_tierface::MEM_PRESSURE_NONE),
            power_mode: Some(berry_tierface::POWER_MODE_NORMAL),
            wake_flood_active: Some(false),
            gpu_fault_fallback: Some(false),
            reduce_motion: Some(false),
            reduce_transparency: Some(false),
        }
    }

    /// 由 pwproto 三设备快照增量聚合；热帧要求至少一个有效传感器。
    pub fn ingest_snapshot(&mut self, snap: &Snapshot) -> Result<(), PressureError> {
        match snap {
            Snapshot::Battery(b) => self.ingest_battery(b),
            Snapshot::Thermal(t) => self.ingest_thermal(t),
            // modem 帧不拥有 op=8 的权威压力字段；保留给遥测，不改变提交资格。
            Snapshot::Modem(_) => Ok(()),
        }
    }

    pub fn ingest_battery(&mut self, battery: &BatterySnapshot) -> Result<(), PressureError> {
        if battery.capacity_pct > 100 || battery.ac_online > 1 {
            return Err(PressureError::BatteryOutOfRange);
        }
        self.battery_pct = Some(battery.capacity_pct);
        self.on_ac_power = Some(battery.ac_online != 0);
        self.power_reserve = Some(battery.capacity_pct <= CRITICAL_SHUTDOWN_PCT);
        Ok(())
    }

    pub fn ingest_thermal(&mut self, thermal: &ThermalSnapshot) -> Result<(), PressureError> {
        if thermal.sensor_count == 0 {
            return Err(PressureError::MissingThermalSensor);
        }
        if thermal.sensor_count as usize > THERMAL_SENSORS_MAX
            || thermal.level_hint > THERMAL_LEVEL_MAX
        {
            return Err(PressureError::ThermalOutOfRange);
        }
        self.thermal_level = Some(thermal.level_hint);
        Ok(())
    }

    pub fn set_mem_pressure(&mut self, pressure: u8) -> Result<(), PressureError> {
        if pressure > berry_tierface::MEM_PRESSURE_HIGH {
            return Err(PressureError::MemPressureOutOfRange);
        }
        self.mem_pressure = Some(pressure);
        Ok(())
    }

    pub fn set_power_mode(&mut self, mode: u8) -> Result<(), PressureError> {
        if mode > POWER_MODE_OFF {
            return Err(PressureError::PowerModeOutOfRange);
        }
        self.power_mode = Some(mode);
        Ok(())
    }

    pub const fn set_wake_flood(&mut self, active: bool) {
        self.wake_flood_active = Some(active);
    }

    pub const fn set_gpu_fault(&mut self, fallback: bool) {
        self.gpu_fault_fallback = Some(fallback);
    }

    pub const fn set_a11y(&mut self, reduce_motion: bool, reduce_transparency: bool) {
        self.reduce_motion = Some(reduce_motion);
        self.reduce_transparency = Some(reduce_transparency);
    }

    /// 所有权威字段齐备（每一拍都要重新构造，不能把缺失传感器当零）。
    pub const fn is_complete(&self) -> bool {
        self.thermal_level.is_some()
            && self.battery_pct.is_some()
            && self.on_ac_power.is_some()
            && self.power_reserve.is_some()
            && self.mem_pressure.is_some()
            && self.power_mode.is_some()
            && self.wake_flood_active.is_some()
            && self.gpu_fault_fallback.is_some()
            && self.reduce_motion.is_some()
            && self.reduce_transparency.is_some()
    }

    pub fn to_runtime_pressure(&self) -> Result<RuntimePressure, PressureError> {
        let (
            Some(thermal_level),
            Some(battery_pct),
            Some(on_ac_power),
            Some(power_reserve),
            Some(mem_pressure),
            Some(power_mode),
            Some(wake_flood_active),
            Some(gpu_fault_fallback),
            Some(reduce_motion),
            Some(reduce_transparency),
        ) = (
            self.thermal_level,
            self.battery_pct,
            self.on_ac_power,
            self.power_reserve,
            self.mem_pressure,
            self.power_mode,
            self.wake_flood_active,
            self.gpu_fault_fallback,
            self.reduce_motion,
            self.reduce_transparency,
        )
        else {
            return Err(PressureError::Incomplete);
        };
        if thermal_level > THERMAL_LEVEL_MAX {
            return Err(PressureError::ThermalOutOfRange);
        }
        if battery_pct > 100 {
            return Err(PressureError::BatteryOutOfRange);
        }
        if mem_pressure > berry_tierface::MEM_PRESSURE_HIGH {
            return Err(PressureError::MemPressureOutOfRange);
        }
        if power_mode > POWER_MODE_OFF {
            return Err(PressureError::PowerModeOutOfRange);
        }
        Ok(RuntimePressure {
            thermal_level,
            battery_pct,
            on_ac_power,
            power_reserve,
            power_mode,
            mem_pressure,
            wake_flood_active,
            gpu_fault_fallback,
            reduce_motion,
            reduce_transparency,
            _pad: [0; 2],
        })
    }
}

/// 输入拒绝/缺席原因。所有变体都保持上一拍，不向内核写零压力。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PressureError {
    Incomplete,
    MissingThermalSensor,
    ThermalOutOfRange,
    BatteryOutOfRange,
    MemPressureOutOfRange,
    PowerModeOutOfRange,
    CommitFailed(Status),
    ReceiptReadFailed(Status),
    ReceiptGenerationMismatch { expected: u32, observed: u32 },
}

/// op=8→op=10 的 host 对账状态机。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PressureCommitter {
    generation: u32,
    last_safe: Option<RuntimePressure>,
    last_receipt: Option<TierReceipt>,
}

/// 一拍提交结果；Held/Rejected 均携带上一拍安全压力（若有）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PressureCommitResult {
    Held {
        pressure: Option<RuntimePressure>,
        reason: PressureError,
    },
    Committed {
        pressure: RuntimePressure,
        gen: u32,
        receipt: TierReceipt,
    },
}

impl PressureCommitter {
    pub const fn new() -> Self {
        Self {
            generation: 0,
            last_safe: None,
            last_receipt: None,
        }
    }

    pub const fn generation(&self) -> u32 {
        self.generation
    }

    pub const fn last_safe(&self) -> Option<RuntimePressure> {
        self.last_safe
    }

    pub const fn last_receipt(&self) -> Option<TierReceipt> {
        self.last_receipt
    }

    /// 失败安全输出：服务亡、停报、快照不完整、syscall 失败都保持上一帽。
    pub const fn hold_outputs(&self) -> Option<RuntimePressure> {
        self.last_safe
    }

    /// 完整快照才调用 op=8；op=8 成功后无条件读 op=10 并核对同代。
    pub fn commit(
        &mut self,
        inputs: &PressureInputs,
        mut pressure_commit: impl FnMut(&RuntimePressureAbi) -> Status,
        mut receipt_read: impl FnMut(&mut TierReceipt) -> Status,
    ) -> PressureCommitResult {
        let pressure = match inputs.to_runtime_pressure() {
            Ok(p) => p,
            Err(reason) => {
                return PressureCommitResult::Held {
                    pressure: self.last_safe,
                    reason,
                }
            }
        };
        let Some(next_gen) = self.generation.checked_add(1) else {
            return PressureCommitResult::Held {
                pressure: self.last_safe,
                reason: PressureError::CommitFailed(berry_sys::BERRY_ERR_OUT_OF_RANGE),
            };
        };
        let abi = RuntimePressureAbi::from_pressure(&pressure);
        let status = pressure_commit(&abi);
        if status != 0 {
            return PressureCommitResult::Held {
                pressure: self.last_safe,
                reason: PressureError::CommitFailed(status),
            };
        }
        let mut receipt = TierReceipt::zeroed();
        let status = receipt_read(&mut receipt);
        if status != 0 {
            return PressureCommitResult::Held {
                pressure: self.last_safe,
                reason: PressureError::ReceiptReadFailed(status),
            };
        }
        if receipt.gen != next_gen {
            return PressureCommitResult::Held {
                pressure: self.last_safe,
                reason: PressureError::ReceiptGenerationMismatch {
                    expected: next_gen,
                    observed: receipt.gen,
                },
            };
        }
        self.generation = next_gen;
        self.last_safe = Some(pressure);
        self.last_receipt = Some(receipt);
        PressureCommitResult::Committed {
            pressure,
            gen: next_gen,
            receipt,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_pwproto::{ThermalSensor, ThermalTrip, THERMAL_KIND_REAL, THERMAL_TRIPS_MAX};

    fn complete_inputs() -> PressureInputs {
        PressureInputs::nominal()
    }

    fn thermal(level: u8, sensors: u8) -> ThermalSnapshot {
        ThermalSnapshot {
            sensor_count: sensors,
            sensors: [ThermalSensor {
                kind: THERMAL_KIND_REAL,
                temp_mc: 40_000,
                trip_count: 1,
                trips: [
                    ThermalTrip {
                        level,
                        threshold_mc: 40_000,
                        clr_mc: 38_000,
                    },
                    ThermalTrip {
                        level: 0,
                        threshold_mc: 0,
                        clr_mc: 0,
                    },
                    ThermalTrip {
                        level: 0,
                        threshold_mc: 0,
                        clr_mc: 0,
                    },
                    ThermalTrip {
                        level: 0,
                        threshold_mc: 0,
                        clr_mc: 0,
                    },
                ],
            }; 2],
            level_hint: level,
        }
    }

    #[test]
    fn incomplete_input_never_commits_or_zeros() {
        let mut c = PressureCommitter::new();
        let result = c.commit(
            &PressureInputs::empty(),
            |_| panic!("must hold"),
            |_| panic!("must hold"),
        );
        assert!(matches!(
            result,
            PressureCommitResult::Held {
                reason: PressureError::Incomplete,
                pressure: None
            }
        ));
        assert_eq!(c.generation(), 0);
    }

    #[test]
    fn missing_sensor_keeps_previous_safe_pressure() {
        let mut c = PressureCommitter::new();
        let inputs = complete_inputs();
        let result = c.commit(
            &inputs,
            |_| 0,
            |r| {
                r.gen = 1;
                0
            },
        );
        assert!(matches!(
            result,
            PressureCommitResult::Committed { gen: 1, .. }
        ));
        let mut missing = inputs;
        missing.thermal_level = None;
        let held = c.commit(
            &missing,
            |_| panic!("missing sensor must not write"),
            |_| panic!("missing sensor must not read"),
        );
        assert!(matches!(
            held,
            PressureCommitResult::Held {
                pressure: Some(_),
                reason: PressureError::Incomplete
            }
        ));
        assert_eq!(c.generation(), 1);
    }

    #[test]
    fn successful_commit_reads_same_generation_receipt() {
        let mut c = PressureCommitter::new();
        let mut writes = 0;
        let mut reads = 0;
        let result = c.commit(
            &complete_inputs(),
            |_| {
                writes += 1;
                0
            },
            |r| {
                reads += 1;
                r.gen = 1;
                0
            },
        );
        assert!(matches!(
            result,
            PressureCommitResult::Committed { gen: 1, .. }
        ));
        assert_eq!((writes, reads), (1, 1));
        assert_eq!(c.last_receipt().unwrap().gen, 1);
    }

    #[test]
    fn receipt_mismatch_holds_previous_generation() {
        let mut c = PressureCommitter::new();
        let result = c.commit(
            &complete_inputs(),
            |_| 0,
            |r| {
                r.gen = 0;
                0
            },
        );
        assert!(matches!(
            result,
            PressureCommitResult::Held {
                reason: PressureError::ReceiptGenerationMismatch {
                    expected: 1,
                    observed: 0
                },
                pressure: None
            }
        ));
        assert_eq!(c.generation(), 0);
    }

    #[test]
    fn thermal_wire_snapshot_requires_sensor_and_six_level_bounds() {
        let mut inputs = PressureInputs::empty();
        assert_eq!(inputs.ingest_thermal(&thermal(5, 1)), Ok(()));
        assert_eq!(inputs.thermal_level, Some(5));
        assert_eq!(
            inputs.ingest_thermal(&thermal(5, 0)),
            Err(PressureError::MissingThermalSensor)
        );
        assert_eq!(
            inputs.ingest_thermal(&thermal(6, 1)),
            Err(PressureError::ThermalOutOfRange)
        );
        let _ = THERMAL_TRIPS_MAX;
    }
}
