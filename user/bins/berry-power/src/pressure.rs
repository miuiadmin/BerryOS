//! 运行期压力聚合与 op=8/op=10 对账纯函数面。
//!
//! `PressureInputs` 是 berry-power 的压力写入合同：每一拍只有
//! thermal、battery、memory、display power mode、wake-flood、GPU fault 与 a11y
//! authority 全部齐备，才会形成 `tierface::RuntimePressure`。缺字段、停报不写。
//! op=8 成功即已换装；读回失败只表示待确认，绝不盲写旧压力或伪造回滚。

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

/// 区分写前失败、写后未确认。均不据此向内核写零压力。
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
    InvalidReceipt,
    ReceiptEchoMismatch,
}

/// Constant space: at most one op=8 awaiting an op=10 observation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PressureCommitter {
    high_water: u32,
    pending: Option<(u32, RuntimePressure)>,
    last_safe: Option<RuntimePressure>,
    last_receipt: Option<TierReceipt>,
}

/// Held 仅指本拍没有写成功。last_safe 是本地确认历史，不是内核当前状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PressureCommitResult {
    Held {
        pressure: Option<RuntimePressure>,
        reason: PressureError,
    },
    Unconfirmed {
        expected: u32,
        reason: PressureError,
    },
    Superseded {
        expected: u32,
        observed: u32,
    },
    /// 此拍只确认了上次写入，没有提交新样本。
    Reconciled {
        gen: u32,
    },
    Unchanged {
        gen: u32,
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
            high_water: 0,
            pending: None,
            last_safe: None,
            last_receipt: None,
        }
    }

    pub const fn generation(&self) -> u32 {
        match self.last_receipt {
            Some(receipt) => receipt.gen,
            None => 0,
        }
    }

    pub const fn last_safe(&self) -> Option<RuntimePressure> {
        self.last_safe
    }

    pub const fn last_receipt(&self) -> Option<TierReceipt> {
        self.last_receipt
    }

    /// 本地上次确认的输出。不作为回写依据。
    pub const fn hold_outputs(&self) -> Option<RuntimePressure> {
        self.last_safe
    }

    fn failure(&self, reason: PressureError) -> PressureCommitResult {
        if let Some((expected, _)) = self.pending {
            PressureCommitResult::Unconfirmed { expected, reason }
        } else {
            PressureCommitResult::Held {
                pressure: self.last_safe,
                reason,
            }
        }
    }

    fn read(
        reader: &mut impl FnMut(&mut TierReceipt) -> Status,
    ) -> Result<TierReceipt, PressureError> {
        let mut r = TierReceipt::zeroed();
        let status = reader(&mut r);
        if status != 0 {
            return Err(PressureError::ReceiptReadFailed(status));
        }
        if r._rsv != 0
            || r.thermal_level > THERMAL_LEVEL_MAX
            || r.battery_pct > 100
            || r.mem_pressure > berry_tierface::MEM_PRESSURE_HIGH
            || r.cpu_tier > 4
            || r.mem_tier > 4
            || r.gpu_tier > 4
            || r.screen_tier > 4
            || r.power_tier > 3
            || r.effects_tier > 4
            || r.freeze_bg_strict > 1
            || r.sched_deep_idle > 1
        {
            return Err(PressureError::InvalidReceipt);
        }
        Ok(r)
    }

    fn confirm(&mut self, receipt: TierReceipt, retry: bool) -> PressureCommitResult {
        let Some((expected, pressure)) = self.pending else {
            return self.failure(PressureError::InvalidReceipt);
        };
        if receipt.gen > expected {
            // Another generation is live. Never replay our sample over it.
            self.high_water = receipt.gen;
            self.pending = None;
            return PressureCommitResult::Superseded {
                expected,
                observed: receipt.gen,
            };
        }
        if receipt.gen != expected {
            return self.failure(PressureError::ReceiptGenerationMismatch {
                expected,
                observed: receipt.gen,
            });
        }
        if (
            receipt.thermal_level,
            receipt.battery_pct,
            receipt.mem_pressure,
        ) != (
            pressure.thermal_level,
            pressure.battery_pct,
            pressure.mem_pressure,
        ) {
            return self.failure(PressureError::ReceiptEchoMismatch);
        }
        self.pending = None;
        self.last_safe = Some(pressure);
        self.last_receipt = Some(receipt);
        if retry {
            PressureCommitResult::Reconciled { gen: expected }
        } else {
            PressureCommitResult::Committed {
                pressure,
                gen: expected,
                receipt,
            }
        }
    }

    /// A complete sample reads the live generation before writing. An
    /// outstanding write spends this turn on one read only, never a loop.
    pub fn commit(
        &mut self,
        inputs: &PressureInputs,
        mut pressure_commit: impl FnMut(&RuntimePressureAbi) -> Status,
        mut receipt_read: impl FnMut(&mut TierReceipt) -> Status,
    ) -> PressureCommitResult {
        let pressure = match inputs.to_runtime_pressure() {
            Ok(p) => p,
            Err(reason) => return self.failure(reason),
        };
        let base = match Self::read(&mut receipt_read) {
            Ok(receipt) => receipt,
            Err(reason) => return self.failure(reason),
        };
        if self.pending.is_some() {
            return self.confirm(base, true);
        }
        if base.gen < self.high_water {
            return self.failure(PressureError::ReceiptGenerationMismatch {
                expected: self.high_water,
                observed: base.gen,
            });
        }
        if let Some(previous) = self.last_receipt {
            if previous.gen == base.gen {
                if previous != base {
                    return self.failure(PressureError::ReceiptEchoMismatch);
                }
                if self.last_safe == Some(pressure) {
                    return PressureCommitResult::Unchanged { gen: base.gen };
                }
            }
        }
        self.high_water = base.gen;
        let Some(next_gen) = base.gen.checked_add(1) else {
            return self.failure(PressureError::CommitFailed(
                berry_sys::BERRY_ERR_OUT_OF_RANGE,
            ));
        };
        let abi = RuntimePressureAbi::from_pressure(&pressure);
        let status = pressure_commit(&abi);
        if status != 0 {
            return self.failure(PressureError::CommitFailed(status));
        }
        self.pending = Some((next_gen, pressure));
        self.high_water = next_gen;
        match Self::read(&mut receipt_read) {
            Ok(receipt) => self.confirm(receipt, false),
            Err(reason) => self.failure(reason),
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
        let mut gen = 0;
        let result = c.commit(
            &inputs,
            |_| 0,
            |r| {
                r.gen = gen;
                gen += 1;
                r.battery_pct = 100;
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
                r.gen = reads;
                r.battery_pct = 100;
                reads += 1;
                0
            },
        );
        assert!(matches!(
            result,
            PressureCommitResult::Committed { gen: 1, .. }
        ));
        assert_eq!((writes, reads), (1, 2));
        assert_eq!(c.last_receipt().unwrap().gen, 1);
    }

    #[test]
    fn stale_receipt_does_not_undo_an_accepted_write() {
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
            PressureCommitResult::Unconfirmed {
                reason: PressureError::ReceiptGenerationMismatch {
                    expected: 1,
                    observed: 0
                },
                expected: 1
            }
        ));
        assert_eq!(c.generation(), 0);
    }

    #[test]
    fn accepted_write_with_lost_ack_recovers_without_duplicate_or_stale_rollback() {
        use core::cell::Cell;
        use PressureCommitResult::*;
        let mut c = PressureCommitter::new();
        let mut data = complete_inputs();
        let mut writes = 0;
        let kernel = Cell::new(TierReceipt {
            gen: 16,
            battery_pct: 100,
            ..TierReceipt::zeroed()
        });
        let mut write = |p: &RuntimePressureAbi| {
            writes += 1;
            let mut applied = kernel.get();
            applied.gen += 1;
            applied.thermal_level = p.thermal_level;
            applied.battery_pct = p.battery_pct;
            applied.mem_pressure = p.mem_pressure;
            kernel.set(applied);
            0
        };
        let read = |r: &mut TierReceipt| {
            *r = kernel.get();
            0
        };
        assert!(matches!(
            c.commit(&data, &mut write, read),
            Committed { gen: 17, .. }
        ));
        let before = c.last_safe();
        data.thermal_level = Some(4);
        assert!(matches!(
            c.commit(&data, &mut write, |r| {
                if kernel.get().gen == 18 {
                    -11
                } else {
                    read(r)
                }
            }),
            Unconfirmed {
                expected: 18,
                reason: PressureError::ReceiptReadFailed(-11)
            }
        ));
        assert_eq!((kernel.get().gen, kernel.get().thermal_level), (18, 4));
        assert_eq!((c.generation(), c.hold_outputs()), (17, before));
        let result = c.commit(&PressureInputs::empty(), &mut write, |_| {
            panic!("incomplete read")
        });
        assert!(matches!(
            result,
            Unconfirmed {
                expected: 18,
                reason: PressureError::Incomplete
            }
        ));
        for wrong in 0..3 {
            let got = c.commit(&data, &mut write, |r| {
                read(r);
                match wrong {
                    0 => r.thermal_level -= 1,
                    1 => r.mem_pressure = 1,
                    _ => r.battery_pct -= 1,
                }
                0
            });
            assert!(matches!(
                got,
                Unconfirmed {
                    expected: 18,
                    reason: PressureError::ReceiptEchoMismatch
                }
            ));
            assert_eq!(c.generation(), 17);
        }
        assert_eq!(c.commit(&data, &mut write, read), Reconciled { gen: 18 });
        assert_eq!(c.commit(&data, &mut write, read), Unchanged { gen: 18 });
        assert_eq!(writes, 2);
        assert_eq!(c.last_receipt(), Some(kernel.get()));
        assert_eq!(c.last_safe().unwrap().thermal_level, 4);
    }

    #[test]
    fn later_writer_never_becomes_our_confirmed_pressure() {
        use PressureCommitResult::*;
        let mut c = PressureCommitter::new();
        let data = complete_inputs();
        let mut generations = [17, 19].into_iter();
        let got = c.commit(
            &data,
            |_| 0,
            |r| {
                r.gen = generations.next().unwrap();
                r.battery_pct = 100;
                0
            },
        );
        assert_eq!(
            got,
            Superseded {
                expected: 18,
                observed: 19
            }
        );
        assert_eq!(c.last_safe(), None);
        let got = c.commit(
            &data,
            |_| panic!("stale baseline"),
            |r| {
                r.gen = 18;
                0
            },
        );
        assert!(matches!(
            got,
            Held {
                reason: PressureError::ReceiptGenerationMismatch { .. },
                ..
            }
        ));
        let mut generations = [19, 20].into_iter();
        assert!(matches!(
            c.commit(
                &data,
                |_| 0,
                |r| {
                    r.gen = generations.next().unwrap();
                    r.battery_pct = 100;
                    0
                }
            ),
            Committed { gen: 20, .. }
        ));
    }

    #[test]
    fn failed_or_malformed_preflight_never_writes() {
        let mut c = PressureCommitter::new();
        for defect in 0..8 {
            let got = c.commit(
                &complete_inputs(),
                |_| panic!("wrote without baseline"),
                |r| {
                    match defect {
                        0 => return -9,
                        1 => r.gen = u32::MAX,
                        2 => r.freeze_bg_strict = 2,
                        3 => r.cpu_tier = 5,
                        4 => r.thermal_level = 6,
                        5 => r.battery_pct = 101,
                        6 => r.mem_pressure = 4,
                        _ => r._rsv = 1,
                    }
                    0
                },
            );
            assert!(matches!(
                got,
                PressureCommitResult::Held { pressure: None, .. }
            ));
            assert_eq!(c.generation(), 0);
        }
    }

    #[test]
    fn rejected_op8_never_leaves_an_outstanding_write() {
        let mut c = PressureCommitter::new();
        let mut reads = 0;
        let got = c.commit(
            &complete_inputs(),
            |_| -13,
            |r| {
                reads += 1;
                r.gen = 7;
                0
            },
        );
        assert!(matches!(
            got,
            PressureCommitResult::Held {
                reason: PressureError::CommitFailed(-13),
                ..
            }
        ));
        assert_eq!((reads, c.generation(), c.pending), (1, 0, None));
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
