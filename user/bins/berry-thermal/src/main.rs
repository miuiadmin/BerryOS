//! berry-thermal —— 热治理常驻服务壳（骨架；ADR #66 L1，`docs/架构决策.md`
//! 决策总表 #66 行）。仲裁引擎全在 lib（`src/lib.rs`，host 单测盖）；本壳只做
//! main 循环骨架——**输入订阅/三类输出写面全部留窗**，未接线相 = 永静默
//! park（被拉起也不产出动作、不写任何帽/票/发布位）。
//!
//! ## 挂接留窗（接线刀逐件补，本刀零碰）
//!
//! 1. **常驻预拉半窗**：装配半边已挂（CP-08 装配件：rootfs 条目 +
//!    build-user PM 段〔--features wired 落 musl 链〕）；**svcmgr 预拉
//!    arm 留窗**——svcmgr 平像满载（.bss 终点 0x1dff0 距内核钉位
//!    .pager_entry@0x1e000 仅 0x10，arm 最小面装不进，链接期 loud 炸响
//!    实证；证据全文 = berry-power main.rs 窗 1），svcmgr 扩容刀挂 arm
//!    补消费（表位/门控/spawn 形态照 simbattery 先例：表项在席 = 门开
//!    相）。rootfs 在册未被拉起 = 零消费零行为变化。
//! 2. **输入面留窗**：驱动自报 trips 订阅（中断 trip 优先 + 轮询兜底，
//!    ADR #66 ①）——tick 组装 = pwproto `ThermalSnapshot`（DEV_THERMAL）→
//!    `Tick`（sensor_id 由通道端点位显式化）；电池温取电池驱动自报
//!    （`BatterySnapshot::temp_mc` 同源）。**F2 终裁（04 号复核 §6-4）：
//!    sim 流按设备分端——`DEV_THERMAL` 帧归本服务**（Tick 组装订阅面；
//!    `DEV_BATTERY` 归 simbattery、`DEV_MODEM` 归 berry-power 遥测——双
//!    消费者分帧错乱的裁决答案；分端执法归通道拓扑接线刀）。
//! 3. **输出① 频率帽请求留窗**：写面 = berry-power 内核聚合点取 min（帽不
//!    新开通道，#66 ②）——聚合点未建（三大接缝之二本体缺位），本壳不写。
//! 4. **输出② 充电限流票留窗**：P11 电流版票 IPC（chargerd 仲裁，#66 ⑤）
//!    ——chargerd 未建。**票面 mA = F1 终裁单位**（04 号复核 §6-3）；线面
//!    若持 #68 `limit_pct` 冻结形，经 berry-power 侧设计容量兼容桥
//!    （`user/bins/berry-power/src/charge.rs` `pct_of_ma`/`ma_of_pct`）换算，
//!    协议升版携 mA 直传（升版改口锚）。
//! 5. **输出③ thermal_level 发布留窗**：只读+订阅两口（PM-15 §4 草案
//!    `berry_thermal_level`/`berry_thermal_subscribe` 形，berry-sys 服务
//!    客户端包装）。
//! 6. **失败安全留窗**：「热服务亡→帽保持」的执法位 = berry-power 聚合点
//!    （last-writer 保持）；本壳以 lib `hold_outputs`/`OutputLatch` 表达契约
//!    （消费侧语义），critical 关机短链在内核、独立于本服务存活。
//! 7. **遥测环留窗**：档位迁移/帽变化进 THERM 臂（PM-07 §4-7 smoke 断言
//!    四件套挂此窗）。
//!
//! 自检：起机一拍 nominal 契约自证（引擎活面）——失败 = 单行诊断 + park
//! （拒绝起，安全侧 loud；标记纪律：无 smoke 契约不打标记）。

use berry_sys::{berry_clock_read, berry_thread_sleep, berry_thread_yield, CLOCK_MONOTONIC};
use berry_thermal::{
    Engine, OutputLatch, Tick, SensorInput, LEVEL_NOMINAL,
};

/// 自检 nominal 温（25 °C 毫摄氏，JEITA NORMAL 区内）。
const SELF_TEMP_MC: i32 = 25_000;
/// 无 trip 传感面（自检用：nominal 必达）。
const SELF_NO_TRIPS: [berry_thermal::ThermalTrip; 0] = [];
/// 稳态低唤醒监督节拍（1 s = 1_000_000_000 ns）。
const POLL_INTERVAL_NS: u64 = 1_000_000_000;

fn main() {
    let mut engine = Engine::new();
    let mut latch = OutputLatch::new();
    boot_selfcheck(&mut engine, &mut latch);
    let mut last_level = latch.current().map(|v| v.thermal_level);
    // Software arbitration only. No measured temperature is claimed here.
    if std::env::args().nth(1).as_deref() == Some("--boot-ack") {
        let h = berry_libc::io::stdin_h();
        let ready = u8::from(last_level.is_some() && berry_clock_read(CLOCK_MONOTONIC, &mut 0) == 0);
        let _ = berry_sys::berry_channel_send(h, &ready, 1, core::ptr::null(), 0);
        let _ = berry_sys::berry_handle_close(h);
    }

    loop {
        // 1 s 稳态低唤醒监督节拍：读单调钟并按绝对 deadline 睡眠。
        // 读钟或睡眠出现瞬态错误时绝不 panic 亦不忙等，保持上一拍安全裁决。
        let mut now: u64 = 0;
        if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
            let _ = latch.hold_on_failure();
            berry_thread_yield();
            continue;
        }
        if berry_thread_sleep(now.saturating_add(POLL_INTERVAL_NS)) != 0 {
            let _ = latch.hold_on_failure();
            berry_thread_yield();
            continue;
        }

        // 【留窗 2·输入面】DEV_THERMAL 通道接线前以基线传感面组装 Tick；
        // 后续接线只需替换为真实通道快照并保留同套 evaluate + commit 路径。
        // 【留窗 3/4/5·输出面】verdict.freq_cap_pct / charge_limit_ma / thermal_level。
        let sensors = [SensorInput {
            sensor_id: 0,
            kind: berry_thermal::THERMAL_KIND_REAL,
            temp_mc: SELF_TEMP_MC,
            trips: &SELF_NO_TRIPS,
        }];
        let tick = Tick {
            sensors: &sensors,
            battery_temp_mc: SELF_TEMP_MC,
        };
        let eval = engine.evaluate(&tick);
        let verdict = latch.commit(eval);
        if eval.is_err() {
            // 坏输入/瞬态错：OutputLatch::commit(Err) 已保持上一拍安全裁决（不松帽）。
            let _ = latch.hold_on_failure();
            continue;
        }
        if let Some(v) = verdict {
            if last_level != Some(v.thermal_level) {
                last_level = Some(v.thermal_level);
                eprintln!(
                    "berry-thermal: level={} cap={}pct chg={}ma",
                    v.thermal_level, v.freq_cap_pct, v.charge_limit_ma
                );
            }
        }
    }
}

/// 起机契约自证：nominal 输入一拍过引擎，必得 nominal 档 + 无帽 + 全速充电
/// 档（JEITA NORMAL）；过检即把 nominal 裁决落锁（锁存器起始态 = nominal，
/// 非 None——服务在册即有基线输出）。失败 = 服务拒绝起（park + 单行诊断）
/// ——仲裁面坏了的热服务不该活着（安全侧）。
fn boot_selfcheck(engine: &mut Engine, latch: &mut OutputLatch) {
    let sensors = [SensorInput {
        sensor_id: 0,
        kind: berry_thermal::THERMAL_KIND_REAL,
        temp_mc: SELF_TEMP_MC,
        trips: &SELF_NO_TRIPS,
    }];
    let tick = Tick { sensors: &sensors, battery_temp_mc: SELF_TEMP_MC };
    let ok = match engine.evaluate(&tick) {
        Ok(v) => {
            let nominal_ma = berry_thermal::JEITA_TABLE
                [berry_thermal::JEITA_NORMAL as usize]
                .2;
            let pass = v.thermal_level == LEVEL_NOMINAL
                && v.freq_cap_pct == berry_thermal::FREQ_CAP_NONE_PCT
                && v.charge_limit_ma == nominal_ma;
            if pass {
                latch.commit(Ok(v)); // 基线落锁（留窗·仲裁路径的首拍）
            }
            pass
        }
        Err(_) => false,
    };
    if !ok {
        eprintln!("berry-thermal: selfcheck failed");
        berry_libc::park();
    }
}
