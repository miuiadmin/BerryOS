//! icons —— app 注册表 + 图标供给桥（波3-件⑦ 抽取自 berry-launcher
//! icons.rs——GUI-8 段③ W2；行为零变化）。
//!
//! 责任：boot 期 APP_LIST 拉取（S3 蓝图：**一请求 → 分片流**——svcmgr
//! `app_serve_list` 对单个 APP_LIST_REQ 发整条 ENTRY/CHUNK/END 流，应答
//! 逐帧到账为独立 channel 消息 → 客户端 send-once + recv-loop）→
//! `ListDecoder` 三执法（idx 单调 +1 / blob 收支 / END 对账——任何 None
//! 弃整流，半张清单不进渲染面）→ `AppEntry` 装配 + BYI1 两遍解码 →
//! [`ShellIcons`]（berry-ui `IconSource` 真供件）。
//!
//! 供件的三种像素面：符号（状态栏三面与导航符号）是八位覆盖率蒙版
//! （[`SYMBOL_MASKS`]——静态表、不占堆，界面库用前景色着墨）；内建像素面
//! （坞四段、电源键两面）开机解码进堆（[`builtin_faces`]）；应用图标是
//! APP_LIST 送来的 BYI1（[`faces`]）。
//!
//! 冻结相（R1 修约 1/2）：消费应用 extras 恰 [wm] → `app_cli_h()==0`
//! → [`init`] 即返（零 RPC 零打印——空注册表常态，桌面全占位格）。
//!
//! **图标 id 稠密域契约**：仅解码成功的条目按序编 0..n 稠密 id
//! （`NO_ICON` = 域外哨兵）——建树侧只对域内 id 建 Icon 节点；
//! [`ShellIcons`] 是**真供件**（`is_empty()==false`）：berry-ui 契约下
//! 真供件对未注册 id 返 None = debug_assert loud（layout.rs icon_dims /
//! paint.rs emit_image 两面同律）。稠密赋值即一致性构造：id ∈ 域 ⟺
//! FACES[id] 在册——两面查表恒 Some，loud 面结构性不可达。
//!
//! **像素常驻帽**（草案 kill criteria ③ 回落）：Σ w*h ≤ 帽——超帽条目
//! 降 `NO_ICON`（label-only 格）+ 诊断，不崩不静默吞。boot 全量常驻
//! （无 LRU 换入换出——D28 供给槽是借用面，缓存编排归消费侧；
//! berry-gfx `IconLruCache` 服务 GlyphBits mono 面非本面）。
//!
//! 静态面：boot 单线程单写原子指针装载（免 static mut 直写 + 首装定界
//! 幂等——boot 单线程无竞态面；OnceLock 是 std 面，no_std 本 crate 以
//! ptr+len 原子对同语义替代）；像素/条目 `Box::leak` 堆置（elf2flat 会
//! 把 .bss 物化进平像——svcmgr 单页墙判例：禁大 static 解码 scratch，
//! 解码缓冲走堆 Vec）。
//!
//! host 测试面：导航符号几何/面生成（纯像素数学）、注册表缺省态、
//! 供给桥壁纸特例、条目竣工拒面——APP_LIST RPC 半程 `cfg(not(test))`
//! （berry-fsclient 先例）。

#[path = "status_icons.rs"]
mod status_icons;

#[path = "wallpaper.rs"]
mod wallpaper;

#[cfg(not(test))]
use alloc::boxed::Box;
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;
use core::ptr;
use core::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};

#[cfg(not(test))]
use berry_appproto as ap;
use berry_gfx::icon::{decode, IconError};
use berry_layout::ID_MAX;
#[cfg(not(test))]
use berry_sys::Handle;
use berry_ui::{Coverage, IconSource};

use crate::host::diag;
#[cfg(not(test))]
use crate::rpc::{close_h, rpc_recv, rpc_send};

/// 壁纸源顶区像素采样（原状态栏 scrim 动态预混供件）：返回顶 `rows`
/// 行的 ARGB 像素切片与源宽。唯一生产消费者 scene::status_scrim 已
/// 退役（2026-11-16 桌面沉浸化撤衬底——status_scrim 现仅测试保活，
/// 2026-11-20 债务清理刀定谳），本函数随之降为测试保活面；保留为
/// 壁纸顶区采样的公共访问口（波 4 状态栏重做/「图标明暗随内容」刀
/// 的既定候选供件——Android12 调研 P2 项）。
pub fn wallpaper_top_rows(rows: u32) -> (&'static [u32], u32) {
    let h = wallpaper::WALLPAPER_H.min(rows);
    let n = (wallpaper::WALLPAPER_W as usize) * (h as usize);
    (&wallpaper::WALLPAPER_PX[..n.min(wallpaper::WALLPAPER_PX.len())], wallpaper::WALLPAPER_W)
}

// —— 符号蒙版（八位覆盖率，静态直供不占堆）——

/// 一枚符号蒙版：某个图标 id 在一个像素尺寸下的覆盖率（行主序、每像素
/// 一字节，0 = 不着墨、255 = 全覆盖；状态栏三面的最大值是墨色浓度
/// [`status_icons::STATUS_INK`]）。
pub struct SymbolMask {
    pub id: u16,
    pub w: u32,
    pub h: u32,
    pub rows: &'static [u8],
}

/// 符号蒙版全表。状态栏三面各一枚；导航符号按桌面实际请求的尺寸出——
/// 屏条三键（back/home/recents）走导航键大档 96 与紧凑档 44，页签条三位
/// （home/recents/rotate）走 72 与 24。建树侧换了尺寸要同步生成器（宿主
/// 测试钉着每个请求尺寸都有蒙版）。
pub const SYMBOL_MASKS: &[SymbolMask] = &[
    SymbolMask { id: STATUS_SIGNAL, w: status_icons::SIGNAL_W, h: status_icons::SIGNAL_H, rows: &status_icons::SIGNAL_MASK },
    SymbolMask { id: STATUS_WIFI, w: status_icons::WIFI_W, h: status_icons::WIFI_H, rows: &status_icons::WIFI_MASK },
    SymbolMask { id: STATUS_BATTERY, w: status_icons::BATTERY_W, h: status_icons::BATTERY_H, rows: &status_icons::BATTERY_MASK },
    SymbolMask { id: NAV_BACK, w: status_icons::NAV_BACK_BIG_W, h: status_icons::NAV_BACK_BIG_H, rows: &status_icons::NAV_BACK_BIG_MASK },
    SymbolMask { id: NAV_BACK, w: status_icons::NAV_BACK_SMALL_W, h: status_icons::NAV_BACK_SMALL_H, rows: &status_icons::NAV_BACK_SMALL_MASK },
    SymbolMask { id: NAV_HOME, w: status_icons::NAV_HOME_BIG_W, h: status_icons::NAV_HOME_BIG_H, rows: &status_icons::NAV_HOME_BIG_MASK },
    SymbolMask { id: NAV_HOME, w: status_icons::NAV_HOME_TAB_W, h: status_icons::NAV_HOME_TAB_H, rows: &status_icons::NAV_HOME_TAB_MASK },
    SymbolMask { id: NAV_HOME, w: status_icons::NAV_HOME_SMALL_W, h: status_icons::NAV_HOME_SMALL_H, rows: &status_icons::NAV_HOME_SMALL_MASK },
    SymbolMask { id: NAV_HOME, w: status_icons::NAV_HOME_TABSMALL_W, h: status_icons::NAV_HOME_TABSMALL_H, rows: &status_icons::NAV_HOME_TABSMALL_MASK },
    SymbolMask { id: NAV_RECENTS, w: status_icons::NAV_RECENTS_BIG_W, h: status_icons::NAV_RECENTS_BIG_H, rows: &status_icons::NAV_RECENTS_BIG_MASK },
    SymbolMask { id: NAV_RECENTS, w: status_icons::NAV_RECENTS_TAB_W, h: status_icons::NAV_RECENTS_TAB_H, rows: &status_icons::NAV_RECENTS_TAB_MASK },
    SymbolMask { id: NAV_RECENTS, w: status_icons::NAV_RECENTS_SMALL_W, h: status_icons::NAV_RECENTS_SMALL_H, rows: &status_icons::NAV_RECENTS_SMALL_MASK },
    SymbolMask { id: NAV_RECENTS, w: status_icons::NAV_RECENTS_TABSMALL_W, h: status_icons::NAV_RECENTS_TABSMALL_H, rows: &status_icons::NAV_RECENTS_TABSMALL_MASK },
    SymbolMask { id: NAV_ROTATE, w: status_icons::NAV_ROTATE_TAB_W, h: status_icons::NAV_ROTATE_TAB_H, rows: &status_icons::NAV_ROTATE_TAB_MASK },
    SymbolMask { id: NAV_ROTATE, w: status_icons::NAV_ROTATE_TABSMALL_W, h: status_icons::NAV_ROTATE_TABSMALL_H, rows: &status_icons::NAV_ROTATE_TABSMALL_MASK },
    SymbolMask { id: NAV_RIPPLE, w: NAV_RIPPLE_PX, h: NAV_RIPPLE_PX, rows: &NAV_RIPPLE_MASK },
    SymbolMask { id: NAV_BLANK, w: NAV_BLANK_PX, h: NAV_BLANK_PX, rows: &NAV_BLANK_MASK },
];

// 状态栏三面的墨色浓度：OH systemui 图标行的 opacity=0.7 烘进覆盖率。
const _: () = assert!(status_icons::STATUS_INK as u32 == (255 * 7 + 5) / 10);

/// 符号蒙版查询：`id` 在 `w`×`h` 像素下的覆盖率，没有这个尺寸返 `None`。
pub fn symbol_mask(id: u16, w: u32, h: u32) -> Option<&'static [u8]> {
    SYMBOL_MASKS.iter().find(|m| m.id == id && m.w == w && m.h == h).map(|m| m.rows)
}

/// 可缩放符号蒙版查询：优先精确命中；无精确命中时取不小于 `w×h` 的最小已烘焙档（向下采样最锐利），
/// 若请求比全部烘焙档都大则取最大档（向上双线性采样）。返回 `(源宽, 源高, 蒙版行)`。
pub fn symbol_mask_nearest(id: u16, w: u32, h: u32) -> Option<(u32, u32, &'static [u8])> {
    if w == 0 || h == 0 {
        return None;
    }
    let mut best_down: Option<&SymbolMask> = None;
    let mut best_up: Option<&SymbolMask> = None;
    for m in SYMBOL_MASKS {
        if m.id != id {
            continue;
        }
        if m.w == w && m.h == h {
            return Some((m.w, m.h, m.rows));
        }
        if m.w >= w && m.h >= h {
            if best_down.map_or(true, |b| (m.w as u64) * (m.h as u64) < (b.w as u64) * (b.h as u64)) {
                best_down = Some(m);
            }
        } else if best_up.map_or(true, |b| (m.w as u64) * (m.h as u64) > (b.w as u64) * (b.h as u64)) {
            best_up = Some(m);
        }
    }
    best_down.or(best_up).map(|m| (m.w, m.h, m.rows))
}

/// 内建图标 id（建树侧直建 Icon 节点；位于 app 图标稠密域前缀——app
/// 稠密 id 从 [`APP_ICON_BASE`] 起，契约不外泄）。
pub const STATUS_SIGNAL: u16 = 0;
pub const STATUS_WIFI: u16 = 1;
pub const STATUS_BATTERY: u16 = 2;
/// 静态壁纸源 id（稠密 app 域外的唯一固定特例——rodata 直供零堆）。
pub const WALLPAPER: u16 = 0xFFFE;
pub const WALLPAPER_DIM: (u32, u32) = (wallpaper::WALLPAPER_W, wallpaper::WALLPAPER_H);
/// dock 分段内建面 id（0..3 号 dock 位对应 Contacts/Photos/Settings/
/// TERMINAL——位 3 随 MMS→TERMINAL 换项：面里烘的是本仓原创的终端图标，
/// `tools/genohstatus.py` 重产；owner 2026-11-16 裁定 dock 位不取 SVG 位图库（位图 id 与
/// BYI1 渲染面不兼容），本面即现行面——launcher desktop `dock_face` 四格一律
/// 取它，不取注册表里的裸图标（裸图标没有底板）。
pub const DOCK0: u16 = 3;
pub const DOCK1: u16 = 4;
pub const DOCK2: u16 = 5;
pub const DOCK3: u16 = 6;
pub const DOCK_FACE_IDS: [u16; 4] = [DOCK0, DOCK1, DOCK2, DOCK3];
/// 导航符号 id（back/home/recents/rotate 是符号蒙版，几何在
/// `tools/genohstatus.py` 光栅化的自绘矢量源里；power 是程序化像素面）。
pub const NAV_BACK: u16 = 7;
pub const NAV_HOME: u16 = 8;
pub const NAV_POWER: u16 = 9;
/// 关机确认态面（二击 3s 窗 armed：同形换暗红警示底——帧循环
/// set_props 换 id，运行期零重建）。唯一消费者 = launcher frameloop
/// `set_power_face`（指针路径恒活；键盘路径不可达——2026-11-20
/// keynav 裁决：键盘词汇仅翻页，见 [`NAV_ARMED_BG`] 注）。
pub const NAV_POWER_ARMED: u16 = 10;
/// 多任务键面（v1 语义 = 重新拉起最近应用）。
pub const NAV_RECENTS: u16 = 11;
/// 旋转键面（v1 语义 = 通知宿主旋转——berry input 键位；键面常驻）。
pub const NAV_ROTATE: u16 = 12;
pub const DOCK0_DIM: (u32, u32) = (status_icons::DOCK0_W, status_icons::DOCK0_H);
pub const DOCK1_DIM: (u32, u32) = (status_icons::DOCK1_W, status_icons::DOCK1_H);
pub const DOCK2_DIM: (u32, u32) = (status_icons::DOCK2_W, status_icons::DOCK2_H);
pub const DOCK3_DIM: (u32, u32) = (status_icons::DOCK3_W, status_icons::DOCK3_H);
pub const DOCK_DIMS: [(u32, u32); 4] = [DOCK0_DIM, DOCK1_DIM, DOCK2_DIM, DOCK3_DIM];
/// 状态三面源真值尺寸（FACES 装配与 status_icon_spec 消费——渲染归一
/// 24vp 由 spec 侧 w/h 显式传递，源尺寸单源在此）。
pub const STATUS_SIGNAL_DIM: (u32, u32) = (status_icons::SIGNAL_W, status_icons::SIGNAL_H);
pub const STATUS_WIFI_DIM: (u32, u32) = (status_icons::WIFI_W, status_icons::WIFI_H);
pub const STATUS_BATTERY_DIM: (u32, u32) = (status_icons::BATTERY_W, status_icons::BATTERY_H);
/// 电源键面的源边长（程序化像素面）。
pub const NAV_SRC_PX: u32 = 66;
/// 导航符号的内在尺寸（页签条档 24vp×3）：不指定尺寸的 Icon 节点按它画。
pub const NAV_SYMBOL_PX: u32 = 72;
/// 屏条键面的边长：大档与紧凑档（建树侧的 Icon 尺寸；导航符号的蒙版按这两个
/// 尺寸出——改了这里要同步 `tools/genohstatus.py` 的 NAV_SIZES）。
pub const NAV_KEY_BIG_PX: u32 = 96;
pub const NAV_KEY_SMALL_PX: u32 = 44;
/// 页签条图标的边长：大档（24vp×3）与紧凑档（24）。
pub const TAB_ICON_BIG_PX: u32 = 24 * 3;
pub const TAB_ICON_SMALL_PX: u32 = 24;
/// 导航符号的着色（前景色——符号蒙版没有颜色，由建树侧递进来）。
pub const NAV_GLYPH_RGB: [u8; 3] = [0xF0, 0xF0, 0xF4];
/// 内建像素面数（坞四段 + 电源键两面）。
const BUILTIN_FACES: usize = 6;
const _: () = assert!(BUILTIN_FACES == 6, "dock 四 + 电源键两面内建像素面钉板");
/// 应用图标稠密 id 的起点：0 到 12 是内建图标与符号的 id 域。
pub const APP_ICON_BASE: u16 = 13;

/// 无图标哨兵（icon 域外值——建树侧不建 Icon 节点）。
pub const NO_ICON: u16 = u16::MAX;
/// 导航键按压圆（2026-12-05）：符号 id 取 icon 域高端——应用图标从 [`APP_ICON_BASE`] 起稠密编号，
/// 壁纸是 [`WALLPAPER`]，它排在其下。
pub const NAV_RIPPLE: u16 = WALLPAPER - 1;
/// 按压圆蒙版的边长（= 导航键大档键面）；别的键面尺寸经 [`symbol_mask_nearest`] 缩放。
pub const NAV_RIPPLE_PX: u32 = NAV_KEY_BIG_PX;
/// 按压圆的覆盖率（64 = 四分之一的墨）。前台态下系统墨只有一种颜色、按覆盖率叠在应用画面上：
/// 浅色页上是一圈浅灰、深色页上是一圈深灰，随墨色自适应；桌面态是四分之一的符号前景色。
pub const NAV_RIPPLE_INK: u8 = 64;
/// 「空」符号（导航键按压面松手后的那一枚）：1×1、覆盖率全零——Icon 节点要一个登记在册的资源号，
/// 尺寸才能从头到尾不变；给它多大它都不着墨。
pub const NAV_BLANK: u16 = WALLPAPER - 2;
pub const NAV_BLANK_PX: u32 = 1;

static NAV_BLANK_MASK: [u8; (NAV_BLANK_PX * NAV_BLANK_PX) as usize] = [0];

/// 按压圆的蒙版（编译期生成，不手抄九千多个字节）：圆内四分之一的墨，外沿半格宽的一圈过渡到一半。
const fn ripple_mask() -> [u8; (NAV_RIPPLE_PX * NAV_RIPPLE_PX) as usize] {
    let mut rows = [0u8; (NAV_RIPPLE_PX * NAV_RIPPLE_PX) as usize];
    // 像素中心到圆心的偏移（带符号整数，单位半像素）；半径同样换成半像素。
    let r = 2 * NAV_RIPPLE_PX as i32;
    let edge = (r - 4) * (r - 4);
    let mut y = 0u32;
    while y < NAV_RIPPLE_PX {
        let mut x = 0u32;
        while x < NAV_RIPPLE_PX {
            let dx = (2 * x + 1) as i32 - NAV_RIPPLE_PX as i32;
            let dy = (2 * y + 1) as i32 - NAV_RIPPLE_PX as i32;
            let d2 = 4 * (dx * dx + dy * dy);
            rows[(y * NAV_RIPPLE_PX + x) as usize] = if d2 <= edge {
                NAV_RIPPLE_INK
            } else if d2 <= r * r {
                NAV_RIPPLE_INK / 2
            } else {
                0
            };
            x += 1;
        }
        y += 1;
    }
    rows
}

static NAV_RIPPLE_MASK: [u8; (NAV_RIPPLE_PX * NAV_RIPPLE_PX) as usize] = ripple_mask();

/// 注册表条目帽（防御面：wire 无条目数先验，超帽 = 协议滥用 → 弃整流；
/// CELL_MAX=48 恰满 + 裕量）。
const REG_MAX: usize = 64;

/// 单条目 BYI1 blob 帽（wire blob_len u32 先验拒面：w*h ≤ 65536 px 的
/// 最坏 RLE 流 ≈ 384KiB，512KiB 帽 = 慷慨上界；超帽弃整流）。
const BLOB_MAX: usize = 512 * 1024;

/// 像素常驻帽（225'000 px ≈ 879KiB——消费应用静态堆实为 1MiB；超帽
/// 单条降 label-only，防 std 分配失败把桌面进程整杀）。
const PX_CAP: u64 = 225_000;

/// 注册表条目（APP_LIST 应答逐条镜像；id 域 = berry-layout/
/// berry-manifest ID_MAX=24 同源词法；label 域 = wire APP_ENTRY label[64]
/// ——草案 §5，两帽值以彼处为对账锚点）。
#[derive(Clone, Copy)]
pub struct AppEntry {
    pub id: [u8; ID_MAX],
    pub id_len: u8,
    pub label: [u8; 64],
    pub label_len: u8,
    /// 稠密图标 id（`NO_ICON` = 无图标/解码失败/超帽）。
    pub icon: u16,
}

impl AppEntry {
    /// id 有效字节切片。
    pub fn id_bytes(&self) -> &[u8] {
        &self.id[..self.id_len as usize]
    }

    /// 显示名有效字节切片（桌面 label / a11y label 同源）。
    pub fn label_bytes(&self) -> &[u8] {
        &self.label[..self.label_len as usize]
    }
}

// —— boot 注册表面（boot 单线程单写：ptr+len 原子对，null = 未装；
// —— 原 OnceLock「首装定界」语义 = null 检查后装，二次装载恒保首装）——

static REGISTRY_PTR: AtomicPtr<AppEntry> = AtomicPtr::new(ptr::null_mut());
static REGISTRY_LEN: AtomicUsize = AtomicUsize::new(0);

/// 注册表只读面（未装载 = 空切片）。
pub fn registry() -> &'static [AppEntry] {
    let p = REGISTRY_PTR.load(Ordering::Acquire);
    if p.is_null() {
        return &[];
    }
    // SAFETY: 装载面 Box::leak 终身切片；len 先于 ptr 发布（Release 对）。
    unsafe { core::slice::from_raw_parts(p, REGISTRY_LEN.load(Ordering::Acquire)) }
}

/// 测试钩子（doc-hidden）：不经过 app 主机 IPC 直接装一份合成注册表（首装定局——同一测试
/// 二进制只能装一次）。launcher 主机测试用它做 Apps 页"不可达应用注记"的端到端验证。
#[doc(hidden)]
pub fn install_registry_for_tests(entries: &'static [AppEntry]) {
    set_registry(entries);
}

/// 注册表装载（幂等——首装定局，二次 set 恒保首装）。
fn set_registry(entries: &'static [AppEntry]) {
    if REGISTRY_PTR.load(Ordering::Relaxed).is_null() {
        REGISTRY_LEN.store(entries.len(), Ordering::Release);
        REGISTRY_PTR.store(entries.as_ptr() as *mut AppEntry, Ordering::Release);
    }
}

/// 解码产物（堆常驻像素面；`Box::leak` 外层切片即整体终身——内层 Vec
/// 随之永不回收 = 分配即常驻，boot 单次无增长面）。
pub(crate) struct IconFace {
    pub(crate) w: u32,
    pub(crate) h: u32,
    pub(crate) px: Vec<u32>,
}

/// 稠密 id → 解码面（`REGISTRY` 同批装配——两表索引一致性由构造序保证；
/// ptr+len 原子对同 REGISTRY 律）。
static FACES_PTR: AtomicPtr<IconFace> = AtomicPtr::new(ptr::null_mut());
static FACES_LEN: AtomicUsize = AtomicUsize::new(0);

/// 稠密 id → 解码面只读切片（未装载 = 空）。
pub(crate) fn faces() -> &'static [IconFace] {
    let p = FACES_PTR.load(Ordering::Acquire);
    if p.is_null() {
        return &[];
    }
    // SAFETY: 同 REGISTRY——装载面 Box::leak 终身。
    unsafe { core::slice::from_raw_parts(p, FACES_LEN.load(Ordering::Acquire)) }
}

fn set_faces(f: &'static [IconFace]) {
    if FACES_PTR.load(Ordering::Relaxed).is_null() {
        FACES_LEN.store(f.len(), Ordering::Release);
        FACES_PTR.store(f.as_ptr() as *mut IconFace, Ordering::Release);
    }
}

/// 内建像素面在 id 域里的槽位（下标 = [`builtin_faces`] 的下标）：坞四段与
/// 电源键两面。
const BUILTIN_FACE_IDS: [u16; BUILTIN_FACES] = [DOCK0, DOCK1, DOCK2, DOCK3, NAV_POWER, NAV_POWER_ARMED];

static BUILTIN_PTR: AtomicPtr<IconFace> = AtomicPtr::new(ptr::null_mut());
static BUILTIN_LEN: AtomicUsize = AtomicUsize::new(0);

/// 内建像素面（坞四段 + 电源键两面；未装载 = 空）。
pub(crate) fn builtin_faces() -> &'static [IconFace] {
    let p = BUILTIN_PTR.load(Ordering::Acquire);
    if p.is_null() {
        return &[];
    }
    // SAFETY: 装载面 Box::leak 终身切片；len 先于 ptr 发布（Release 对）。
    unsafe { core::slice::from_raw_parts(p, BUILTIN_LEN.load(Ordering::Acquire)) }
}

fn set_builtin_faces(f: &'static [IconFace]) {
    if BUILTIN_PTR.load(Ordering::Relaxed).is_null() {
        BUILTIN_LEN.store(f.len(), Ordering::Release);
        BUILTIN_PTR.store(f.as_ptr() as *mut IconFace, Ordering::Release);
    }
}

/// id → 内建像素面（坞四段与电源键两面；其余 id 返 `None`）。
fn builtin_face(id: u16) -> Option<&'static IconFace> {
    let slot = BUILTIN_FACE_IDS.iter().position(|&i| i == id)?;
    builtin_faces().get(slot)
}

/// boot 期初始化（main 早期单次调用）。`app_h == 0`（冻结相 extras 恰
/// [wm]）→ 即返空注册表零 RPC；在场 → APP_LIST 拉取装载（失败 = 诊断
/// + 空注册表——半张清单不进渲染面，应用不死）。
#[cfg(not(test))]
pub fn init(app_h: Handle) {
    // 坞面与电源键面在任何拓扑下都在（BYI 解码进堆）；应用图标面看 APP_LIST。
    set_builtin_faces(Box::leak(make_builtin_faces().into_boxed_slice()));
    if app_h == 0 {
        return;
    }
    match pull(app_h) {
        Some(entries) => set_registry(entries),
        None => {
            diag("app list unavailable -- empty registry");
            set_registry(Box::leak(Vec::new().into_boxed_slice()));
            set_faces(Box::leak(Vec::new().into_boxed_slice()));
        }
    }
}

/// 宿主生成期 BYI1 → 运行期 IconFace（dock 大面走 RLE，应用二进制
/// 只携压缩字节；decode 契约与 APP_LIST 图标同源）。
fn decoded_face(blob: &[u8]) -> IconFace {
    let need = match decode(blob, &mut []) {
        Err(IconError::BufferTooSmall { need, .. }) => need,
        _ => {
            diag("builtin icon probe bad");
            return IconFace { w: 1, h: 1, px: vec![0] };
        }
    };
    let mut px = vec![0u32; need];
    match decode(blob, &mut px) {
        Ok(desc) => IconFace { w: desc.w, h: desc.h, px },
        Err(e) => {
            diag(&format!("builtin icon decode {e:?}"));
            IconFace { w: 1, h: 1, px: vec![0] }
        }
    }
}

/// 内建像素面：坞四分段面 + 电源键两面（常态与关机确认态）——纯像素面，
/// host 测试锚。状态栏三面与屏条/页签条符号是蒙版（[`SYMBOL_MASKS`]），
/// 不在这里。
pub(crate) fn make_builtin_faces() -> Vec<IconFace> {
    vec![
        decoded_face(&status_icons::DOCK0_BYI),
        decoded_face(&status_icons::DOCK1_BYI),
        decoded_face(&status_icons::DOCK2_BYI),
        decoded_face(&status_icons::DOCK3_BYI),
        power_face(NAV_BASE_BG),
        power_face(NAV_ARMED_BG),
    ]
}

// —— 电源键面（关机确认的覆盖态逃生面——程序化自绘，generic_face 同先例；
//    屏条三键与页签条符号是蒙版，几何在生成器光栅化的矢量源里）——

/// 导航键底块色（常态：全透明——P0-① 裁决 2026-11-17：白符号直浮
/// 壁纸、无任何底色块；透明像素合成时不写即得穿透。
/// 裁决出处：.agents/plans/2026-11-17-图标透明与系统栏跟随综合裁决.md）。
const NAV_BASE_BG: u32 = 0x0000_0000;
/// 导航键底块色（关机确认态：暗红警示——不透明是刻意立法，2026-11-17
/// P0-① 透明化裁决明文保留）。**活代码，勿当死代码清（2026-11-20 债务
/// 核查定谳）**：消费链 = [`make_builtin_faces`] 表项 → 面 id
/// [`NAV_POWER_ARMED`] → launcher frameloop `set_power_face` 二击关机
/// 窗换面——指针路径恒活（导航键是覆盖态逃生面，消息分流「恒最先」）。
/// 不可达的只有**键盘**路径：2026-11-20 keynav 裁决定键盘词汇 = 箭头
/// 翻页（裸 Esc 需超时裁决而 on_key 无 timer 钩子，弃）——armed 仅
/// 指针点击可触发，「键盘不可达」不构成整体死代码判据。
const NAV_ARMED_BG: u32 = 0xFF7A_1F1F;
/// 符号白（TEXT_FG 同值系）。
const NAV_GLYPH_FG: u32 = 0xFFF0_F0F4;

/// 电源符号的单像素判定（`(x, y)` → 符号白？）——纯几何，host 测试面：
/// 中心 (c, c+4) 圆环外 r=20 内 r=13，顶部 70° 开口（与竖向夹角 <35° 的
/// 环段不画）；竖线 x∈[c-4,c+4] y∈[c-25,c-7]。
pub(crate) fn power_glyph_covers(x: i32, y: i32) -> bool {
    let c = NAV_SRC_PX as i32 / 2;
    let dx = x - c;
    let dy = y - (c + 4);
    let d2 = dx * dx + dy * dy;
    if (169..=400).contains(&d2) {
        // 顶部开口：与竖向（-y 向）夹角 <35° 即 |dx| < tan35°·|dy|
        // 近似（dy<0 段 |dx|·10 < 7·|dy|·… 用整数近似 tan35°≈0.70）。
        if dy < 0 && (dx.abs() as i64) * 10 < ((-dy) as i64) * 7 {
            return false;
        }
        return true;
    }
    (x >= c - 4) && (x <= c + 4) && (y >= c - 25) && (y <= c - 7)
}

/// 电源面生成（66×66 Argb：圆角域内符号白、底 `bg`（常态透明——P0-①），
/// 圆角 r=18 外透明）——纯像素面，host 测试锚。
pub(crate) fn power_face(bg: u32) -> IconFace {
    const S: usize = NAV_SRC_PX as usize;
    const R: i32 = 18;
    let mut px = vec![0u32; S * S];
    let mut y = 0usize;
    while y < S {
        let mut x = 0usize;
        while x < S {
            // 圆角：四角 (R,R) 内距离场外 = 透明（generic_face 同形）。
            let ex = x as i32;
            let ey = y as i32;
            let in_corner =
                (ex < R || ex >= S as i32 - R) && (ey < R || ey >= S as i32 - R);
            let corner_out = in_corner
                && (if ex < R { R - ex } else { ex - (S as i32 - 1 - R) }).pow(2)
                    + (if ey < R { R - ey } else { ey - (S as i32 - 1 - R) }).pow(2)
                    > R * R;
            if !corner_out {
                px[y * S + x] = if power_glyph_covers(x as i32, y as i32) {
                    NAV_GLYPH_FG
                } else {
                    bg
                };
            }
            x += 1;
        }
        y += 1;
    }
    IconFace { w: S as u32, h: S as u32, px }
}

/// 流中待竣工条目（ENTRY 开工 → CHUNK 供料 → 满员转竣工解码）。
pub(crate) struct Pending {
    pub id: [u8; ID_MAX],
    pub id_len: u8,
    pub label: [u8; 64],
    pub label_len: u8,
    pub blob: Vec<u8>,
}

/// APP_LIST 拉取 + 装配（FACES 同批装载）。返 None = 弃整流（诊断已打）。
#[cfg(not(test))]
fn pull(app_h: Handle) -> Option<&'static [AppEntry]> {
    let mut req = [0u8; 256];
    let m = ap::encode_list_request(&mut req);
    rpc_send(app_h, &req[..m], &[]);

    let mut rep = [0u8; 256];
    let mut rhs = [0 as Handle; 8];
    let mut dec = ap::ListDecoder::new();
    let mut entries: Vec<AppEntry> = Vec::new();
    let mut faces: Vec<IconFace> = Vec::new();
    let mut px_used: u64 = builtin_faces().iter().map(|f| f.px.len() as u64).sum();
    let mut pending: Option<Pending> = None;

    loop {
        let (n, nh) = rpc_recv(app_h, &mut rep, &mut rhs);
        if nh > 0 {
            // 应答流无随行 handle 面——协议破缺，即关防泄漏后弃流。
            for i in 0..nh {
                close_h(rhs[i]);
            }
            diag("app list reply carries handles");
            return None;
        }
        if let Some(()) = ap::parse_err_reply(&rep, n) {
            diag("app list st=bad");
            return None;
        }
        let frame = match dec.feed(&rep, n) {
            Some(f) => f,
            None => {
                diag(&format!("app list stream corrupt at {}", entries.len()));
                return None;
            }
        };
        match frame {
            ap::ListFrame::Entry { id, label, icon_w, icon_h, blob_len } => {
                if entries.len() >= REG_MAX {
                    diag(&format!("app list > {REG_MAX} entries"));
                    return None;
                }
                if blob_len as usize > BLOB_MAX {
                    diag(&format!("app icon blob {blob_len} > cap"));
                    return None;
                }
                let _ = (icon_w, icon_h); // 尺寸真值源 = blob 头（decode 产物）
                // 前条目已满员（decoder 执法 remain==0 才放行 ENTRY）→ 竣工。
                if let Some(pe) = pending.take() {
                    finish_entry(&mut entries, &mut faces, &mut px_used, pe);
                }
                let mut e = Pending {
                    id: [0; ID_MAX],
                    id_len: id.len() as u8,
                    label: [0; 64],
                    label_len: label.len() as u8,
                    blob: Vec::with_capacity(blob_len as usize),
                };
                e.id[..id.len()].copy_from_slice(id);
                e.label[..label.len()].copy_from_slice(label);
                pending = Some(e);
            }
            ap::ListFrame::Chunk { data, .. } => {
                match pending.as_mut() {
                    Some(pe) => pe.blob.extend_from_slice(data),
                    // decoder 已执法「无待收拒 CHUNK」——此臂结构性不可达。
                    None => {
                        diag("app chunk without entry");
                        return None;
                    }
                }
            }
            ap::ListFrame::End { .. } => {
                if let Some(pe) = pending.take() {
                    finish_entry(&mut entries, &mut faces, &mut px_used, pe);
                }
                break;
            }
        }
    }

    // 通用图标 fallback：无 [ui] 图标的 app（测试控制件/系统件）不再
    // 裸 label 浮在桌面；给一枚中性圆角 tile（108×108），
    // app 域/APPUI 记账不受影响。
    let generic_id = app_icon_id(faces.len());
    faces.push(generic_face());
    for e in &mut entries {
        if e.icon == NO_ICON {
            e.icon = generic_id;
        }
    }

    let leaked: &'static [AppEntry] = Box::leak(entries.into_boxed_slice());
    set_faces(Box::leak(faces.into_boxed_slice()));
    Some(leaked)
}

/// 条目竣工：BYI1 两遍解码 + 稠密 id 赋值 + 常驻帽执法。
/// 拒面（magic/版本/几何/截断/超帽）→ `NO_ICON` + 诊断（label-only
/// 格降级，不弃整流——单条目坏件不连坐整桌）。
/// 零长 blob = 应用没声明图标（manifest 无 `[ui]` 段，svcmgr 合法降级面发
/// `blob_len=0`）——直接 `NO_ICON` 走通用回退面，不当解码错误打印
///（2026-11-27 根修第一轮：此前每靴一行 `icon decode BadMagic { got:
/// [0, 0, 0, 0] }` 的来源正是无 `[ui]` 的 APPQUIET）。
pub(crate) fn finish_entry(
    entries: &mut Vec<AppEntry>,
    faces: &mut Vec<IconFace>,
    px_used: &mut u64,
    pe: Pending,
) {
    let mut icon = NO_ICON;
    if pe.blob.is_empty() {
        entries.push(AppEntry {
            id: pe.id,
            id_len: pe.id_len,
            label: pe.label,
            label_len: pe.label_len,
            icon,
        });
        return;
    }
    // 第一遍空缓冲探尺：头合法 → BufferTooSmall{need = blob 真值 w*h}
    //（magic/版本/flags/几何拒面也在此遍全数暴露）；need ≤ 65536 由
    // decode 几何帽执法——帽/账以 blob 头为准（ENTRY 帧尺寸域非真值源）。
    match decode(&pe.blob, &mut []) {
        Ok(_) => {} // w*h ≥ 1 恒不可达（空缓冲必 BufferTooSmall）
        Err(IconError::BufferTooSmall { need, .. }) => {
            if *px_used + need as u64 > PX_CAP {
                diag(&format!("icon residency cap hit (need {need} px) -- label only"));
            } else {
                let mut px = vec![0u32; need];
                match decode(&pe.blob, &mut px) {
                    Ok(desc) => {
                        *px_used += need as u64;
                        icon = app_icon_id(faces.len());
                        faces.push(IconFace { w: desc.w, h: desc.h, px });
                    }
                    Err(e) => diag(&format!("icon decode {e:?}")),
                }
            }
        }
        Err(e) => diag(&format!("icon decode {e:?}")),
    }
    entries.push(AppEntry {
        id: pe.id,
        id_len: pe.id_len,
        label: pe.label,
        label_len: pe.label_len,
        icon,
    });
}

/// 应用图标面的稠密 id（下标 = [`faces`] 的下标）。
pub(crate) fn app_icon_id(index: usize) -> u16 {
    APP_ICON_BASE.saturating_add(index as u16)
}

/// 通用图标面（无图标 app 的 fallback；中性石板底 + 白环，只有全透明与
/// 不透明两种像素）——纯像素面，host 测试锚。
pub(crate) fn generic_face() -> IconFace {
    // 108px 源：目标 162px 由 ScaledArgb 1.5x 采样（省 1MiB 堆）。
    const S: usize = 108;
    let mut px = vec![0u32; S * S];
    let mut y = 0usize;
    while y < S {
        let mut x = 0usize;
        while x < S {
            // 圆角半径 10：四角外 = 透明。
            let cx = if x < 24 { 24 - x } else if x >= S - 24 { x - (S - 25) } else { 0 };
            let cy = if y < 24 { 24 - y } else if y >= S - 24 { y - (S - 25) } else { 0 };
            if cx * cx + cy * cy > 576 {
                px[y * S + x] = 0;
                x += 1;
                continue;
            }
            let dx = x as i32 - 53;
            let dy = y as i32 - 53;
            let d2 = dx * dx + dy * dy;
            // 白环：半径 30..=40。
            px[y * S + x] = if (1225..=2025).contains(&d2) {
                0xFFFF_FFFF
            } else {
                0xFF45_5A7A
            };
            x += 1;
        }
        y += 1;
    }
    IconFace { w: S as u32, h: S as u32, px }
}

/// 应用壳图标供件（berry-ui D28 供给槽真身——`Ui::set_icon_source`
/// 消费）。
pub struct ShellIcons;

static ICONS: ShellIcons = ShellIcons;

/// 供件引用（`&'static dyn`——供给槽生命周期面；unit static 即终身）。
pub fn icon_source() -> &'static dyn IconSource {
    &ICONS
}

impl IconSource for ShellIcons {
    fn dims(&self, id: u16) -> Option<(u32, u32)> {
        if id == WALLPAPER {
            return Some(WALLPAPER_DIM);
        }
        // 内建像素面的尺寸是定值，不依赖装载。
        if let Some(k) = DOCK_FACE_IDS.iter().position(|&i| i == id) {
            return Some(DOCK_DIMS[k]);
        }
        if id == NAV_POWER || id == NAV_POWER_ARMED {
            return Some((NAV_SRC_PX, NAV_SRC_PX));
        }
        if id == NAV_RIPPLE {
            return Some((NAV_RIPPLE_PX, NAV_RIPPLE_PX));
        }
        if id == NAV_BLANK {
            return Some((NAV_BLANK_PX, NAV_BLANK_PX));
        }
        // 符号 id 的内在尺寸：状态栏三面取蒙版尺寸，导航符号取页签条档。
        if let Some(m) = SYMBOL_MASKS.iter().find(|m| m.id == id) {
            let (w, h) = if id <= STATUS_BATTERY { (m.w, m.h) } else { (NAV_SYMBOL_PX, NAV_SYMBOL_PX) };
            return Some((w, h));
        }
        let f = faces().get((id.wrapping_sub(APP_ICON_BASE)) as usize)?;
        Some((f.w, f.h))
    }

    fn pixels(&self, id: u16) -> Option<&[u32]> {
        if id == WALLPAPER {
            return Some(&wallpaper::WALLPAPER_PX);
        }
        if let Some(f) = builtin_face(id) {
            return Some(&f.px);
        }
        let f = faces().get((id.wrapping_sub(APP_ICON_BASE)) as usize)?;
        Some(&f.px)
    }

    /// 符号面：状态栏三面与导航符号按请求的尺寸给蒙版。
    fn coverage(&self, id: u16, w: u32, h: u32) -> Option<Coverage<'_>> {
        symbol_mask(id, w, h).map(|rows| Coverage { ox: 0, oy: 0, w, h, rows })
    }

    /// 可缩放符号面：没有精确尺寸时取最接近档交界面库经 `FillMaskScaled` 缩放。
    fn coverage_nearest(&self, id: u16, w: u32, h: u32) -> Option<(Coverage<'_>, u32, u32)> {
        symbol_mask_nearest(id, w, h)
            .map(|(mw, mh, rows)| (Coverage { ox: 0, oy: 0, w: mw, h: mh, rows }, mw, mh))
    }

    fn smooth_scale(&self, id: u16) -> bool {
        id == WALLPAPER
    }

    /// 除壁纸外的面都是预乘形：`icon::decode` 的出口即预乘；电源键面与
    /// 通用面只有全透明（0x00000000）与不透明两种像素，预乘后同值；位图
    /// 条目同律。壁纸是不透明大面，留在原臂（像素逐字节不动）。
    fn premultiplied(&self, id: u16) -> bool {
        id != WALLPAPER
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 内建像素面钉板：恰 6 面（坞四段 + 电源键两面）；坞面 167×156、
    /// 电源面 66×66；armed 面与常态面仅底色异（符号同）。坞面带真透明度：
    /// 背板内点（图标之外）是 #85FAFAFA 解码后的预乘值，整条背板两端的角透明。
    #[test]
    fn builtin_faces_are_six_and_dims_pinned() {
        let f = make_builtin_faces();
        assert_eq!(f.len(), BUILTIN_FACES);
        for i in 0..4 {
            assert_eq!((f[i].w, f[i].h), DOCK_DIMS[i]);
            assert_eq!((f[i].w, f[i].h), (167, 156));
        }
        for i in 4..6 {
            assert_eq!((f[i].w, f[i].h), (NAV_SRC_PX, NAV_SRC_PX));
        }
        assert_ne!(f[4].px, f[5].px);
        let at = |f: &IconFace, x: usize, y: usize| f.px[y * 167 + x];
        let m = |c: u32| (c * 0x85 + 127) / 255;
        let plate = (0x85u32 << 24) | (m(250) << 16) | (m(250) << 8) | m(250);
        for i in 0..4 {
            assert_eq!(at(&f[i], 2, 78), plate, "坞面 {i} 的背板内点");
        }
        assert_eq!(at(&f[0], 0, 0) >> 24, 0, "首段左上角在圆角外");
        assert_eq!(at(&f[0], 0, 155) >> 24, 0, "首段左下角在圆角外");
        assert_eq!(at(&f[3], 166, 0) >> 24, 0, "末段右上角在圆角外");
        assert_eq!(at(&f[3], 166, 155) >> 24, 0, "末段右下角在圆角外");
    }

    /// 符号蒙版：桌面请求的每个 (id, 尺寸) 都有蒙版——恰长、带过渡像素、四角
    /// 透明；状态栏三面的最大覆盖率是墨色浓度、导航符号是 255；表里没有桌面
    /// 不请求的蒙版。
    #[test]
    fn symbol_masks_cover_every_requested_size() {
        // 页签条大档的边长 = berry-ui 页签条组件的 24vp×3（建树侧用的就是它）。
        assert_eq!(TAB_ICON_BIG_PX, 24 * berry_ui::pattern::DENSITY);
        // (id, 宽, 高)：状态栏三面按源尺寸；屏条三键走导航键两档；页签条三位走
        // 页签两档——尺寸都取上面导出的常量（建树侧用的就是它们）。
        let big = NAV_KEY_BIG_PX;
        let small = NAV_KEY_SMALL_PX;
        let tab = TAB_ICON_BIG_PX;
        let tab_small = TAB_ICON_SMALL_PX;
        let requests: [(u16, u32, u32); 17] = [
            (STATUS_SIGNAL, 65, 45),
            (STATUS_WIFI, 47, 45),
            (STATUS_BATTERY, 64, 45),
            (NAV_BACK, big, big),
            (NAV_BACK, small, small),
            (NAV_HOME, big, big),
            (NAV_HOME, tab, tab),
            (NAV_HOME, small, small),
            (NAV_HOME, tab_small, tab_small),
            (NAV_RECENTS, big, big),
            (NAV_RECENTS, tab, tab),
            (NAV_RECENTS, small, small),
            (NAV_RECENTS, tab_small, tab_small),
            (NAV_ROTATE, tab, tab),
            (NAV_ROTATE, tab_small, tab_small),
            (NAV_RIPPLE, NAV_RIPPLE_PX, NAV_RIPPLE_PX),
            (NAV_BLANK, NAV_BLANK_PX, NAV_BLANK_PX),
        ];
        assert_eq!((big, small, tab, tab_small), (96, 44, 72, 24), "键面与页签图标的尺寸钉板");
        assert_eq!(SYMBOL_MASKS.len(), requests.len(), "表里没有桌面不请求的蒙版");
        for (id, w, h) in requests {
            let rows = symbol_mask(id, w, h).unwrap_or_else(|| panic!("{id} 没有 {w}×{h} 的蒙版"));
            assert_eq!(rows.len(), (w * h) as usize);
            let top = if id == NAV_RIPPLE {
                NAV_RIPPLE_INK
            } else if id == NAV_BLANK {
                0
            } else if id <= STATUS_BATTERY {
                status_icons::STATUS_INK
            } else {
                255
            };
            assert_eq!(*rows.iter().max().unwrap(), top, "{id} {w}×{h} 的最大覆盖率");
            if id != NAV_BLANK {
                assert!(rows.iter().any(|&v| 0 < v && v < top), "{id} {w}×{h} 没有过渡像素");
            }
            assert_eq!(rows[0], 0, "{id} {w}×{h} 左上角");
            assert_eq!(rows[(w * h - 1) as usize], 0, "{id} {w}×{h} 右下角");
        }
    }

    /// 导航键按压圆（2026-12-05）：圆心四分之一的墨、圆外空、四角空；紧凑档键面经最近档缩放取到它；
    /// 内在尺寸是它自己的边长；id 不落进应用图标域，也不是壁纸与无图标哨兵。
    #[test]
    fn nav_ripple_mask_is_a_quarter_ink_disc() {
        let rows = symbol_mask(NAV_RIPPLE, NAV_RIPPLE_PX, NAV_RIPPLE_PX).unwrap();
        let at = |x: u32, y: u32| rows[(y * NAV_RIPPLE_PX + x) as usize];
        assert_eq!(NAV_RIPPLE_PX, 96);
        assert_eq!(at(48, 48), NAV_RIPPLE_INK, "圆心");
        assert_eq!(at(48, 8), NAV_RIPPLE_INK, "圆内靠上");
        assert_eq!(at(2, 2), 0, "角");
        assert_eq!(at(95, 95), 0, "角");
        assert_eq!(at(0, 48), NAV_RIPPLE_INK / 2, "左沿是过渡圈");
        let lit = rows.iter().filter(|&&v| v == NAV_RIPPLE_INK).count();
        let expect = (3.14159 * 47.0 * 47.0) as usize;
        assert!(lit.abs_diff(expect) < 300, "full-ink pixels {lit} vs a disc of radius 47 {expect}");
        assert_eq!(symbol_mask_nearest(NAV_RIPPLE, NAV_KEY_SMALL_PX, NAV_KEY_SMALL_PX).map(|(w, h, _)| (w, h)), Some((96, 96)));
        assert_eq!(symbol_mask_nearest(NAV_RIPPLE, 128, 128).map(|(w, h, _)| (w, h)), Some((96, 96)), "larger keys scale it up");
        let src = ShellIcons;
        assert_eq!(IconSource::dims(&src, NAV_RIPPLE), Some((NAV_RIPPLE_PX, NAV_RIPPLE_PX)));
        assert_eq!(IconSource::dims(&src, NO_ICON), None);
        assert!(NAV_RIPPLE > APP_ICON_BASE && NAV_RIPPLE < WALLPAPER && NAV_RIPPLE != NO_ICON);
        // 空符号：登记在册、放大到任何尺寸都是全零——松手后的按压面靠它保住尺寸、不着墨。
        assert_eq!(src.dims(NAV_BLANK), Some((1, 1)));
        let (w, h, blank) = symbol_mask_nearest(NAV_BLANK, NAV_KEY_BIG_PX, NAV_KEY_BIG_PX).unwrap();
        assert_eq!((w, h, blank), (1, 1, &[0u8][..]));
    }

    /// 按压圆经软光栅落笔后的真实形状：一条 FillMask 画进 300×300 的黑底面，着墨像素的外接框应是
    /// (100,100)-(195,195) 的一个圆（四角不着墨、圆心着墨）。
    #[test]
    fn nav_ripple_rasterizes_to_a_disc() {
        use berry_gfx::cmd::{CommandEncoder, Mask, MaskBlend};
        use berry_gfx::color::{TextureDesc, TextureFormat};
        use berry_gfx::queue::Queue;
        let (w, h) = (300u32, 300u32);
        let mut fb = vec![0u8; (w * h * 4) as usize];
        let desc = TextureDesc::new(w as usize, h as usize, (w * 4) as usize, TextureFormat::Rgbx).unwrap();
        let rows = symbol_mask(NAV_RIPPLE, NAV_RIPPLE_PX, NAV_RIPPLE_PX).unwrap();
        let mut enc = CommandEncoder::new();
        enc.fill_mask(
            Mask { w: NAV_RIPPLE_PX, h: NAV_RIPPLE_PX, rows },
            100,
            100,
            berry_gfx::cmd::Color { r: 255, g: 255, b: 255 },
            MaskBlend::Shape,
        )
        .unwrap();
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb, &desc, &berry_gfx::pass::PassDescriptor::clear(0, 0, 0)).unwrap();
        let px = |x: i32, y: i32| u32::from_le_bytes(fb[((y * w as i32 + x) * 4) as usize..][..4].try_into().unwrap());
        let mut x0 = w as i32;
        let mut y0 = h as i32;
        let (mut x1, mut y1) = (-1i32, -1i32);
        let mut lit = 0usize;
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                if px(x, y) & 0xFF != 0 {
                    lit += 1;
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
            }
        }
        eprintln!("DBG ripple raster bbox=({x0},{y0})-({x1},{y1}) lit={lit} center={:#x}", px(148, 148));
        assert_eq!((x0, y0, x1, y1), (100, 100, 195, 195), "the disc fills its 96x96 box");
        assert!(lit > 6000, "a disc, not a stripe: {lit}");
    }

    /// 符号几何探针（蒙版坐标 = 66 画布 × 尺寸/66）：返回键尖头朝左、开口在
    /// 中心；桌面键圆心全墨、圆外空；多任务键边框在、内芯空。坐标按
    /// `tools/genohstatus.py` 的导航键键线格（2026-12-02）：折线的顶点在画布
    /// (24.75, 33)、两臂端在 (41.25, 16.5) 与 (41.25, 49.5)；圆半径 15.59；方框
    /// 中心线边长 29（外沿 36、线宽 7）。
    #[test]
    fn symbol_masks_geometry_probes() {
        let at = |id: u16, px: i32, x: i32, y: i32| -> u8 {
            symbol_mask(id, px as u32, px as u32).unwrap()[(y * px + x) as usize]
        };
        // 返回键 96：顶点 (24.75,33) → (36,48)；两臂端 (41.25,16.5) → (60,24)、
        // (41.25,49.5) → (60,72)；开口中心 (33+10,33) → (48,48)。
        assert_eq!(at(NAV_BACK, 96, 36, 48), 255, "顶点");
        assert_eq!(at(NAV_BACK, 96, 60, 24), 255, "上臂端");
        assert_eq!(at(NAV_BACK, 96, 60, 72), 255, "下臂端");
        assert_eq!(at(NAV_BACK, 96, 48, 48), 0, "开口内");
        // 桌面键 96（空心环：外沿直径 58、线宽 10）：环心空；中行左右两弧、竖行上弧全墨。
        assert_eq!(at(NAV_HOME, 96, 48, 48), 0, "环心");
        assert_eq!(at(NAV_HOME, 96, 24, 48), 255, "左弧");
        assert_eq!(at(NAV_HOME, 96, 71, 48), 255, "右弧");
        assert_eq!(at(NAV_HOME, 96, 48, 24), 255, "上弧");
        // 多任务键 96：左边框（外沿 x=22 起、宽 10）全墨；内芯空；右边框在。
        assert_eq!(at(NAV_RECENTS, 96, 28, 48), 255, "左边框");
        assert_eq!(at(NAV_RECENTS, 96, 48, 48), 0, "内芯");
        assert_eq!(at(NAV_RECENTS, 96, 73, 48), 255, "右边框");
    }

    /// 导航键键线格（owner 2026-12-02「导航栏三个按钮图标大小不一样，很难受，要彻底
    /// 解决」；2026-12-03 起主页也是描边形）：屏条三键的蒙版量出来在同一张键线格上——
    /// 墨迹（覆盖率 ≥ 128 的像素）的外沿：返回的折线高 40 画布单位、宽 23.5；主页的
    /// 空心环外沿直径 40；多任务的方框外沿 36；三枚的线宽都是 7、都以画布中心为中心。
    /// 2026-12-02 之前三枚各定各的（大档 96 像素下旧蒙版上量的墨迹——同一口径——是
    /// 38×64、40×40、36×35，线宽 12 对 9；真屏上近白的墨比蒙版上瘦一两像素）。真源是
    /// `tools/genohstatus.py` 的键线格
    /// 常量（矢量源由它生成、哈希在它那边自检）；这里钉的是光栅之后的像素——换了
    /// 产物没过键线格就红。大档与紧凑档各量一遍。
    #[test]
    fn nav_key_glyphs_share_the_keyline() {
        fn bbox(id: u16, px: u32) -> (i32, i32, i32, i32) {
            let rows = symbol_mask(id, px, px).unwrap();
            let mut x0 = px as i32;
            let mut y0 = px as i32;
            let (mut x1, mut y1) = (-1, -1);
            for (i, &v) in rows.iter().enumerate() {
                if v >= 128 {
                    let (x, y) = ((i % px as usize) as i32, (i / px as usize) as i32);
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
            }
            (x0, y0, x1, y1)
        }
        // (尺寸, 返回的宽高, 主页环的外沿直径, 多任务的外沿, 线宽)——键线 × 尺寸/66 光栅后的像素。
        let tiers: [(u32, (i32, i32), i32, i32, i32); 2] = [(96, (34, 58), 58, 52, 10), (44, (16, 26), 26, 24, 4)];
        for (px, back, ring, square, stroke) in tiers {
            let mid = px as i32 - 1;
            let back_box = bbox(NAV_BACK, px);
            let home_box = bbox(NAV_HOME, px);
            let rec_box = bbox(NAV_RECENTS, px);
            for ((x0, y0, x1, y1), (w, h), what) in
                [(back_box, back, "返回"), (home_box, (ring, ring), "主页"), (rec_box, (square, square), "多任务")]
            {
                assert_eq!((x1 - x0 + 1, y1 - y0 + 1), (w, h), "{what}键 {px}: 墨迹不在键线上");
                assert_eq!((x0 + x1, y0 + y1), (mid, mid), "{what}键 {px}: 墨迹框没有以画布中心为中心");
            }
            // 描边类的线宽：中行从左沿起的实墨长（方框的左边、圆环的左弧在中行都是竖直段）。
            for (rows_owner, (x0, y0, _, y1), what) in
                [(NAV_RECENTS, rec_box, "多任务"), (NAV_HOME, home_box, "主页")]
            {
                let rows = symbol_mask(rows_owner, px, px).unwrap();
                let ymid = (y0 + y1) / 2;
                let run = (x0..px as i32).take_while(|&x| rows[(ymid * px as i32 + x) as usize] >= 128).count() as i32;
                assert!((run - stroke).abs() <= 1, "{what}键 {px}: 线宽 {run} 不在键线上（应 {stroke}，容光栅取整一像素）");
            }
            // 三枚彼此（量的全是上面三只蒙版框，不取档位表里的期望值）：环的外沿高与折线
            // 一样（都是方形的 20/18）、比方框外沿大一成上下；环心是空的（描边形，不是实心）。
            let (back_h, ring_w, ring_h, square_w) =
                (back_box.3 - back_box.1 + 1, home_box.2 - home_box.0 + 1, home_box.3 - home_box.1 + 1, rec_box.2 - rec_box.0 + 1);
            assert_eq!(ring_h, back_h, "{px}: 环的外沿高该等于折线的高");
            assert!(ring_w > square_w, "{px}: 圆类比方形类大一成上下（键线 40 对 36），环的外沿该比方框宽");
            let rows = symbol_mask(NAV_HOME, px, px).unwrap();
            assert_eq!(rows[(mid * px as i32 + mid) as usize], 0, "{px}: 主页是空心环，环心该空");
        }
    }

    /// 电源面几何探针：常态底透明（P0-① 裁决）、圆角外透明、顶部开口不画、
    /// 竖线段在位；armed 面同符号、暗红底块。
    #[test]
    fn power_face_geometry_probes() {
        assert_eq!(NAV_BASE_BG, 0, "常态底块恒 A==0");
        const S: usize = NAV_SRC_PX as usize;
        let at = |f: &IconFace, x: usize, y: usize| f.px[y * S + x];
        let power = power_face(NAV_BASE_BG);
        assert_eq!(at(&power, 0, 0), 0, "圆角外");
        assert_eq!(at(&power, S - 1, S - 1), 0, "圆角外");
        assert_eq!(at(&power, 33, 33 + 4 - 19), 0, "顶部开口段");
        assert_eq!(at(&power, 33, 13), NAV_GLYPH_FG, "竖线段");
        let armed = power_face(NAV_ARMED_BG);
        assert_eq!(at(&armed, 33, 13), NAV_GLYPH_FG, "armed 面同符号");
        assert_eq!(at(&armed, 5, 33), NAV_ARMED_BG, "armed 面暗红底块");
        assert_eq!(at(&armed, 0, 0), 0, "armed 面圆角外仍透明");
        // 纯几何真值探针：侧带在、顶部开口段出、竖线在。
        let c = NAV_SRC_PX as i32 / 2;
        assert!(power_glyph_covers(c + 17, c + 4));
        assert!(!power_glyph_covers(c, c + 4 - 18));
        assert!(power_glyph_covers(c, c + 4 - 12));
    }

    /// 供件分派：符号 id 给蒙版不给像素；电源键与坞是像素面不是符号；导航
    /// 符号的内在尺寸是页签条档；应用图标 id 从 [`APP_ICON_BASE`] 起。
    #[test]
    fn shell_icons_route_symbols_and_faces() {
        let src = icon_source();
        assert!(src.coverage(STATUS_SIGNAL, 65, 45).is_some());
        assert_eq!(src.dims(STATUS_SIGNAL), Some(STATUS_SIGNAL_DIM));
        assert!(src.pixels(STATUS_SIGNAL).is_none(), "状态栏三面是蒙版，没有像素面");
        assert!(src.coverage(NAV_BACK, 96, 96).is_some());
        assert!(src.coverage(NAV_BACK, 66, 66).is_none(), "蒙版按尺寸出");
        assert_eq!(src.dims(NAV_BACK), Some((NAV_SYMBOL_PX, NAV_SYMBOL_PX)));
        assert!(src.pixels(NAV_BACK).is_none(), "导航符号是蒙版，没有像素面");
        assert_eq!(src.dims(NAV_POWER), Some((NAV_SRC_PX, NAV_SRC_PX)));
        assert!(src.coverage(NAV_POWER, 66, 66).is_none(), "电源键是像素面");
        assert!(src.coverage(WALLPAPER, 1, 1).is_none());
        for (k, &id) in DOCK_FACE_IDS.iter().enumerate() {
            assert!(SYMBOL_MASKS.iter().all(|m| m.id != id), "{id} 既是像素面又是符号");
            assert_eq!(src.dims(id), Some(DOCK_DIMS[k]), "坞面尺寸是定值");
            assert!(src.coverage(id, DOCK_DIMS[k].0, DOCK_DIMS[k].1).is_none(), "坞面是像素面");
        }
        for id in [APP_ICON_BASE, APP_ICON_BASE + 1, u16::MAX] {
            assert!(SYMBOL_MASKS.iter().all(|m| m.id != id), "{id} 落进了符号域");
        }
        // 未装载应用面：应用域 id 查 None（真供件契约——debug_assert 面的
        // release 语义）。
        if faces().is_empty() {
            assert!(src.dims(APP_ICON_BASE).is_none());
            assert!(src.pixels(APP_ICON_BASE).is_none());
        }
        assert_eq!(app_icon_id(0), APP_ICON_BASE);
        assert_eq!(app_icon_id(3), APP_ICON_BASE + 3);
    }

    /// 通用 fallback 面：108×108、圆角外透明、白环带/石板底两色。
    #[test]
    fn generic_face_tile_shape() {
        let f = generic_face();
        assert_eq!((f.w, f.h), (108, 108));
        assert_eq!(f.px.len(), 108 * 108);
        let at = |x: usize, y: usize| f.px[y * 108 + x];
        assert_eq!(at(0, 0), 0); // 圆角透明
        // 环带（d2 ∈ 1225..=2025 → 白）；石板底（d2 小）。
        assert_eq!(at(53 + 35, 53), 0xFFFF_FFFF);
        assert_eq!(at(53, 53), 0xFF45_5A7A);
    }

    /// decoded_face 拒面：坏 blob → 1×1 降级面（不炸、px 单像素）。
    #[test]
    fn decoded_face_bad_blob_degrades() {
        let f = decoded_face(&[0u8; 8]);
        assert_eq!((f.w, f.h), (1, 1));
        assert_eq!(f.px.len(), 1);
    }

    /// 注册表缺省态：未装载 = 空切片（boot 门未过的常态面）；AppEntry
    /// 有效字节切片语义。
    #[test]
    fn registry_default_empty_and_entry_slices() {
        // 本测试不写 REGISTRY（boot 单写面）——只验读缺省。若同进程其他
        // 测试已装载（本 crate 测试面无人调 init/pull——cfg(not(test))
        // 门掉），此处恒空。
        if REGISTRY_PTR.load(Ordering::Acquire).is_null() {
            assert!(registry().is_empty());
        }
        let mut e = AppEntry {
            id: [0; ID_MAX],
            id_len: 0,
            label: [0; 64],
            label_len: 0,
            icon: NO_ICON,
        };
        e.id[..7].copy_from_slice(b"APPDEMO");
        e.id_len = 7;
        e.label[..3].copy_from_slice(b"App");
        e.label_len = 3;
        assert_eq!(e.id_bytes(), b"APPDEMO");
        assert_eq!(e.label_bytes(), b"App");
    }

    /// 壁纸顶区采样：行数钳制（min(240, req)）、切片长 = 宽×行、供件
    /// 壁纸特例三面。
    #[test]
    fn wallpaper_top_rows_clamps() {
        let (px, w) = wallpaper_top_rows(15);
        assert_eq!(w, WALLPAPER_DIM.0);
        assert_eq!(px.len(), 135 * 15);
        let (px_all, _) = wallpaper_top_rows(1000);
        assert_eq!(px_all.len(), 135 * 240);
        assert!(icon_source().smooth_scale(WALLPAPER));
        assert_eq!(icon_source().dims(WALLPAPER), Some(WALLPAPER_DIM));
        assert!(icon_source().pixels(WALLPAPER).is_some());
        // 状态栏三面是静态蒙版：不依赖装载就能答尺寸。
        assert_eq!(icon_source().dims(STATUS_SIGNAL), Some(STATUS_SIGNAL_DIM));
    }

    /// 条目竣工拒面：坏 blob（非 BYI 头）→ NO_ICON 条目照常入册（不弃
    /// 整流的单条降级语义）；帽账零增。
    /// 零长 blob（无 `[ui]` 段的应用——svcmgr 发 blob_len=0）：条目照入表、
    /// 图标 NO_ICON（后由通用回退面顶替）、不进解码面——每靴不再打
    /// BadMagic 诊断行。
    #[test]
    fn finish_entry_empty_blob_is_label_only_without_decode() {
        let mut entries = Vec::new();
        let mut faces: Vec<IconFace> = Vec::new();
        let faces_before = faces.len();
        let mut used = 0u64;
        let mut pe = Pending {
            id: [0; ID_MAX],
            id_len: 8,
            label: [0; 64],
            label_len: 8,
            blob: Vec::new(),
        };
        pe.id[..8].copy_from_slice(b"APPQUIET");
        pe.label[..8].copy_from_slice(b"APPQUIET");
        finish_entry(&mut entries, &mut faces, &mut used, pe);
        assert_eq!(entries.len(), 1);
        assert_eq!(&entries[0].id[..entries[0].id_len as usize], b"APPQUIET");
        assert_eq!(entries[0].icon, NO_ICON);
        assert_eq!(faces.len(), faces_before);
        assert_eq!(used, 0);
    }

    /// 条目竣工正路：合法 BYI1（2×1、一段两个不透明绿）→ 解码进面、稠密 id 从
    /// [`APP_ICON_BASE`] 起、帽账按像素数增。
    #[test]
    fn finish_entry_good_blob_becomes_app_face() {
        let mut blob = Vec::new();
        blob.extend_from_slice(b"BYI1");
        blob.extend_from_slice(&[1, 0]);
        blob.extend_from_slice(&2u16.to_le_bytes());
        blob.extend_from_slice(&1u16.to_le_bytes());
        blob.extend_from_slice(&2u16.to_le_bytes());
        blob.extend_from_slice(&0xFF00_FF00u32.to_le_bytes());
        let mut pe = Pending {
            id: [0; ID_MAX],
            id_len: 7,
            label: [0; 64],
            label_len: 3,
            blob,
        };
        pe.id[..7].copy_from_slice(b"APPGOOD");
        let mut entries = Vec::new();
        let mut faces: Vec<IconFace> = Vec::new();
        let mut used = 0u64;
        finish_entry(&mut entries, &mut faces, &mut used, pe);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].icon, APP_ICON_BASE);
        assert_eq!(faces.len(), 1);
        assert_eq!((faces[0].w, faces[0].h), (2, 1));
        assert_eq!(faces[0].px, [0xFF00_FF00; 2], "不透明像素出口原样");
        assert_eq!(used, 2);
    }

    #[test]
    fn finish_entry_bad_blob_is_label_only() {
        let mut entries = Vec::new();
        let mut faces: Vec<IconFace> = Vec::new();
        let mut used = 0u64;
        let mut pe = Pending {
            id: [0; ID_MAX],
            id_len: 7,
            label: [0; 64],
            label_len: 3,
            blob: Vec::new(),
        };
        pe.id[..7].copy_from_slice(b"APPDEMO");
        pe.blob.extend_from_slice(&[0u8; 16]); // 坏头
        finish_entry(&mut entries, &mut faces, &mut used, pe);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].icon, NO_ICON);
        assert_eq!(used, 0);
    }

    #[test]
    fn symbol_mask_nearest_picks_exact_or_best_rung() {
        // Exact match on baked nav key size.
        let (w, h, _) = symbol_mask_nearest(NAV_HOME, 96, 96).unwrap();
        assert_eq!((w, h), (96, 96));
        // Non-baked intermediate size (53x53 at 5/3 density) picks smallest rung >= 53 (72x72).
        let (w, h, _) = symbol_mask_nearest(NAV_HOME, 53, 53).unwrap();
        assert_eq!((w, h), (72, 72));
        // Larger than largest rung (128x128 at 4x density) picks largest rung (96x96).
        let (w, h, _) = symbol_mask_nearest(NAV_BACK, 128, 128).unwrap();
        assert_eq!((w, h), (96, 96));
        // Status bar icons scale cleanly from their baked rung.
        for id in [STATUS_SIGNAL, STATUS_WIFI, STATUS_BATTERY] {
            let hit = symbol_mask_nearest(id, 30, 30);
            assert!(hit.is_some(), "status icon {id} must resolve nearest mask");
        }
        assert!(symbol_mask_nearest(NAV_HOME, 0, 53).is_none());
    }
}
