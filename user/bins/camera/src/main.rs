//! camera —— 波 4 第五件真 GUI 应用（CAMERA appstub 秒退壳替换；
//! `.agents/plans/2026-11-15-波4预制应用翻新实施设计.md` §2.5，侦察/
//! 对账底册 = worktree 根 `W4-RECON.md`）。
//!
//! **页面树**（单窗全幅取景——v1 全幅窗近似，W4-RECON §四）：
//!
//! - 取景器：全幅 Image（程序化模拟景——渐变天 + 落日/山影/流云（后置）
//!   或室内渐变 + 面盘 + 波克光斑（前置），`IconSource` 真供件、帧节拍
//!   微动 = slab 重生成 + `invalidate`）+ 三分网格线（取景辅助线 = 纯
//!   装饰 Rect，非卡片拼装）。
//! - 顶行控制带：`pattern::icon_button`(Flash) + 标题行 "Flash Auto/
//!   Off"；`pattern::icon_button`(Front/Back) + 标题行 "Back/Front"——
//!   切换即时重生成模拟景（补光提升/母题换景）。
//! - 底行控制带：大圆快门（168px 程序化白环 Image + 200px 外扩按压
//!   暗框 chip）+ 瞬态行 "Saved n"（2s 帧循环节拍自撤）。
//!
//! **铁律执法**：按压 = 引擎 `set_press_map`（`PRESSED_BG` 单源换底——
//! v1 无 alpha 通道，呈现为控件四周暗框；0.95 缩放档未落，见模块尾
//! 「v1 降解」）；控制钮 = `pattern::icon_button` 配方；骨架 =
//! `pattern::stack`/`spacer`——应用零手写 press 字面量、零手拼 Rect 卡片；
//! **全屏白 Rect = 设计稿 §2.5 明载的快门白闪特效**（单帧、非拼卡、
//! 不走 press/遮罩/圆角三禁区）；文案全 ASCII（词汇表 Camera 域：
//! Flash/Auto/Off/Front/Back/Saved）。
//!
//! **链形态** = settings/photos crate 镜像（W4-RECON §1 先例）：wm 门控
//!（本 app 带 fs 词 → wm 礼物落 extras[2]，经同槽访问器
//! `berry_libc::io::wm_present_h` 取用；0 = 无 GUI 礼物 → 一行诊断 +
//! 非零退出）→ WM_GETINFO → present 三部曲 → 帧 VMO 三连 →
//! INPUT_POLL 批拉 + `pump_input`（referee + press_react/widget_react
//! 同拍）→ MsgBuf 消费（快门 Click/DragEnd 暗框复位）→ `take_events`
//!（Flash/Flip 切换）→ `render_frame` damage 驱动零空转。RPC 半程族
//!（`rpc_send`/`rpc_recv`/`rpc`）与 `input_arm` 均
//! launcher/settings/photos 同形拷贝。
//!
//! **持久化**：CAMERA.JSN（FAT 数据盘根，`launcher layout_io` 食谱自实现
//! ——appshell::conf 未落，W4-RECON §四降解）：`{"schema":1,"count":n,
//! "last":t}` 快门计数 + 最近时戳 ≤64B 单簇近原子；三约束纪律继承
//!（缺席回默认 + 坏读自愈回写 + 写失败非致命 eprintln 常驻不死）；
//! `fs_h()==0` 结构性早退零 RPC。诚实边界：无传感器——取景器为程序化
//! 模拟景、快门不产图档（BYI 编码器 + 卷容量预算挂 v2）；Flash Auto
//! 无闪光硬件 → 呈现为模拟景补光提升 + 快门白闪节拍面。
//!
//! **v1 降解**（3b/波 2 未落面的就地替代，全清单见 W4-IMPL-CAMERA.md）：
//! 无 `WM_CREATE_F_IMMERSIVE` → 单窗全幅近似（surface 全幅取景常驻，
//! 无状态栏隐藏/避让/回显语义）；无 wm back 路由 → 单页应用无退出路径
//!（settings 先例同形，fail = eprintln + 非零退出，崩溃监督归
//! svcmgr）；Toast 未落 → 瞬态行 Saved n（帧循环节拍 2s 自撤）；theme
//! 样式族（card_style/oh_press_bg/OH_PRESS_SCALE_MIDDLE_PERMIL=950）
//! 未落 → 引擎 press_map 等价面（`PRESSED_BG` 换底）。

mod shutter;

use berry_gfx::cmd::Color;
use berry_gfx::font::FontSize;
use berry_sdk::app_entry;
use berry_sdk::gui::session::{AppConfig, FramePass, InputPoll, UiSession, CHECK_PERIOD_NS, EXIT_FAIL, EXIT_WINDOW_GONE};
use berry_sdk::gui::session::{exit, now, Poll};
use berry_sdk::gui::SharedPixels;
use berry_sdk::storage::{Storage, StorageErr};
use berry_ui::desc::{
    ColProps, ImageProps, Msg, NodeId, Props, RectProps, RowProps, TextBuf, TextProps, TextStyle,
    ViewKind, ViewSpec,
};
use berry_ui::layout::CrossAlign;
use berry_ui::pattern::{self, TOPBAR_H};
use berry_ui::theme::{Theme, Tokens};
use berry_ui::{metrics, UiError, UiMain, ROLE_BUTTON, ROLE_IMAGE, ROLE_TEXT};


/// 默认 vsync 周期（60Hz；present GETINFO 无周期域——launcher 同值）。
const VSYNC_NS: u64 = 16_666_666;

/// IDLE 稳态等待帽（S1 判词：Idle 相撤定时器 → 10s 周期兜底醒；本应用
/// 取景微动常驻 → 实际等待恒 ≤ MOTION_STEP_NS）。
const IDLE_CAP_NS: u64 = 10 * 1_000_000_000;

/// glyph scratch 容量（堆置——paint 对超容 run 截断尾字形；本应用文案
/// 面（标题行/瞬态行）≤16 字形富余）。
const SCRATCH_GLYPHS: usize = 256;

// —— 应用几何（px @3x；pattern 常量族之外的拟定位，单源本块）——
// big 档（OH 1080×1920）与紧凑档（800×600 横屏一类的 512 行视口）各一组；
// 取用见 `cam_metrics`。紧凑档不沿用 big 档的像素高：两条控制带按 big 档
// 的 168 + 264 行在 512 行视口里只给取景器留 80 行。
/// 控制带水平留白（big 16vp / 紧凑 8vp）。
const SIDE_PAD: u32 = 48;
const SIDE_PAD_COMPACT: u32 = 24;
/// 底行控制带高（big：快门外扩按压框 200 + 上下各 32；紧凑：按压框 88 +
/// 上下各 12）。
const BOTBAR_H: u32 = 264;
const BOTBAR_H_COMPACT: u32 = 112;
/// 快门钮边长（big 56vp 白环 / 紧凑 24vp）。
const SHUTTER_SZ: u32 = 168;
const SHUTTER_SZ_COMPACT: u32 = 72;
/// 快门按压暗框外扩边长（快门外 16px / 8px 暗框带 = 按压可见域）。
const SHUTTER_MASK_SZ: u32 = 200;
const SHUTTER_MASK_SZ_COMPACT: u32 = 88;
/// 三分网格线厚（px）。
const GRID_T: u32 = 2;
/// 瞬态行与快门间缝（big 16vp / 紧凑 8vp）。
const SAVED_GAP: u32 = 48;
const SAVED_GAP_COMPACT: u32 = 24;
/// Flash 标题定宽列（最长 "Flash Auto" 10 字 × S16x32 字格）。
const FLASH_CAP_W: u32 = 160;
/// Front/Back 标题定宽列（最长 "Front" 5 字 × S16x32 字格）。
const FLIP_CAP_W: u32 = 80;
/// 瞬态行定宽列（big："Saved " + 6 位计数 = 12 字 × S24x48 字格；紧凑：
/// 同文案 × S16x32 字格——数字进位不推快门位、超 6 位域不溢列）。
const SAVED_W: u32 = 288;
const SAVED_W_COMPACT: u32 = 160;

/// 档位几何（建窗后按档定一次，应用生命周期内不变——有效矩形不变是
/// berry-appwin 的前提；档位按显示尺寸判 `AppWin::big_tier`，不按视口）：
/// 顶带 = Fab 56 + 钮缝 + 标题行 32；big 档再各留上下余量到 `TOPBAR_H`。
#[derive(Clone, Copy)]
struct CamMetrics {
    band_t_h: u32,
    band_b_h: u32,
    shutter_sz: u32,
    shutter_mask_sz: u32,
    side_pad: u32,
    saved_gap: u32,
    saved_w: u32,
    /// 钮栈内圆钮与标题行的间距。
    btn_gap: u32,
    saved_size: FontSize,
}

fn cam_metrics(big: bool) -> CamMetrics {
    if big {
        CamMetrics {
            band_t_h: TOPBAR_H,
            band_b_h: BOTBAR_H,
            shutter_sz: SHUTTER_SZ,
            shutter_mask_sz: SHUTTER_MASK_SZ,
            side_pad: SIDE_PAD,
            saved_gap: SAVED_GAP,
            saved_w: SAVED_W,
            btn_gap: 24,
            saved_size: FontSize::S24x48,
        }
    } else {
        CamMetrics {
            band_t_h: 56 + 16 + 32,
            band_b_h: BOTBAR_H_COMPACT,
            shutter_sz: SHUTTER_SZ_COMPACT,
            shutter_mask_sz: SHUTTER_MASK_SZ_COMPACT,
            side_pad: SIDE_PAD_COMPACT,
            saved_gap: SAVED_GAP_COMPACT,
            saved_w: SAVED_W_COMPACT,
            btn_gap: 16,
            saved_size: FontSize::S16x32,
        }
    }
}

// —— 拍拍节拍（帧循环 app 侧定时——引擎无通用 timer 面，deadline 自管）——
/// 取景微动步进（~10fps：模拟景重生成 + invalidate；活取景器常驻 redraw
/// 是取景器语义本义，功耗面如实记账见报告）。
const MOTION_STEP_NS: u64 = 100 * 1_000_000;
/// 取景节拍抖动半幅：每拍在步进上叠加 [-本值, +本值) 的伪随机偏移。固定
/// 100ms 的帧周期与让位方（启动器 pump）的 100ms 重试步进同频——重试相位
/// 相对本应用的帧循环不动，连续落在两次提交之间让不出仲裁的锁相形上。
/// 帧间空隙量到约 93 毫秒，让步的缺口不在空隙长短而在节拍与外界重试
/// 同频；抖动是纵深防御，仲裁侧的结构性解在 gui-wmd 的让位队列。
const MOTION_JITTER_NS: u64 = 12 * 1_000_000;
/// 瞬态行 Saved n 驻留（设计稿 §2.5「2s」直录）。
const SAVED_NS: u64 = 2 * 1_000_000_000;

// —— 事件 ID 面（props on_tap 携载——take_events 消费锚；快门走
//    Msg::Click 路由（Image 非 widget，photos 缩略格同形））——
const EV_FLASH: u32 = 1;
const EV_FLIP: u32 = 2;

/// 闪光与前后摄翻转两个圆钮的图标号：界面库约定域的闪电与翻转箭头（圆钮按图标号
/// 从系统符号包取符号画在圆心；取景与快门是另一路的资源号，不在这个域里）。
const ICON_FLASH: u32 = pattern::icons::FLASH as u32;
const ICON_FLIP: u32 = pattern::icons::FLIP as u32;

// —— 程序化供件面（零资产增量——设计稿 §3.3「取景器全部程序化生成」）——
/// 取景模拟景资源 id（ImageProps res 域；避开 pattern::icons 约定域）。
const SCENE_ID: u16 = 0x2200;
/// 快门白环资源 id。
const SHUTTER_ID: u16 = 0x2201;
/// 模拟景内在分辨率（9:16 竖档；全幅显示经 SmoothArgb 双线性上采样
/// ——壁纸/样张同律；230,400 px 重生成 ~10fps 纯整数算术轻担）。
const SCENE_W: u32 = 360;
const SCENE_H: u32 = 640;
const SCENE_PX: usize = SCENE_W as usize * SCENE_H as usize;

/// RGB 三元组。
type Rgb = [u8; 3];

/// 双色整数插值（`t` 0..=256——Q8 定点，无浮点；photos 同形）。
fn lerp3(a: Rgb, b: Rgb, t: i32) -> Rgb {
    [
        (a[0] as i32 + (b[0] as i32 - a[0] as i32) * t / 256) as u8,
        (a[1] as i32 + (b[1] as i32 - a[1] as i32) * t / 256) as u8,
        (a[2] as i32 + (b[2] as i32 - a[2] as i32) * t / 256) as u8,
    ]
}

/// ARGB 打包（0xAARRGGBB——launcher wallpaper/photos 同字节序）。
fn pack(px: Rgb) -> u32 {
    0xFF00_0000 | ((px[0] as u32) << 16) | ((px[1] as u32) << 8) | px[2] as u32
}

/// 节拍三角波（tick → -64..=64 居中——落日漂移/面盘浮动/波克升腾的
/// 确定性相位源，纯整数无浮点）。
fn tri_c(t: u64) -> i32 {
    let p = (t % 256) as i32;
    (if p < 128 { p } else { 256 - p }) - 64
}

// —— 模拟景色板（程序化确定性生成——深底亮面系；取景艺术面非
//    press/遮罩/圆角禁区值域）——
/// 后置（风景档）：天空顶/地平、落日、山影、地面、流云。
const SKY_TOP: Rgb = [0x14, 0x3E, 0x8C];
const SKY_HOR: Rgb = [0xA8, 0xC8, 0xF0];
const SUN: Rgb = [0xFF, 0xE2, 0x8A];
const MOUNT: Rgb = [0x21, 0x30, 0x46];
const GND_TOP: Rgb = [0x2E, 0x4A, 0x36];
const GND_BOT: Rgb = [0x1B, 0x2C, 0x22];
const CLOUD: Rgb = [0xF4, 0xF7, 0xFC];
/// 前置（自拍档）：室内渐变、面盘、波克光斑。
const FR_TOP: Rgb = [0x2C, 0x1B, 0x3E];
const FR_BOT: Rgb = [0x7C, 0x40, 0x5E];
const FACE: Rgb = [0xD8, 0xB4, 0x96];
const BOKEH: Rgb = [0xFF, 0xDF, 0xA8];
/// 补光提升目标色（Flash Auto 档 = 模拟景预升 ~11%——无闪光硬件的
/// 可判等效面，诚实边界见模块头）。
const LIFT: Rgb = [0xFF, 0xFF, 0xFF];
const LIFT_T: i32 = 28;

/// 生成单帧取景模拟景（确定性纯整数：`(front, flash_auto, tick)` 唯一
/// 决定全像素——同参恒同帧；photos `gen_photo` 同律）。
fn gen_scene(front: bool, flash_auto: bool, tick: u64, out: &mut [u32]) {
    let w = SCENE_W as i32;
    let h = SCENE_H as i32;
    let tc = tri_c(tick);
    if !front {
        // 后置风景：渐变天 + 落日漂移 + 双山剪影 + 三流云 + 地面渐变。
        let horizon = h * 9 / 16;
        let (sx, sy, sr) = (w / 2 + tc * w / 512, h / 4, 26);
        // 山剪影参数：(峰尖 x, 峰尖 y, 半底宽)。
        let mounts: [(i32, i32, i32); 2] =
            [(w * 2 / 5, horizon - 110, 150), (w * 7 / 10, horizon - 70, 170)];
        // 流云参数：(中心 y, 半长, 步速, 相位基)。
        let clouds: [(i32, i32, u64, i32); 3] = [(56, 45, 2, 40), (120, 60, 3, 200), (190, 35, 1, 300)];
        for y in 0..h {
            for x in 0..w {
                let mut px = if y < horizon {
                    lerp3(SKY_TOP, SKY_HOR, y * 256 / horizon)
                } else {
                    lerp3(GND_TOP, GND_BOT, (y - horizon) * 256 / (h - horizon))
                };
                // 落日（先绘——山影随后覆盖下缘成剪影）。
                let (dx, dy) = (x - sx, y - sy);
                if dx * dx + dy * dy <= sr * sr {
                    px = SUN;
                }
                // 双山剪影（整数半平面族：|dx|·(底-峰) ≤ (y-峰)·半底宽）。
                for &(ax, ay, half) in &mounts {
                    if y >= ay && y <= horizon && (x - ax).abs() * (horizon - ay) <= (y - ay) * half {
                        px = MOUNT;
                    }
                }
                // 三流云（横向整数椭圆胶囊；x 随 tick 线性漂移回绕）。
                for &(cy, hw, spd, base) in &clouds {
                    let cdy = y - cy;
                    if cdy.abs() > 10 {
                        continue; // 早出：椭圆竖半径 10
                    }
                    let span = (w + hw) as u64;
                    let cx = ((base as u64 + tick * spd) % span) as i32 - hw;
                    let cdx = x - cx;
                    if cdx.abs() > hw {
                        continue;
                    }
                    if cdx * cdx * 100 + cdy * cdy * hw * hw <= hw * hw * 100 {
                        px = CLOUD;
                    }
                }
                if flash_auto {
                    px = lerp3(px, LIFT, LIFT_T);
                }
                out[(y * w + x) as usize] = pack(px);
            }
        }
    } else {
        // 前置自拍：室内渐变 + 面盘浮动（顶带暗化成发影）+ 八枚波克升腾。
        let (fcx, fcy, fr) = (w / 2, h * 2 / 5 + tc / 8, 90);
        for y in 0..h {
            for x in 0..w {
                let mut px = lerp3(FR_TOP, FR_BOT, y * 256 / h);
                // 波克光斑（先绘——面盘随后覆盖中心域）。
                for i in 0..8i32 {
                    let br = 4 + (i % 3) * 3;
                    let bx = (i * 53 + (tick * 2) as i32) % w;
                    let by = (i * 97 + h * 3 - (tick * 4) as i32).rem_euclid(h);
                    let (dx, dy) = (x - bx, y - by);
                    if dx * dx + dy * dy <= br * br {
                        px = BOKEH;
                    }
                }
                // 面盘（顶四分之一暗化带 = 发影层次）。
                let (dx, dy) = (x - fcx, y - fcy);
                if dx * dx + dy * dy <= fr * fr {
                    px = if dy < -fr / 2 { lerp3(FACE, [0x40, 0x28, 0x20], 96) } else { FACE };
                }
                if flash_auto {
                    px = lerp3(px, LIFT, LIFT_T);
                }
                out[(y * w + x) as usize] = pack(px);
            }
        }
    }
}

/// 取景/快门供件（berry-ui `IconSource` 真供件——launcher
/// `LauncherIcons`/photos `PhotoSource` 先例）：slab 启动期一次堆置；
/// 取景 slab 每拍重生成（读写不交叠——单线程主循环内严格先后序）。
struct CamSource {
    scene: SharedPixels,
    shutter: SharedPixels,
    shutter_sz: u32,
}

impl metrics::IconSource for CamSource {
    fn dims(&self, id: u16) -> Option<(u32, u32)> {
        match id {
            SCENE_ID => Some((SCENE_W, SCENE_H)),
            SHUTTER_ID => Some((self.shutter_sz, self.shutter_sz)),
            _ => None,
        }
    }

    fn pixels(&self, id: u16) -> Option<&[u32]> {
        match id {
            // SAFETY: 见 impl Sync 注——slab 终身有效、单线程先后序。
            SCENE_ID => Some(self.scene.get()),
            // SAFETY: 同上；快门 slab 按 `shutter_sz²` 堆置（main 一次成型）。
            SHUTTER_ID => {
                Some(self.shutter.get())
            }
            _ => None,
        }
    }

    /// 取景/快门 = 大面观感图——请求 SmoothArgb 双线性缩放（壁纸/样张
    /// 同律；快门 1:1 直载不受扰）。
    fn smooth_scale(&self, _id: u16) -> bool {
        true
    }
}

/// 重生成取景 slab（写侧半程——与 `CamSource::pixels` 读侧半程在帧循环
/// 内严格先后，见 Sync 注）。
fn scene_regen(front: bool, flash_auto: bool, tick: u64, scene: &SharedPixels) {
    scene.regen(|out| gen_scene(front, flash_auto, tick, out));
}

// —— CAMERA.JSN 持久化（launcher layout_io 食谱：三约束 + 单簇近原子 +
//    严格串行单 RPC 会话 + close 即 commit）——

/// 卷根持久化文件（8.3 大写——fsmgr 单 FAT 卷根；CWD 默认根）。
const JSN_PATH: &[u8] = b"CAMERA.JSN\0";

/// JSN 读写帽（合法形上界 59B（count u32 + last u64 满档）；>64 长读即坏）。
const JSN_MAX: usize = 64;

/// 快门持久态（计数 + 最近时戳——CLOCK_MONOTONIC ns，boot 期归零语义
/// 如实见报告）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CamState {
    count: u32,
    last: u64,
}

/// 尾接辅助（普通 fn——photos 同形）。
fn put(out: &mut [u8], k: &mut usize, s: &[u8]) {
    out[*k..*k + s.len()].copy_from_slice(s);
    *k += s.len();
}

/// 十进制尾接（u64 域；≤20 位——无格式化分配面）。
fn push_dec(out: &mut [u8], k: &mut usize, mut v: u64) {
    let mut tmp = [0u8; 20];
    let mut n = 0usize;
    loop {
        tmp[n] = b'0' + (v % 10) as u8;
        n += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    while n > 0 {
        n -= 1;
        out[*k] = tmp[n];
        *k += 1;
    }
}

/// 严格十进制解析（非空、全数字、无前导零、u64 域内——违者 None）。
fn dec_strict(b: &[u8]) -> Option<u64> {
    if b.is_empty() || b.len() > 20 {
        return None;
    }
    if b.len() > 1 && b[0] == b'0' {
        return None;
    }
    let mut v: u64 = 0;
    for &d in b {
        if !d.is_ascii_digit() {
            return None;
        }
        v = v.checked_mul(10)?.checked_add((d - b'0') as u64)?;
    }
    Some(v)
}

/// canonical 编码：`{"schema":1,"count":<u32>,"last":<u64>}`（≤59B）。
fn jsn_encode(c: &CamState, out: &mut [u8; JSN_MAX]) -> usize {
    let mut k = 0usize;
    put(out, &mut k, b"{\"schema\":1,\"count\":");
    push_dec(out, &mut k, c.count as u64);
    put(out, &mut k, b",\"last\":");
    push_dec(out, &mut k, c.last);
    put(out, &mut k, b"}");
    k
}

/// 严格解析（头/中/尾形与两十进制域任一不符 = None——调用方自愈重写）。
fn jsn_parse(b: &[u8]) -> Option<CamState> {
    const HEAD: &[u8] = b"{\"schema\":1,\"count\":";
    const MID: &[u8] = b",\"last\":";
    if b.len() < HEAD.len() + MID.len() + 3 {
        return None; // "0}"+ 至少 3 位尾
    }
    if &b[..HEAD.len()] != HEAD {
        return None;
    }
    let rest = &b[HEAD.len()..];
    let mi = rest.windows(MID.len()).position(|w| w == MID)?;
    let tail = &rest[mi + MID.len()..];
    if tail.last() != Some(&b'}') || tail.len() < 2 {
        return None;
    }
    let count = u32::try_from(dec_strict(&rest[..mi])?).ok()?;
    let last = dec_strict(&tail[..tail.len() - 1])?;
    Some(CamState { count, last })
}

/// 读结局（layout_io `ReadOutcome` 同形精简）。
enum JsnRead {
    Absent,
    Bytes([u8; JSN_MAX], usize),
    Bad(&'static str),
}

/// 全量读（经 SDK `Storage::read_all`，帽 JSN_MAX——超帽即 Bad；坏读自愈由调用方回写）。
fn jsn_read() -> JsnRead {
    match Storage::read_all(JSN_PATH, JSN_MAX) {
        Ok(v) => {
            let mut buf = [0u8; JSN_MAX];
            let n = v.len().min(JSN_MAX);
            buf[..n].copy_from_slice(&v[..n]);
            JsnRead::Bytes(buf, n)
        }
        Err(StorageErr::NotFound) => JsnRead::Absent,
        Err(StorageErr::TooLarge) => JsnRead::Bad("too big"),
        Err(_) => JsnRead::Bad("read errno"),
    }
}

/// 整写（经 SDK `Storage::write_all`；写失败非致命——调用方 eprintln 常驻不死）。
fn jsn_put(data: &[u8]) -> Result<(), StorageErr> {
    Storage::write_all(JSN_PATH, data)
}

/// 持久化收口（写失败非致命——eprintln 后照用内存值常驻不死）。
fn cam_save(c: &CamState) {
    if !Storage::available() {
        return; // 无 fs 词授权：结构性零 RPC（内存态照用）
    }
    let mut out = [0u8; JSN_MAX];
    let n = jsn_encode(c, &mut out);
    if let Err(e) = jsn_put(&out[..n]) {
        eprintln!("camera: jsn write {e:?}");
    }
}

/// 启动期读入（缺席/坏读自愈：回默认 + 重写；缺席常态零打印）。
fn cam_load() -> CamState {
    let d = CamState { count: 0, last: 0 };
    if !Storage::available() {
        return d;
    }
    match jsn_read() {
        JsnRead::Absent => {
            cam_save(&d);
            d
        }
        JsnRead::Bytes(b, n) => match jsn_parse(&b[..n]) {
            Some(c) => c,
            None => {
                eprintln!("camera: jsn bad -- default");
                cam_save(&d);
                d
            }
        },
        JsnRead::Bad(why) => {
            eprintln!("camera: jsn {why} -- default");
            cam_save(&d);
            d
        }
    }
}

// —— RPC 半程族（launcher/settings/photos 同形拷贝）——

/// 诊断 + 非零退出收口（app 常驻不被 reap；崩溃监督归 svcmgr
/// app_supervise 域，本进程不自救）。
fn fail(what: &str) -> ! {
    eprintln!("camera: {what}");
    // 非零退出（不 park）：svcmgr 收到非零码才打 `eco: app <ID> exit code`——失败在
    // 生产串口上可见，槽位随 reap 释放，已建的窗随 DETACH 对账销掉（契约 C4/C7）。
    exit(EXIT_FAIL)
}

/// 单节点 spec 构造（key=0——调和键路径挂账 v1.5）。
fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

/// Text 叶 spec（超 TEXT_INLINE=64B loud Err——本应用文案 ≤16B 域内）。
fn text_spec(text: &[u8], fg: Color, scale: FontSize) -> Result<ViewSpec, UiError> {
    Ok(vspec(
        ViewKind::Text,
        Props::Text(TextProps {
            style: TextStyle { fg, bg: None, scale, px_size: 0 },
            text: TextBuf::new(text)?,
        }),
    ))
}

/// 定尺寸 Rect spec（网格线/控制带底/白闪特效共用——非卡片拼装）。
fn rect_spec(bg: Color, w: u32, h: u32) -> ViewSpec {
    vspec(ViewKind::Rect, Props::Rect(RectProps { bg, w: Some(w), h: Some(h), radius: 0 }))
}

/// 应用运行态（建树一次落定；帧循环只换字/重生成/增删白闪节点）。
struct App {
    t: Tokens,
    cam: CamState,
    /// 取景档（false = 后置风景 / true = 前置自拍）。
    front: bool,
    /// 闪光档（true = Auto 补光预升 / false = Off）。
    flash_auto: bool,
    /// 根叠放（子 = [取景, 网格线, 顶带, 底带, (白闪)?]——后子盖上）。
    layers: NodeId,
    /// 取景器 Image（微动 invalidate 锚）。
    vf: NodeId,
    /// Flash 钮 Fab 锚。
    flash_btn: NodeId,
    /// Flash 钮按压 chip（press_map visual）。
    flash_chip: NodeId,
    /// Flash 标题行 Text。
    flash_cap: NodeId,
    /// Front/Back 钮 Fab 锚。
    flip_btn: NodeId,
    flip_chip: NodeId,
    flip_cap: NodeId,
    /// 瞬态行 "Saved n" Text。
    saved_text: NodeId,
    /// 瞬态行撤除时刻（0 = 隐藏）。
    saved_until: u64,
    /// 快门环 Image（Click 首锚）。
    shutter_img: NodeId,
    /// 快门内容 Col（Click 次锚）。
    shutter_col: NodeId,
    /// 快门外扩按压暗框（press_map visual + Click 三锚）。
    shutter_mask: NodeId,
    /// 档位几何（建树前按视口定一次）。
    m: CamMetrics,
    /// 全屏白闪节点（在席 = 本帧白闪；呈现后即撤）。
    flash_fx: Option<NodeId>,
    /// 取景 slab 裸指针（regen 写侧）。
    scene: &'static SharedPixels,
    /// 微动节拍计数（场景确定性相位源）。
    tick: u64,
    /// 下拍时刻（帧循环 deadline 面之一）。
    next_motion: u64,
}

impl App {
    /// 节点 → 按压 chip 映射（DragEnd 误触复位路由）。
    fn chip_of(&self, node: NodeId) -> Option<NodeId> {
        if node == self.flash_btn || node == self.flash_cap {
            Some(self.flash_chip)
        } else if node == self.flip_btn || node == self.flip_cap {
            Some(self.flip_chip)
        } else if node == self.shutter_img || node == self.shutter_col || node == self.shutter_mask {
            Some(self.shutter_mask)
        } else {
            None
        }
    }

    /// 快门命中判定（Click 三锚：环 Image / 内容 Col / 外扩框）。
    fn is_shutter(&self, node: NodeId) -> bool {
        node == self.shutter_img || node == self.shutter_col || node == self.shutter_mask
    }
}

/// "Saved n" 瞬态行文案（≤16B）。
fn saved_bytes(count: u32, out: &mut [u8]) -> usize {
    let mut k = 0usize;
    put(out, &mut k, b"Saved ");
    push_dec(out, &mut k, count as u64);
    k
}

/// press_map 整表登记（trigger = Fab/标题/快门三族锚 → visual = 按压
/// chip Rect；7 条 < PRESS_MAP_MAX=28；visual 全 Rect 过白名单——
/// PRESSED_BG 引擎单源，应用零 press 字面量）。
fn press_rebind(ui: &mut UiMain, app: &App) -> Result<(), UiError> {
    let e = [
        (app.flash_btn, app.flash_chip),
        (app.flash_cap, app.flash_chip),
        (app.flip_btn, app.flip_chip),
        (app.flip_cap, app.flip_chip),
        (app.shutter_img, app.shutter_mask),
        (app.shutter_col, app.shutter_mask),
        (app.shutter_mask, app.shutter_mask),
    ];
    ui.set_press_map(&e)
}

/// 顶行控制钮装配（Stack[chip Rect（常态 = 带底同色无缝，Press 经引擎
/// press_react 换 PRESSED_BG）, 内容 Col[Fab, 标题定宽列]]；`gap` = 圆钮与
/// 标题行间距，档位几何 `btn_gap`）。返回 (fab 锚, chip 锚, 标题 Text 锚)。
fn hud_button(
    ui: &mut UiMain,
    parent: NodeId,
    t: &Tokens,
    icon: u32,
    on_tap: u32,
    cap: &[u8],
    cap_w: u32,
    gap: u32,
) -> Result<(NodeId, NodeId, NodeId), UiError> {
    let st = pattern::stack(ui, parent)?;
    let chip = ui.add(st, vspec(ViewKind::Rect, Props::Rect(RectProps { bg: t.bg_comp, w: None, h: None, radius: 0 })))?;
    let col = ui.add(
        st,
        vspec(ViewKind::Col, Props::Col(ColProps {
            gap, // 8vp / 紧凑档 16px：圆钮与标题行间距
            w: None,
            h: None,
            cross: CrossAlign::Center,
        })),
    )?;
    let btn = pattern::icon_button(ui, col, icon, on_tap)?;
    // 标题定宽列（文案换字不推布局——换档零抖动）。
    let cc = ui.add(
        col,
        vspec(ViewKind::Col, Props::Col(ColProps {
            gap: 0,
            w: Some(cap_w),
            h: None,
            cross: CrossAlign::Center,
        })),
    )?;
    let cap_node = ui.add(cc, text_spec(cap, t.font_secondary, FontSize::S16x32)?)?;
    Ok((btn.node, chip, cap_node))
}

/// 三分网格线（取景辅助线：2 竖 + 2 横，比例布局定位——非卡片拼装；
/// 色取 theme 次级文本 token）。
fn grid_overlay(ui: &mut UiMain, parent: NodeId, t: &Tokens, w: u32, h: u32) -> Result<(), UiError> {
    let (w3, h3) = (w / 3, h / 3);
    let color = t.font_secondary; // 中灰——亮天空/暗山影双底可判
    // 竖线 ×2：Row[spacer(w3), line, spacer(w3−t), line, spacer(w3−t)]。
    let vr = ui.add(
        parent,
        vspec(ViewKind::Row, Props::Row(RowProps {
            gap: 0,
            w: Some(w),
            h: Some(h),
            cross: CrossAlign::Start,
        })),
    )?;
    pattern::spacer(ui, vr, w3, h)?;
    ui.add(vr, rect_spec(color, GRID_T, h))?;
    pattern::spacer(ui, vr, w3.saturating_sub(GRID_T), h)?;
    ui.add(vr, rect_spec(color, GRID_T, h))?;
    pattern::spacer(ui, vr, w3.saturating_sub(GRID_T), h)?;
    // 横线 ×2：Col[spacer(h3), line, spacer(h3−t), line, spacer(h3−t)]。
    let hr = ui.add(
        parent,
        vspec(ViewKind::Col, Props::Col(ColProps {
            gap: 0,
            w: Some(w),
            h: Some(h),
            cross: CrossAlign::Start,
        })),
    )?;
    pattern::spacer(ui, hr, w, h3)?;
    ui.add(hr, rect_spec(color, w, GRID_T))?;
    pattern::spacer(ui, hr, w, h3.saturating_sub(GRID_T))?;
    ui.add(hr, rect_spec(color, w, GRID_T))?;
    pattern::spacer(ui, hr, w, h3.saturating_sub(GRID_T))?;
    Ok(())
}

/// 建页树：根叠放 → 取景 Image → 网格线 → HUD 列[顶带（Flash/Flip 钮）、
/// 弹性空隙、底带（Saved 行 + 大圆快门）]。Err = 容量/文本域违例 → fail 收口。
fn build(ui: &mut UiMain, app: &mut App) -> Result<(), UiError> {
    let t = app.t;
    let (vp_w, vp_h) = ui.viewport();

    // —— 取景器（全幅 Image——v1 全幅窗近似：surface 全幅取景常驻）——
    let vf = ui.add(
        app.layers,
        vspec(ViewKind::Image, Props::Image(ImageProps {
            res: SCENE_ID,
            w: Some(vp_w),
            h: Some(vp_h),
        })),
    )?;
    let _ = ui.set_a11y(vf, ROLE_IMAGE, b"viewfinder");
    app.vf = vf;

    grid_overlay(ui, app.layers, &t, vp_w, vp_h)?;

    // —— HUD 列（透明、铺满视口）：顶带贴顶、弹性空隙、底带贴底——取景器
    //    露出的行数 = 视口高 − 两带高（档位几何 `app.m`，紧凑档两带各按档缩）。
    let m = app.m;
    let hud = ui.add(
        app.layers,
        vspec(ViewKind::Col, Props::Col(ColProps {
            gap: 0,
            w: Some(vp_w),
            h: Some(vp_h),
            cross: CrossAlign::Start,
        })),
    )?;

    // —— 顶行控制带（Stack[带底 Rect, 内容 Row]——取景器上缘 HUD）——
    let band_t = pattern::stack(ui, hud)?;
    ui.add(band_t, rect_spec(t.bg_comp, vp_w, m.band_t_h))?;
    let row_t = ui.add(
        band_t,
        vspec(ViewKind::Row, Props::Row(RowProps {
            gap: 0,
            w: Some(vp_w),
            h: Some(m.band_t_h),
            cross: CrossAlign::Center,
        })),
    )?;
    pattern::spacer(ui, row_t, m.side_pad, 1)?;
    let (flash_btn, flash_chip, flash_cap) =
        hud_button(ui, row_t, &t, ICON_FLASH, EV_FLASH, b"Flash Auto", FLASH_CAP_W, m.btn_gap)?;
    let _ = ui.set_a11y(flash_cap, ROLE_TEXT, b"flash mode");
    // 中缝推位 = vp_w − 双留白 − 双钮栈宽（钮栈宽 = 标题定宽列宽——
    // 恒 ≥ Fab 56px 内在宽；行内总宽恒 vp_w——右钮贴右缘钉位）。
    let flex_t = vp_w
        .saturating_sub(2 * m.side_pad)
        .saturating_sub(FLASH_CAP_W)
        .saturating_sub(FLIP_CAP_W);
    pattern::spacer(ui, row_t, flex_t, 1)?;
    let (flip_btn, flip_chip, flip_cap) =
        hud_button(ui, row_t, &t, ICON_FLIP, EV_FLIP, b"Back", FLIP_CAP_W, m.btn_gap)?;
    let _ = ui.set_a11y(flip_cap, ROLE_TEXT, b"camera face");
    pattern::spacer(ui, row_t, m.side_pad, 1)?;
    app.flash_btn = flash_btn;
    app.flash_chip = flash_chip;
    app.flash_cap = flash_cap;
    app.flip_btn = flip_btn;
    app.flip_chip = flip_chip;
    app.flip_cap = flip_cap;

    // —— 底行控制带（Stack[带底 Rect, 内容 Row]：Saved 行 + 大圆快门）——
    pattern::spacer(ui, hud, 1, vp_h.saturating_sub(m.band_t_h + m.band_b_h))?;
    let band_b = pattern::stack(ui, hud)?;
    ui.add(band_b, rect_spec(t.bg_comp, vp_w, m.band_b_h))?;
    let row_b = ui.add(
        band_b,
        vspec(ViewKind::Row, Props::Row(RowProps {
            gap: 0,
            w: Some(vp_w),
            h: Some(m.band_b_h),
            cross: CrossAlign::Center,
        })),
    )?;
    let flex_b = vp_w
        .saturating_sub(m.saved_w)
        .saturating_sub(m.saved_gap)
        .saturating_sub(m.shutter_mask_sz) / 2;
    pattern::spacer(ui, row_b, flex_b, 1)?;
    // 瞬态行（定宽列——数字进位不推快门位）。
    let sc = ui.add(
        row_b,
        vspec(ViewKind::Col, Props::Col(ColProps {
            gap: 0,
            w: Some(m.saved_w),
            h: None,
            cross: CrossAlign::Start,
        })),
    )?;
    let saved_text = ui.add(sc, text_spec(b"", t.font_primary, m.saved_size)?)?;
    let _ = ui.set_a11y(saved_text, ROLE_TEXT, b"saved count");
    pattern::spacer(ui, row_b, m.saved_gap, 1)?;
    // 大圆快门：Stack[外扩按压暗框, 内容 Col(cross=Center) > 白环 Image]
    //（Image 满盖中心 → 按压可见域 = 外扩暗框带；边长按档）。
    let shst = pattern::stack(ui, row_b)?;
    let shutter_mask = ui.add(
        shst,
        rect_spec(t.bg_comp, m.shutter_mask_sz, m.shutter_mask_sz),
    )?;
    let shutter_col = ui.add(
        shst,
        vspec(ViewKind::Col, Props::Col(ColProps {
            gap: 0,
            w: Some(m.shutter_mask_sz),
            h: Some(m.shutter_mask_sz),
            cross: CrossAlign::Center,
        })),
    )?;
    let shutter_img = ui.add(
        shutter_col,
        vspec(ViewKind::Image, Props::Image(ImageProps {
            res: SHUTTER_ID,
            w: Some(m.shutter_sz),
            h: Some(m.shutter_sz),
        })),
    )?;
    let _ = ui.set_a11y(shutter_img, ROLE_BUTTON, b"shutter");
    app.saved_text = saved_text;
    app.shutter_img = shutter_img;
    app.shutter_col = shutter_col;
    app.shutter_mask = shutter_mask;
    pattern::spacer(ui, row_b, flex_b, 1)?;

    press_rebind(ui, app)?;
    Ok(())
}

app_entry!("bin/camera", app);

/// 入口：`app_entry!` 已埋 crt0 锚点、锁跳板并校验 `argv[0]`；开窗到帧缓冲的 GUI 运行时
/// 由 `berry_sdk::gui::session` 收编（十维 S3），本函数只剩页面装配。
fn app(_ctx: &berry_sdk::AppContext) -> std::process::ExitCode {
    // 页面是深底（Theme::Dark，相机 HUD 暗档）：整帧清屏底与系统栏墨色都由同一份页底色推出。
    let t = Tokens::pick(Theme::Dark);
    let cfg = AppConfig::new("camera")
        .with_clear_color(t.bg_page.r, t.bg_page.g, t.bg_page.b)
        .with_light_bar_ink(pattern::ink_style_for(t.bg_page))
        .with_auto_style(false)
        .with_glyph_scratch(SCRATCH_GLYPHS)
        .with_vsync_ns(VSYNC_NS);
    let mut session = match UiSession::open(cfg) {
        Ok(s) => s,
        Err(e) => fail(e.as_str()),
    };
    eprintln!(
        "camera: wm v={} {}x{} input={}",
        session.gui_ref().wm_version(),
        session.gui_ref().disp().0,
        session.gui_ref().disp().1,
        session.gui_ref().input_alive() as u8
    );
    {
        let g = session.gui_ref();
        let (ex, ey, ew, eh) = g.eff();
        eprintln!("camera: window wid={} eff={}x{}+{}+{}", g.wid(), ew, eh, ex, ey);
    }
    // 显示档位判据在密度不变量上表达（「密度 ≥ 2」；R2 不给二值档位开口子）。
    let big = {
        let d = session.gui_ref().display_density();
        d.num as u32 >= d.den as u32 * 2
    };
    // 开箱会话已装好系统矢量字库（Sans/Mono/Serif + 自动回落）、符号包、安全区、圆角与字形暂存区。
    let ui = session.ui();
    ui.set_drag_slop_px(berry_ui::drag_slop_px_for(big));

    // —— 供件（slab 启动期一次堆置：取景 360×640 ≈ 0.9 MiB 可变 +
    //    快门环 按档边长² 静态；快门环底带色 = theme token 同值预热）。
    let m = cam_metrics(big);
    let scene_slab: &'static mut [u32] = Box::leak(vec![0u32; SCENE_PX].into_boxed_slice());
    let shutter_px = m.shutter_sz as usize * m.shutter_sz as usize;
    let shutter_slab: &'static mut [u32] = Box::leak(vec![0u32; shutter_px].into_boxed_slice());
    {
        let band: Rgb = [t.bg_comp.r, t.bg_comp.g, t.bg_comp.b];
        shutter::gen_shutter(band, m.shutter_sz, shutter_slab);
    }
    static CAM_SRC: std::sync::OnceLock<CamSource> = std::sync::OnceLock::new();
    let src: &'static CamSource = CAM_SRC.get_or_init(|| CamSource {
        scene: SharedPixels::new(scene_slab),
        shutter: SharedPixels::new(shutter_slab),
        shutter_sz: m.shutter_sz,
    });
    ui.set_icon_source(src);

    // —— 持久态读入 + 建树（占位锚先挂根下隐形 spacer，随即覆写——
    //    NodeId 无外部可造哨兵的折衷，photos 同形）。
    let root = ui.root();
    let layers = pattern::stack(ui, root).expect("root stack");
    let ph = pattern::spacer(ui, layers, 1, 1).expect("anchor placeholder");
    let mut app = App {
        t,
        cam: cam_load(),
        front: false,
        flash_auto: true,
        layers,
        vf: ph,
        flash_btn: ph,
        flash_chip: ph,
        flash_cap: ph,
        flip_btn: ph,
        flip_chip: ph,
        flip_cap: ph,
        saved_text: ph,
        saved_until: 0,
        shutter_img: ph,
        shutter_col: ph,
        shutter_mask: ph,
        m,
        flash_fx: None,
        scene: &src.scene,
        tick: 0,
        next_motion: 0,
    };
    if let Err(e) = build(ui, &mut app) {
        fail(&format!("page build err={e:?}"));
    }
    let _ = ui.remove(ph); // 建树占位锚退役
    scene_regen(app.front, app.flash_auto, app.tick, app.scene);

    run(session, app)
}

/// 帧循环 + 输入 + 事件消费（settings/photos `run` 镜像；增量 = 取景
/// 微动节拍 + 瞬态行自撤 + 快门三连（按压暗框/白闪单帧/Saved n）+
/// Flash/Flip 即时换景）。
fn run(mut session: UiSession, mut app: App) -> ! {
    app.next_motion = now() + MOTION_STEP_NS;

    loop {
        let t_now = now();

        // —— 窗在场核对（契约 C4/C6）：窗被系统销掉（主页键、被新应用顶下、wmd 兜底）
        //    即停帧退出，不再往屏上提交；返回键一到自己关（裁决 S1）。
        let polled = match session.poll_window(t_now) {
            Ok(p) => p,
            Err(e) => fail(e.as_str()),
        };
        match polled {
            // 安全区 / 样式 / 收起露出由 UiSession::poll_window 自动同步。
            Poll::Alive | Poll::Shown | Poll::Style(_) | Poll::ScrollTop => {}
            // 单页应用没有「应用内后退」：销自己的窗、以 0 退出；wmd 的 500 毫秒兜底
            // 不再被走到（裁决 S1）。
            Poll::Back => {
                eprintln!("camera: back, closing");
                session.gui().destroy();
                exit(EXIT_WINDOW_GONE);
            }
            // 收起（主页键、被新应用顶下）：停帧驻留、不退出——窗与进程留在后台，等露出。
            Poll::Hidden => {
                if let Err(wst) = session.wait_hidden(now() + CHECK_PERIOD_NS) {
                    fail(&format!("wait hidden err={wst}"));
                }
                continue;
            }
            Poll::Gone => {
                eprintln!("camera: window gone (destroyed by system), exiting");
                exit(EXIT_WINDOW_GONE);
            }
            // 有效矩形在运行期变了（系统层窗增减）：视口与渲染原点建窗后冻结，照旧提交
            // 就是错位的帧——打诊断行、销窗、以失败码退出（svcmgr 转 exit 行与尾部，失败看得见）。
            Poll::Moved(g) => {
                eprintln!("camera: window geometry moved to {g:?} (viewport frozen), exiting");
                session.gui().destroy();
                exit(EXIT_FAIL);
            }
        }

        // —— 真实输入：收上一轮 INPUT_POLL 应答（指针自动入引擎）并挂下一轮。
        let input = session.pump_input(|_ui, _item| {});
        match input {
            InputPoll::Events => session.wake(now()),
            InputPoll::Again | InputPoll::Pending | InputPoll::NotArmed => {}
            InputPoll::Status(st) => eprintln!("camera: input poll st={st}"),
            InputPoll::BadLen(nb) => eprintln!("camera: input poll rep bad len={nb}"),
            InputPoll::Dead => eprintln!("camera: input face lost（静态页续活）"),
            InputPoll::CloseFailed => fail("handle close"),
        }

        {
            let ui = session.ui();
        // —— 取景器动画节拍（应用特有）：到点重生成景片、失效取景节点、带抖动的下一拍。
        if t_now >= app.next_motion {
            app.tick = app.tick.wrapping_add(1);
            scene_regen(app.front, app.flash_auto, app.tick, app.scene);
            if let Err(e) = ui.invalidate(app.vf) {
                eprintln!("camera: vf invalidate err={e:?}");
            }
            let spread = (t_now.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 33) % (2 * MOTION_JITTER_NS);
            app.next_motion = t_now + MOTION_STEP_NS + spread - MOTION_JITTER_NS;
            ui.wake(t_now);
        }

        // —— 「已保存」瞬态文案到点自撤。
        if app.saved_until != 0 && t_now >= app.saved_until {
            if let Err(e) = ui.set_text(app.saved_text, b"") {
                eprintln!("camera: saved clear err={e:?}");
            }
            app.saved_until = 0;
            ui.wake(t_now);
        }

        // —— 输入泵（referee + 重采样 + widget_react——引擎单口）；
        //    MsgBuf 本应用两消费者：①快门 Click（拍照三连）②拖拽误触
        //    按压暗框复位（引擎 press_react 无 DragEnd 还原臂——photos
        //    同款 app 侧复位）。
        // 重采样目标取当前时刻（`pump_input_at`——规则 15：不喂上一帧的 expected，拖跟预测才在）。
        let msgs = ui.pump_input_at(t_now);

        for m in msgs.iter() {
            match m {
                Msg::Click { node } => {
                    if app.is_shutter(*node) {
                        do_capture(ui, &mut app);
                    }
                }
                // 引擎 press_react 只在 Release/Cancel 还原换底——拖拽
                // 误触（slop 外抬手）走 DragEnd 无还原臂，暗框会卡死；
                // app 侧复位常态底色（theme token 取色非按压字面量）+
                // press_map 整表重登记（active/saved 归零）。
                Msg::DragEnd { node, .. } => {
                    if let Some(chip) = app.chip_of(*node) {
                        let bg = app.t.bg_comp;
                        let _ = ui.set_props(chip, Props::Rect(RectProps { bg, w: None, h: None, radius: 0 }));
                        if let Err(e) = press_rebind(ui, &app) {
                            eprintln!("camera: press rebind err={e:?}");
                        }
                        ui.wake(now());
                    }
                }
                _ => {}
            }
        }

        // —— 组件事件消费（widget_react 产物）：Flash/Flip 即时换景。
        let evs = ui.take_events();
        for ev in evs.iter() {
            match ev.event {
                EV_FLASH => {
                    app.flash_auto = !app.flash_auto;
                    let cap: &[u8] = if app.flash_auto { b"Flash Auto" } else { b"Flash Off" };
                    if let Err(e) = ui.set_text(app.flash_cap, cap) {
                        eprintln!("camera: flash cap err={e:?}");
                    }
                    scene_regen(app.front, app.flash_auto, app.tick, app.scene);
                    let _ = ui.invalidate(app.vf);
                    ui.wake(now());
                }
                EV_FLIP => {
                    app.front = !app.front;
                    let cap: &[u8] = if app.front { b"Front" } else { b"Back" };
                    if let Err(e) = ui.set_text(app.flip_cap, cap) {
                        eprintln!("camera: flip cap err={e:?}");
                    }
                    scene_regen(app.front, app.flash_auto, app.tick, app.scene);
                    let _ = ui.invalidate(app.vf);
                    ui.wake(now());
                }
                _ => {}
            }
        }

        }

        // —— 渲染 + 提交 + 回执 + RELEASE + 帧率投票（UiSession 一步闭环）。
        match session.render_and_present(t_now, FramePass::Auto) {
            Ok(p) => {
                if p.presented && session.presented_count() == 1 {
                    println!("camera: first frame"); // 诊断面（console=false 走私有对）
                    // 闪光特效节点随首帧提交后摘除（应用特有：取景 HUD 的一拍特效）。
                }
                if p.presented {
                    if let Some(fx) = app.flash_fx.take() {
                        let ui = session.ui();
                        if let Err(e) = ui.remove(fx) {
                            eprintln!("camera: flash fx remove err={e:?}");
                        }
                        ui.wake(now());
                    }
                }
            }
            Err(e) => fail(&format!("present {}", e.as_str())),
        }

        let mut deadline = session.next_deadline(IDLE_CAP_NS);
        deadline = deadline.min(app.next_motion);
        if app.saved_until != 0 {
            deadline = deadline.min(app.saved_until);
        }
        if let Err(e) = session.wait(deadline) {
            fail(&format!("wait {}", e.as_str()));
        }
    }
}

/// 快门拍照三连：计数 + 持久化 + 瞬态行 "Saved n"（2s 自撤）+ 全屏白闪
/// 单帧节点入树（呈现后 run 帧循环撤收）。
fn do_capture(ui: &mut UiMain, app: &mut App) {
    app.cam.count = app.cam.count.saturating_add(1);
    app.cam.last = now();
    cam_save(&app.cam);
    let mut b = [0u8; 16];
    let n = saved_bytes(app.cam.count, &mut b);
    if let Err(e) = ui.set_text(app.saved_text, &b[..n]) {
        eprintln!("camera: saved set_text err={e:?}");
    }
    app.saved_until = now() + SAVED_NS;
    if app.flash_fx.is_none() {
        let (vp_w, vp_h) = ui.viewport();
        match ui.add(app.layers, rect_spec(Color { r: 0xFF, g: 0xFF, b: 0xFF }, vp_w, vp_h)) {
            Ok(fx) => app.flash_fx = Some(fx),
            Err(e) => eprintln!("camera: flash fx add err={e:?}"),
        }
    }
    ui.wake(now());
}
