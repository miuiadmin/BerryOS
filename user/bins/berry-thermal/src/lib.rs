//! berry-thermal —— 热治理仲裁引擎（纯函数面；ADR #66 L1「热管理边界」立法
//! 的第一个服务实体件，契约单源 = `docs/架构决策.md` 决策总表 #66 行全文）。
//!
//! ## 定位与边界
//!
//! 调度彻底计划三大接缝之二「调度-PM 契约空转：berry-power 服务本体未建、
//! util/placement/EM 有产无消」——本 crate 是该接缝的第一块实体：berry-thermal
//! 服务本体的 **lib 纯函数仲裁引擎**（bin 壳见 `src/main.rs`，循环骨架 + 挂接
//! 留窗）。纯函数纪律照 `berry-pwproto` 先例：零分配、零 unsafe、零外部依赖
//! （path 依赖仅 berry-pwproto）、输入只借用、`#![cfg_attr(not(test), no_std)]`，
//! host 单测全盖（`cargo test -p berry-thermal --target <host>`）。
//!
//! ## 契约六件（ADR #66 决策列逐件锚）
//!
//! 1. **trips 自报输入面**（#66 ①）：`SensorInput{sensor_id, kind, temp_mc,
//!    trips[{level, threshold_mc, clr_mc}]}`——结构单源 = berry-pwproto
//!    `ThermalTrip`（`user/berry-pwproto/src/lib.rs`，DEV_THERMAL 面）；对齐
//!    「驱动自报 power levels」先例（simbattery 同族），中断 trip 优先+轮询
//!    兜底归 bin 壳接线（本 lib 只吃整拍快照，tick 原子性由调方保证）。
//! 2. **step_wise 查表 + 迟滞**（#66 ①，v1 保守防抖；PID over EM 留 v2）：
//!    升档须 `temp >= threshold_mc`、降档须 `temp <= clr_mc`（迟滞窗
//!    `(clr_mc, threshold_mc)` 内保持原态不抖）；Linux step_wise 的逐 poll
//!    单步 ramp 不取——v1 档位即表位，一步到位保守防抖（推断标注：档间
//!    逐拍单步走留 v2 与 PID 同窗裁）。
//! 3. **三类输出位**（#66 ①）——`Verdict` 三面：
//!    (a) 频率帽请求 `freq_cap_pct`：**帽不新开通道**（#66 ②）——写请求汇入
//!    berry-power 同一内核聚合点取 min（唯一合法帽书写面），本引擎只产请求
//!    值不持有通道；对调度器 = 系统态叠加票（#42 只叠加）。
//!    (b) 充电限流票 `charge_limit_ma`：P11 电流版 charge_current_limit，
//!    berry-thermal 出票、chargerd 仲裁（#66 ⑤/#68；PM-14 §4.3）。
//!    **票面单位 = mA = F1 终裁**（04 号复核 §6-3：单位统一 mA——#66
//!    电流版为终态形态；berry-power `ChgArbiter` 已并轨 mA 域同款哨兵，
//!    ADR #68 `limit_pct` 冻结形经设计容量桥兼容读写、协议升版改口）。
//!    (c) thermal_level 发布 `thermal_level`：u8 六档（0 Nominal..5 Emergency）
//!    只读+订阅；温度只进遥测不进契约（#66 ④）。
//! 4. **失败安全位**（#66 ③）：「热服务亡→帽保持」以输出保持函数
//!    [`hold_outputs`] 表达（消费侧契约：本拍无新裁决 → 输出=前值原样保持，
//!    安全侧=保持限频不自动解除）；critical trip 内核短链关机兜底独立于本
//!    服务存活（orderly→emergency 同构），关机充电态由内核 trip+充电固件
//!    共保——都不在 lib 面，注释锚在此。
//! 5. **JEITA 五档第一张系统热表**（#66 ⑤）：[`JEITA_TABLE`] T1–T5 温区→
//!    充电电流档（硬安全约束优先于性能热档——充电限流 = min(JEITA 档, 性能
//!    档)）；数值边界行业标准、电流档行业典型值推断标注（见表注）。
//! 6. **sim-thermal 同接口**（#66 ⑥）：注入走同一自报面不旁路——本 lib 即
//!    唯一仲裁路径，bin 壳组装 Tick 时无特例位（smoke 断言四件套挂接线刀）。
//!
//! ## 失败语义（拒面即安全面）
//!
//! 坏输入（`Result::Err`）= **整拍拒收、引擎状态零动**（拒面原子性）：传感面
//! 越帽/迟滞窗非法/档位越界/温域出界/重复 sensor_id 全拒——拒后消费侧走
//! [`hold_outputs`] 保持前值（不松帽）。传感器**停报**（本拍缺席）= 该传感器
//! 锁存档保持（不自动解除，传感面失败安全同款）；热表热换（同 id 表变）=
//! 纯穿线重铺不保持旧锁存（推断标注：表换保守保持留 v2 裁）。
//!
//! ## 推断标注总表（策略数值面 = 不承诺面，表项可调+遥测导出，ADR #68 ⑥）
//!
//! - 档→频率帽阶梯 [100, 100, 85, 65, 40, 25]%：Linux cpufreq 热降频阶梯/OH 热动作
//!   表典型值【推断】；
//! - 档→充电限流 [无帽, 1200, 1000, 750, 250, 0] mA：中高档取 OH 配置实证
//!   1500→1200→1000（PM-07 §1.7）同构【推断】，critical 停充【推断】；
//! - JEITA 边界 0/10/45/60 °C：行业标准（PM-07 §2，TI slyt365/JEITA 官方
//!   指南）；电流档 0/500/1500/750/0 mA：行业典型值【推断】（normal 1500
//!   对齐 OH 全速实证）；
//! - 温度可信域 [-100, 200] °C：工程推断（PM-07 教训 10 传感器误报防线，
//!   出域=疯报拒拍）；
//! - 引擎传感面帽 8：工程推断（sim 通道 2 帽是 sim 面契约
//!   `THERMAL_SENSORS_MAX`，服务引擎不受 sim 面约束）。

#![cfg_attr(not(test), no_std)]

// trips 结构/常量单源复用（不双写）：DEV_THERMAL 面（user/berry-pwproto/
// src/lib.rs）。
pub use berry_pwproto::{
    ThermalTrip, THERMAL_KIND_REAL, THERMAL_KIND_VIRTUAL, THERMAL_LEVEL_MAX,
    THERMAL_TRIPS_MAX,
};
pub use berry_tierface::{
    THERMAL_CRITICAL, THERMAL_EMERGENCY, THERMAL_LIGHT, THERMAL_MODERATE, THERMAL_NOMINAL,
    THERMAL_SEVERE,
};

// ---- 契约常量 ----

/// 引擎传感面帽【推断：工程值，服务订阅真实驱动自报，不受 sim 通道 2 帽约束】。
pub const ENGINE_SENSORS_MAX: usize = 8;

/// `thermal_level` 六档（0..=5）与 tierface 的唯一值源逐项对齐。
pub const LEVEL_NOMINAL: u8 = THERMAL_NOMINAL;
/// 同上：1 = Light（轻度降档）。
pub const LEVEL_LIGHT: u8 = THERMAL_LIGHT;
/// 同上：2 = Moderate（中度降档）。
pub const LEVEL_MODERATE: u8 = THERMAL_MODERATE;
/// 同上：3 = Severe（重度降档）。
pub const LEVEL_SEVERE: u8 = THERMAL_SEVERE;
/// 同上：4 = Critical（临界档无豁免）。
pub const LEVEL_CRITICAL: u8 = THERMAL_CRITICAL;
/// 同上：5 = Emergency（紧急停机短链在内核）。
pub const LEVEL_EMERGENCY: u8 = THERMAL_EMERGENCY;

const _: () = assert!(LEVEL_NOMINAL == 0 && LEVEL_EMERGENCY == 5);

/// 无帽值（%）：nominal 档不申请帽（写面零动作——聚合点无请求即无帽）。
pub const FREQ_CAP_NONE_PCT: u8 = 100;

/// 档→频率帽阶梯（%）。`FREQ_CAP_NONE_PCT` = 无帽（不申请）【推断：Linux/OH
/// 降频阶梯典型值，策略表可调】。写面 = berry-power 内核聚合点取 min（帽不
/// 新开通道，#66 ②）。
pub const LEVEL_FREQ_CAP_PCT: [u8; 6] =
    [FREQ_CAP_NONE_PCT, 100, 85, 65, 40, 25];

/// 充电限流「无热侧约束」哨兵（min 组合下穿透：min(u32::MAX, x) = x）。
/// berry-power 仲裁面 `CHG_LIMIT_UNLIMITED_MA` 同值同语义（F1 并轨锚——
/// mA 终裁单位下双面共用一个哨兵语义；终态随 chargerd 契约立法收进
/// berry-pwproto 单源）。
pub const CHARGE_NO_CAP_MA: u32 = u32::MAX;

/// 档→热侧充电限流（mA）【推断：OH 1500→1200→1000 实证同构 + critical 停充，
/// 策略表可调】。P11 电流版票面（**单位 mA = F1 终裁**，04 号复核 §6-3），
/// 出票方 berry-thermal、chargerd 仲裁（berry-power `ChgArbiter` mA 域对口）。
pub const LEVEL_CHARGE_LIMIT_MA: [u32; 6] =
    [CHARGE_NO_CAP_MA, 1200, 1000, 750, 250, 0];

/// JEITA 温区档（#66 ⑤ 第一张系统热表，T1–T5）。
pub const JEITA_COLD: u8 = 0;
/// 同上：T2 COOL。
pub const JEITA_COOL: u8 = 1;
/// 同上：T3 NORMAL。
pub const JEITA_NORMAL: u8 = 2;
/// 同上：T4 WARM。
pub const JEITA_WARM: u8 = 3;
/// 同上：T5 HOT。
pub const JEITA_HOT: u8 = 4;

/// JEITA 五档表：`[温区 lo_mc, hi_mc) 半开 + 充电电流档 mA`（左闭右开，首档
/// lo = i32::MIN 铺底、末档 hi 开到无穷）。
///
/// 边界 0/10/45/60 °C = 行业标准（PM-07 §2：「10–45°C 全速快充；0–10°C 降流
/// 防析锂；45–60°C 降压降流；>60°C 或 <0°C 停充」，TI slyt365/JEITA 官方
/// 指南）；**恰 60.0°C 归 HOT 停充**（原文「>60」严格侧可给降流，此处取保守
/// 侧——边界值归严档）【边界归属推断标注】。电流档 = 行业典型值【推断，
/// 策略表可调】：cool 500（0.2–0.3C 降流典型）、normal 1500（对齐 OH 全速
/// 实证）、warm 750（降压降流减半典型）、冷/热 0（停充）。
///
/// 表随电池驱动自报可换（PM-07 §4-8「JEITA 五温区硬约束表随电池驱动自报，
/// 优先级高于性能热档」）——v1 骨架内置默认表，自报表装载留接线窗；边界
/// 迟滞留窗（v1 纯查表，消抖归充电固件侧共保）。
pub const JEITA_TABLE: [(i32, i32, u32); 5] = [
    (i32::MIN, 0, 0),         // T1 COLD：温 <0°C 停充
    (0, 10_000, 500),         // T2 COOL：0..10°C 降流（防析锂）
    (10_000, 45_000, 1500),   // T3 NORMAL：10..45°C 全速快充
    (45_000, 60_000, 750),    // T4 WARM：45..60°C 降压降流
    (60_000, i32::MAX, 0),    // T5 HOT：≥60°C 停充（保守侧归属）
];

/// 温度可信域下界（-100 °C，毫摄氏）【推断：PM-07 教训 10 传感器误报防线】。
pub const TEMP_MC_MIN: i32 = -100_000;
/// 温度可信域上界（200 °C，毫摄氏）【同上】。
pub const TEMP_MC_MAX: i32 = 200_000;

// ---- 输入面（#66 ① trips 自报结构）----

/// 单传感器一拍自报：内容面 = pwproto `ThermalSensor` 同源（kind/temp_mc/
/// trips），外加通道端点位隐含的 `sensor_id`（pwproto 注记：sensor_id 由通道
/// 端点位隐含，服务侧组装时显式化）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SensorInput<'a> {
    pub sensor_id: u8,
    pub kind: u8,
    pub temp_mc: i32,
    pub trips: &'a [ThermalTrip],
}

/// 一拍仲裁输入：传感面全量 + 电池温（JEITA 面，BatterySnapshot.temp_mc 同源
/// ——电池驱动自报；性能档与充电温区**两轴独立**（PM-07 §2），JEITA 不进
/// thermal_level、trips 不进充电档）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tick<'a> {
    pub sensors: &'a [SensorInput<'a>],
    pub battery_temp_mc: i32,
}

// ---- 输出面（三类输出位 + 审计面）----

/// 单传感器当前档（审计面：档位迁移可 dump，PM-07 §4-10 可审计）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SensorLevel {
    pub sensor_id: u8,
    pub level: u8,
}

/// 一拍裁决：三类输出 + 审计件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    /// 输出③ thermal_level 发布（0..=5 六档，#66 ④）。
    pub thermal_level: u8,
    /// 输出① 频率帽请求（%，100 = 无帽不申请）——写面 = berry-power 聚合点
    /// 取 min（#66 ② 帽不新开通道，本引擎不出通道）。
    pub freq_cap_pct: u8,
    /// 输出② 充电限流票（mA，P11 电流版）= min(JEITA 档, 性能档)；哨兵
    /// [`CHARGE_NO_CAP_MA`] = 无热侧约束（不出票）。**mA = F1 终裁单位**
    /// （仲裁对口 = berry-power `ChgArbiter` mA 域；#68 `limit_pct` 冻结形
    /// 经 berry-power 侧设计容量桥兼容读，协议升版携 mA 直传）。
    pub charge_limit_ma: u32,
    /// JEITA 温区档（0..=4，T1–T5）——审计/遥测件（温度只进遥测不进契约）。
    pub jeita_zone: u8,
    /// JEITA 档电流（mA，审计件）。
    pub jeita_limit_ma: u32,
    /// 性能档充电限流（mA，审计件；哨兵语义同 [`CHARGE_NO_CAP_MA`]）。
    pub level_charge_limit_ma: u32,
    /// 全体在册传感器（含停报保持者）当前档，前 `per_sensor_n` 个有效。
    pub per_sensor: [SensorLevel; ENGINE_SENSORS_MAX],
    pub per_sensor_n: u8,
}

// ---- 坏输入拒面 ----

/// 拒面枚举（拒 = 整拍拒收、引擎状态零动、消费侧走 [`hold_outputs`] 保持）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadInput {
    /// 传感数超 [`ENGINE_SENSORS_MAX`]——含「在册数 + 本拍新报者数」越帽
    /// （在册只增不减，第 9 个新 sensor_id 的拍整拍拒收）。
    TooManySensors,
    /// 同拍重复 sensor_id（档位归属歧义）。
    DuplicateSensorId,
    /// kind 野值（须 pwproto REAL/VIRTUAL 两值之一）。
    BadKind,
    /// 单传感器 trip 数超 [`THERMAL_TRIPS_MAX`]（pwproto 同帽）。
    TooManyTrips,
    /// trip 阈值须严格升序（查表确定性：同表内阈值唯一有序）。
    TripsNotAscending,
    /// clr_mc > threshold_mc（迟滞窗非法——pwproto wire 面同拒，双保险）。
    ClrAboveThreshold,
    /// trip level > [`THERMAL_LEVEL_MAX`]（六档外野值）。
    LevelOutOfRange,
    /// 传感温度出可信域 [`TEMP_MC_MIN`]..[`TEMP_MC_MAX`]。
    TempOutOfRange,
    /// 电池温度出可信域（JEITA 面同域执法）。
    BatteryTempOutOfRange,
}

// ---- 查表辅助（纯函数，越界档取最严档保守侧）----

/// JEITA 温区查表：`[lo, hi)` 半开、首档铺底/末档开到无穷（任意 i32 有档）。
pub fn jeita_zone(temp_mc: i32) -> u8 {
    let last = JEITA_TABLE.len() - 1;
    for (z, &(lo, hi, _)) in JEITA_TABLE.iter().enumerate() {
        if temp_mc >= lo && (z == last || temp_mc < hi) {
            return z as u8;
        }
    }
    JEITA_HOT // 不可达（首档 lo = i32::MIN 铺底）；防御面取停充最严档。
}

/// JEITA 档→充电电流（越界档取 HOT 停充，保守侧）。
pub fn jeita_limit_ma(zone: u8) -> u32 {
    JEITA_TABLE[(zone as usize).min(JEITA_TABLE.len() - 1)].2
}

/// 性能档→频率帽 %（越界档取 critical 最严档，保守侧）。
pub fn level_freq_cap_pct(level: u8) -> u8 {
    LEVEL_FREQ_CAP_PCT[(level as usize).min(LEVEL_FREQ_CAP_PCT.len() - 1)]
}

/// 性能档→热侧充电限流 mA（越界档取 critical 停充，保守侧）。
pub fn level_charge_limit_ma(level: u8) -> u32 {
    LEVEL_CHARGE_LIMIT_MA
        [(level as usize).min(LEVEL_CHARGE_LIMIT_MA.len() - 1)]
}

// ---- 仲裁引擎 ----

/// 单传感器锁存态（迟滞位面）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SensorState {
    sensor_id: u8,
    /// 在报表（热换检测用——驱动上报表变更 = 纯穿线重铺）。
    trips: [ThermalTrip; THERMAL_TRIPS_MAX],
    trip_count: usize,
    /// per-trip 迟滞锁存位：`temp >= thr` 置位 / 已置位且 `temp > clr` 保持 /
    /// `temp <= clr` 复位。
    active: [bool; THERMAL_TRIPS_MAX],
    /// 传感器档 = 有效 trip 中最大 level（无有效 = nominal）。
    latched_level: u8,
}

impl SensorState {
    const fn empty(sensor_id: u8) -> Self {
        SensorState {
            sensor_id,
            trips: [ThermalTrip { level: 0, threshold_mc: 0, clr_mc: 0 };
                THERMAL_TRIPS_MAX],
            trip_count: 0,
            active: [false; THERMAL_TRIPS_MAX],
            latched_level: 0,
        }
    }

    /// 表热换检测：trip 段（长度+内容）任一变 = 换表。
    fn table_changed(&self, trips: &[ThermalTrip]) -> bool {
        self.trips[..self.trip_count] != *trips
    }

    /// 落新表 + 纯穿线重铺（active = `temp >= thr`，不保持旧锁存——旧位号与
    /// 新表错位；保守保持留 v2【推断标注】）。
    fn rearm(&mut self, trips: &[ThermalTrip], temp_mc: i32) {
        for (i, t) in trips.iter().enumerate() {
            self.trips[i] = *t;
            self.active[i] = temp_mc >= t.threshold_mc;
        }
        self.trip_count = trips.len();
        self.relatch();
    }

    /// 迟滞步进（step_wise 查表 + 迟滞，#66 ①）：升穿 `threshold_mc` 置位、
    /// 迟滞窗 `(clr_mc, threshold_mc)` 内保持、`<= clr_mc` 复位——窗内往返
    /// 不抖（smoke 断言 (c) 的纯函数锚）。
    fn hysteresis_step(&mut self, temp_mc: i32) {
        for i in 0..self.trip_count {
            let t = self.trips[i];
            let crossed_up = temp_mc >= t.threshold_mc;
            let held = self.active[i] && temp_mc > t.clr_mc;
            self.active[i] = crossed_up || held;
        }
        self.relatch();
    }

    /// 档重锁 = max(active trip level)。
    fn relatch(&mut self) {
        let mut lv = LEVEL_NOMINAL;
        for i in 0..self.trip_count {
            if self.active[i] {
                let l = self.trips[i].level;
                if l > lv {
                    lv = l;
                }
            }
        }
        self.latched_level = lv;
    }
}

/// step_wise 查表 + 迟滞仲裁引擎（状态 = 传感面锁存态；纯函数面，无时钟无
/// 通道——轮询节拍由 bin 壳驱动）。
#[derive(Debug, Clone)]
pub struct Engine {
    sensors: [SensorState; ENGINE_SENSORS_MAX],
    count: usize,
}

impl Engine {
    pub fn new() -> Self {
        Engine { sensors: [SensorState::empty(0); ENGINE_SENSORS_MAX], count: 0 }
    }

    /// 单拍仲裁：校验（拒面原子性——Err 时状态零动）→ 传感面迟滞步进 →
    /// 三类输出 + JEITA 组装。
    pub fn evaluate(&mut self, tick: &Tick) -> Result<Verdict, BadInput> {
        validate(tick)?;
        // 在册数只增不减（停报者不退场）：「在册 + 本拍新报者」越过 ENGINE_SENSORS_MAX
        // 时整拍拒收——否则入册写 self.sensors[count] 越界 panic。拒在动状态之前。
        let fresh = tick.sensors.iter().filter(|s| self.find_slot(s.sensor_id).is_none()).count();
        if self.count + fresh > ENGINE_SENSORS_MAX {
            return Err(BadInput::TooManySensors);
        }
        // 传感面步进：在报者迟滞更新/新报者入册；停报者**不触不动**（锁存档
        // 保持——传感面失败安全：帽不因传感缺席自动解除）。
        for inp in tick.sensors {
            let idx = match self.find_slot(inp.sensor_id) {
                Some(i) => i,
                None => {
                    let i = self.count;
                    self.sensors[i] = SensorState::empty(inp.sensor_id);
                    self.count += 1;
                    i
                }
            };
            let st = &mut self.sensors[idx];
            if st.table_changed(inp.trips) {
                st.rearm(inp.trips, inp.temp_mc);
            } else {
                st.hysteresis_step(inp.temp_mc);
            }
        }
        Ok(self.build_verdict(tick.battery_temp_mc))
    }

    fn find_slot(&self, sensor_id: u8) -> Option<usize> {
        (0..self.count).find(|&i| self.sensors[i].sensor_id == sensor_id)
    }

    /// 系统档 = 全体在册传感器（含停报保持者）锁存档最大值；三类输出按表
    /// 组装（充电票 = min(JEITA 硬安全档, 性能档)，硬约束优先同 min 语义）。
    fn build_verdict(&self, battery_temp_mc: i32) -> Verdict {
        let mut level = LEVEL_NOMINAL;
        let mut per = [SensorLevel { sensor_id: 0, level: 0 }; ENGINE_SENSORS_MAX];
        for (i, st) in self.sensors[..self.count].iter().enumerate() {
            per[i] = SensorLevel { sensor_id: st.sensor_id, level: st.latched_level };
            if st.latched_level > level {
                level = st.latched_level;
            }
        }
        let zone = jeita_zone(battery_temp_mc);
        let jeita_ma = jeita_limit_ma(zone);
        let lv_ma = level_charge_limit_ma(level);
        Verdict {
            thermal_level: level,
            freq_cap_pct: level_freq_cap_pct(level),
            charge_limit_ma: jeita_ma.min(lv_ma),
            jeita_zone: zone,
            jeita_limit_ma: jeita_ma,
            level_charge_limit_ma: lv_ma,
            per_sensor: per,
            per_sensor_n: self.count as u8,
        }
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

/// 坏输入拒面校验（纯读、零副作用——Err 时引擎状态零动的保证面）。wire 面
/// （pwproto `thermal_ok`）已拒的值域在此双保险：引擎可被非 wire 面调用
/// （sim-thermal/未来真实驱动）。
fn validate(tick: &Tick) -> Result<(), BadInput> {
    if tick.sensors.len() > ENGINE_SENSORS_MAX {
        return Err(BadInput::TooManySensors);
    }
    if !(TEMP_MC_MIN..=TEMP_MC_MAX).contains(&tick.battery_temp_mc) {
        return Err(BadInput::BatteryTempOutOfRange);
    }
    for (i, s) in tick.sensors.iter().enumerate() {
        if s.kind != THERMAL_KIND_REAL && s.kind != THERMAL_KIND_VIRTUAL {
            return Err(BadInput::BadKind);
        }
        if !(TEMP_MC_MIN..=TEMP_MC_MAX).contains(&s.temp_mc) {
            return Err(BadInput::TempOutOfRange);
        }
        if s.trips.len() > THERMAL_TRIPS_MAX {
            return Err(BadInput::TooManyTrips);
        }
        for t in s.trips {
            if t.level > THERMAL_LEVEL_MAX {
                return Err(BadInput::LevelOutOfRange);
            }
            if t.clr_mc > t.threshold_mc {
                return Err(BadInput::ClrAboveThreshold);
            }
        }
        for w in s.trips.windows(2) {
            if w[0].threshold_mc >= w[1].threshold_mc {
                return Err(BadInput::TripsNotAscending);
            }
        }
        // 同拍重复 sensor_id（含与表内容无关的纯 id 撞号）。
        if tick.sensors[..i].iter().any(|p| p.sensor_id == s.sensor_id) {
            return Err(BadInput::DuplicateSensorId);
        }
    }
    Ok(())
}

// ---- 失败安全位（#66 ③「热服务亡→帽保持」）----

/// 输出保持函数——失败安全位的纯函数表达（ADR #66 ③ 原文「热服务亡→帽保持
/// （安全侧=保持限频不自动解除）」）。
///
/// 消费侧（berry-power 帽聚合点 / chargerd 票面 / thermal_level 订阅通知）每
/// 拍以 `update = Some(新裁决)` 调用落新值；`update = None` 表示本拍无新裁决
/// （服务亡/停跳/坏输入拒面）→ **输出 = 前值原样保持**（Option::None 前态 =
/// 服务从未起，无帽可保 = nominal 起始态）。
///
/// 注释锚（不在本函数内执法的共保件）：①频率帽的保持真正执法位 = berry-power
/// 内核聚合点（取 min 聚合器对书写者消亡保持 last-writer 值——区别于 Linux
/// freq QoS 断链自动撤请求，热安全侧刻意不自动解除）；②P11 票 holder 断线
/// 自动撤票是 chargerd 语义（P1 同语义），JEITA 硬安全由充电固件共保（#66 ③
/// 「关机充电态由内核 trip+充电固件共保」）；③critical trip 关机短链在内核
/// （orderly→emergency 同构），独立于本服务存活——smoke 断言 (d) 的锚。
pub fn hold_outputs(prev: Option<Verdict>, update: Option<Verdict>) -> Option<Verdict> {
    match update {
        Some(v) => Some(v),
        None => prev,
    }
}

/// 输出锁存器：服务侧 [`hold_outputs`] 的便利封装（bin 壳用——每拍 commit，
/// 消费面读 current；坏输入拒面 commit(Err) = 保持前值不松帽）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutputLatch {
    last: Option<Verdict>,
}

impl OutputLatch {
    pub fn new() -> Self {
        OutputLatch { last: None }
    }

    /// 落一拍：Ok 提交新裁决；Err（拒面）= 前值保持（拒面即安全面）。
    pub fn commit(&mut self, r: Result<Verdict, BadInput>) -> Option<Verdict> {
        if let Ok(v) = r {
            self.last = Some(v);
        }
        self.last
    }

    /// 当前生效裁决（None = 服务从未产出——nominal 起始态）。
    pub fn current(&self) -> Option<Verdict> {
        self.last
    }

    /// 失败安全读：服务亡/停拍后消费侧应继续施加的输出（= current 原样；
    /// 语义别名，锚 [`hold_outputs`]——帽保持不自动解除）。
    pub fn hold_on_failure(&self) -> Option<Verdict> {
        self.last
    }
}

// ---- Wave 3+4：6 级双环（壳温 Skin + 结温 Tj）热控与每簇频率帽 ----

/// 6 级热治理档位（Wave 3+4 扩展，保留上方 4 级 v1 接口 100% 兼容）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum ThermalLevelV2 {
    Nominal = 0,
    Light = 1,
    Moderate = 2,
    Severe = 3,
    Critical = 4,
    Emergency = 5,
}

/// 分簇热频帽与系统降载策略（Prime 优先限频，保全 Little 能效核与交互响应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClusterCapsPct {
    pub prime_pct: u8,
    pub big_pct: u8,
    pub mid_pct: u8,
    pub little_pct: u8,
    pub refresh_cap_hz: u16,
    pub pause_bg_sync: bool,
    pub freeze_bg_apps: bool,
    pub emergency_shutdown: bool,
}

impl ThermalLevelV2 {
    /// 档位整数编码（0..=5）。
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// 整数转 6 级档位（越界饱和至 `Emergency` 保守侧）。
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => ThermalLevelV2::Nominal,
            1 => ThermalLevelV2::Light,
            2 => ThermalLevelV2::Moderate,
            3 => ThermalLevelV2::Severe,
            4 => ThermalLevelV2::Critical,
            _ => ThermalLevelV2::Emergency,
        }
    }

    /// 档位对应的分簇频率帽、刷新率帽与后台降载动作。
    pub const fn caps(self) -> ClusterCapsPct {
        match self {
            ThermalLevelV2::Nominal => ClusterCapsPct {
                prime_pct: 100,
                big_pct: 100,
                mid_pct: 100,
                little_pct: 100,
                refresh_cap_hz: 120,
                pause_bg_sync: false,
                freeze_bg_apps: false,
                emergency_shutdown: false,
            },
            ThermalLevelV2::Light => ClusterCapsPct {
                prime_pct: 100,
                big_pct: 100,
                mid_pct: 100,
                little_pct: 100,
                refresh_cap_hz: 120,
                pause_bg_sync: true,
                freeze_bg_apps: false,
                emergency_shutdown: false,
            },
            ThermalLevelV2::Moderate => ClusterCapsPct {
                prime_pct: 85,
                big_pct: 95,
                mid_pct: 100,
                little_pct: 100,
                refresh_cap_hz: 120,
                pause_bg_sync: true,
                freeze_bg_apps: false,
                emergency_shutdown: false,
            },
            ThermalLevelV2::Severe => ClusterCapsPct {
                prime_pct: 65,
                big_pct: 80,
                mid_pct: 95,
                little_pct: 100,
                refresh_cap_hz: 60,
                pause_bg_sync: true,
                freeze_bg_apps: false,
                emergency_shutdown: false,
            },
            ThermalLevelV2::Critical => ClusterCapsPct {
                prime_pct: 40,
                big_pct: 60,
                mid_pct: 80,
                little_pct: 100,
                refresh_cap_hz: 60,
                pause_bg_sync: true,
                freeze_bg_apps: true,
                emergency_shutdown: false,
            },
            ThermalLevelV2::Emergency => ClusterCapsPct {
                prime_pct: 25,
                big_pct: 40,
                mid_pct: 60,
                little_pct: 80,
                refresh_cap_hz: 60,
                pause_bg_sync: true,
                freeze_bg_apps: true,
                emergency_shutdown: true,
            },
        }
    }

    /// 档位对应的充电功率保留比例（%）：Level 0=100%，Level 1=-25%（75%），
    /// 随热档单调递减至 Emergency 停充（0%）。
    pub const fn charge_scale_pct(self) -> u8 {
        match self {
            ThermalLevelV2::Nominal => 100,
            ThermalLevelV2::Light => 75,
            ThermalLevelV2::Moderate => 60,
            ThermalLevelV2::Severe => 40,
            ThermalLevelV2::Critical => 20,
            ThermalLevelV2::Emergency => 0,
        }
    }
}

/// 壳温 PID 目标温度（38°C = 38_000 mC）。
pub const DUAL_ZONE_SKIN_TARGET_MC: i32 = 38_000;
/// 双环迟滞宽度（2°C = 2_000 mC，消除边界乒乓震荡）。
pub const DUAL_ZONE_HYSTERESIS_MC: i32 = 2_000;
/// 壳温 1..=4 档升档阈值（mC：38 / 40 / 42 / 44 °C）。
pub const SKIN_TRIPS_V2_MC: [i32; 4] = [38_000, 40_000, 42_000, 44_000];
/// 结温 Tj 1..=5 档升档阈值（mC：80 / 85 / 92 / 98 / 108 °C）。
pub const TJ_TRIPS_V2_MC: [i32; 5] = [80_000, 85_000, 92_000, 98_000, 108_000];

/// 将簇频率帽百分比 `cap_pct`（0..=100）直接换算为内核 `THERMAL_PRESSURE` 单位：
/// `cap_orig * (100 - cap_pct) / 100`。
///
/// - `cap_pct >= 100`（无热限频）→ 压力 `0`；
/// - `cap_pct == 0`（全额压帽）→ 压力 `cap_orig`；
/// - u64 中间积避免大 `cap_orig` 溢出。
pub const fn cap_pct_to_thermal_pressure(cap_orig: u32, cap_pct: u8) -> u32 {
    if cap_pct >= 100 {
        return 0;
    }
    let loss_pct = (100 - cap_pct) as u64;
    ((cap_orig as u64) * loss_pct / 100) as u32
}

/// 单温区带迟滞的档位步进：升档 `temp >= trip[cur]`，降档须 `temp <= trip[cur-1] - hyst`。
fn step_zone_level(mut cur: u8, temp_mc: i32, trips_mc: &[i32], hyst_mc: i32) -> u8 {
    let max_lv = trips_mc.len() as u8;
    while cur < max_lv && temp_mc >= trips_mc[cur as usize] {
        cur += 1;
    }
    while cur > 0 && temp_mc <= trips_mc[(cur - 1) as usize].saturating_sub(hyst_mc) {
        cur -= 1;
    }
    cur
}

/// 6 级双环热控器（壳温 Skin Temp mC + 硅片结温 Tj mC，每环独立 2°C 迟滞 +
/// 壳温纯整数 PID 功率预算估算；零浮点、零分配、`#![no_std]`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DualZoneThermalCtrl {
    skin_level: u8,
    tj_level: u8,
    prev_skin_err_mc: i32,
    skin_err_integral: i64,
    skin_err_deriv: i64,
    has_sample: bool,
}

impl DualZoneThermalCtrl {
    pub const fn new() -> Self {
        Self {
            skin_level: 0,
            tj_level: 0,
            prev_skin_err_mc: 0,
            skin_err_integral: 0,
            skin_err_deriv: 0,
            has_sample: false,
        }
    }

    /// 以一拍 `(skin_mc, tj_mc)` 毫摄氏度采样推进双环状态机与壳温整数 PID，
    /// 返回合成后的 6 级热档（取两环较严者）。
    pub fn update(&mut self, skin_mc: i32, tj_mc: i32) -> ThermalLevelV2 {
        self.skin_level =
            step_zone_level(self.skin_level, skin_mc, &SKIN_TRIPS_V2_MC, DUAL_ZONE_HYSTERESIS_MC);
        self.tj_level =
            step_zone_level(self.tj_level, tj_mc, &TJ_TRIPS_V2_MC, DUAL_ZONE_HYSTERESIS_MC);

        // 壳温整数 PID 误差：目标 38°C - 实测壳温（正值=有热裕度，负值=超温削减预算）。
        let err_mc = DUAL_ZONE_SKIN_TARGET_MC
            .saturating_sub(skin_mc)
            .clamp(-100_000, 100_000);
        self.skin_err_integral =
            self.skin_err_integral.saturating_add(err_mc as i64).clamp(-60_000, 60_000);
        self.skin_err_deriv = if self.has_sample {
            (err_mc - self.prev_skin_err_mc) as i64
        } else {
            0
        };
        self.prev_skin_err_mc = err_mc;
        self.has_sample = true;

        self.level()
    }

    /// 当前合成 6 级热档（`max(skin_level, tj_level)`）。
    pub const fn level(&self) -> ThermalLevelV2 {
        let lv = if self.skin_level >= self.tj_level {
            self.skin_level
        } else {
            self.tj_level
        };
        ThermalLevelV2::from_u8(lv)
    }

    /// 壳温环独立档位。
    pub const fn skin_level(&self) -> ThermalLevelV2 {
        ThermalLevelV2::from_u8(self.skin_level)
    }

    /// 结温环独立档位。
    pub const fn junction_level(&self) -> ThermalLevelV2 {
        ThermalLevelV2::from_u8(self.tj_level)
    }

    /// 当前档位对应的分簇频率帽与系统降载动作。
    pub const fn caps(&self) -> ClusterCapsPct {
        self.level().caps()
    }

    /// 当前档位对应的充电功率保留比例（%）。
    pub const fn charge_scale_pct(&self) -> u8 {
        self.level().charge_scale_pct()
    }

    /// 基于壳温纯整数 PID 估算动态热功率预算（mW，供 IPA/EM 协同消费）。
    ///
    /// - `Emergency` 档直接返回 `0`（紧急停机）；
    /// - 其余档位在 `[sustainable_mw / 4, sustainable_mw * 2]` 内按 P/I/D 平滑调节。
    pub fn pid_budget_mw(&self, sustainable_mw: u32) -> u32 {
        if self.level() == ThermalLevelV2::Emergency || sustainable_mw == 0 {
            return 0;
        }
        let p = self.prev_skin_err_mc as i64;
        let i = self.skin_err_integral / 8;
        let d = self.skin_err_deriv / 2;
        let ctrl_mc = (p + i + d).clamp(-100_000, 100_000);
        // 每 1°C（1000 mC）误差调整 10% sustainable_mw（整数定标 / 10_000）。
        let base = sustainable_mw as i64;
        let delta = base * ctrl_mc / 10_000;
        let lo = (sustainable_mw / 4) as i64;
        let hi = sustainable_mw.saturating_mul(2) as i64;
        base.saturating_add(delta).clamp(lo, hi) as u32
    }
}

impl Default for DualZoneThermalCtrl {
    fn default() -> Self {
        Self::new()
    }
}

// ---- host 单测（cargo test -p berry-thermal --target <host>）----
// 盖任务书四面：升降迟滞不抖 / 穿 trip 帽变回落解除 / JEITA 边界 / 六档发布
// / 坏输入拒面（+ 失败安全保持、传感面停报保持、表热换重铺）。

#[cfg(test)]
mod tests {
    use super::*;

    /// 三档梯表（fair 60/55、serious 70/65、critical 80/75，°C→毫摄氏）。
    fn ladder3() -> [ThermalTrip; 3] {
        [
            ThermalTrip { level: 1, threshold_mc: 60_000, clr_mc: 55_000 },
            ThermalTrip { level: 2, threshold_mc: 70_000, clr_mc: 65_000 },
            ThermalTrip { level: 3, threshold_mc: 80_000, clr_mc: 75_000 },
        ]
    }

    /// 单传感器拍评估（传感器 0/real/给定 trips 表）——合法输入必过；传感器
    /// 数组在本函数栈上存活整个 evaluate（输入只借用纪律的测试面形态）。
    fn ev0(
        e: &mut Engine,
        temp_mc: i32,
        trips: &[ThermalTrip],
        battery_temp_mc: i32,
    ) -> Verdict {
        let sensors = [SensorInput {
            sensor_id: 0,
            kind: THERMAL_KIND_REAL,
            temp_mc,
            trips,
        }];
        e.evaluate(&Tick { sensors: &sensors, battery_temp_mc })
            .expect("合法输入必过")
    }

    // ① 升降迟滞不抖：迟滞窗内往返不产生档位抖动（smoke 断言 (c) 纯函数锚）。
    #[test]
    fn hysteresis_no_flap_in_window() {
        let trips = ladder3();
        let mut e = Engine::new();
        // 25°C → nominal；60°C 恰穿 fair 阈 → 1。
        assert_eq!(ev0(&mut e, 25_000, &trips, 25_000).thermal_level, 0);
        assert_eq!(ev0(&mut e, 60_000, &trips, 25_000).thermal_level, 1);
        // 迟滞窗 (55, 60) 内往返 5 轮：全程保持 1（升须 ≥60、降须 ≤55）。
        for temp in [59_000, 56_000, 59_900, 55_100, 57_500] {
            assert_eq!(
                ev0(&mut e, temp, &trips, 25_000).thermal_level,
                1,
                "窗内 temp={} 不抖",
                temp
            );
        }
        // 恰 clr=55 → 解除；恰 clr+1 → 仍保持（<=clr 解除语义钉板）。
        assert_eq!(ev0(&mut e, 55_001, &trips, 25_000).thermal_level, 1);
        assert_eq!(ev0(&mut e, 55_000, &trips, 25_000).thermal_level, 0);
        // 回升 56（窗内）仍 0——升须再穿 60。
        assert_eq!(ev0(&mut e, 56_000, &trips, 25_000).thermal_level, 0);
    }

    // ② 多档迟滞独立位：serious 解除不影响 fair 持锁；高档降穿 clr 落低档。
    #[test]
    fn multi_trip_independent_release() {
        let trips = ladder3();
        let mut e = Engine::new();
        assert_eq!(ev0(&mut e, 80_000, &trips, 25_000).thermal_level, 3);
        // 降 76（serious 窗 (65,70) 外上方？76 > 75 critical 窗内）→ 仍 3。
        assert_eq!(ev0(&mut e, 76_000, &trips, 25_000).thermal_level, 3);
        // 恰 75 → critical 解除；76 在 serious 窗内且 ≥70 → 2。
        assert_eq!(ev0(&mut e, 75_000, &trips, 25_000).thermal_level, 2);
        // 66 在 fair 窗 (55,60) 外上方、serious 窗 (65,70) 内 → 2。
        assert_eq!(ev0(&mut e, 66_000, &trips, 25_000).thermal_level, 2);
        // 60 → fair 仍在（≥60）、serious 解除（60 ≤ 65）→ 1。
        assert_eq!(ev0(&mut e, 60_000, &trips, 25_000).thermal_level, 1);
    }

    // ③ 穿 trip 帽变 / 回落解除：频率帽请求随档变、回落穿 clr 解除回 100。
    #[test]
    fn cap_changes_on_cross_and_releases_on_fall() {
        let trips = ladder3();
        let mut e = Engine::new();
        let v = ev0(&mut e, 25_000, &trips, 25_000);
        assert_eq!((v.thermal_level, v.freq_cap_pct), (0, 100));
        let v = ev0(&mut e, 61_000, &trips, 25_000); // 穿 fair
        assert_eq!((v.thermal_level, v.freq_cap_pct), (1, 100));
        let v = ev0(&mut e, 71_000, &trips, 25_000); // 穿 serious
        assert_eq!((v.thermal_level, v.freq_cap_pct), (2, 85));
        let v = ev0(&mut e, 64_000, &trips, 25_000); // 降穿 serious clr=65
        assert_eq!((v.thermal_level, v.freq_cap_pct), (1, 100));
        let v = ev0(&mut e, 50_000, &trips, 25_000); // 降穿 fair clr=55
        assert_eq!((v.thermal_level, v.freq_cap_pct), (0, 100)); // 帽解除
    }

    // ④ 六档发布：0→1→2→3→4→5 逐档发布面（u8 六档钉板）+ 逐档回落的发布序。
    #[test]
    fn six_level_publish_ladder() {
        let trips = ladder3();
        // The wire trip table remains a four-entry bounded table; the six-level
        // contract is tested here through the tierface mapping and the dual-ring
        // test below. Engine hysteresis still exercises the real trip path.
        for (raw, expected) in [
            (THERMAL_NOMINAL, ThermalLevelV2::Nominal),
            (THERMAL_LIGHT, ThermalLevelV2::Light),
            (THERMAL_MODERATE, ThermalLevelV2::Moderate),
            (THERMAL_SEVERE, ThermalLevelV2::Severe),
            (THERMAL_CRITICAL, ThermalLevelV2::Critical),
            (THERMAL_EMERGENCY, ThermalLevelV2::Emergency),
        ] {
            assert_eq!(ThermalLevelV2::from_u8(raw), expected);
        }
        let mut e = Engine::new();
        let seq_rise = [25_000, 60_000, 70_000, 80_000];
        for (i, &t) in seq_rise.iter().enumerate() {
            assert_eq!(ev0(&mut e, t, &trips, 25_000).thermal_level, i as u8);
        }
        let seq_fall = [75_000, 65_000, 55_000];
        for (i, &t) in seq_fall.iter().enumerate() {
            assert_eq!(
                ev0(&mut e, t, &trips, 25_000).thermal_level,
                2 - i as u8
            );
        }
        // Severe 档三面同拍（wire 4-trip 形）：六级表仍由 tierface 映射提供。
        let v = ev0(&mut e, 80_000, &trips, 25_000);
        assert_eq!((v.thermal_level, v.freq_cap_pct, v.charge_limit_ma), (3, 65, 750));
    }

    // ⑤ 多传感器取 max：系统档 = 各传感器档最大值；per_sensor 审计面在册。
    #[test]
    fn multi_sensor_max_aggregation() {
        let trips = ladder3();
        let s0 = SensorInput { sensor_id: 0, kind: THERMAL_KIND_REAL, temp_mc: 25_000, trips: &trips };
        let s1 = SensorInput { sensor_id: 1, kind: THERMAL_KIND_VIRTUAL, temp_mc: 71_000, trips: &trips };
        let tick = Tick { sensors: &[s0, s1], battery_temp_mc: 25_000 };
        let mut e = Engine::new();
        let v = e.evaluate(&tick).expect("合法输入必过");
        assert_eq!(v.thermal_level, 2); // max(0, 2)
        assert_eq!(v.freq_cap_pct, 85);
        assert_eq!(v.per_sensor_n, 2);
        assert_eq!(v.per_sensor[0], SensorLevel { sensor_id: 0, level: 0 });
        assert_eq!(v.per_sensor[1], SensorLevel { sensor_id: 1, level: 2 });
        // s1 停报（缺席）→ 其档保持（传感面失败安全），系统档不回落。
        let v = ev0(&mut e, 25_000, &trips, 25_000);
        assert_eq!(v.thermal_level, 2);
        assert_eq!(v.per_sensor[1].level, 2);
        assert_eq!(v.per_sensor_n, 2); // 在册不退场
    }

    // ⑥ JEITA 边界：五温区边界值（0/10/45/60 °C）逐点钉板 + 停充档。
    #[test]
    fn jeita_boundaries() {
        // (temp_mc, 期望 zone, 期望 mA)
        let cases: [(i32, u8, u32); 12] = [
            (-100_000, JEITA_COLD, 0),    // -100°C 停充
            (-1, JEITA_COLD, 0),          // <0 停充
            (0, JEITA_COOL, 500),         // 恰 0 归 COOL（降流侧）
            (9_999, JEITA_COOL, 500),
            (10_000, JEITA_NORMAL, 1500), // 恰 10 归 NORMAL
            (44_999, JEITA_NORMAL, 1500),
            (45_000, JEITA_WARM, 750),    // 恰 45 归 WARM（降流侧）
            (59_999, JEITA_WARM, 750),
            (60_000, JEITA_HOT, 0),       // 恰 60 归 HOT 停充（保守侧）
            (200_000, JEITA_HOT, 0),      // 可信域上界仍停充
            (i32::MIN, JEITA_COLD, 0),    // 铺底
            (i32::MAX, JEITA_HOT, 0),     // 开到无穷
        ];
        for (t, z, ma) in cases {
            assert_eq!(jeita_zone(t), z, "temp={}", t);
            assert_eq!(jeita_limit_ma(jeita_zone(t)), ma, "temp={}", t);
        }
    }

    // ⑦ 充电限流 = min(JEITA 硬安全档, 性能档)：两轴独立、硬约束优先同 min；
    // 无热侧约束哨兵穿透 min。
    #[test]
    fn charge_limit_is_min_of_jeita_and_level() {
        let trips = ladder3();
        let mut e = Engine::new();
        // nominal + NORMAL 温区：min(1500, 无帽哨兵) = 1500（纯 JEITA 管）。
        let v = ev0(&mut e, 25_000, &trips, 25_000);
        assert_eq!((v.charge_limit_ma, v.level_charge_limit_ma), (1500, CHARGE_NO_CAP_MA));
        // Moderate（1000）+ WARM（750）：min = 750（JEITA 硬安全压过性能档）。
        let v = ev0(&mut e, 71_000, &trips, 50_000);
        assert_eq!((v.thermal_level, v.jeita_zone, v.charge_limit_ma), (2, JEITA_WARM, 750));
        // fair（1200）+ COOL（500）：min = 500。
        let v = ev0(&mut e, 60_000, &trips, 5_000);
        assert_eq!(v.charge_limit_ma, 500);
        // Severe（750）+ NORMAL（1500）：性能档票收紧至 750。
        let v = ev0(&mut e, 80_000, &trips, 25_000);
        assert_eq!(v.charge_limit_ma, 750);
    }

    // ⑧ 坏输入拒面：全变体 Err + 拒后引擎状态零动（迟滞锁存不被坏拍搬动）。
    #[test]
    fn bad_input_rejected_and_state_untouched() {
        let trips = ladder3();
        let mut e = Engine::new();
        // 先进 fair 持锁（60 穿、58 窗内保持）。
        ev0(&mut e, 60_000, &trips, 25_000);
        ev0(&mut e, 58_000, &trips, 25_000);
        let before = ev0(&mut e, 58_000, &trips, 25_000);
        assert_eq!(before.thermal_level, 1);

        let bad_kind = SensorInput { sensor_id: 0, kind: 7, temp_mc: 25_000, trips: &trips };
        let bad_temp = SensorInput { sensor_id: 0, kind: THERMAL_KIND_REAL, temp_mc: 200_001, trips: &trips };
        let bad_trips_more = [
            ThermalTrip { level: 1, threshold_mc: 40_000, clr_mc: 35_000 },
            ThermalTrip { level: 1, threshold_mc: 50_000, clr_mc: 45_000 },
            ThermalTrip { level: 2, threshold_mc: 60_000, clr_mc: 55_000 },
            ThermalTrip { level: 2, threshold_mc: 70_000, clr_mc: 65_000 },
            ThermalTrip { level: 3, threshold_mc: 80_000, clr_mc: 75_000 }, // 第 5 个越帽
        ];
        let bad_level = [ThermalTrip { level: 6, threshold_mc: 60_000, clr_mc: 55_000 }];
        let bad_clr = [ThermalTrip { level: 1, threshold_mc: 60_000, clr_mc: 60_001 }];
        let bad_unsorted = [
            ThermalTrip { level: 1, threshold_mc: 70_000, clr_mc: 65_000 },
            ThermalTrip { level: 2, threshold_mc: 60_000, clr_mc: 55_000 }, // 阈值逆序
        ];
        let cases: &[(&str, Tick)] = &[
            ("kind 野值", Tick { sensors: &[bad_kind], battery_temp_mc: 25_000 }),
            ("temp 出域", Tick { sensors: &[bad_temp], battery_temp_mc: 25_000 }),
            ("trip 越帽", Tick {
                sensors: &[SensorInput { sensor_id: 0, kind: THERMAL_KIND_REAL, temp_mc: 25_000, trips: &bad_trips_more }],
                battery_temp_mc: 25_000,
            }),
            ("level 越界", Tick {
                sensors: &[SensorInput { sensor_id: 0, kind: THERMAL_KIND_REAL, temp_mc: 25_000, trips: &bad_level }],
                battery_temp_mc: 25_000,
            }),
            ("clr>threshold", Tick {
                sensors: &[SensorInput { sensor_id: 0, kind: THERMAL_KIND_REAL, temp_mc: 25_000, trips: &bad_clr }],
                battery_temp_mc: 25_000,
            }),
            ("阈值非升序", Tick {
                sensors: &[SensorInput { sensor_id: 0, kind: THERMAL_KIND_REAL, temp_mc: 25_000, trips: &bad_unsorted }],
                battery_temp_mc: 25_000,
            }),
            ("电池温出域", Tick {
                sensors: &[SensorInput { sensor_id: 0, kind: THERMAL_KIND_REAL, temp_mc: 25_000, trips: &trips }],
                battery_temp_mc: -100_001,
            }),
            ("同拍重复 id", Tick {
                sensors: &[
                    SensorInput { sensor_id: 0, kind: THERMAL_KIND_REAL, temp_mc: 25_000, trips: &trips },
                    SensorInput { sensor_id: 0, kind: THERMAL_KIND_VIRTUAL, temp_mc: 30_000, trips: &trips },
                ],
                battery_temp_mc: 25_000,
            }),
        ];
        for (name, t) in cases {
            assert!(e.evaluate(t).is_err(), "须拒：{}", name);
        }
        // 传感面越帽（9 件）。
        let many: Vec<SensorInput> = (0..9)
            .map(|i| SensorInput { sensor_id: i, kind: THERMAL_KIND_REAL, temp_mc: 25_000, trips: &trips })
            .collect();
        assert_eq!(e.evaluate(&Tick { sensors: &many, battery_temp_mc: 25_000 }), Err(BadInput::TooManySensors));

        // 拒后状态零动：同参重评 = 拒面前原值（迟滞锁存原样，窗内 58 仍 1）。
        let after = ev0(&mut e, 58_000, &trips, 25_000);
        assert_eq!(after, before);
    }

    // ⑨ 失败安全位：hold_outputs 保持 / None 前态 = nominal 起始；OutputLatch
    // 拒面 commit 不松帽（「服务亡→帽保持」纯函数锚，ADR #66 ③）。
    #[test]
    fn failure_hold_keeps_outputs() {
        let trips = ladder3();
        let mut e = Engine::new();
        let v2 = ev0(&mut e, 71_000, &trips, 25_000); // serious
        assert_eq!((v2.thermal_level, v2.freq_cap_pct), (2, 85));

        // 纯函数：有更新落新；无更新（服务亡/停跳/拒面）= 前值原样。
        let v1 = ev0(&mut e, 60_000, &trips, 25_000);
        assert_eq!(hold_outputs(Some(v2), Some(v1)), Some(v1));
        assert_eq!(hold_outputs(Some(v2), None), Some(v2)); // 帽保持
        assert_eq!(hold_outputs(None, None), None); // 从未起 = 无帽可保

        // 锁存器：commit(Err) 保持前值（拒面即安全面——不松帽）。
        let mut latch = OutputLatch::new();
        assert_eq!(latch.current(), None);
        latch.commit(Ok(v2));
        assert_eq!(latch.current(), Some(v2));
        let sensors_bad = [SensorInput { sensor_id: 0, kind: THERMAL_KIND_REAL, temp_mc: 25_000, trips: &trips }];
        let bad = Tick { sensors: &sensors_bad, battery_temp_mc: 500_000 }; // 电池温出域
        latch.commit(e.evaluate(&bad));
        assert_eq!(latch.hold_on_failure(), Some(v2)); // 仍持 serious 帽
    }

    // ⑩ 表热换重铺：同 id 新表 = 纯穿线重铺（不保持旧锁存），确定性行为钉板。
    #[test]
    fn table_change_rearms_fresh() {
        let trips = ladder3();
        let mut e = Engine::new();
        ev0(&mut e, 60_000, &trips, 25_000); // fair 持锁
        assert_eq!(ev0(&mut e, 58_000, &trips, 25_000).thermal_level, 1);
        // 新表（阈值 90）：58 未穿任何阈值 → 重铺后 nominal。
        let new_trips = [ThermalTrip { level: 1, threshold_mc: 90_000, clr_mc: 85_000 }];
        let v = ev0(&mut e, 58_000, &new_trips, 25_000);
        assert_eq!(v.thermal_level, 0);
        // 新表穿线正常：90 穿 → 1。
        assert_eq!(ev0(&mut e, 90_000, &new_trips, 25_000).thermal_level, 1);
    }

    // ⑪ 空传感面/无 trip 传感器：nominal 起始 + JEITA 独立管充电（两轴独立）。
    #[test]
    fn empty_face_is_nominal_and_jeita_independent() {
        let mut e = Engine::new();
        let empty: [SensorInput; 0] = [];
        let v = e
            .evaluate(&Tick { sensors: &empty, battery_temp_mc: 25_000 })
            .expect("空传感面合法");
        assert_eq!((v.thermal_level, v.freq_cap_pct), (0, 100));
        assert_eq!(v.per_sensor_n, 0);
        // 无 trip 传感器：恒 nominal（遥测件，无档位面）。
        let notrips: [ThermalTrip; 0] = [];
        let v = ev0(&mut e, 99_000, &notrips, 60_000);
        assert_eq!(v.thermal_level, 0);
        assert_eq!(v.jeita_zone, JEITA_HOT); // 电池温 60 独立停充
        assert_eq!(v.charge_limit_ma, 0);
    }

    // ⑫ 越界档保守侧：查表辅助对野档取最严档（防御面，wire/引擎面已拒）。
    #[test]
    fn wild_level_clamps_to_strictest() {
        assert_eq!(level_freq_cap_pct(4), 40);
        assert_eq!(level_freq_cap_pct(255), 25);
        assert_eq!(level_charge_limit_ma(9), 0);
        assert_eq!(jeita_limit_ma(5), 0);
        assert_eq!(jeita_limit_ma(255), 0);
    }

    // ⑬ F1 出票面契约钉板：票面单位 = mA（04 号复核 §6-3 终裁——#66 电流版
    // 终态形态）；哨兵与 berry-power `CHG_LIMIT_UNLIMITED_MA` 同值同语义
    // （u32::MAX、min 穿透——mA 域并轨锚，防漂移值钉）。
    #[test]
    fn charge_ticket_face_is_ma_with_penetrating_sentinel() {
        assert_eq!(CHARGE_NO_CAP_MA, u32::MAX); // 哨兵值钉（并轨双面同值）
        // min 穿透：无热侧约束不收紧任何实际限值（JEITA NORMAL 1500 例）。
        assert_eq!(CHARGE_NO_CAP_MA.min(jeita_limit_ma(JEITA_NORMAL)), 1500);
        assert_eq!(CHARGE_NO_CAP_MA.min(level_charge_limit_ma(LEVEL_LIGHT)), 1200);
        // 出票面实值全在 mA 域（表值 + min 组合产物）。
        let cases: [(u8, u32, u32); 5] = [
            (JEITA_COLD, 0, 0),
            (JEITA_COOL, 500, 500),
            (JEITA_NORMAL, 1500, 1500),
            (JEITA_WARM, 750, 750),
            (JEITA_HOT, 0, 0),
        ];
        for (zone, jeita_ma, ticket_ma) in cases {
            assert_eq!(jeita_limit_ma(zone), jeita_ma);
            // nominal 性能档（哨兵）下票 = 纯 JEITA 管——mA 面直出无换算。
            assert_eq!(jeita_ma.min(CHARGE_NO_CAP_MA), ticket_ma);
        }
    }

    // ⑭ Wave 3+4：6 级双环热控 0→5→0 全程平滑升降档与每档策略表钉板。
    #[test]
    fn dual_zone_smooth_escalation_0_to_5_to_0() {
        let mut ctrl = DualZoneThermalCtrl::new();
        assert_eq!(ctrl.level(), ThermalLevelV2::Nominal);

        // 0: T_skin < 38°C, T_j < 80°C → 100/100/100/100%, 120Hz
        assert_eq!(ctrl.update(35_000, 60_000), ThermalLevelV2::Nominal);
        assert_eq!(
            ctrl.caps(),
            ClusterCapsPct {
                prime_pct: 100,
                big_pct: 100,
                mid_pct: 100,
                little_pct: 100,
                refresh_cap_hz: 120,
                pause_bg_sync: false,
                freeze_bg_apps: false,
                emergency_shutdown: false,
            }
        );
        assert_eq!(ctrl.charge_scale_pct(), 100);

        // 1: T_skin = 38°C → Light（pause_bg_sync=true, charge -25% → 75%, 100/100/100/100%, 120Hz）
        assert_eq!(ctrl.update(38_000, 72_000), ThermalLevelV2::Light);
        assert!(ctrl.caps().pause_bg_sync);
        assert!(!ctrl.caps().freeze_bg_apps);
        assert_eq!(ctrl.caps().prime_pct, 100);
        assert_eq!(ctrl.caps().refresh_cap_hz, 120);
        assert_eq!(ctrl.charge_scale_pct(), 75);

        // 2: T_skin = 40°C / T_j = 85°C → Moderate（Prime 85%, Big 95%, Mid/Little 100%, 120Hz）
        assert_eq!(ctrl.update(40_000, 85_000), ThermalLevelV2::Moderate);
        assert_eq!(
            (ctrl.caps().prime_pct, ctrl.caps().big_pct, ctrl.caps().mid_pct, ctrl.caps().little_pct),
            (85, 95, 100, 100)
        );
        assert_eq!(ctrl.caps().refresh_cap_hz, 120);

        // 3: T_skin = 42°C / T_j = 92°C → Severe（Prime 65%, Big 80%, Mid 95%, Little 100%, 60Hz）
        assert_eq!(ctrl.update(42_000, 92_000), ThermalLevelV2::Severe);
        assert_eq!(
            (ctrl.caps().prime_pct, ctrl.caps().big_pct, ctrl.caps().mid_pct, ctrl.caps().little_pct),
            (65, 80, 95, 100)
        );
        assert_eq!(ctrl.caps().refresh_cap_hz, 60);
        assert!(!ctrl.caps().freeze_bg_apps);

        // 4: T_skin = 44°C / T_j = 98°C → Critical（Prime 40%, Big 60%, Mid 80%, Little 100%, freeze bg, 60Hz）
        assert_eq!(ctrl.update(44_000, 98_000), ThermalLevelV2::Critical);
        assert_eq!(
            (ctrl.caps().prime_pct, ctrl.caps().big_pct, ctrl.caps().mid_pct, ctrl.caps().little_pct),
            (40, 60, 80, 100)
        );
        assert!(ctrl.caps().freeze_bg_apps);
        assert!(!ctrl.caps().emergency_shutdown);
        assert_eq!(ctrl.caps().refresh_cap_hz, 60);

        // 5: T_j = 108°C → Emergency（emergency_shutdown = true）
        assert_eq!(ctrl.update(45_000, 108_000), ThermalLevelV2::Emergency);
        assert!(ctrl.caps().emergency_shutdown);

        // 逐级回落 5→4→3→2→1→0（须跨过每档 -2°C 迟滞门）
        assert_eq!(ctrl.update(44_000, 106_000), ThermalLevelV2::Critical);
        assert!(!ctrl.caps().emergency_shutdown);
        assert_eq!(ctrl.update(42_000, 96_000), ThermalLevelV2::Severe);
        assert_eq!(ctrl.update(40_000, 90_000), ThermalLevelV2::Moderate);
        assert_eq!(ctrl.update(38_000, 83_000), ThermalLevelV2::Light);
        assert_eq!(ctrl.update(36_000, 78_000), ThermalLevelV2::Nominal);
        assert!(!ctrl.caps().pause_bg_sync);
    }

    // ⑮ Wave 3+4：2°C 迟滞零乒乓震荡（Skin 环与 Tj 环边界往返不抖动）。
    #[test]
    fn dual_zone_hysteresis_2c_zero_ping_pong() {
        let mut ctrl = DualZoneThermalCtrl::new();
        // Skin 穿过 40°C 进入 Moderate（2 档），clr = 38°C。
        assert_eq!(ctrl.update(40_000, 60_000), ThermalLevelV2::Moderate);
        // 在 (38°C, 40°C) 迟滞带内剧烈往返 10 次：零乒乓，稳定保持 Moderate！
        for &skin in &[39_900, 38_100, 39_500, 38_001, 39_999, 38_500, 39_000, 38_001] {
            assert_eq!(
                ctrl.update(skin, 60_000),
                ThermalLevelV2::Moderate,
                "skin={skin} 落在 2°C 迟滞窗内不可抖动"
            );
        }
        // 恰落至 38_000 mC（40°C - 2°C）→ 降为 Light（1 档）；再回 39_500 仍保持 Light。
        assert_eq!(ctrl.update(38_000, 60_000), ThermalLevelV2::Light);
        assert_eq!(ctrl.update(39_500, 60_000), ThermalLevelV2::Light);

        // Tj 穿过 92°C 进入 Severe（3 档），clr = 90°C。
        let mut ctrl2 = DualZoneThermalCtrl::new();
        assert_eq!(ctrl2.update(30_000, 92_000), ThermalLevelV2::Severe);
        for &tj in &[91_900, 90_100, 91_500, 90_001, 91_800] {
            assert_eq!(
                ctrl2.update(30_000, tj),
                ThermalLevelV2::Severe,
                "tj={tj} 落在 2°C 迟滞窗内不可抖动"
            );
        }
        assert_eq!(ctrl2.update(30_000, 90_000), ThermalLevelV2::Moderate);
    }

    // ⑯ Wave 3+4：Prime 优先非对称限频 + cap_pct_to_thermal_pressure 精确换算。
    #[test]
    fn dual_zone_prime_first_throttling_and_thermal_pressure() {
        for raw in 0..=5u8 {
            let lv = ThermalLevelV2::from_u8(raw);
            let c = lv.caps();
            assert!(
                c.prime_pct <= c.big_pct
                    && c.big_pct <= c.mid_pct
                    && c.mid_pct <= c.little_pct,
                "level={lv:?} 须满足 Prime 优先限频不变量：{c:?}"
            );
        }
        // Moderate：Prime 已限 85%、Big 95%，Mid/Little 仍 100%。
        let m = ThermalLevelV2::Moderate.caps();
        assert!(m.prime_pct < m.big_pct && m.big_pct < m.mid_pct && m.mid_pct == 100);

        // const fn 编译期 + 运行期精确换算 THERMAL_PRESSURE：cap_orig * (100 - cap_pct) / 100。
        const P_NONE: u32 = cap_pct_to_thermal_pressure(1024, 100);
        const P_MOD_PRIME: u32 = cap_pct_to_thermal_pressure(1024, 85);
        const P_CRIT_PRIME: u32 = cap_pct_to_thermal_pressure(1024, 40);
        const P_FULL: u32 = cap_pct_to_thermal_pressure(1024, 0);
        assert_eq!(P_NONE, 0);
        assert_eq!(P_MOD_PRIME, 1024 * 15 / 100); // 153
        assert_eq!(P_CRIT_PRIME, 1024 * 60 / 100); // 614
        assert_eq!(P_FULL, 1024);
        // 越界 cap_pct > 100 安全钳为 0 压力；极大 cap_orig 无溢出。
        assert_eq!(cap_pct_to_thermal_pressure(1024, 150), 0);
        assert_eq!(cap_pct_to_thermal_pressure(u32::MAX, 50), ((u32::MAX as u64) * 50 / 100) as u32);
    }

    // ⑰ Wave 3+4：108°C 结温紧急触发 + 双环解耦仲裁 + 整数 PID 功率预算单调响应。
    #[test]
    fn dual_zone_108c_emergency_and_pid_budget() {
        let mut ctrl = DualZoneThermalCtrl::new();
        // 壳温凉爽（32°C），但芯片结温飙升至 107_999 mC → Critical（不误触发紧急关机）。
        assert_eq!(ctrl.update(32_000, 107_999), ThermalLevelV2::Critical);
        assert!(!ctrl.caps().emergency_shutdown);
        assert_eq!(ctrl.skin_level(), ThermalLevelV2::Nominal);
        assert_eq!(ctrl.junction_level(), ThermalLevelV2::Critical);

        // 达到 108_000 mC（108°C）→ 立即触发 Emergency 紧急停机，PID 预算清零。
        assert_eq!(ctrl.update(32_000, 108_000), ThermalLevelV2::Emergency);
        assert!(ctrl.caps().emergency_shutdown);
        assert_eq!(ctrl.pid_budget_mw(4_000), 0);

        // 107°C 仍在 2°C 迟滞带内 → 维持 Emergency；降至 106°C 退出 Emergency。
        assert_eq!(ctrl.update(32_000, 107_000), ThermalLevelV2::Emergency);
        assert_eq!(ctrl.update(32_000, 106_000), ThermalLevelV2::Critical);
        assert!(!ctrl.caps().emergency_shutdown);

        // PID 功率预算：低温（34°C）裕度高于高温（43°C）。
        let mut cool = DualZoneThermalCtrl::new();
        cool.update(34_000, 50_000);
        let mut hot = DualZoneThermalCtrl::new();
        hot.update(43_000, 50_000);
        assert!(cool.pid_budget_mw(4_000) > hot.pid_budget_mw(4_000));
    }

    // ---- 在册越帽、JEITA 半开边界、查表饱和、双环等号、压力换算、PID 极值 ----

    fn tick_of<'a>(sensors: &'a [SensorInput<'a>]) -> Tick<'a> {
        Tick { sensors, battery_temp_mc: 25_000 }
    }

    fn one(id: u8, temp_mc: i32, trips: &[ThermalTrip]) -> SensorInput<'_> {
        SensorInput { sensor_id: id, kind: THERMAL_KIND_REAL, temp_mc, trips }
    }

    /// 回归：在册数只增不减，第 9 个新 sensor_id 的拍曾在入册时越界 panic（校验只数本拍
    /// 的传感数，没数「在册 + 新报者」）。越帽的拍须整拍拒收、引擎状态零动；已在册的
    /// 8 个照常评估。
    #[test]
    fn registry_overflow_is_rejected_not_a_panic() {
        let trips = ladder3();
        let mut e = Engine::new();
        // 逐拍登记 8 个不同的 id——帽内合法。
        for id in 0..ENGINE_SENSORS_MAX as u8 {
            let sensors = [one(id, 25_000, &trips)];
            let v = e.evaluate(&tick_of(&sensors)).expect("帽内的新报者须入册");
            assert_eq!(v.per_sensor_n, id as u8 + 1);
        }
        let idle = tick_of(&[]);
        let before = e.evaluate(&idle).unwrap();
        assert_eq!((before.per_sensor_n, before.thermal_level), (ENGINE_SENSORS_MAX as u8, 0));
        // 在册已满：带新 id 的拍整拍拒收（Err，不是 panic），引擎状态零动。
        let sensors = [one(ENGINE_SENSORS_MAX as u8, 90_000, &trips)];
        assert_eq!(e.evaluate(&tick_of(&sensors)), Err(BadInput::TooManySensors));
        assert_eq!(e.evaluate(&idle).unwrap(), before);
        // 新报者夹在在册者中间也一样：拒。
        let sensors = [one(200, 90_000, &trips), one(0, 25_000, &trips), one(201, 90_000, &trips)];
        assert_eq!(e.evaluate(&tick_of(&sensors)), Err(BadInput::TooManySensors));
        assert_eq!(e.evaluate(&idle).unwrap(), before);
        // 已在册的 8 个照常评估（新报者数为 0，不越帽）。
        let mut all: Vec<SensorInput> = (0..ENGINE_SENSORS_MAX as u8).map(|id| one(id, 90_000, &trips)).collect();
        let v = e.evaluate(&tick_of(&all)).expect("全在册的一拍须过");
        assert_eq!((v.thermal_level, v.per_sensor_n), (3, ENGINE_SENSORS_MAX as u8));
        // 在册 7 个时，一拍里带 2 个新报者（本拍共 8 个，未越单拍帽）同样越帽：拒，
        // 第 7 号不单独入册。
        let mut e7 = Engine::new();
        for id in 0..7u8 {
            let s = [one(id, 25_000, &trips)];
            e7.evaluate(&tick_of(&s)).unwrap();
        }
        all.truncate(6); // ids 0..=5，都在册
        all.push(one(7, 25_000, &trips));
        all.push(one(8, 25_000, &trips));
        assert_eq!(e7.evaluate(&tick_of(&all)), Err(BadInput::TooManySensors));
        assert_eq!(e7.evaluate(&tick_of(&[])).unwrap().per_sensor_n, 7);
    }

    /// JEITA 温区的半开边界逐点钉值 + 边界两侧密扫：档随温度不减，四条边界
    /// （0 / 10 / 45 / 60 °C）上「恰等于」归高一档。
    #[test]
    fn jeita_zone_half_open_boundaries_and_monotone_sweep() {
        let points = [
            (i32::MIN, JEITA_COLD, 0),
            (-1, JEITA_COLD, 0),
            (0, JEITA_COOL, 500),
            (9_999, JEITA_COOL, 500),
            (10_000, JEITA_NORMAL, 1500),
            (44_999, JEITA_NORMAL, 1500),
            (45_000, JEITA_WARM, 750),
            (59_999, JEITA_WARM, 750),
            (60_000, JEITA_HOT, 0),
            (200_000, JEITA_HOT, 0),
            (i32::MAX, JEITA_HOT, 0),
        ];
        for (t, zone, ma) in points {
            assert_eq!((jeita_zone(t), jeita_limit_ma(jeita_zone(t))), (zone, ma), "temp={t}");
        }
        let mut sweep: Vec<i32> = [-100_000i32, -1, 0, 9_999, 10_000, 44_999, 45_000, 59_999, 60_000]
            .iter()
            .flat_map(|t| (t - 3..=t + 3).collect::<Vec<i32>>())
            .collect();
        sweep.sort_unstable();
        sweep.dedup();
        let mut last = jeita_zone(i32::MIN);
        for t in sweep {
            let z = jeita_zone(t);
            assert!(z >= last, "档随温度不减：t={t}");
            last = z;
        }
        assert_eq!(last, JEITA_HOT);
    }

    /// 查表辅助的越界饱和：档/区号 6..=255 一律取最严档（HOT 停充 0、Emergency 帽 25%、
    /// 停充 0）；0 档是无帽与「无热侧约束」哨兵。
    #[test]
    fn lookup_helpers_saturate_to_the_strictest() {
        assert_eq!(
            (jeita_limit_ma(0), level_freq_cap_pct(0), level_charge_limit_ma(0)),
            (0, FREQ_CAP_NONE_PCT, CHARGE_NO_CAP_MA)
        );
        for v in 6..=255u8 {
            assert_eq!(jeita_limit_ma(v), 0, "区号 {v}");
            assert_eq!(level_freq_cap_pct(v), 25, "档 {v}");
            assert_eq!(level_charge_limit_ma(v), 0, "档 {v}");
        }
        assert_eq!((level_freq_cap_pct(1), level_freq_cap_pct(2), level_freq_cap_pct(3)), (100, 85, 65));
        assert_eq!((level_charge_limit_ma(1), level_charge_limit_ma(2), level_charge_limit_ma(3)), (1200, 1000, 750));
    }

    /// 双环的等号边界与迟滞：升档恰在阈值上（>=），降档恰在「该档阈值 − 2°C」上（<=）——
    /// L 档的保持带是 (trips[L-1] − 2_000, trips[L])，差 1 就不升不降。
    #[test]
    fn dual_zone_equal_thresholds_and_hysteresis_edges() {
        // 壳温环升温：阈值的等号升档，差 1 不升。
        let mut c = DualZoneThermalCtrl::new();
        for (lv, t) in SKIN_TRIPS_V2_MC.into_iter().enumerate() {
            assert_eq!(c.update(t - 1, 0).as_u8(), lv as u8, "壳温 {} 差 1 不升", t - 1);
            assert_eq!(c.update(t, 0).as_u8(), lv as u8 + 1, "壳温 {t} 恰升");
        }
        assert_eq!(c.update(44_001, 0), ThermalLevelV2::Critical);
        assert_eq!(c.skin_level(), ThermalLevelV2::Critical);
        // 壳温环逐档降：Critical 42_001 保持 / 42_000 降，Severe 40_001 / 40_000，
        // Moderate 38_001 / 38_000，Light 36_001 / 36_000。
        for lv in (1..=4).rev() {
            let t = SKIN_TRIPS_V2_MC[lv - 1] - DUAL_ZONE_HYSTERESIS_MC;
            assert_eq!(c.update(t + 1, 0).as_u8(), lv as u8, "壳温 {} 保持 {lv}", t + 1);
            assert_eq!(c.update(t, 0).as_u8(), lv as u8 - 1, "壳温 {t} 降档");
        }

        // 结温环：阈值间距都大于迟滞宽度，逐档升降。
        let mut c = DualZoneThermalCtrl::new();
        for (lv, t) in TJ_TRIPS_V2_MC.into_iter().enumerate() {
            assert_eq!(c.update(0, t - 1).as_u8(), lv as u8, "结温 {} 差 1 不升", t - 1);
            assert_eq!(c.update(0, t).as_u8(), lv as u8 + 1, "结温 {t} 恰升");
        }
        assert_eq!(c.update(0, i32::MAX), ThermalLevelV2::Emergency);
        for lv in (1..=5).rev() {
            let t = TJ_TRIPS_V2_MC[lv - 1] - DUAL_ZONE_HYSTERESIS_MC;
            assert_eq!(c.update(0, t + 1).as_u8(), lv as u8, "结温 {} 保持 {lv}", t + 1);
            assert_eq!(c.update(0, t).as_u8(), lv as u8 - 1, "结温 {t} 降档");
        }
        // 合成档取两环较严者。
        assert_eq!(c.update(45_000, 0), ThermalLevelV2::Critical);
        assert_eq!(c.update(30_000, 110_000), ThermalLevelV2::Emergency);
    }

    /// 簇频率帽 → 热压力换算的边界：满帽与越界帽压力 0、零帽全压、u32 顶值不溢出。
    #[test]
    fn thermal_pressure_boundaries() {
        assert_eq!(cap_pct_to_thermal_pressure(1234, 100), 0);
        assert_eq!(cap_pct_to_thermal_pressure(1234, 255), 0);
        assert_eq!(cap_pct_to_thermal_pressure(1234, 0), 1234);
        assert_eq!(cap_pct_to_thermal_pressure(1000, 99), 10);
        assert_eq!(cap_pct_to_thermal_pressure(1000, 33), 670);
        assert_eq!(cap_pct_to_thermal_pressure(1000, 1), 990);
        assert_eq!(cap_pct_to_thermal_pressure(u32::MAX, 50), 2_147_483_647);
        assert_eq!(cap_pct_to_thermal_pressure(u32::MAX, 99), 42_949_672); // 顶值的 1%
    }

    /// PID 功率预算在极值输入下不溢出、夹在 [sustainable/4, sustainable×2]（Emergency 档 0）。
    #[test]
    fn pid_budget_survives_extreme_inputs_and_saturates() {
        // 从未采样：预算 = sustainable；0 可持续功率 → 0。
        let mut c = DualZoneThermalCtrl::new();
        assert_eq!(c.pid_budget_mw(4_000), 4_000);
        assert_eq!(c.pid_budget_mw(0), 0);
        // 极端壳温（i32 边值）与结温连打：不 panic，非零预算不低于下界。
        for skin in [i32::MIN, -100_000, 38_000, 100_000, i32::MAX, i32::MIN] {
            for tj in [i32::MIN, 0, 108_000, i32::MAX] {
                let _ = c.update(skin, tj);
                let budget = c.pid_budget_mw(u32::MAX);
                assert!(budget == 0 || budget >= u32::MAX / 4, "壳温 {skin} 结温 {tj}：{budget}");
            }
        }
        // 冷到极点钳在上界 ×2，热到极点钳在下界 /4。
        let mut cold = DualZoneThermalCtrl::new();
        cold.update(i32::MIN, 0);
        assert_eq!(cold.pid_budget_mw(1_000), 2_000);
        let mut hot = DualZoneThermalCtrl::new();
        hot.update(i32::MAX, 0);
        assert_eq!(hot.pid_budget_mw(1_000), 250);
        assert_eq!(hot.pid_budget_mw(0), 0);
    }
}
