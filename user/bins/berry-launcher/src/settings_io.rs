//! settings_io —— 设置页数据面（波3-件⑤c：BOOT.JSN / SETTINGS.JSN
//! 持久键）。
//!
//! 责任：设置页两持久文件的 canonical 读写——I/O 半程走
//! **`appshell::conf`**（单簇 ≤2048B 近原子写：open(O_WRONLY|O_CREAT)
//! → write 循环 → **close 即 commit**（TRUNC(游标) 两段式，bsh
//! `put_file` 同款）——SA 件⑦ f016aa99a 落地后即时切换，mandate 首选
//! 项「appshell::conf 同款」兑现；schema 面（canonical 编解码）2026-12-08
//! 起住 berry-appshell 的 `settings`，默认值回退留本模块）。
//!
//! - **BOOT.JSN**：boot 模式默认键（波3 设计 §1「boot 模式默认持久键」
//!   / §7 验收句「Toggle 切 verbose → FAT 落 BOOT.JSN」）。canonical
//!   字节两形：`{"boot":"splash"}`（17B，默认档——图形 splash 相）/
//!   `{"boot":"verbose"}`（18B——串口滚屏相；16B/17B 为初稿笔误，波3a
//!   验收修正）。宿主消费面 = berry CLI `--boot-mode` 缺席时的数据盘
//!   默认读回（波1 合入方；FAT12 宿主读回复用 tools/gui8-smoke.py
//!   `Fat12Volume.read_file` 先例——2026-11-15 审查建议 c）。
//! - **SETTINGS.JSN**：其余设置项真存（设置页 Toggle/Seg/Slider 的真值
//!   面）。canonical 字节单形（键序字典序固定、无空白）：
//!   `{"anim":1,"theme":0,"volume":500}`——`anim` 0/1 = 动画开关、
//!   `theme` 0/1 = light/dark、`volume` 0..=1000 permille。
//!
//! 读语义（与 layout_io 三约束同族但**不重写自愈**）：缺席 = 默认值
//! 零打印（首 boot 常态）；坏件/I-O 错 = eprintln 诊断 + 内存默认值
//! （写失败非致命同律——下一次 save 全量覆写即自愈，不额外造写流量）。
//!
//! 冻结相零扰动：`fs_h()==0` → 读 = 默认直返零 RPC，写 = 静默跳过
//! （bsh 手跑/冻结相 extras 面——layout_io 同款结构性早退）。
//!
//! v1 诚实边界：boot 键只影响**下次 reboot** 的宿主默认（本 boot 相
//! 不可逆——splash/verbose 是 boot 早期链）；设置项的真值消费面
//! （theme 全局换肤 / anim 帧率档 / volume 真混音）挂后续波，本波只
//! 立「真存真读」数据面 + 控件真值反映。

use berry_appshell::conf::{read_key, write_key, ConfKey, ReadOutcome as ConfRead};
use crate::gifts::fs_h;

/// boot 模式默认键（8.3 大写——fsmgr 单 FAT 卷根；单簇帽 2048 同
/// layout_io `LAYOUT_BYTES_MAX` 纪律）。
const BOOT_KEY: ConfKey = ConfKey { path: b"BOOT.JSN\0", cap: 2048 };
/// 设置项键。
const SETTINGS_KEY: ConfKey = ConfKey { path: b"SETTINGS.JSN\0", cap: 2048 };
/// 设置应用的持久文件（十键 canonical 形，单源在 `berry-prefs`）。
const APP_SETTINGS_KEY: ConfKey = ConfKey { path: b"SETTINGS.CFG\0", cap: 2048 };

/// 读设置应用的十键配置（单源在 `berry-prefs`）：只在启动器 init 调一次（运行环不碰 fs，
/// 变更由设置应用经输入通道 HOST_NOTIFY_LOCALE / HOST_NOTIFY_RECENTS 实时报来）。
/// 缺席或坏件回出厂默认；旧五/六键形（带分钟偏移）经 `region_for_offset` 折成偏移相同的地区。
/// 返 `(State, pristine)`：`pristine = true` 当且仅当**设置文件缺席**（`ConfRead` 非 Bytes）——
/// 形态缺省（G5 §2.10）只在这时生效；文件在（哪怕解析失败/缺键）一律当用户态，不动 recents。
pub fn load_prefs(now_unix: i64) -> (berry_prefs::State, bool) {
    match read_key(&APP_SETTINGS_KEY) {
        ConfRead::Bytes(b) => {
            if let Some(st) = berry_prefs::parse(&b) {
                return (st, false);
            }
            if let Some((mut st, tz)) = berry_prefs::parse_legacy(&b) {
                if let Some(r) = tz.and_then(|m| berry_prefs::region_for_offset(m, now_unix)) {
                    st.region = r;
                }
                return (st, false);
            }
            (berry_prefs::State::default_state(), false)
        }
        _ => (berry_prefs::State::default_state(), true),
    }
}

/// boot 模式默认键读（main 建树单次调用——设置页 Toggle 初值真源）。
/// 缺席 = Splash 默认（波1：图形模式为默认形态）；坏件 = 诊断 + 默认。
pub fn load_boot() -> BootMode {
    if fs_h() == 0 {
        return BootMode::Splash; // 冻结相：零 RPC 默认直返
    }
    match read_key(&BOOT_KEY) {
        ConfRead::Bytes(b) => parse_boot(&b),
        ConfRead::Absent => BootMode::Splash,
        ConfRead::Oversize(n) => {
            elog!("launcher: boot key too big {n} -- default splash");
            BootMode::Splash
        }
        ConfRead::Failed(e) => {
            elog!("launcher: boot key read errno={e} -- default splash");
            BootMode::Splash
        }
    }
}

/// boot 模式写（设置页 Toggle 翻转即落——canonical 单簇原子写）。
/// 写失败非致命（eprintln 后返回 false，控件态照翻——真值下次再追）。
pub fn save_boot(mode: BootMode) -> bool {
    if fs_h() == 0 {
        return false; // 冻结相：无持久面，静默
    }
    let doc = mode.canonical();
    match write_key(&BOOT_KEY, &doc[..mode.canonical_len()]) {
        Ok(()) => true,
        Err(e) => {
            elog!("launcher: boot key write errno={e}");
            false
        }
    }
}

/// 设置项读（main 建树单次调用——设置页控件初值真源）。
pub fn load_settings() -> Settings {
    if fs_h() == 0 {
        return Settings::default();
    }
    match read_key(&SETTINGS_KEY) {
        ConfRead::Bytes(b) => parse_settings(&b),
        ConfRead::Absent => Settings::default(),
        ConfRead::Oversize(n) => {
            elog!("launcher: settings too big {n} -- defaults");
            Settings::default()
        }
        ConfRead::Failed(e) => {
            elog!("launcher: settings read errno={e} -- defaults");
            Settings::default()
        }
    }
}

/// 设置项写（控件变更即落——canonical 单簇原子写；失败非致命）。
pub fn save_settings(s: &Settings) -> bool {
    if fs_h() == 0 {
        return false;
    }
    let doc = s.canonical();
    match write_key(&SETTINGS_KEY, &doc[..s.canonical_len()]) {
        Ok(()) => true,
        Err(e) => {
            elog!("launcher: settings write errno={e}");
            false
        }
    }
}

pub use berry_appshell::settings::{parse_boot, parse_settings, BootMode, Settings};
