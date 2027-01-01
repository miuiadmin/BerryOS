//! berry-guiproto —— GUI wire 协议纯函数库（GUI-4 段①，`berry-fsproto`/
//! `berry-psproto`/`berry-netdproto` 先例：「解析器即产品」，零分配、零
//! unsafe、输入只借用；唯一依赖 = berry-manifest——GUI-8 §4 段①/ADR #58
//! 收官：VOTE scene 字节改携 berry_intent 六档值，`Intent` 判别值经其
//! 镜像 sched/src/intent.rs 单源转发，禁第三份手抄）。
//!
//! 拓扑（docs/GUI-4实施设计草案-v1.0.md §2）：**三域 = 三对独立 channel**，不是
//! 一个 op 空间——能力即权限（客户端拿不到它域 channel 端点就结构性发不了
//! 它域 op，微内核纪律，替代「op 层鉴权」的第二套机制）：
//! - **present 域**（op 1..6）：应用 → gui-wmd 代理（GUI-5 换手，ADR #61：
//!   客户端改连 wm 域，present/hdi 客户端端归 wmd 中继，guifbd 零改动）↔
//!   显示服务端——GETINFO（能力/版本/格式协商）/ SUBMIT（提交帧）/
//!   FRAME_CALLBACK（帧完成回执，阻塞应答）/ RELEASE（归还 buffer，阻塞
//!   应答）/ VOTE（帧率投票）/ POWER_MODE（显示电源模式）；
//! - **input 域**（op 0x20..0x21）：gui-inputd（`drivers/bins/gui-inputd`）
//!   持服务端，消费者 INPUT_SUBSCRIBE（订阅）/ INPUT_POLL（拉事件批，可
//!   阻塞）——**段①唯一接线面**；
//! - **hdi 域**（op 0x40..0x43）：REG_VBLANK / VBLANK_WAIT / PREPARE /
//!   COMMIT——GUI-2 / virtio-gpu S1 挂账（§9-⑨），段①仅编解码 + 测试；
//! - **wm 域**（op 0x60..=0x7F 互斥带，v1 六 op 0x60..0x65，GUI-5 第四域）：
//!   gui-wmd 持权威窗口表（两层窗/Z 序/避让/parent·group/焦点）；**两对
//!   channel 共享同一 op 空间**——wm 服务对（GETINFO/CREATE/DESTROY/SET/
//!   TABLE_GET）+ wmd↔inputd 推送对（inputd 发 TABLE_WAIT，wmd park 至表
//!   版本新于 last_seen 应答全表快照 ≤[`WM_REP_MAX`]）。TABLE_WAIT 携
//!   last_seen = **库内首个带参阻塞请求**（vblank_wait 无参阻塞先例的带参
//!   扩展——唤醒判据进 wire，立法注记）。
//!
//! 每域独立**严格串行 RPC**（一请求一应答、队列深 1 用量，netdproto 同款
//! 纪律）；服务端→客户端「推送」一律建模为**阻塞应答**（frame_callback /
//! release / vblank_wait 阻塞到终态才应答）——严格串行下**零服务端主动
//! send**（「零唤醒」增件的结构性保证：无未决请求时服务端不发任何消息）。
//! v1 无请求序号 → 超帽不重发纪律写给 client（迟到应答滞留队列无害）。
//!
//! 通用 wire 约定（§3.0）：全字段**小端**、`u16/u32/u64` 逐字节显式拼装
//! （非 `#[repr(C)]` 结构直拷——跨边界纪律）；帧首 4B 对齐头
//! `[op u8][域内参数 a u8][域内参数 b u8][r u8]`，**保留位编码侧恒写 0、
//! 解析侧恒不校验**（前向兼容锚）；定义过的位域（SUBMIT flags /
//! PointerEvent flags/buttons）未知位双侧拒（netdproto poll flags 先例）。
//!
//! **应答烘焙线不变量**：非 OK 应答恒 1B `[st]` 永不携带数据（「超时了但
//! 带数据」的歧义形态线上不存在）；成功应答 per-op 定长（变长面用 count
//! 前缀收在定长头内）。`ST_*` 是 u8 协议错误空间（不是 errno）。
//!
//! 严格解析：截断/尾随字节/越帽/野值/未知 op 一律 None（「编不出就拒绝，
//! 不截断」）；编码器 None 契约同 netdproto（含空 out 切片）；定长帧编码
//! 器（`-> usize` 形）buf 不足 / 值域野值 = 调用方程序员错，assert 炸响
//! （psproto `encode_mem_reply` 先例）。
//!
//! **对设计稿 §6-I1 的两处笔误修正**（签名语义不变、借用形态修正，理由：
//! §0.3-2 钉死「显式小端字节串编码、非结构直拷」+ 零 unsafe 纪律 ⇒ 解析侧
//! 不可能从 `&[u8]` 安全产出借用结构切片 `&[Rect]`/`&[Sample]`/`&[u32]`）：
//! 1. 解析产物携带变长数组一律 **owned 定容数组 + len**（I3 `PumpEvent`
//!    同款形态）：`PointerEvent.history`/`PresentReq::Submit.rects`/
//!    `ReleaseRep.buffer_ids` 借用切片 → `[T; 帽]` + `*_len`/`*_count`，
//!    类型生命周期参数随之移除；
//! 2. 数据结构补 `Debug/Clone/Copy/PartialEq/Eq` derive（roundtrip 对拍
//!    面先例：netdproto Req/Reply 同款）。

#![cfg_attr(not(test), no_std)]

pub mod insets;
pub mod ltpo;

// ---------- 显示模型（2026-12-03 横屏适配；接管 2026-11-29 的两档判据）----------
//
// 两类显示。**真机档**：短边不少于 [`PHONE_MIN_SHORT`] 像素的面板——1080×1920 的竖屏与翻转
// 成 1920×1080 的横屏是同一块三倍密度面板，密度都是 [`PHONE_DENSITY`]。**调试档**：800×600
// 一类的低分窗口，密度 1，几何冻结在旧值（只给开发调试窗口与软件模拟门用）。
// 此前的判据是「宽 ≥ 600 且高 ≥ 1800 才是大档」，横屏 16:9 被判进调试档：密度 1、状态栏与
// 导航带各 44 像素、桌面图标 56 像素，在 1080P 的屏上整套界面只有竖屏的三分之一大，导航键
// 还挤在带顶上（owner 2026-12-03 指出的横屏缺陷）。
//
// 真机档里朝向决定系统栏的几何。竖屏：状态栏 39vp、导航带 45vp（owner 定的现行值）。横屏：
// 状态栏 24vp、导航带 40vp——iOS 与 Android 横屏的通行值，横屏的竖向空间只剩 360vp。导航键
// 两个朝向同尺寸（32vp），三键水平居中。
//
// 启动器（建带窗、桌面建树）、guifbd（兼容档带几何）、八个应用（字体档与组件密度）、
// berry-ui 的手指闲散都从这里取数：全树判档的唯一一处。按**显示尺寸**算，不按视口：应用
// 的视口是内容带。

/// 真机档的短边下限（像素）：1080P 一类面板的短边是 1080（行距对齐后 1088）。
pub const PHONE_MIN_SHORT: u32 = 960;
/// 真机档密度（每 vp 的像素数）。
pub const PHONE_DENSITY: u32 = 3;
/// 竖屏状态栏高（vp）。
pub const STATUS_VP_PORTRAIT: u32 = 39;
/// Watch 状态栏 vp（G5 3b-2 刀 b）——小圆屏，39vp 占比过高。
pub const STATUS_VP_WATCH: u32 = 18;
/// 横屏状态栏高（vp）。
pub const STATUS_VP_LANDSCAPE: u32 = 24;
/// 竖屏导航带高（vp）。
pub const NAV_VP_PORTRAIT: u32 = 45;
/// 横屏导航带高（vp）。
pub const NAV_VP_LANDSCAPE: u32 = 40;
/// 导航键边长（vp；两个朝向同值）。
pub const NAV_KEY_VP: u32 = 32;
/// 三键的节距（像素）：键面 96 加键间 176。
pub const NAV_PITCH_PX: u32 = 272;
/// 调试档状态栏高（像素；冻结值）。
pub const DEBUG_STATUS_H: u32 = 44;
/// 调试档导航带高（像素；冻结值）。
pub const DEBUG_NAV_H: u32 = 44;
/// 调试档导航键边长与键间（像素；冻结值）。
pub const DEBUG_NAV_KEY_PX: u32 = 44;
pub const DEBUG_NAV_GAP_PX: u32 = 76;
/// 窗口尺寸类的两道门（dp）：宽或高不足 600 是紧凑，600 到 839 是中等，840 起是展开——
/// Material 3 窗口尺寸类的通行分法。按逻辑宽高算，与朝向无关：手机竖屏是「宽紧凑、高中等」，
/// 翻转成横屏是「宽中等、高紧凑」。
pub const SIZE_CLASS_MEDIUM_DP: u32 = 600;
pub const SIZE_CLASS_EXPANDED_DP: u32 = 840;

/// 窗口尺寸类（按逻辑宽或逻辑高各判一次）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeClass {
    Compact,
    Medium,
    Expanded,
}

/// 一边的逻辑长度（dp）落在哪一档。
pub const fn size_class_for_dp(dp: u32) -> SizeClass {
    if dp >= SIZE_CLASS_EXPANDED_DP {
        SizeClass::Expanded
    } else if dp >= SIZE_CLASS_MEDIUM_DP {
        SizeClass::Medium
    } else {
        SizeClass::Compact
    }
}

/// 有理数显示密度（每 dp/vp 对应的物理像素数 = `num / den`，恒最简正分数，零浮点）。
///
/// 夹在 `[1/2, 6/1]` 之间：覆盖 0.5× 极小调试窗到 4K 加 150% 老人机大档。
/// 例：1080P = 3/1、1440P = 4/1、720P = 2/1、800×600 = 5/3、1080P 加 120% 显示比例 = 18/5。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Density {
    pub num: u16,
    pub den: u16,
}

const fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    if a == 0 { 1 } else { a }
}

impl Density {
    pub const MIN: Density = Density { num: 1, den: 2 };
    pub const ONE: Density = Density { num: 1, den: 1 };
    pub const THREE_HALVES: Density = Density { num: 3, den: 2 };
    pub const FIVE_THIRDS: Density = Density { num: 5, den: 3 };
    pub const TWO: Density = Density { num: 2, den: 1 };
    pub const THREE: Density = Density { num: 3, den: 1 };
    pub const FOUR: Density = Density { num: 4, den: 1 };
    pub const MAX: Density = Density { num: 6, den: 1 };

    /// 构造并约分至最简，夹在 `[MIN, MAX]`；零分子或零分母保守回退 `ONE`。
    pub const fn new(num: u16, den: u16) -> Density {
        if num == 0 || den == 0 {
            return Density::ONE;
        }
        let n = num as u64;
        let d = den as u64;
        if n * 2 < d {
            return Density::MIN;
        }
        if n > d * 6 {
            return Density::MAX;
        }
        let g = gcd_u64(n, d);
        Density { num: (n / g) as u16, den: (d / g) as u16 }
    }

    /// 整数密度（夹在 1..=6）。
    pub const fn from_int(n: u32) -> Density {
        let c = if n < 1 { 1 } else if n > 6 { 6 } else { n };
        Density { num: c as u16, den: 1 }
    }

    /// 面板声明的每英寸像素数 → 密度 = `dpi / 160` 四舍五入到八分之一（对齐 Android 密度桶）。
    pub const fn from_dpi(dpi: u32) -> Density {
        if dpi == 0 {
            return Density::ONE;
        }
        let mut eighths = ((dpi as u64) * 8 + 80) / 160;
        if eighths < 4 {
            eighths = 4;
        }
        if eighths > 48 {
            eighths = 48;
        }
        Density::new(eighths as u16, 8)
    }

    /// 未声明 DPI 时按短边折算（手机基准短边 360dp），四舍五入到十二分之一：
    /// 600 → 5/3（480×360dp）、720 → 2、1080 与行距对齐的 1088 → 3、1440 → 4。
    pub const fn from_short_side(short_px: u32) -> Density {
        if short_px == 0 {
            return Density::ONE;
        }
        let mut twelfths = ((short_px as u64) * 12 + 180) / 360;
        if twelfths < 6 {
            twelfths = 6;
        }
        if twelfths > 72 {
            twelfths = 72;
        }
        Density::new(twelfths as u16, 12)
    }

    /// 乘上用户显示比例（千分比，1000 = 100%，800..=1400 对应紧凑到老人机大档），
    /// 约分后仍落在 `[MIN, MAX]`；若约分后越出 u16 则量化到二十四分之一。
    pub const fn scale_permille(self, permille: u32) -> Density {
        if permille == 0 {
            return Density::MIN;
        }
        let n = (self.num as u64) * (permille as u64);
        let d = (self.den as u64) * 1000;
        if n * 2 < d {
            return Density::MIN;
        }
        if n > d * 6 {
            return Density::MAX;
        }
        let g = gcd_u64(n, d);
        let (rn, rd) = (n / g, d / g);
        if rn <= u16::MAX as u64 && rd <= u16::MAX as u64 {
            Density { num: rn as u16, den: rd as u16 }
        } else {
            let t = (n * 24 + d / 2) / d;
            Density::new(t as u16, 24)
        }
    }

    /// 逻辑单位（vp/dp）→ 物理像素（四舍五入，饱和 u32；整数密度下与手乘逐值相同）。
    pub const fn vp(self, v: u32) -> u32 {
        let d = self.den as u64;
        let q = ((v as u64) * (self.num as u64) + d / 2) / d;
        if q > u32::MAX as u64 { u32::MAX } else { q as u32 }
    }

    /// 带符号逻辑单位 → 带符号物理像素（向零对称四舍五入，饱和 i32）。
    pub const fn vp_i32(self, v: i32) -> i32 {
        let neg = v < 0;
        let mag = v.unsigned_abs();
        let d = self.den as u64;
        let q = ((mag as u64) * (self.num as u64) + d / 2) / d;
        if neg {
            if q >= 0x8000_0000 { i32::MIN } else { -(q as i32) }
        } else if q >= i32::MAX as u64 {
            i32::MAX
        } else {
            q as i32
        }
    }

    /// 分数个逻辑单位 → 物理像素：`round(num × 密度 / den)`，与 [`Density::vp`] 同一取整（`vp(v)` 即
    /// `vp_ratio(v, 1)`）。`den` 给 0 按 1 算。
    pub const fn vp_ratio(self, num: u32, den: u32) -> u32 {
        let den = if den == 0 { 1 } else { den };
        let n = self.den as u64 * den as u64;
        let q = ((num as u64) * (self.num as u64) + n / 2) / n;
        if q > u32::MAX as u64 { u32::MAX } else { q as u32 }
    }

    /// 3 倍屏上的像素基数 → 本密度的像素（`d == 3/1` 时精确等于原值）。现役界面的尺寸多以 3 倍屏
    /// 像素记录（四档字号的 em 是 14、28、42、34，栏高是 168 一类）；应用要从「3 倍屏挑档」改成
    /// 按密度连续取值时用它：`Density::vp` 只收整 vp，34 这样的数先除成 11vp 就丢精度了。
    pub const fn px3(self, v: u32) -> u32 {
        self.vp_ratio(v, 3)
    }

    /// `self` 是 `base` 的几倍（`self / base`，约分后仍夹在 `[MIN, MAX]`）：界面样式里的密度除以面板的
    /// 基准密度就是用户的显示比例。组件仍按 1 倍量尺寸的界面（启动器）只取这个倍率当密度——显示比例
    /// 100% 时恰是 1 倍，与从前逐值相同。`base` 是手造的零密度（分子或分母为 0）时按 1 倍算。
    pub const fn ratio_over(self, base: Density) -> Density {
        let base = if base.num == 0 || base.den == 0 { Density::ONE } else { base };
        let n = (self.num as u32) * (base.den as u32);
        let d = (self.den as u32) * (base.num as u32);
        // 分子分母各自夹到 u16：密度不超过 6、分母不过千出头，乘积远在界内，夹只为 const 里不溢出。
        let n = if n > u16::MAX as u32 { u16::MAX as u32 } else { n };
        let d = if d > u16::MAX as u32 { u16::MAX as u32 } else { d };
        Density::new(n as u16, if d == 0 { 1 } else { d as u16 })
    }

    /// `self` 相对 `base` 的千分比（四舍五入）——[`Density::ratio_over`] 的百分数形。设置应用的滑杆按
    /// 5% 一步，从窗口管理器下发的样式里读回显示比例时用它。手造的零密度：`base` 是就按 1 倍算，`self`
    /// 是就得 1000。
    pub const fn permille_over(self, base: Density) -> u32 {
        if self.den == 0 {
            return 1000; // 自己是零密度：当作没缩放
        }
        let base = if base.num == 0 || base.den == 0 { Density::ONE } else { base };
        let n = (self.num as u64) * (base.den as u64) * 1000;
        let d = (self.den as u64) * (base.num as u64);
        ((n + d / 2) / d) as u32
    }

    /// 物理像素 → 逻辑单位（四舍五入，饱和 u32）。
    pub const fn px_to_dp(self, px: u32) -> u32 {
        let n = self.num as u64;
        let q = ((px as u64) * (self.den as u64) + n / 2) / n;
        if q > u32::MAX as u64 { u32::MAX } else { q as u32 }
    }

    /// 最近的整数档（至少 1）。
    pub const fn round_int(self) -> u32 {
        let q = (self.num as u32 + self.den as u32 / 2) / self.den as u32;
        if q < 1 { 1 } else { q }
    }

    /// Q8 定点表示（`density × 256` 四舍五入）。
    pub const fn as_x256(self) -> u32 {
        let d = self.den as u64;
        (((self.num as u64) * 256 + d / 2) / d) as u32
    }
}

impl core::cmp::PartialOrd for Density {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl core::cmp::Ord for Density {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        ((self.num as u64) * (other.den as u64)).cmp(&((other.num as u64) * (self.den as u64)))
    }
}

impl core::fmt::Display for Density {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.den == 1 {
            write!(f, "{}", self.num)
        } else {
            write!(f, "{}/{}", self.num, self.den)
        }
    }
}

/// 显示规格：由显示尺寸算出的全部档位量（纯数据，`const` 可算）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplaySpec {
    /// 显示宽、高（像素）。
    pub w: u32,
    pub h: u32,
    /// 有理数密度（每 vp/dp 的像素数）：1080P = 3/1、1440P = 4/1、800×600 统一模型 = 5/3（过渡调试档 1/1）。
    pub density: Density,
    /// 是不是横屏（宽大于高）。
    pub landscape: bool,
    /// 是不是真机档（过渡标记：为真时系统栏与桌面走密度公式；为假时沿用调试档冻结像素）。
    pub phone: bool,
    /// 形态（G5 3b-2 刀 b）：0 未声明 / 1 Watch / 2 Phone / 3 Tablet / 4 Desktop——内核 `ShellKind`
    /// 序数（fw_cfg form / DT 注入 → `TierReceipt._rsv` → 壳）。影响 `nav_h`（Desktop/Watch 无手势
    /// 导航栏 → 0）、`status_h`（Watch 更矮）。缺 0 = 零漂移（按 Phone）。
    pub shell: u8,
}

impl DisplaySpec {
    /// 逻辑宽（dp）。
    pub const fn dp_w(&self) -> u32 {
        self.density.px_to_dp(self.w)
    }

    /// 逻辑高（dp）。
    pub const fn dp_h(&self) -> u32 {
        self.density.px_to_dp(self.h)
    }

    /// 宽的尺寸类。
    pub const fn width_class(&self) -> SizeClass {
        size_class_for_dp(self.dp_w())
    }

    /// 高的尺寸类。
    pub const fn height_class(&self) -> SizeClass {
        size_class_for_dp(self.dp_h())
    }

    /// 形态是不是桌面（4）——桌面无手势导航栏、状态栏归 WM（任务栏）。
    pub const fn is_desktop(&self) -> bool {
        self.shell == 4
    }
    /// 形态是不是手表（1）——无导航栏、状态栏更矮（18vp）。
    pub const fn is_watch(&self) -> bool {
        self.shell == 1
    }
    /// 状态栏高（像素）：竖屏 39vp、横屏 24vp 乘有理数密度；Watch 18vp；Desktop 0（归任务栏）。
    pub const fn status_h(&self) -> u32 {
        if self.is_desktop() {
            return 0;
        }
        if self.is_watch() {
            return self.density.vp(STATUS_VP_WATCH);
        }
        self.density.vp(if self.landscape { STATUS_VP_LANDSCAPE } else { STATUS_VP_PORTRAIT })
    }

    /// 导航带高（像素）：竖屏 45vp、横屏 40vp 乘有理数密度。
    /// 导航栏高（像素）：Desktop/Watch → 0（桌面无手势导航、手表无导航栏）。
    pub const fn nav_h(&self) -> u32 {
        if self.is_desktop() || self.is_watch() {
            return 0;
        }
        self.density.vp(if self.landscape { NAV_VP_LANDSCAPE } else { NAV_VP_PORTRAIT })
    }

    /// 导航键边长（像素）：32vp 乘有理数密度。
    pub const fn nav_key_px(&self) -> u32 {
        self.density.vp(NAV_KEY_VP)
    }

    /// 导航键之间的缝（像素）：按 3× 下的 272 节距随密度等比缩放，密度 3 时恰得 272 − 96 = 176。
    pub const fn nav_gap_px(&self) -> u32 {
        let d3 = (self.density.den as u64) * 3;
        let pitch = ((NAV_PITCH_PX as u64) * (self.density.num as u64) + d3 / 2) / d3;
        (pitch as u32).saturating_sub(self.nav_key_px())
    }
}

/// 统一显示模型（无调试档特例）：按可选 DPI 或短边 360dp 折算基准密度，再乘用户显示比例千分比
/// （1000 = 100%）。任何显示尺寸都走同一套公式。
pub const fn display_spec_for(w: u32, h: u32, dpi: Option<u32>, dscale_permille: u32) -> DisplaySpec {
    let short = if w < h { w } else { h };
    let base = match dpi {
        Some(d) => Density::from_dpi(d),
        None => Density::from_short_side(short),
    };
    display_spec_at(w, h, base.scale_permille(dscale_permille))
}

/// 按给定的（有效）显示密度建显示规格：密度取自界面样式（[`WmStyle`]，已含用户的显示比例）的
/// 消费面用它——[`display_spec`] 等价于密度取基准值的这一形。
pub const fn display_spec_at(w: u32, h: u32, density: Density) -> DisplaySpec {
    DisplaySpec { w, h, density: Density::new(density.num, density.den), landscape: w > h, phone: true, shell: 0 }
}

/// [`display_spec_at`] + 形态（G5 3b-2 刀 b）。`shell` 见 [`DisplaySpec::shell`]。
pub const fn display_spec_at_shell(w: u32, h: u32, density: Density, shell: u8) -> DisplaySpec {
    DisplaySpec { w, h, density: Density::new(density.num, density.den), landscape: w > h, phone: true, shell }
}

/// 显示尺寸 `(w, h)` 的显示规格——全树档位量的唯一出处（调试档已取消：所有显示尺寸一律走
/// `display_spec_for(w, h, None, 1000)` 统一有理数密度公式——800×600 得 5/3 即 480×360dp，
/// 1080P 横竖屏得 3/1，1440P 得 4/1）。
pub const fn display_spec(w: u32, h: u32) -> DisplaySpec {
    display_spec_for(w, h, None, 1000)
}

/// 历史二值档位投影（密度 ≥ 2× 为真——720P/1080P/1280×800/1440P 为真，800×600 为假，
/// 供尚未迁令牌的应用挑大号字体档；新代码直接用 [`display_spec`] 的有理数密度与尺寸类）。
pub const fn big_tier(w: u32, h: u32) -> bool {
    let d = display_spec(w, h).density;
    (d.num as u32) >= (d.den as u32) * 2
}

/// 显示尺寸 `(w, h)` 的有理数密度（每 vp/dp 的像素数）。
pub const fn density(w: u32, h: u32) -> Density {
    display_spec(w, h).density
}

/// 显示尺寸 `(w, h)` 的状态栏高（像素）。
pub const fn status_bar_h(w: u32, h: u32) -> u32 {
    display_spec(w, h).status_h()
}

/// 显示尺寸 `(w, h)` 的导航带高（像素）。
pub const fn nav_bar_h(w: u32, h: u32) -> u32 {
    display_spec(w, h).nav_h()
}

// ---------- op 表（三域）----------

/// present 域：能力/版本/格式协商（per-interface version，Wayland 先例）。
pub const OP_GETINFO: u8 = 1;
/// present 域：提交一帧（damage/帧调度/格式/帧率意图四件载体）。
pub const OP_SUBMIT: u8 = 2;
/// present 域：帧完成回执（阻塞应答——阻塞到 token 终态：呈现或被弃）。
pub const OP_FRAME_CALLBACK: u8 = 3;
/// present 域：归还 buffer（阻塞应答——阻塞到服务端确认可回收）。
pub const OP_RELEASE: u8 = 4;
/// present 域：帧率投票（幂等、无应答数据；低功耗缝 + C1）。
pub const OP_VOTE: u8 = 5;
/// present 域：显示电源模式（低功耗缝）。
pub const OP_POWER_MODE: u8 = 6;
/// present 域：输入脉冲（刀3 A6 触摸加速触发面——4B 无参、ST_OK 应答；
/// 任何持 present 端的观察者可发：v1 = 客户端输入环，inputd 直连挂
/// extras 抬帽刀）。add-only：7 前此号空缺。
pub const OP_INPUT_PULSE: u8 = 7;
/// present 域：呈现回执查询（刀4 P3——8B 请求携 frame_token，28B 应答
/// `{frame_token, presented_ns, seq, refresh_ns, flags}`；FRAME_CALLBACK
/// 16B 定长不动，本 op 是非阻塞的时序真相查询面）。add-only：8 前此号
/// 空缺（规范 v1.0 原文 0x07 与刀3 INPUT_PULSE 撞号，v1.1 修订）。
pub const OP_FRAME_TIMING: u8 = 8;
/// input 域：订阅 + 投递模式声明。
pub const OP_INPUT_SUBSCRIBE: u8 = 0x20;
/// input 域：拉事件批（可阻塞：阻塞到至少 1 个完整事件）。
pub const OP_INPUT_POLL: u8 = 0x21;
/// hdi 域：注册 vblank 通知源（随行 1 个 Event handle）。
pub const OP_REG_VBLANK: u8 = 0x40;
/// hdi 域：等下一次 vblank（阻塞应答）。
pub const OP_VBLANK_WAIT: u8 = 0x41;
/// hdi 域：buffer 进槽（随行 1 个 buffer VMO handle）。
pub const OP_PREPARE: u8 = 0x42;
/// hdi 域：提交槽到目标时刻。
pub const OP_COMMIT: u8 = 0x43;
/// hdi 域：面板能力宣告（刷新率档位表 + 率域模型 + 当前档——刷新率体系
/// 规范 §4-4；hdi 域下一空位，Q2 裁弃先例 = 不塞 present GETINFO 保留位）。
pub const OP_PANEL_CAPS: u8 = 0x44;
/// hdi 域：等下一次 vblank 并取拍点三元组 `{seq u64, ts_ns u64,
/// refresh_ns u32}`（刷新率体系规范 §4-4 事件面；刀2）。VBLANK_WAIT 的
/// 16B 应答是 GOLDEN 钉板面（ADR #60 ⑥ add-only）——三元组走本新 op
/// 24B 应答，16B 形永不动。
pub const OP_VBLANK_TIMING: u8 = 0x45;
/// wm 域：能力/版本/窗口帽协商（GUI-5；wm 域自带版本面——塞 present
/// GetinfoRep 保留位 = 协议面变更，Q2 裁弃）。
pub const OP_WM_GETINFO: u8 = 0x60;
/// wm 域：建窗（两层窗 + parent/group 字段缝 + 避让标志；ack 携 window_id）。
pub const OP_WM_CREATE: u8 = 0x61;
/// wm 域：毁窗（应答 1B OK）。
pub const OP_WM_DESTROY: u8 = 0x62;
/// wm 域：掩码式属性设置（几何/可见/Z 同帧原子生效；应答 1B OK）。
pub const OP_WM_SET: u8 = 0x63;
/// wm 域：拉窗口表快照（非阻塞全量）。
pub const OP_WM_TABLE_GET: u8 = 0x64;
/// wm 域：等表变更快照（阻塞应答——携 last_seen 版本号，表已新立即答）。
pub const OP_WM_TABLE_WAIT: u8 = 0x65;
// ---------- 波2 输入焦点协议（六波方案步骤 3——add-only 扩面） ----------
//
// guiproto add-only 纪律：只增常量与新编解码函数，不动任何既有 op 的
// 字节面；服务端执法（wmd/guifbd 侧）挂波3 接线。

/// wm 域：焦点请求（客户端 → wmd：申请/让出焦点。payload `[op][win][r16]`）。
pub const OP_WM_FOCUS: u8 = 0x66;
/// wm 域：返回键路由（导航窗 → wmd：路由到焦点窗；payload `[op][r24]`）。
pub const OP_WM_BACK: u8 = 0x67;
/// input 域：授权注入（softime/测试 → gui-inputd：以真实输入同一事件面
/// 注入键盘/文本事件；payload `[op][dev_kind][key/text...]`——dev_kind =
/// DEV_KEYBOARD 的 code = Linux input 码（EV_KEY 泵同词汇，softime 镜像；
/// 与 INPUT_POLL 出向覆载的翻译后字节构成两域分注，见 DEV_KEYBOARD 注）。
/// 授权面（谁可注入）执法在 inputd 服务端。
pub const OP_INPUT_INJECT: u8 = 0x22;

/// 应用通知宿主（启动器）请求。两种键两种帧长，按键分家：
///
/// - 键 1 [`HOST_NOTIFY_TZ`]：`[op][key][value i16 小端]`（恰 4B）。
/// - 键 2 [`HOST_NOTIFY_LOCALE`]：`[op][key][hour][lang][region ×2][zone][保留 = 0]`（恰 8B，
///   见 [`HostLocaleNotify`]）。
/// - 键 3 [`HOST_NOTIFY_RECENTS`]：`[op][key][style 0/1][0]`（恰 4B——2026-12-03 卡片多任务的排布）。
///
/// 走应用与启动器之间的输入通道——那条通道是应用能主动对启动器说话的唯一现成面（此前只有
/// INPUT_POLL 一种请求，按首字节分 op、再按第二字节分键）。不走文件的理由是结构性的：fs
/// 服务那条通道全系统共用、同一时刻只许一个读者（两个读者 = 应答互劫，svcmgr 的「唯一活跃
/// 客户」纪律），启动器在应用相位不碰 fs（2026-11-29 时区刀第一版让启动器关掉设置后读文件，
/// 云桌面数据盘的拷贝上每次必卡 90 秒）。
pub const OP_HOST_NOTIFY: u8 = 0x23;

/// [`OP_HOST_NOTIFY`] 的键：时区偏移（分钟，东正西负；值域单源在 berry-ui 的 `time` 模块）。
/// 2026-11-29 到 2026-12-03 之间设置应用报这一个键；此后时区由地区定出，改报
/// [`HOST_NOTIFY_LOCALE`]——这一个键照旧认（协议只增不改）。
pub const HOST_NOTIFY_TZ: u8 = 1;

/// [`OP_HOST_NOTIFY`] 的键：语言与地区（2026-12-03 桌面三件）。值是定长 8 字节的
/// [`HostLocaleNotify`]。
pub const HOST_NOTIFY_LOCALE: u8 = 2;
/// [`OP_HOST_NOTIFY`] 的键：多任务卡片排布（0 卡片堆叠、1 悬浮卡片——2026-12-04 起对调；4 字节 `[op][3][style][0]`）。
pub const HOST_NOTIFY_RECENTS: u8 = 3;

/// [`HostLocaleNotify`] 的帧长（含 op 与键）。
pub const HOST_LOCALE_NOTIFY_LEN: usize = 8;

/// [`HostLocaleNotify::lang`]：简体中文。
pub const HOST_LANG_ZH_HANS: u8 = 0;
/// [`HostLocaleNotify::lang`]：英文。
pub const HOST_LANG_EN: u8 = 1;

/// [`HOST_NOTIFY_LOCALE`] 的值。启动器收到后按它重排状态栏的时刻（上下午字样、十二或
/// 二十四小时制）与桌面的文案；规范形与值域单源在 `berry-prefs`（设置文件的九键），这里
/// 只管线上的字节。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostLocaleNotify {
    /// 时间制那一项：0 自动、1 十二小时制、2 二十四小时制。
    pub hour: u8,
    /// 界面语言：[`HOST_LANG_ZH_HANS`] 或 [`HOST_LANG_EN`]。
    pub lang: u8,
    /// 地区代码：ISO 3166-1 alpha-2，两个大写 ASCII 字母。
    pub region: [u8; 2],
    /// 地区内时区覆盖在该地区名下的序号；[`HOST_ZONE_DEFAULT`] = 不覆盖（取地区的默认时区）。
    pub zone: u8,
}

/// [`HostLocaleNotify::zone`]：不覆盖时区。
pub const HOST_ZONE_DEFAULT: u8 = 255;

/// 窗口层：服务层（软键盘 softime 等——压 SYSTEM 之上、独立合成带）。
pub const WM_LAYER_SERVICE: u8 = 2;

/// input 域设备类（PointerEvent.device_id 高位带——指针帧 v1 device_id
/// = 0 恒触屏；键盘/文本注入事件的 dev_kind 字节值域；DEV_KEYBOARD 另
/// 有 INPUT_POLL 出向覆载义，见其分注）：触摸屏。
pub const DEV_POINTER: u8 = 0;
/// 键盘（key 事件）。code 两域双口径（原单口径注「code = ASCII 可打印
/// 字节或控制键」只对出向成立，本批分注澄清）：
/// - 入向 OP_INPUT_INJECT：code = Linux input 码（gui-inputd EV_KEY
///   feed 泵同词汇——非 BerryOS 私码；softime 镜像 KEY_BACKSPACE=14/
///   KEY_ENTER=28，user/berry-softime/src/lib.rs）。
/// - 出向覆载 INPUT_POLL：inputd 把键盘事件借 PointerEvent 32B 定长帧
///   出向——device_id = DEV_KEYBOARD 时 x = 翻译后出向字节（ASCII 可
///   打印 + 控制码 0x0A 回车/0x08 退格/0x09 Tab/0x1B Esc + Ctrl 组合码
///   `c and 0x1F`）、phase = PHASE_DOWN、其余字段 0/合法占位；v1 只发
///   按下（release 不上 wire）。
pub const DEV_KEYBOARD: u8 = 1;
/// 文本提交（IME 提交面——payload = ASCII 字节串）。
pub const DEV_TEXT: u8 = 2;

// ---------- 波3 wm 事件通道（六波方案步骤 4 / 波3设计 §3——add-only） ----------
//
// guiproto add-only 纪律同波2：只增常量与新编解码函数，不动任何既有 op
// 的字节面。事件通道 = wm 域旁路单帧通道——WM_CREATE 应答随行 gift 的
// 属主端（表项记属主）或 OP_WM_SUBSCRIBE 订阅端（无窗跟随者面），只承载
// 下列三帧型，不与 wm_srv 请求面混跑。帧型带 0x90..=0x9F 落在全部 op 带
// （present 1..=6 / input 0x20..=0x22 / hdi 0x40..=0x43 / wm 0x60..=0x7F）
// 之外——错投任一请求分发面恒 ST_BAD，结构性防错投（wm 带互斥 Q1 同法）。

/// wm 域：订阅表变更事件通道（无窗跟随者——guifbd 表快照「通知驱动 +
/// 异步拉取」面，波3设计 §4）；ack = 1B ST_OK + 随行恰 1 handle（订阅者
/// 事件通道客户端端）。表跟随纪律（波3设计 §9）：TABLE_WAIT 冻结零新增
/// 驻留者，跟随一律走本通道通知 + TABLE_GET 快照。
pub const OP_WM_SUBSCRIBE: u8 = 0x68;

// ---------- per-app wm 通道（K1——launcher/各 [ui] app 独占通道面） ----------
//
// add-only 纪律同波2/波3：只增常量与新编解码函数，不动任何既有 op 的
// 字节面。0x69/0x6A 落 wm 域 0x60..=0x7F 带内（0x68 之后顺位），与
// 0x90..=0x9F 事件帧带外互不认领（帧型带隔离——新 codec 与 parse_wm_evt
// 双向钉板）。

/// wm 域：per-app 通道挂接（K1：客户端 → wmd 控制通道发）。请求恰 1B
/// `[op]` + 随行恰 1 handle（对端 srv 端——能力随消息迁入 wmd apps 表，
/// 应答面自此走该新通道——共享 dup 单 FIFO 应答互截缺陷的结构性解）；
/// 应答 = wmd 在**新通道**上回 1B ST_OK + 随行恰 1 handle（wmd 自持
/// srv 端的 TRANSFER 别名——DETACH 寻址面）。恰 1 随行的执法在 wmd
/// on_wm 分发层（wm 域零随行门之前——0x69 是 wm 域唯一合法随行 op）。
pub const OP_WM_ATTACH: u8 = 0x69;
/// wm 域：per-app 通道摘除（K1：app 退出的 wmd 侧槽回收面——app_reap_tail
/// 经控制通道发）。请求 5B `[op][srv_handle u32 LE]` 零随行；应答 1B
/// ST_OK/ST_BAD（wm_srv 控制通道回）。`srv_handle` 语义 = wmd apps 表项
/// handle 值（wmd 命名空间——内核 handle 表按进程私有、随行迁移必重编号，
/// 跨进程 id 不互通；寻址合同细面见 wmd 侧实现注）。
pub const OP_WM_DETACH: u8 = 0x6A;
/// wm 域：带角色的 per-app 通道挂接（GUI 根修 svc 车道——add-only；随行语义
/// 同 0x69：对端 srv 端随帧迁入 apps 表，应答走新通道）。请求恰 2B
/// `[op][role u8]` + 随行恰 1 handle；应答 4B `[st=0][session u16 LE][r]` +
/// 随行恰 1 handle（wmd 自持 srv 端的 TRANSFER 别名，同 0x69）。`session` 是
/// wmd 签发的会话号（1..=0xFFFF，跳 0）——跨进程 handle 值不互通，会话号是
/// 控制面（[`OP_WM_SESSION`]）寻址该通道的唯一合法键。角色决定该通道所建
/// 窗的归类：[`WM_ROLE_SHELL`] 建的窗在快照里带 [`WM_WIN_F_DESKTOP`]。
/// 只在控制通道受理（[`wm_op_control_only`]）——app 通道发来 ST_BAD。
pub const OP_WM_ATTACH_ROLE: u8 = 0x6B;
/// wm 域：按会话号查窗与前台化（控制通道发，零随行——svcmgr 用）。请求 8B
/// `[op][r][session u16 LE][act u8][r16]`；`act` = [`WM_SESSION_QUERY`] 只查
/// 不动表、[`WM_SESSION_SHOW`] 把该会话最上一枚自有窗露出来（隐藏则取消
/// 隐藏并聚焦——v1 单可见应用：其余可见的非桌面 APP 层窗随之收起）。应答
/// 会话在册 = 4B `[st=0][n_wins u8][n_vis u8][r]`（`n_wins` = 该会话名下窗
/// 数、`n_vis` = 其中可见窗数，动作之后取值）；会话号不认识 = 1B ST_NOENT
/// （烘焙线：非 OK 恒 1B）。畸形帧 1B ST_BAD。
pub const OP_WM_SESSION: u8 = 0x6C;
/// wm 域：按会话号取最上一枚应用窗的元信息与最近一帧缓冲的只读 VMO 句柄（2026-12-03 卡片
/// 多任务，桌面壳或控制通道可发，普通应用通道 ST_BAD）。请求 4B `[op][sid u16 LE][0]`；
/// 应答 18B [`WmSnapRep`]（`has_frame` 为真时随行恰 1 只读 VMO 句柄）；会话无窗 = 1B ST_NOENT。
pub const OP_WM_SNAPSHOT: u8 = 0x6D;

/// wm 域：动态安全区查询（2026-12-03 系统栏与安全区契约——add-only）。请求恰 4B
/// `[op][r][r16]` 零随行；成功应答恰 13B `[st=0][status_top u16][nav_bottom u16]
/// [cutout_left u16][cutout_right u16][ime_bottom u16][src u8]`，非 OK 恒 1B。
/// 由 wmd 按在场可见 SYSTEM 窗实时推导，客户端与组件库不再硬编码系统栏像素高度。
pub const OP_WM_INSETS: u8 = 0x6E;
/// wm 域：更新应用窗系统栏墨色（add-only）。请求恰 8B
/// `[op][r][r16][window_id u16 LE][bar_flags u8][r]` 零随行；应答 1B ST_OK/ST_NOENT/ST_BAD。
/// `bar_flags` 位域见 [`WM_BAR_F_STATUS_DARK_INK`]/[`WM_BAR_F_NAV_DARK_INK`]——
/// 只报深浅墨、不报栏色。
pub const OP_WM_BAR_STYLE: u8 = 0x6F;
/// wm 域：状态栏轻点回顶投递（add-only，启动器 → wmd 焦点非桌面 APP 窗属主事件通道）。
/// 请求恰 4B `[op][r][r16]` 零随行；应答 1B ST_OK/ST_NOENT/ST_BAD。
pub const OP_WM_SCROLL_TOP: u8 = 0x70;
/// wm 域：界面样式查询与设置（2026-12-04 显示适配与设计令牌底座第 4 步——add-only）。样式由 wmd
/// 持有、全体图形进程共用：主题档、显示密度（分子分母，已含用户的显示比例）、字号比例与圆角系数，
/// 线形见 [`WmStyle`]。查询请求恰 4B `[op][WM_STYLE_GET][r16]` 零随行，成功应答恰 10B
/// `[st=0][样式体 9B]`，非 OK 恒 1B；设置请求恰 13B `[op][WM_STYLE_SET][r16][样式体 9B]`，应答 1B
/// ST_OK/ST_BAD。设置成功后 wmd 向全体窗属主与订阅者广播 [`WM_EVT_STYLE`]；值没变也答 OK、不广播。
pub const OP_WM_STYLE: u8 = 0x71;
/// G5 刀 1：窗口布局形态查询/设置（桌面壳或控制通道可发；普通应用 ST_BAD——同 INSETS 口径）。
/// 请求 `[op][act][r16]`（GET）或 `[op][act=1][r16][layout u8][r×3]`（SET）；
/// 应答 `[st=0][layout u8][r×2]`（4B）或 1B 非 OK。
pub const OP_WM_LAYOUT: u8 = 0x72;
/// G3 刀 2：OP_WM_HINGE——壳/合成器（传感器路径）喂铰链姿态，8B 体 = 铰链块 `[x u16][y u16][w u16][angle_deg u16]`
/// （h 不上线，消费者按屏算）。门与 STYLE/LAYOUT 同。
pub const OP_WM_HINGE: u8 = 0x73;
/// 只许在控制通道（wmd 的 wm_srv 端——svcmgr 的 dup 源）受理的 wm 域 op：
/// [`OP_WM_ATTACH_ROLE`] 与 [`OP_WM_SESSION`]。wmd 对从 app 通道到达的这两
/// 枚回 1B ST_BAD 并关收随行——挂接进 apps 表的通道不能给自己换角色、不能
/// 寻址别的会话（第二轮契约审查：协议注写「CREATE 不能自封——只有挂接角色
/// 能」，挂接角色本身也得有同样的门）。门按**到达通道**判，不按发送者判：
/// 持有 wm_srv 裸端（或其 dup）的进程照样能发——存量面是开机自检件
/// gfxdemo（svcmgr 把 wm_cli 直递给它），所以本门挡的是「已挂接的 app」，不是
/// 「非桌面壳的任何进程」。
pub fn wm_op_control_only(op: u8) -> bool {
    op == OP_WM_ATTACH_ROLE || op == OP_WM_SESSION
}
/// 挂接角色：普通应用（缺省归类——窗不带桌面旗标）。
pub const WM_ROLE_APP: u8 = 0;
/// 挂接角色：桌面壳（启动器——名下窗在快照里带 [`WM_WIN_F_DESKTOP`]，判
/// 「有应用在前台」时排除）。
pub const WM_ROLE_SHELL: u8 = 1;
/// 会话动作：只查（零副作用）。
pub const WM_SESSION_QUERY: u8 = 0;
/// 会话动作：前台化（取消隐藏 + 聚焦，单可见执法）。
pub const WM_SESSION_SHOW: u8 = 1;
/// [`OP_WM_STYLE`] 的动作：查询。
pub const WM_STYLE_GET: u8 = 0;
/// [`OP_WM_STYLE`] 的动作：设置。
pub const WM_STYLE_SET: u8 = 1;
/// 样式体长：`[flags][density_num u16 LE][density_den u16 LE][font_permille u16 LE][radius_permille u16 LE]`。
pub const WM_STYLE_BODY_LEN: usize = 9;
/// [`OP_WM_STYLE`] 查询成功应答恰长（`[st][样式体]`）。
pub const WM_STYLE_REP_LEN: usize = 10;
/// [`OP_WM_STYLE`] 设置请求恰长（`[op][act][r16][样式体]`）。
pub const WM_STYLE_SET_REQ_LEN: usize = 13;
/// [`WM_EVT_STYLE`] 帧恰长（`[kind][样式体]`）。
pub const WM_EVT_STYLE_LEN: usize = 10;
/// 样式旗标：暗色主题。
pub const WM_STYLE_F_DARK: u8 = 0x01;

/// G5 刀 1：窗口布局形态。刀 1 **只实现 `Fullscreen`**（现状——每窗自决全屏，wmd 只记
/// Z 序/焦点）；其余三值是 wire 合法但 wmd `SET` 返 `ST_BAD`、`GET` 恒返 `Fullscreen`
/// ——枚举先占位，刀 2（`SplitV/SplitH`）刀 3（`Free`）逐个放行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum WmLayout {
    Fullscreen = 0,
    SplitV = 1,
    SplitH = 2,
    Free = 3,
}

pub const WM_LAYOUT_FULLSCREEN: WmLayout = WmLayout::Fullscreen;
/// 形态 → 窗口布局缺省（G5 §2.2 表 / 3b-2 刀 c）：Watch(1)/Phone(2)/未声明(0) → Fullscreen
///（单窗口 + 壳导航）；Tablet(3) → SplitV（上下分屏多任务）；Desktop(4) → Free（自由窗口 +
/// 标题栏——`WM_SYS_F_TITLEBAR`）。未知 → Fullscreen（零漂移）。
pub const fn default_wm_layout_for(shell: u8) -> WmLayout {
    match shell {
        3 => WmLayout::SplitV,
        4 => WmLayout::Free,
        _ => WmLayout::Fullscreen,
    }
}

pub const fn wm_layout_known(v: u8) -> bool {
    matches!(v, 0..=3)
}

pub const fn wm_layout_from_u8(v: u8) -> Option<WmLayout> {
    Some(match v {
        0 => WmLayout::Fullscreen,
        1 => WmLayout::SplitV,
        2 => WmLayout::SplitH,
        3 => WmLayout::Free,
        _ => return None,
    })
}

/// [`OP_WM_LAYOUT`] 的动作：查询 / 设置。
pub const WM_LAYOUT_GET: u8 = 0;
pub const WM_LAYOUT_SET: u8 = 1;
/// 布局查询成功应答恰长：`[st][layout u8][r][r]`（4B——对齐 4B 请求头）。
pub const WM_LAYOUT_REP_LEN: usize = 4;
/// 布局设置请求恰长：`[op][act=SET][r16][layout u8][r][r][r]`（8B）。
pub const WM_LAYOUT_SET_REQ_LEN: usize = 8;
/// 字号比例的合法范围（千分比）：与界面库 `tokens::FONT_SCALE_MIN`、`tokens::FONT_SCALE_MAX` 逐值相同
/// （界面库那边有测试对账）。
pub const WM_STYLE_FONT_PERMILLE_MIN: u16 = 800;
pub const WM_STYLE_FONT_PERMILLE_MAX: u16 = 2000;
/// 圆角系数上限（千分比，0 = 全直角）：与界面库 `tokens::RADIUS_SCALE_MAX` 逐值相同。
pub const WM_STYLE_RADIUS_PERMILLE_MAX: u16 = 1500;
/// 事件帧型：返回键投递（wmd → 焦点窗属主；`[kind][wid u16][r]`——500ms
/// 无 BACK_ACK 且无表变更则 wmd 兜底 DESTROY，wire 只管投递不管兜底）。
pub const WM_EVT_BACK: u8 = 0x90;
/// 事件帧型：表变更通知（wmd → 全体属主/订阅者；`[kind][version u32]`——
/// 尽力而为：非阻塞 send 满即丢，真值恒经 TABLE_GET 快照，丢弃至多迟一拍）。
pub const WM_EVT_TABLE: u8 = 0x91;
/// 事件帧型：返回应答（属主 → wmd，1B 无域——解除 500ms 兜底槽）。
pub const WM_EVT_BACK_ACK: u8 = 0x92;
/// 事件帧型：窗可见性变更通知（wmd → 该窗属主；4B `[kind][wid u16 LE][vis u8]`，
/// `vis` 取 [`WM_VIS_HIDE`]/[`WM_VIS_SHOW`]——窗被系统收起（单可见执法、
/// 会话前台化）或重新露出时各发一次。非阻塞 send 满即丢，但 wmd 给该窗
/// 锁一个待发位（只记最新的 vis 值），属主通道排空后补发；属主已死（通道
/// 病态）则关通道降级为无通道窗。属主收到 `vis=SHOW` 应重画一帧：共享帧
/// 缓存下它被收起期间画面已被桌面盖掉。
pub const WM_EVT_VIS: u8 = 0x93;
/// 事件帧型：点状态栏回顶通知（wmd → 焦点应用窗属主；恰 4B `[kind][wid u16 LE][r]`，
/// 与 [`WM_EVT_BACK`] 同形；应用收到后将当前主滚动视图滚回顶部）。
pub const WM_EVT_SCROLL_TOP: u8 = 0x94;
/// 事件帧型：界面样式变更通知（wmd → 全体窗属主与订阅者；恰 10B `[kind][样式体 9B]`——尽力而为，
/// 非阻塞 send 满即丢，真值恒经 [`OP_WM_STYLE`] 查询，丢弃至多迟一拍）。
pub const WM_EVT_STYLE: u8 = 0x95;
/// 事件帧型：返回键已被应用在应用内消费（属主 → wmd，1B 无域；2026-12-05 返回层级）。应用在二级页上收到
/// 返回键、自己退回了一级，回这一帧，wmd 撤掉这一次返回的兜底、窗不动。与 [`WM_EVT_BACK_ACK`] 互斥：
/// 那一帧的意思是「收到了，我会在两秒内销窗」。
/// 事件帧型：窗口配置变化（add-only，固定 22B，小端）。
pub const WM_EVT_CONFIGURE: u8 = 0x97;
/// 事件帧型：显示形态/输入能力变化（add-only，固定 11B，小端；末字节保留=0）。
pub const WM_EVT_BACK_HANDLED: u8 = 0x96;
/// 事件帧型：显示形态/输入能力变化。
pub const WM_EVT_DISPLAY_METRICS: u8 = 0x98;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WmConfigureMetrics { pub window_id:u16, pub width_vp:u32, pub height_vp:u32, pub safe_top:u16, pub safe_bottom:u16, pub safe_left:u16, pub safe_right:u16, pub safe_ime:u16, pub src_bits:u8 }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WmDisplayMetrics { pub shell_kind:u8, pub density_q8:u32, pub input_caps:u32 }
pub const WM_EVT_CONFIGURE_LEN: usize = 22;
pub const WM_EVT_DISPLAY_METRICS_LEN: usize = 11;
pub const WM_EVT_SRC_KNOWN: u8 = 0b11;
pub const WM_INPUT_CAP_KNOWN: u32 = 0b111;
fn wm_shell_kind_known(v:u8)->bool { v<=4 }
pub fn encode_wm_evt_configure(out: &mut [u8], v: WmConfigureMetrics) -> Option<usize> {
    if out.len() < WM_EVT_CONFIGURE_LEN || v.width_vp == 0 || v.height_vp == 0 || v.src_bits & !WM_EVT_SRC_KNOWN != 0 { return None; }
    out[0] = WM_EVT_CONFIGURE;
    out[1..3].copy_from_slice(&v.window_id.to_le_bytes());
    out[3..7].copy_from_slice(&v.width_vp.to_le_bytes());
    out[7..11].copy_from_slice(&v.height_vp.to_le_bytes());
    for (i, x) in [v.safe_top, v.safe_bottom, v.safe_left, v.safe_right, v.safe_ime].into_iter().enumerate() {
        out[11 + i * 2..13 + i * 2].copy_from_slice(&x.to_le_bytes());
    }
    out[21] = v.src_bits;
    Some(WM_EVT_CONFIGURE_LEN)
}

pub fn parse_wm_evt_configure(b: &[u8]) -> Option<WmConfigureMetrics> {
    if b.len() != WM_EVT_CONFIGURE_LEN || b[0] != WM_EVT_CONFIGURE { return None; }
    let width = u32::from_le_bytes(b[3..7].try_into().ok()?);
    let height = u32::from_le_bytes(b[7..11].try_into().ok()?);
    if width == 0 || height == 0 || b[21] & !WM_EVT_SRC_KNOWN != 0 { return None; }
    Some(WmConfigureMetrics { window_id: u16::from_le_bytes([b[1], b[2]]), width_vp: width, height_vp: height,
        safe_top: u16::from_le_bytes([b[11], b[12]]), safe_bottom: u16::from_le_bytes([b[13], b[14]]),
        safe_left: u16::from_le_bytes([b[15], b[16]]), safe_right: u16::from_le_bytes([b[17], b[18]]),
        safe_ime: u16::from_le_bytes([b[19], b[20]]), src_bits: b[21] })
}

pub fn encode_wm_evt_display_metrics(out: &mut [u8], v: WmDisplayMetrics) -> Option<usize> {
    if out.len() < WM_EVT_DISPLAY_METRICS_LEN || !wm_shell_kind_known(v.shell_kind) || v.density_q8 == 0 || v.input_caps & !WM_INPUT_CAP_KNOWN != 0 { return None; }
    out[0] = WM_EVT_DISPLAY_METRICS; out[1] = v.shell_kind;
    out[2..6].copy_from_slice(&v.density_q8.to_le_bytes()); out[6..10].copy_from_slice(&v.input_caps.to_le_bytes()); out[10] = 0;
    Some(WM_EVT_DISPLAY_METRICS_LEN)
}

pub fn parse_wm_evt_display_metrics(b: &[u8]) -> Option<WmDisplayMetrics> {
    if b.len() != WM_EVT_DISPLAY_METRICS_LEN || b[0] != WM_EVT_DISPLAY_METRICS || b[10] != 0 { return None; }
    let density = u32::from_le_bytes(b[2..6].try_into().ok()?); let caps = u32::from_le_bytes(b[6..10].try_into().ok()?);
    if !wm_shell_kind_known(b[1]) || density == 0 || caps & !WM_INPUT_CAP_KNOWN != 0 { return None; }
    Some(WmDisplayMetrics { shell_kind: b[1], density_q8: density, input_caps: caps })
}

// ---------- wm 域值域（GUI-5；钦定位域未知位双侧拒）----------

/// 窗口层：应用层（桌面/普通窗）。
pub const WM_LAYER_APP: u8 = 0;
/// 窗口层：系统层（状态栏等——压应用层任意 Z）。
pub const WM_LAYER_SYSTEM: u8 = 1;
/// CREATE flags：申请几何避让系统层（wmd 写有效几何进表，不变量式重推导）。
pub const WM_CREATE_F_AVOID_SYS: u8 = 1 << 0;
/// CREATE flags：铺到边全屏窗（有效矩形等于物理显示矩形，与 [`WM_CREATE_F_AVOID_SYS`]
/// 互斥——双置由 wmd 策略面拒 `ST_BAD`；应用经 [`OP_WM_INSETS`] 避让系统栏）。
pub const WM_CREATE_F_EDGE_TO_EDGE: u8 = 1 << 1;
/// CREATE flags：状态栏区域初始使用深色符号墨（0 = 浅色/白墨，1 = 深色/黑墨）。
pub const WM_CREATE_F_STATUS_DARK_INK: u8 = 1 << 2;
/// CREATE flags：导航带区域初始使用深色符号墨（0 = 浅色/白墨，1 = 深色/黑墨）。
pub const WM_CREATE_F_NAV_DARK_INK: u8 = 1 << 3;
/// 系统层窗角色（承载在 `WM_LAYER_SYSTEM` 窗的 `group` 字段；非系统层与老窗恒 0）。
pub const WM_SYS_ROLE_NONE: u8 = 0;
pub const WM_SYS_ROLE_STATUS: u8 = 1;
pub const WM_SYS_ROLE_NAV: u8 = 2;
pub const WM_SYS_ROLE_OVERLAY: u8 = 3;
/// G5 刀 3b-1：系统层窗是**标题栏**（`group` bit 2；`parent` 指向所挂的 APP 窗 id）。
/// 角色两位（bit 0–1）仍按 rect 位置推（标题栏在顶 → STATUS 语义——它确实要进 `status_top`
/// inset，让 APP 内容让位）。wmd 不画标题栏——它在 `Free` 布局下给标题栏窗**派生** rect
///（贴所挂窗顶、[`WM_TITLEBAR_H`] 高），Launcher/壳读快照画。
pub const WM_SYS_F_TITLEBAR: u8 = 1 << 2;
/// 标题栏高（px）——与 `WM_SYS_ROLE_STATUS` 的典型状态栏同量级；刀 3b-1 定 40。
pub const WM_TITLEBAR_H: u16 = 40;

/// [`OP_WM_BAR_STYLE`] 墨色位域：状态栏使用深色符号墨。
pub const WM_BAR_F_STATUS_DARK_INK: u8 = 1 << 0;
/// [`OP_WM_BAR_STYLE`] 墨色位域：导航带使用深色符号墨。
pub const WM_BAR_F_NAV_DARK_INK: u8 = 1 << 1;
/// [`WmInsets::src`] 来源位域：状态栏在场可见。
pub const INSETS_SRC_STATUS: u8 = 1 << 0;
/// [`WmInsets::src`] 来源位域：导航带在场可见。
pub const INSETS_SRC_NAV: u8 = 1 << 1;
/// [`WmInsets::src`] 来源位域：挖孔区生效。
pub const INSETS_SRC_CUTOUT: u8 = 1 << 2;
/// [`WmInsets::src`] 来源位域：输入法软键盘在场。
pub const INSETS_SRC_IME: u8 = 1 << 3;
/// SET mask 位：几何四槽（x/y/w/h）。
pub const WM_SET_F_GEOM: u8 = 1 << 0;
/// SET mask 位：可见槽（vis）。
pub const WM_SET_F_VIS: u8 = 1 << 1;
/// SET mask 位：Z 序槽（z）。
pub const WM_SET_F_Z: u8 = 1 << 2;
/// SET vis 槽值：隐藏。
pub const WM_VIS_HIDE: u8 = 0;
/// SET vis 槽值：显示。
pub const WM_VIS_SHOW: u8 = 1;
/// WmEntry flags 位：可见（wm_hit_test 唯一参选位）。
pub const WM_WIN_F_VISIBLE: u8 = 1 << 0;
/// WmEntry flags 位：持焦点（wmd 单焦点窗策略面）。
pub const WM_WIN_F_FOCUSED: u8 = 1 << 1;
/// WmEntry flags 位：桌面壳自有窗（启动器经 [`WM_ROLE_SHELL`] 角色通道建的
/// 窗——桌面自窗与状态栏；GUI 根修契约 C3）。判「有应用在前台」时排除带
/// 本位的窗（单源函数 [`wm_foreground_app`]）；叠序执法方（显示服务）以本
/// 位认出「启动器的桌面帧」。CREATE 不能直接置位——只有挂接角色能。
pub const WM_WIN_F_DESKTOP: u8 = 1 << 2;
/// WmEntry flags 位：铺到边应用窗（wmd 由 [`WM_CREATE_F_EDGE_TO_EDGE`] 回显——
/// 显示服务据此不再裁去系统栏带并走两层带合成）。
pub const WM_WIN_F_EDGE_TO_EDGE: u8 = 1 << 3;
/// WmEntry flags 位：状态栏符号使用深色墨（显示服务两层带合成即时取色）。
pub const WM_WIN_F_STATUS_DARK_INK: u8 = 1 << 4;
/// WmEntry flags 位：导航带符号使用深色墨（显示服务两层带合成即时取色）。
pub const WM_WIN_F_NAV_DARK_INK: u8 = 1 << 5;

// ---------- 状态码 / 值域 ----------

/// 成功。
pub const ST_OK: u8 = 0;
/// 畸形请求（长度/值域/保留位非零——「请求本身不合法」）。
pub const ST_BAD: u8 = 1;
/// 暂无资源/暂无数据（input poll 空批合法态）。
pub const ST_EAGAIN: u8 = 2;
/// 单会话独占冲突（netdproto ST_BUSY 同款）。
pub const ST_BUSY: u8 = 3;
/// 引用不存在（frame_token/buffer_id/slot 无效）。
pub const ST_NOENT: u8 = 4;
/// 容量满（credits/slots/damage 超帽）。
pub const ST_FULL: u8 = 5;
/// 能力不支持（格式不在协商集等）。
pub const ST_UNSUPPORTED: u8 = 6;

/// SUBMIT flags：整面 damage（K 必须为 0）。
pub const SUBMIT_F_DAMAGE_FULL: u8 = 1 << 0;
/// SUBMIT flags：禁止 squash（只能延迟，不得判弃——latch/squash 增件）。
pub const SUBMIT_F_UNSQUASHABLE: u8 = 1 << 1;

/// 接触按下。
pub const PHASE_DOWN: u8 = 1;
/// 接触移动。
pub const PHASE_MOVE: u8 = 2;
/// 接触抬起。
pub const PHASE_UP: u8 = 3;
/// 接触取消（SYN_DROPPED 合成等）。
pub const PHASE_CANCEL: u8 = 4;
/// hover 进入（v1 留位不解码语义——pump 不产）。
pub const PHASE_HOVER_ENTER: u8 = 5;
/// hover 移动（同上留位）。
pub const PHASE_HOVER_MOVE: u8 = 6;
/// hover 离开（同上留位）。
pub const PHASE_HOVER_EXIT: u8 = 7;

/// PointerEvent flags：本事件含重采样点（消费侧标注回写面）。
pub const PE_FL_RESAMPLED: u8 = 1 << 0;
/// PointerEvent flags：合成事件（如 CANCEL）。
pub const PE_FL_SYNTHESIZED: u8 = 1 << 1;

/// 左键（位域）。
pub const BUTTON_L: u8 = 1 << 0;
/// 右键（位域）。
pub const BUTTON_R: u8 = 1 << 1;
/// 中键（位域）。
pub const BUTTON_M: u8 = 1 << 2;

// ---------- SCENE 词表（已退役——GUI-8 §4 段① / ADR #58 收官）----------
//
// v0 帧率意图第一版五值词表；GUI-8 起 VOTE scene 字节**改携 berry_intent
// 六档值**（下方 [`Intent`] 转发，单源链 = sched/src/intent.rs →
// berry-manifest 判别值钉板）。本词表**停发非删值**：常量保留 +
// deprecated 标注（add-only 纪律——删 wire 值 = 破已出货编码器的跨版本
// 流）；旧值 0..=4 落在 intent 域 0x00..=0x05 之内，parse 面随刀收宽
// （见 `scene_known`）——老编码器不炸，语义重释。发送侧折算走
// [`scene_to_intent`] 或直接发 [`Intent`] 档。

/// 场景：常态（退役词表——停发非删值，见上方块注）。
#[deprecated(note = "SCENE 词表已退役（GUI-8/ADR #58）：VOTE scene 位改携 Intent 六档值；旧值折算走 scene_to_intent")]
pub const SCENE_NORMAL: u8 = 0;
/// 场景：滚动（退役词表——停发非删值，见上方块注）。
#[deprecated(note = "SCENE 词表已退役（GUI-8/ADR #58）：VOTE scene 位改携 Intent 六档值；旧值折算走 scene_to_intent")]
pub const SCENE_SCROLL: u8 = 1;
/// 场景：拖拽（退役词表——停发非删值，见上方块注）。
#[deprecated(note = "SCENE 词表已退役（GUI-8/ADR #58）：VOTE scene 位改携 Intent 六档值；旧值折算走 scene_to_intent")]
pub const SCENE_DRAG: u8 = 2;
/// 场景：动画（退役词表——停发非删值，见上方块注）。
#[deprecated(note = "SCENE 词表已退役（GUI-8/ADR #58）：VOTE scene 位改携 Intent 六档值；旧值折算走 scene_to_intent")]
pub const SCENE_ANIMATED: u8 = 3;
/// 场景：空闲（退役词表——停发非删值，见上方块注）。
#[deprecated(note = "SCENE 词表已退役（GUI-8/ADR #58）：VOTE scene 位改携 Intent 六档值；旧值折算走 scene_to_intent")]
pub const SCENE_IDLE: u8 = 4;

/// berry_intent 六档词表（转发 `berry_manifest::Intent`——判别值
/// 0x00..=0x05 的镜像钉板在彼处，单一事实源 = `sched/src/intent.rs`）。
/// VOTE scene 字节的值域即此域（GUI-8 §4 段①/ADR #58 收官：帧率
/// ballot = berry_intent 的图形场景特化——hz 三元组是图形面，档位字节
/// 归六档语义域；呈现侧仲裁位保留，ADR #53 per-surface 意图位不撤）。
pub use berry_manifest::Intent;

/// SCENE 旧词表 → berry_intent 六档折算（ADR #58 收官映射表）：交互
/// 谱系四值（NORMAL/SCROLL/DRAG/ANIMATED）→ [`Intent::Interactive`]、
/// IDLE（可全停）→ [`Intent::Background`]；未知值 None loud——不静默折
/// [`Intent::Unspecified`]：「未声明」是 0x00 自身的语义，误折 = 顶档
/// 通胀（`sched/src/intent.rs` 数值约定注）。
#[allow(deprecated)] // 折算的源域就是退役词表本体（停发 ≠ 禁读）
pub const fn scene_to_intent(scene: u8) -> Option<u8> {
    match scene {
        SCENE_NORMAL | SCENE_SCROLL | SCENE_DRAG | SCENE_ANIMATED => {
            Some(Intent::Interactive as u8)
        }
        SCENE_IDLE => Some(Intent::Background as u8),
        _ => None,
    }
}

/// 电源模式：正常。
pub const POWER_NORMAL: u8 = 0;
/// 电源模式：调暗。
pub const POWER_DIM: u8 = 1;
/// 电源模式：常显（AOD）。
pub const POWER_AOD: u8 = 2;
/// 电源模式：关屏。
pub const POWER_OFF: u8 = 3;

/// 像素格式位（GETINFO format_bits 位域）：XRGB8888。
pub const FMT_XRGB8888: u32 = 1 << 0;
/// 像素格式位（位域）：ARGB8888。
pub const FMT_ARGB8888: u32 = 1 << 1;
/// 像素格式位（位域）：RGB565。
pub const FMT_RGB565: u32 = 1 << 2;

/// PREPARE flags 位（hdi 域 buffer 对象能力位）：预留——可被服务端
/// （合成器）直接采样（Veda 启示八，调研 23 号；与 per-surface 帧率意图位
/// 同批的伙伴位，GUI-2 消费侧已实施）；v1 无消费者，wire 位 add-only 冻结
/// 语义=0 不可采样——置位帧 encode assert 炸响 / parse None（既有「flags
/// v1 恒 0」双侧执法即其冻结面，位认领零 wire 行为变更）；未来激活 = 编码
/// assert 与解析值域同步收宽（`scene_known` 收宽先例，add-only）。
pub const PREPARE_F_SERVER_SAMPLABLE: u8 = 1 << 0;

/// 投递模式：攒批（SYN 批聚合）。
pub const DELIVERY_BATCHED: u8 = 0;
/// 投递模式：即到即派逃生门（v0 服务端允许降级 BATCHED——合法不违协议）。
pub const DELIVERY_IMMEDIATE: u8 = 1;

/// 帧终态：已呈现。
pub const FRAME_PRESENTED: u8 = 1;
/// 帧终态：被弃（squash/判弃）。
pub const FRAME_DISCARDED: u8 = 2;

/// 压力哨兵：设备无压力面（W3C 0.5 折叠语义由消费侧做——wire 只传哨兵）。
pub const PRESSURE_UNAVAILABLE: u16 = 0x8000;

// ---------- 帽（§3.1；const assert 钉板见文件尾）----------

/// SUBMIT damage 矩形数上限。
pub const DAMAGE_MAX: usize = 8;
/// 单次 RELEASE 归还 buffer 数上限。
pub const RELEASE_MAX: usize = 4;
/// 每 surface 未决帧信用上限（S6 背压闸）。
pub const CREDITS_MAX: u8 = 2;
/// 单 PointerEvent 采样数上限（含 header 采样）。
pub const INPUT_SAMPLES_MAX: usize = 4;
/// 单次 INPUT_POLL 应答事件数上限。
pub const INPUT_EVENTS_MAX: usize = 3;
/// PREPARE/COMMIT slot 数上限。
pub const HDI_SLOTS_MAX: u8 = 2;
/// PANEL_CAPS 档位表条目数上限（全表 9 档 + 余量）。
pub const PANEL_TIERS_MAX: usize = 16;

/// present 域请求帧帽 = 24 + 16×8（SUBMIT 最坏）。
pub const PRESENT_REQ_MAX: usize = 152;
/// present 域应答帧帽（GETINFO 应答 24B）。
pub const PRESENT_REP_MAX: usize = 24;
/// 单 PointerEvent 帧帽 = 32 + 16×(4-1)。
pub const INPUT_EVT_MAX_LEN: usize = 80;
/// INPUT_POLL 应答帧帽 = 4 + 3×80。
pub const INPUT_REP_MAX: usize = 244;
/// hdi 域请求帧帽（PREPARE 请求 20B）。
pub const HDI_REQ_MAX: usize = 20;
/// hdi 域应答帧帽（VBLANK_WAIT 应答 16B；PANEL_CAPS 变长应答独帽见下）。
pub const HDI_REP_MAX: usize = 16;
/// PANEL_CAPS 应答头定长（§4-4 头布局）。
pub const PANEL_CAPS_REP_HEAD: usize = 32;
/// PANEL_CAPS 档位条目长（8B）。
pub const PANEL_TIER_LEN: usize = 8;
/// PANEL_CAPS 应答帧帽 = 32 + 8×16（≤ CHAN_MSG_MAX 256——relay 256 窗直过）。
pub const PANEL_CAPS_REP_MAX: usize = PANEL_CAPS_REP_HEAD + PANEL_TIER_LEN * PANEL_TIERS_MAX;
/// wm 域窗口表上限（快照 = 12B 头 + 15×16B 表项 = [`WM_REP_MAX`] 单帧
/// 顶格；帽按快照单帧 ≤ CHAN_MSG_MAX 硬约束定，GUI-8 launcher 桌面形态复核）。
pub const WM_WINDOWS_MAX: usize = 15;
/// wm 域请求帧帽（SET 请求 20B 最坏）。
pub const WM_REQ_MAX: usize = 20;
/// wm 域应答帧帽 = 快照 12B 头 + 15×16B 表项。
pub const WM_REP_MAX: usize = 252;

/// SUBMIT 请求随行 handle 数（buffer VMO——须 dup 别名，vblk 协议头注契约）。
pub const ATTACH_SUBMIT: usize = 1;
/// REG_VBLANK 请求随行 handle 数（Event）。
pub const ATTACH_REG_VBLANK: usize = 1;
/// PREPARE 请求随行 handle 数（buffer VMO）。
pub const ATTACH_PREPARE: usize = 1;
/// PREPARE 应答随行 handle 数（fence Event——v1 恒空置位态）。
pub const REPLY_ATTACH_PREPARE: usize = 1;
/// RELEASE 应答随行 handle 数上限（归还 buffer 别名）。
pub const REPLY_ATTACH_RELEASE_MAX: usize = 4;

// ---------- 重采样常量单源（§3.6；消费侧 import，不长第二套）----------

/// 重采样目标延迟（Android AOSP InputTransport 实测值口径）。
pub const RESAMPLE_LATENCY_MS: u64 = 5;
/// 两采样间最小 Δ（低于此直接用最近点——不插值）。
pub const RESAMPLE_MIN_DELTA_MS: u64 = 2;
/// 两采样间最大 Δ（超过此不外推——序列断裂面交消费侧）。
pub const RESAMPLE_MAX_DELTA_MS: u64 = 20;
/// 预测量帽（预测量 = min(Δ/2, 8ms)）。
pub const RESAMPLE_MAX_PREDICTION_MS: u64 = 8;

// ---------- 域版本（per-interface version，v0 全部 = 1）----------

/// present 域版本（v2 = 刀4 增 OP_FRAME_TIMING 呈现回执查询——刷新率
/// 体系规范 §7-P3）。
pub const VER_PRESENT: u8 = 2;
/// input 域版本。
pub const VER_INPUT: u8 = 1;
/// hdi 域版本（v2 = 刀1 增 OP_PANEL_CAPS；v3 = 刀2 增 OP_VBLANK_TIMING
/// 事件三元组 + PANEL_CAPS v2 档位行 stage 字节——刷新率体系规范 §4-4）。
pub const VER_HDI: u8 = 3;
/// wm 域版本（GUI-5 定形刀在册——ADR #50：per-interface version 随定形刀必落）。
pub const VER_WM: u8 = 1;

// ---------- 帧长常量（私有；公开帽常量见上）----------

/// SUBMIT 请求定长头。
const SUBMIT_REQ_HEAD: usize = 24;
/// SUBMIT 应答恰长：`[st][r][r16][frame_token u32]`。
const SUBMIT_ACK_LEN: usize = 8;
/// FRAME_CALLBACK 应答恰长 16B。
const FRAME_DONE_REP_LEN: usize = 16;
/// FRAME_TIMING 应答恰长（刀4 P3：`[st][flags][r16][token u32]
/// [presented_ns u64][seq u64][refresh_ns u32]`）。
const FRAME_TIMING_REP_LEN: usize = 28;
/// RELEASE 应答定长头。
const RELEASE_REP_HEAD: usize = 4;
/// VOTE 请求恰长 12B。
const VOTE_REQ_LEN: usize = 12;
/// VBLANK_WAIT 应答恰长 16B。
const VBLANK_REP_LEN: usize = 16;
/// VBLANK_TIMING 应答恰长 24B（事件面三元组——规范 §4-4）。
const VBLANK_TIMING_REP_LEN: usize = 24;
/// PREPARE 请求恰长 20B。
const PREPARE_REQ_LEN: usize = 20;
/// COMMIT 请求恰长 12B。
const COMMIT_REQ_LEN: usize = 12;
/// PointerEvent 定长头。
const PE_HEAD: usize = 32;
/// PointerEvent 历史采样单项宽。
const PE_SAMPLE: usize = 16;
/// INPUT_POLL 应答定长头。
const INPUT_REP_HEAD: usize = 4;
/// WM_GETINFO 应答恰长 12B。
const WM_GETINFO_REP_LEN: usize = 12;
/// WM_CREATE 请求恰长 16B / ack 恰长 8B。
const WM_CREATE_REQ_LEN: usize = 16;
const WM_CREATE_ACK_LEN: usize = 8;
/// WM_DESTROY 请求恰长 8B。
const WM_DESTROY_REQ_LEN: usize = 8;
/// WM_SET 请求恰长 20B。
const WM_SET_REQ_LEN: usize = 20;
/// WM_TABLE_WAIT 请求恰长 8B。
const WM_TABLE_WAIT_REQ_LEN: usize = 8;
/// 窗口表快照定长头 / 表项单项宽。
const WM_SNAP_HEAD: usize = 12;
const WM_ENTRY_LEN: usize = 16;

// ---------- 值域谓词（const fn——位域/域值双侧对称执法）----------

const fn st_known(st: u8) -> bool {
    st <= ST_UNSUPPORTED
}

const fn phase_known(p: u8) -> bool {
    p >= PHASE_DOWN && p <= PHASE_HOVER_EXIT
}

const fn pe_flags_known(f: u8) -> bool {
    f & !(PE_FL_RESAMPLED | PE_FL_SYNTHESIZED) == 0
}

const fn buttons_known(b: u8) -> bool {
    b & !(BUTTON_L | BUTTON_R | BUTTON_M) == 0
}

/// pressure 值域（§3.3）：0..=1000 毫单位或 [`PRESSURE_UNAVAILABLE`] 哨兵
/// （双侧执法——1001..0x7FFF / 0x8001.. 越域拒）。
const fn pressure_known(p: u16) -> bool {
    p <= 1000 || p == PRESSURE_UNAVAILABLE
}

const fn submit_flags_known(f: u8) -> bool {
    f & !(SUBMIT_F_DAMAGE_FULL | SUBMIT_F_UNSQUASHABLE) == 0
}

/// VOTE scene 字节值域 = berry_intent 六档（GUI-8 §4 段① 起 scene 位携
/// [`Intent`] 判别值 0x00..=0x05；退役 SCENE 值 0..=4 为其子集——域随刀
/// 收宽属 add-only，老编码器不破）。0x06.. 保留段双侧拒（对齐
/// `sched/src/intent.rs` 编码冻结注记：0x06..0x0F 保留、内核 -EINVAL）。
const fn scene_known(s: u8) -> bool {
    s <= Intent::Maintenance as u8
}

const fn mode_known(m: u8) -> bool {
    m <= POWER_OFF
}

const fn delivery_known(d: u8) -> bool {
    d <= DELIVERY_IMMEDIATE
}

const fn frame_status_known(s: u8) -> bool {
    s == FRAME_PRESENTED || s == FRAME_DISCARDED
}

/// 层值域执法（波3 收宽——波2 R1 立法「拒点从 2 移钉 3」落地）：SERVICE=2
/// 入域（softime 服务窗面），3 起仍拒。scene_known 收宽先例同款（值域
/// 收宽不升版——VER_WM 恒 1）。
const fn wm_layer_known(l: u8) -> bool {
    l <= WM_LAYER_SERVICE
}

const fn wm_create_flags_known(f: u8) -> bool {
    f & !(WM_CREATE_F_AVOID_SYS
        | WM_CREATE_F_EDGE_TO_EDGE
        | WM_CREATE_F_STATUS_DARK_INK
        | WM_CREATE_F_NAV_DARK_INK)
        == 0
}

/// SET mask 值域：mask=0（「空设置」非法定义在协议层——netdproto port 0 /
/// INPUT_POLL max_events 0 同款）与未知位双侧拒。
const fn wm_set_mask_known(m: u8) -> bool {
    m != 0 && m & !(WM_SET_F_GEOM | WM_SET_F_VIS | WM_SET_F_Z) == 0
}

const fn wm_vis_known(v: u8) -> bool {
    v <= WM_VIS_SHOW
}

const fn wm_win_flags_known(f: u8) -> bool {
    f & !(WM_WIN_F_VISIBLE
        | WM_WIN_F_FOCUSED
        | WM_WIN_F_DESKTOP
        | WM_WIN_F_EDGE_TO_EDGE
        | WM_WIN_F_STATUS_DARK_INK
        | WM_WIN_F_NAV_DARK_INK)
        == 0
}

const fn wm_bar_flags_known(f: u8) -> bool {
    f & !(WM_BAR_F_STATUS_DARK_INK | WM_BAR_F_NAV_DARK_INK) == 0
}

const fn wm_insets_src_known(s: u8) -> bool {
    s & !(INSETS_SRC_STATUS | INSETS_SRC_NAV | INSETS_SRC_CUTOUT | INSETS_SRC_IME) == 0
}

// ---------- LE 读写辅助（私有；encode 侧长度已由 get_mut 定界）----------

fn le16(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(off..off + 2)?.try_into().ok()?))
}

fn le32(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(off..off + 4)?.try_into().ok()?))
}

fn le64(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(off..off + 8)?.try_into().ok()?))
}

// ---------- 共享结构 ----------

/// damage 矩形（SUBMIT；wire 16B：x/y/w/h 各 u32 LE）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// 历史采样（PointerEvent history 单项；wire 16B：ts u64 + x/y u32）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    pub timestamp_ns: u64,
    pub x: u32,
    pub y: u32,
}

/// 指针事件 v1（input 域与 gui-inputd 内部共用同一定义——单源编解码）。
///
/// wire 布局（§3.3）：定长头 32B + `(n-1)×16B` 历史采样，
/// `n = history_len + 1 ∈ 1..=[`INPUT_SAMPLES_MAX`]`：
///
/// ```text
/// off 0  phase u8 / 1 device_id u8 / 2 buttons u8 / 3 flags u8
/// off 4  pointer_id u16 / 6 rsv u16（0）
/// off 8  timestamp_ns u64（CNTVCT 口径）
/// off 16 x u32 / 20 y u32（整数物理像素，Y 向下为正）
/// off 24 pressure u16 / 26 contact_major u16 / 28 contact_minor u16
/// off 30 sample_count u8（header 采样 = 最新）/ 31 rsv u8（0）
/// off 32 history：(n-1)×{ts u64, x u32, y u32}（oldest→newest）
/// ```
///
/// `history` 为 owned 定容数组 + `history_len`（I3 `PumpEvent` 同款——见
/// 模块头注「笔误修正」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerEvent {
    pub phase: u8,
    pub device_id: u8,
    pub buttons: u8,
    pub flags: u8,
    /// 稳定指针 id（接触期间不变）。
    pub pointer_id: u16,
    pub timestamp_ns: u64,
    pub x: u32,
    pub y: u32,
    /// 毫单位压力（0..=1000）或 [`PRESSURE_UNAVAILABLE`] 哨兵（双侧执法）。
    pub pressure: u16,
    /// 接触椭圆长轴（px）——v1 留位恒 0（双侧执法，PREPARE flags 同款；
    /// v2 赋义随 input 域版本域升级）。
    pub contact_major: u16,
    /// 同上恒 0（双侧执法）。
    pub contact_minor: u16,
    /// 历史采样（前 `history_len` 项有效，oldest→newest）。
    pub history: [Sample; INPUT_SAMPLES_MAX - 1],
    pub history_len: usize,
}

/// PointerEvent 帧长：`history_len` ∈ 0..=INPUT_SAMPLES_MAX-1 →
/// `32 + history_len×16`；越帽 None（「编不出就拒绝」）。
pub fn pointer_event_len(history_len: usize) -> Option<usize> {
    if history_len >= INPUT_SAMPLES_MAX {
        return None;
    }
    Some(PE_HEAD + history_len * PE_SAMPLE)
}

/// 编码 PointerEvent（恰长写入；phase/flags/buttons/pressure 值域 +
/// contact_* v1 恒 0 + history 越帽 + out 不足 → None，不截断）。
/// sample_count 由 `history_len + 1` 单源推导。
pub fn encode_pointer_event(out: &mut [u8], ev: &PointerEvent) -> Option<usize> {
    let n = ev.history_len;
    if n >= INPUT_SAMPLES_MAX {
        return None;
    }
    if !phase_known(ev.phase)
        || !pe_flags_known(ev.flags)
        || !buttons_known(ev.buttons)
        || !pressure_known(ev.pressure)
        || ev.contact_major != 0
        || ev.contact_minor != 0
    {
        return None; // contact_*：v1 留位恒 0（双侧执法——PREPARE flags 同款）
    }
    let total = PE_HEAD + n * PE_SAMPLE;
    let m = out.get_mut(..total)?;
    m[0] = ev.phase;
    m[1] = ev.device_id;
    m[2] = ev.buttons;
    m[3] = ev.flags;
    m[4..6].copy_from_slice(&ev.pointer_id.to_le_bytes());
    m[6..8].copy_from_slice(&0u16.to_le_bytes()); // rsv 恒 0
    m[8..16].copy_from_slice(&ev.timestamp_ns.to_le_bytes());
    m[16..20].copy_from_slice(&ev.x.to_le_bytes());
    m[20..24].copy_from_slice(&ev.y.to_le_bytes());
    m[24..26].copy_from_slice(&ev.pressure.to_le_bytes());
    m[26..28].copy_from_slice(&ev.contact_major.to_le_bytes());
    m[28..30].copy_from_slice(&ev.contact_minor.to_le_bytes());
    m[30] = (n + 1) as u8; // sample_count：header 采样计入
    m[31] = 0;
    let mut off = PE_HEAD;
    for i in 0..n {
        let s = &ev.history[i];
        m[off..off + 8].copy_from_slice(&s.timestamp_ns.to_le_bytes());
        m[off + 8..off + 12].copy_from_slice(&s.x.to_le_bytes());
        m[off + 12..off + 16].copy_from_slice(&s.y.to_le_bytes());
        off += PE_SAMPLE;
    }
    Some(total)
}

/// 解析 PointerEvent：恰长执法（sample_count 定帧长，尾随字节 = 野值拒）；
/// sample_count 0 或越帽 / phase·flags·buttons·pressure 值域野值 /
/// contact_* 非 0 → None。保留位（off 6/31）恒不校验（前向兼容锚）。
pub fn parse_pointer_event(buf: &[u8]) -> Option<PointerEvent> {
    if buf.len() < PE_HEAD {
        return None;
    }
    let n = buf[30] as usize;
    if n == 0 || n > INPUT_SAMPLES_MAX {
        return None;
    }
    if buf.len() != PE_HEAD + (n - 1) * PE_SAMPLE {
        return None; // 恰长（尾随/截断一并拒）
    }
    let phase = buf[0];
    let buttons = buf[2];
    let flags = buf[3];
    let pressure = le16(buf, 24)?;
    let contact_major = le16(buf, 26)?;
    let contact_minor = le16(buf, 28)?;
    if !phase_known(phase)
        || !buttons_known(buttons)
        || !pe_flags_known(flags)
        || !pressure_known(pressure)
        || contact_major != 0
        || contact_minor != 0
    {
        return None; // contact_*：v1 留位恒 0（双侧执法——PREPARE flags 同款）
    }
    let history_len = n - 1;
    let mut history = [Sample { timestamp_ns: 0, x: 0, y: 0 }; INPUT_SAMPLES_MAX - 1];
    for i in 0..history_len {
        let off = PE_HEAD + i * PE_SAMPLE;
        history[i] = Sample {
            timestamp_ns: le64(buf, off)?,
            x: le32(buf, off + 8)?,
            y: le32(buf, off + 12)?,
        };
    }
    Some(PointerEvent {
        phase,
        device_id: buf[1],
        buttons,
        flags,
        pointer_id: le16(buf, 4)?,
        timestamp_ns: le64(buf, 8)?,
        x: le32(buf, 16)?,
        y: le32(buf, 20)?,
        pressure,
        contact_major,
        contact_minor,
        history,
        history_len,
    })
}

/// 事件流游标步进（私有）：读 `buf[off..]` 处 PointerEvent 的帧长
/// （header sample_count 定长）；截断/计数野值 → None。
fn event_span(buf: &[u8], off: usize) -> Option<usize> {
    let sc = *buf.get(off + 30)? as usize;
    if sc == 0 || sc > INPUT_SAMPLES_MAX {
        return None;
    }
    Some(PE_HEAD + (sc - 1) * PE_SAMPLE)
}

// ---------- present 域 ----------

/// present 域请求（解析产物；rects 为 owned 定容数组——见模块头注）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentReq {
    /// GETINFO：能力/版本/格式协商。
    Getinfo,
    /// SUBMIT：提交一帧（随行 1 个 buffer VMO handle；语义立法「K>0 或
    /// DAMAGE_FULL 二取一」是**服务端** ST_BAD 拒面——wire 层两者皆无仍
    /// 合法帧，编码/解析不拦）。
    Submit {
        surface_id: u32,
        buffer_id: u32,
        flags: u8,
        /// per-surface 帧率意图位（route A——day-one wire 位）。
        rate_hint: u8,
        /// 期望呈现时刻（0 = 尽快）。
        target_present_ns: u64,
        rects: [Rect; DAMAGE_MAX],
        rect_count: usize,
    },
    /// FRAME_CALLBACK：帧完成回执（阻塞应答）。
    FrameCallback { frame_token: u32 },
    /// RELEASE：归还 buffer（阻塞应答；请求无参，应答携归还清单）。
    ReleaseWait,
    /// VOTE：帧率投票（幂等）。
    Vote {
        /// 布尔语义（0/1）：跨场景切换保持。
        sticky: u8,
        /// 帧率意图档（GUI-8 §4 段①起携 berry_intent 六档值——[`Intent`]
        /// 判别值 0x00..=0x05；旧 SCENE 词表退役，折算见 [`scene_to_intent`]）。
        scene: u8,
        min_hz: u16,
        max_hz: u16,
        preferred_hz: u16,
    },
    /// POWER_MODE：显示电源模式。
    PowerMode { mode: u8 },
    /// INPUT_PULSE：输入活动脉冲（刀3 A6——无参，ST_OK 应答；触发仲裁器
    /// boost 窗，非投票面）。
    InputPulse,
    /// FRAME_TIMING：呈现回执查询（刀4 P3——8B 请求携 frame_token；命中
    /// → 28B 回执，未命中 → 1B ST_NOENT；非阻塞）。
    FrameTiming { frame_token: u32 },
}

/// 编码 present 域请求（None 契约：rect_count 越帽 / flags·scene·mode·
/// sticky 野值 / out 不足——不截断）。
pub fn encode_present_req(out: &mut [u8], req: &PresentReq) -> Option<usize> {
    match req {
        PresentReq::Getinfo => {
            let m = out.get_mut(..4)?;
            m[0] = OP_GETINFO;
            m[1] = 0;
            m[2] = 0;
            m[3] = 0;
            Some(4)
        }
        PresentReq::Submit {
            surface_id,
            buffer_id,
            flags,
            rate_hint,
            target_present_ns,
            rects,
            rect_count,
        } => {
            if *rect_count > DAMAGE_MAX {
                return None;
            }
            if !submit_flags_known(*flags) {
                return None;
            }
            let total = SUBMIT_REQ_HEAD + rect_count * 16;
            let m = out.get_mut(..total)?;
            m[0] = OP_SUBMIT;
            m[1] = 0;
            m[2] = 0;
            m[3] = 0;
            m[4..8].copy_from_slice(&surface_id.to_le_bytes());
            m[8..12].copy_from_slice(&buffer_id.to_le_bytes());
            m[12] = *flags;
            m[13] = *rate_hint;
            m[14] = 0;
            m[15] = 0;
            m[16..24].copy_from_slice(&target_present_ns.to_le_bytes());
            let mut off = SUBMIT_REQ_HEAD;
            for i in 0..*rect_count {
                let r = &rects[i];
                m[off..off + 4].copy_from_slice(&r.x.to_le_bytes());
                m[off + 4..off + 8].copy_from_slice(&r.y.to_le_bytes());
                m[off + 8..off + 12].copy_from_slice(&r.w.to_le_bytes());
                m[off + 12..off + 16].copy_from_slice(&r.h.to_le_bytes());
                off += 16;
            }
            Some(total)
        }
        PresentReq::FrameCallback { frame_token } => {
            let m = out.get_mut(..8)?;
            m[0] = OP_FRAME_CALLBACK;
            m[1] = 0;
            m[2] = 0;
            m[3] = 0;
            m[4..8].copy_from_slice(&frame_token.to_le_bytes());
            Some(8)
        }
        PresentReq::ReleaseWait => {
            let m = out.get_mut(..4)?;
            m[0] = OP_RELEASE;
            m[1] = 0;
            m[2] = 0;
            m[3] = 0;
            Some(4)
        }
        PresentReq::Vote {
            sticky,
            scene,
            min_hz,
            max_hz,
            preferred_hz,
        } => {
            if !scene_known(*scene) || *sticky > 1 {
                return None;
            }
            let m = out.get_mut(..VOTE_REQ_LEN)?;
            m[0] = OP_VOTE;
            m[1] = *sticky;
            m[2] = *scene;
            m[3] = 0;
            m[4..6].copy_from_slice(&min_hz.to_le_bytes());
            m[6..8].copy_from_slice(&max_hz.to_le_bytes());
            m[8..10].copy_from_slice(&preferred_hz.to_le_bytes());
            m[10] = 0;
            m[11] = 0;
            Some(VOTE_REQ_LEN)
        }
        PresentReq::PowerMode { mode } => {
            if !mode_known(*mode) {
                return None;
            }
            let m = out.get_mut(..4)?;
            m[0] = OP_POWER_MODE;
            m[1] = *mode;
            m[2] = 0;
            m[3] = 0;
            Some(4)
        }
        PresentReq::InputPulse => {
            let m = out.get_mut(..4)?;
            m[0] = OP_INPUT_PULSE;
            m[1] = 0;
            m[2] = 0;
            m[3] = 0;
            Some(4)
        }
        PresentReq::FrameTiming { frame_token } => {
            let m = out.get_mut(..8)?;
            m[0] = OP_FRAME_TIMING;
            m[1] = 0;
            m[2] = 0;
            m[3] = 0;
            m[4..8].copy_from_slice(&frame_token.to_le_bytes());
            Some(8)
        }
    }
}

/// 解析 present 域请求：七 op 各自恰长执法（截断/尾随 = 野值拒）；rect
/// 数由帧长推导（越帽拒）/ flags·scene·mode·sticky 值域对称拒；保留位
/// （off 1/2/3 等）恒不校验。
/// 从 SUBMIT 请求帧头直接取 `surface_id`（wmd 留存每窗最新帧 VMO 用，零全帧解析开销）。
pub fn parse_submit_surface_id(buf: &[u8]) -> Option<u32> {
    if buf.len() < SUBMIT_REQ_HEAD || buf[0] != OP_SUBMIT {
        return None;
    }
    Some(u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]))
}

pub fn parse_present_req(buf: &[u8]) -> Option<PresentReq> {
    match *buf.first()? {
        OP_GETINFO => {
            if buf.len() != 4 {
                return None;
            }
            Some(PresentReq::Getinfo)
        }
        OP_SUBMIT => {
            if buf.len() < SUBMIT_REQ_HEAD {
                return None;
            }
            let rem = buf.len() - SUBMIT_REQ_HEAD;
            let k = rem / 16;
            if buf.len() != SUBMIT_REQ_HEAD + k * 16 || k > DAMAGE_MAX {
                return None; // 16B 对齐尾数 / 越帽均野值
            }
            let flags = buf[12];
            if !submit_flags_known(flags) {
                return None;
            }
            let mut rects = [Rect { x: 0, y: 0, w: 0, h: 0 }; DAMAGE_MAX];
            for i in 0..k {
                let off = SUBMIT_REQ_HEAD + i * 16;
                rects[i] = Rect {
                    x: le32(buf, off)?,
                    y: le32(buf, off + 4)?,
                    w: le32(buf, off + 8)?,
                    h: le32(buf, off + 12)?,
                };
            }
            Some(PresentReq::Submit {
                surface_id: le32(buf, 4)?,
                buffer_id: le32(buf, 8)?,
                flags,
                rate_hint: buf[13],
                target_present_ns: le64(buf, 16)?,
                rects,
                rect_count: k,
            })
        }
        OP_FRAME_CALLBACK => {
            if buf.len() != 8 {
                return None;
            }
            Some(PresentReq::FrameCallback {
                frame_token: le32(buf, 4)?,
            })
        }
        OP_RELEASE => {
            if buf.len() != 4 {
                return None;
            }
            Some(PresentReq::ReleaseWait)
        }
        OP_VOTE => {
            if buf.len() != VOTE_REQ_LEN {
                return None;
            }
            let sticky = buf[1];
            let scene = buf[2];
            if !scene_known(scene) || sticky > 1 {
                return None;
            }
            Some(PresentReq::Vote {
                sticky,
                scene,
                min_hz: le16(buf, 4)?,
                max_hz: le16(buf, 6)?,
                preferred_hz: le16(buf, 8)?,
            })
        }
        OP_POWER_MODE => {
            if buf.len() != 4 {
                return None;
            }
            let mode = buf[1];
            if !mode_known(mode) {
                return None;
            }
            Some(PresentReq::PowerMode { mode })
        }
        OP_INPUT_PULSE => {
            if buf.len() != 4 {
                return None;
            }
            Some(PresentReq::InputPulse)
        }
        OP_FRAME_TIMING => {
            if buf.len() != 8 {
                return None;
            }
            Some(PresentReq::FrameTiming {
                frame_token: le32(buf, 4)?,
            })
        }
        _ => None,
    }
}

/// GETINFO 应答（解析产物）。24B 布局见 `encode_getinfo_rep`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GetinfoRep {
    pub version_present: u8,
    pub version_input: u8,
    pub version_hdi: u8,
    /// 格式**位域**（FMT_* 位或）；未知位前向兼容不拒（v2 加格式不改旧读端）。
    pub format_bits: u32,
    pub display_w: u32,
    pub display_h: u32,
    /// ≤ CREDITS_MAX（双侧执法）。
    pub max_credits: u8,
}

/// 编码 GETINFO 应答（恰 [`PRESENT_REP_MAX`] 24B；buf 不足 / max_credits
/// 越帽 = 调用方错，assert——psproto `encode_mem_reply` 先例）。
///
/// 布局：`[st=0][vp][vi][vh][r u32][format_bits u32][w u32][h u32]
/// [max_credits u8][r u8][r16 u16]`。
pub fn encode_getinfo_rep(out: &mut [u8], rep: &GetinfoRep) -> usize {
    assert!(out.len() >= PRESENT_REP_MAX, "guiproto: getinfo buf 不足");
    assert!(rep.max_credits <= CREDITS_MAX, "guiproto: max_credits 越帽");
    out[0] = ST_OK;
    out[1] = rep.version_present;
    out[2] = rep.version_input;
    out[3] = rep.version_hdi;
    out[4..8].copy_from_slice(&0u32.to_le_bytes()); // r 恒 0
    out[8..12].copy_from_slice(&rep.format_bits.to_le_bytes());
    out[12..16].copy_from_slice(&rep.display_w.to_le_bytes());
    out[16..20].copy_from_slice(&rep.display_h.to_le_bytes());
    out[20] = rep.max_credits;
    out[21] = 0;
    out[22..24].copy_from_slice(&0u16.to_le_bytes());
    PRESENT_REP_MAX
}

/// 解析 GETINFO 应答：恰 24B + st=ST_OK + max_credits ≤ [`CREDITS_MAX`]；
/// 保留区（off 4..8/21/22..24）恒不校验。
pub fn parse_getinfo_rep(buf: &[u8]) -> Option<GetinfoRep> {
    if buf.len() != PRESENT_REP_MAX || buf[0] != ST_OK {
        return None;
    }
    let max_credits = buf[20];
    if max_credits > CREDITS_MAX {
        return None;
    }
    Some(GetinfoRep {
        version_present: buf[1],
        version_input: buf[2],
        version_hdi: buf[3],
        format_bits: le32(buf, 8)?,
        display_w: le32(buf, 12)?,
        display_h: le32(buf, 16)?,
        max_credits,
    })
}

/// 编码 SUBMIT 应答（恰 8B `[st=0][r][r16][frame_token u32 LE]`；buf 不足
/// = 调用方错，assert）。
pub fn encode_submit_ack(out: &mut [u8], frame_token: u32) -> usize {
    assert!(out.len() >= SUBMIT_ACK_LEN, "guiproto: submit ack buf 不足");
    out[0] = ST_OK;
    out[1] = 0;
    out[2] = 0;
    out[3] = 0;
    out[4..8].copy_from_slice(&frame_token.to_le_bytes());
    SUBMIT_ACK_LEN
}

/// 解析 SUBMIT 应答：恰 8B + st=ST_OK → frame_token；错误应答是 1B 形
/// （`parse_status_rep` 面），8B 非 OK → None。
pub fn parse_submit_ack(buf: &[u8]) -> Option<u32> {
    if buf.len() != SUBMIT_ACK_LEN || buf[0] != ST_OK {
        return None;
    }
    le32(buf, 4)
}

/// FRAME_CALLBACK 应答（时序反馈 = 不可逆五件之三）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameDoneRep {
    /// FRAME_PRESENTED / FRAME_DISCARDED（0 非法值）。
    pub status: u8,
    /// 应答时刻剩余信用（≤ CREDITS_MAX）。
    pub credits: u8,
    /// 呈现序号（DISCARDED 时 = 被弃帧前最近呈现序）。
    pub present_seq: u32,
    /// 实际呈现时刻（DISCARDED 时 = 判弃时刻）。
    pub presented_ns: u64,
}

/// 编码 FRAME_CALLBACK 应答（恰 16B：`[st=0][status][credits][r]
/// [present_seq u32][presented_ns u64]`；buf 不足 / status·credits 野值
/// = 调用方错，assert）。
pub fn encode_frame_done_rep(out: &mut [u8], rep: &FrameDoneRep) -> usize {
    assert!(out.len() >= FRAME_DONE_REP_LEN, "guiproto: frame done buf 不足");
    assert!(frame_status_known(rep.status), "guiproto: 野 frame status");
    assert!(rep.credits <= CREDITS_MAX, "guiproto: credits 越帽");
    out[0] = ST_OK;
    out[1] = rep.status;
    out[2] = rep.credits;
    out[3] = 0;
    out[4..8].copy_from_slice(&rep.present_seq.to_le_bytes());
    out[8..16].copy_from_slice(&rep.presented_ns.to_le_bytes());
    FRAME_DONE_REP_LEN
}

/// 解析 FRAME_CALLBACK 应答：恰 16B + st=ST_OK + status ∈ {1,2} +
/// credits ≤ [`CREDITS_MAX`]。
pub fn parse_frame_done_rep(buf: &[u8]) -> Option<FrameDoneRep> {
    if buf.len() != FRAME_DONE_REP_LEN || buf[0] != ST_OK {
        return None;
    }
    let status = buf[1];
    let credits = buf[2];
    if !frame_status_known(status) || credits > CREDITS_MAX {
        return None;
    }
    Some(FrameDoneRep {
        status,
        credits,
        present_seq: le32(buf, 4)?,
        presented_ns: le64(buf, 8)?,
    })
}

/// FRAME_TIMING 应答（刀4 P3 呈现回执——非阻塞时序真相查询；一次消费
/// 面可反复查直至 token 被环覆盖）。`seq` = 呈现归属拍的全点序（软面板
/// vblank 谱系——与 OP_VBLANK_TIMING 事件 seq 同域，T6 一号到底）；未
/// 启动拍点的停帧窗内 = 下一将拍点的序号（预告语义归属拍）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameTimingRep {
    pub frame_token: u32,
    /// 呈现时刻（guest 钟单源——P4 断言锚）。
    pub presented_ns: u64,
    /// 呈现归属拍全点序（vblank 事件 seq 同域）。
    pub seq: u64,
    /// 呈现时面板周期（ns）。
    pub refresh_ns: u32,
    /// FRAME_TIMING_F_* 位或。
    pub flags: u8,
}

/// FRAME_TIMING_F_PRESENTED：本帧已呈现（P1 恒置；P2 latch 呈现时置——
/// DISCARDED 与之互斥）。
pub const FRAME_TIMING_F_PRESENTED: u8 = 0x01;
/// FRAME_TIMING_F_FULL：damage = FULL（全帧重绘 vs 局部 rect 集）。
pub const FRAME_TIMING_F_FULL: u8 = 0x02;
/// FRAME_TIMING_F_DISCARDED：本帧被 squash 弃帧（P2 深度 1 管线：新
/// P2 帧压旧 P2 帧 = 旧帧从未上墙——刀6 §7-P2；与 PRESENTED 互斥）。
pub const FRAME_TIMING_F_DISCARDED: u8 = 0x04;

/// 编码 FRAME_TIMING 应答（恰 28B：`[st=0][flags][r16][frame_token u32]
/// [presented_ns u64][seq u64][refresh_ns u32]`；buf 不足 / flags 野位 =
/// 调用方错，assert）。
pub fn encode_frame_timing_rep(out: &mut [u8], rep: &FrameTimingRep) -> usize {
    assert!(out.len() >= FRAME_TIMING_REP_LEN, "guiproto: frame timing buf 不足");
    assert!(rep.flags & !(FRAME_TIMING_F_PRESENTED | FRAME_TIMING_F_FULL | FRAME_TIMING_F_DISCARDED) == 0,
        "guiproto: 野 frame timing flags");
    out[0] = ST_OK;
    out[1] = rep.flags;
    out[2] = 0;
    out[3] = 0;
    out[4..8].copy_from_slice(&rep.frame_token.to_le_bytes());
    out[8..16].copy_from_slice(&rep.presented_ns.to_le_bytes());
    out[16..24].copy_from_slice(&rep.seq.to_le_bytes());
    out[24..28].copy_from_slice(&rep.refresh_ns.to_le_bytes());
    FRAME_TIMING_REP_LEN
}

/// 解析 FRAME_TIMING 应答：恰 28B + st=ST_OK；flags 未知位前向兼容不拒
/// （v2 加位不改旧读端——FMT 位域先例）。
pub fn parse_frame_timing_rep(buf: &[u8]) -> Option<FrameTimingRep> {
    if buf.len() != FRAME_TIMING_REP_LEN || buf[0] != ST_OK {
        return None;
    }
    Some(FrameTimingRep {
        frame_token: le32(buf, 4)?,
        presented_ns: le64(buf, 8)?,
        seq: le64(buf, 16)?,
        refresh_ns: le32(buf, 24)?,
        flags: buf[1],
    })
}

/// RELEASE 应答（解析产物；owned 定容数组——见模块头注）。应答随行
/// `count` 个 VMO handle（服务端归还的 buffer 别名），handle 面不在帧内。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReleaseRep {
    pub buffer_ids: [u32; RELEASE_MAX],
    pub count: usize,
}

/// 编码 RELEASE 应答（`[st=0][count u8][r16][count×u32 LE]`；count 越帽 /
/// out 不足 → None，不截断）。
pub fn encode_release_rep(out: &mut [u8], buffer_ids: &[u32]) -> Option<usize> {
    if buffer_ids.len() > RELEASE_MAX {
        return None;
    }
    let total = RELEASE_REP_HEAD + buffer_ids.len() * 4;
    let m = out.get_mut(..total)?;
    m[0] = ST_OK;
    m[1] = buffer_ids.len() as u8;
    m[2] = 0;
    m[3] = 0;
    for (i, id) in buffer_ids.iter().enumerate() {
        m[4 + i * 4..8 + i * 4].copy_from_slice(&id.to_le_bytes());
    }
    Some(total)
}

/// 解析 RELEASE 应答：st=ST_OK + count ≤ [`RELEASE_MAX`] + 恰长
/// （4 + count×4，尾随/截断一并拒）。
pub fn parse_release_rep(buf: &[u8]) -> Option<ReleaseRep> {
    if buf.len() < RELEASE_REP_HEAD || buf[0] != ST_OK {
        return None;
    }
    let count = buf[1] as usize;
    if count > RELEASE_MAX {
        return None;
    }
    if buf.len() != RELEASE_REP_HEAD + count * 4 {
        return None;
    }
    let mut rep = ReleaseRep {
        buffer_ids: [0; RELEASE_MAX],
        count,
    };
    for i in 0..count {
        rep.buffer_ids[i] = le32(buf, RELEASE_REP_HEAD + i * 4)?;
    }
    Some(rep)
}

/// 编码 1B 状态应答（一切非 OK 错误应答 + VOTE/POWER_MODE/SUBSCRIBE/
/// REG_VBLANK/COMMIT 的成功形；buf 不足 / 未知 st = 调用方错，assert）。
pub fn encode_status_rep(out: &mut [u8], st: u8) -> usize {
    assert!(st_known(st), "guiproto: 未知 st");
    assert!(!out.is_empty(), "guiproto: status rep buf 不足");
    out[0] = st;
    1
}

/// 解析 1B 状态应答：恰 1B + st 在册。烘焙线锚点：一切 st≠OK 的应答恒
/// 此形（对 1B 帧恒成功）。
pub fn parse_status_rep(buf: &[u8]) -> Option<u8> {
    if buf.len() != 1 {
        return None;
    }
    let st = buf[0];
    if !st_known(st) {
        return None;
    }
    Some(st)
}

// ---------- input 域 ----------

/// 编码 INPUT_SUBSCRIBE 请求（恰 4B `[op][delivery][r16]`；delivery 野值 /
/// buf 不足 = 调用方错，assert——解析侧对称拒）。
pub fn encode_input_sub_req(out: &mut [u8], delivery: u8) -> usize {
    assert!(delivery_known(delivery), "guiproto: 野 delivery");
    assert!(out.len() >= 4, "guiproto: input sub buf 不足");
    out[0] = OP_INPUT_SUBSCRIBE;
    out[1] = delivery;
    out[2] = 0;
    out[3] = 0;
    4
}

/// 解析 INPUT_SUBSCRIBE 请求：恰 4B + delivery ∈ {0,1}。
pub fn parse_input_sub_req(buf: &[u8]) -> Option<u8> {
    if buf.len() != 4 || buf[0] != OP_INPUT_SUBSCRIBE {
        return None;
    }
    let d = buf[1];
    if !delivery_known(d) {
        return None;
    }
    Some(d)
}

/// 编码 INPUT_POLL 请求（恰 4B `[op][max_events][r16]`；max_events 域
/// 1..=INPUT_EVENTS_MAX——0 拒（「拉零个事件」非法定义在协议层，netdproto
/// port 0 同款）；野值 / buf 不足 = 调用方错，assert）。
pub fn encode_input_poll_req(out: &mut [u8], max_events: u8) -> usize {
    assert!(
        max_events >= 1 && max_events as usize <= INPUT_EVENTS_MAX,
        "guiproto: 野 max_events"
    );
    assert!(out.len() >= 4, "guiproto: input poll buf 不足");
    out[0] = OP_INPUT_POLL;
    out[1] = max_events;
    out[2] = 0;
    out[3] = 0;
    4
}

/// 解析 INPUT_POLL 请求：恰 4B + max_events ∈ 1..=[`INPUT_EVENTS_MAX`]。
pub fn parse_input_poll_req(buf: &[u8]) -> Option<u8> {
    if buf.len() != 4 || buf[0] != OP_INPUT_POLL {
        return None;
    }
    let m = buf[1];
    if m < 1 || m as usize > INPUT_EVENTS_MAX {
        return None;
    }
    Some(m)
}

/// 编码 4 字节形的应用通知请求（恰 4B）：键 1 [`HOST_NOTIFY_TZ`]（值 = 分钟偏移，任意 i16）与
/// 键 3 [`HOST_NOTIFY_RECENTS`]（值 0 或 1）；键 2 是 8 字节形，走 [`encode_host_locale_notify_req`]。
/// 别的键、键 3 带野值、buf 不足都是调用方错，assert。
pub fn encode_host_notify_req(out: &mut [u8], key: u8, value: i16) -> usize {
    assert!(
        key == HOST_NOTIFY_TZ || (key == HOST_NOTIFY_RECENTS && (value == 0 || value == 1)),
        "guiproto: bad host notify key or value"
    );
    assert!(out.len() >= 4, "guiproto: host notify buf 不足");
    out[0] = OP_HOST_NOTIFY;
    out[1] = key;
    out[2] = value as u16 as u8;
    out[3] = (value as u16 >> 8) as u8;
    4
}

/// 解析应用通知请求：恰 4B、op 对、键是已分配的键 → `Some((key, value))`；未分配的键与
/// 别的 op（INPUT_POLL 请求与它同通道）一律 None。只认键 1——键 2 的帧长不同，走
/// [`parse_host_locale_notify_req`]；两种键都要认的入口是 [`parse_host_notify`]。
pub fn parse_host_notify_req(buf: &[u8]) -> Option<(u8, i16)> {
    if buf.len() != 4 || buf[0] != OP_HOST_NOTIFY || buf[1] != HOST_NOTIFY_TZ {
        return None;
    }
    Some((buf[1], i16::from_le_bytes([buf[2], buf[3]])))
}

/// 编码语言与地区通知请求（恰 [`HOST_LOCALE_NOTIFY_LEN`] 字节；buf 不足 = 调用方错，assert）。
pub fn encode_host_locale_notify_req(out: &mut [u8], v: &HostLocaleNotify) -> usize {
    assert!(out.len() >= HOST_LOCALE_NOTIFY_LEN, "guiproto: host locale notify buf too short");
    out[0] = OP_HOST_NOTIFY;
    out[1] = HOST_NOTIFY_LOCALE;
    out[2] = v.hour;
    out[3] = v.lang;
    out[4] = v.region[0];
    out[5] = v.region[1];
    out[6] = v.zone;
    out[7] = 0;
    HOST_LOCALE_NOTIFY_LEN
}

/// 解析语言与地区通知请求：恰 8B、op 与键都对、保留字节是 0、时间制 0..=2、语言是已分配的
/// 两个之一、地区代码是两个大写 ASCII 字母 → `Some`；`zone` 原样带回（255 = 不覆盖，其余
/// 由启动器对着地区表核）。别的 op、别的键、畸形的值一律 None。
pub fn parse_host_locale_notify_req(buf: &[u8]) -> Option<HostLocaleNotify> {
    if buf.len() != HOST_LOCALE_NOTIFY_LEN || buf[0] != OP_HOST_NOTIFY || buf[1] != HOST_NOTIFY_LOCALE {
        return None;
    }
    if buf[7] != 0 || buf[2] > 2 || !(buf[3] == HOST_LANG_ZH_HANS || buf[3] == HOST_LANG_EN) {
        return None;
    }
    if ![buf[4], buf[5]].iter().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    Some(HostLocaleNotify { hour: buf[2], lang: buf[3], region: [buf[4], buf[5]], zone: buf[6] })
}

/// 应用通知宿主（启动器）请求的两种键：时区偏移（旧报法）或语言与地区（现行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostNotify {
    /// 键 1：时区偏移（分钟，东正西负）。
    Tz(i16),
    /// 键 2：语言与地区。
    Locale(HostLocaleNotify),
    /// 键 3：卡片多任务排布（0 悬浮、1 堆叠）。
    Recents(u8),
}

/// 应用通知请求的总入口：按第二字节的键分家，三种键都认；未分配的键（0、4 起）与别的 op
/// （INPUT_POLL 请求与它同通道）一律 None。
pub fn parse_host_notify(buf: &[u8]) -> Option<HostNotify> {
    match *buf.get(1)? {
        HOST_NOTIFY_TZ => parse_host_notify_req(buf).map(|(_, v)| HostNotify::Tz(v)),
        HOST_NOTIFY_LOCALE => parse_host_locale_notify_req(buf).map(HostNotify::Locale),
        HOST_NOTIFY_RECENTS
            if buf.len() == 4 && buf[0] == OP_HOST_NOTIFY && buf[3] == 0 && buf[2] <= 1 =>
        {
            Some(HostNotify::Recents(buf[2]))
        }
        _ => None,
    }
}

/// 编码 INPUT_POLL 事件批应答（`[st=0][count u8][r16][count 个
/// PointerEvent 依次串接]`，总长 ≤ [`INPUT_REP_MAX`]；events 空（该用 1B
/// `[ST_EAGAIN]` 形——`encode_status_rep`）或越帽 / out 不足 → None）。
pub fn encode_input_events_rep(out: &mut [u8], events: &[PointerEvent]) -> Option<usize> {
    if events.is_empty() || events.len() > INPUT_EVENTS_MAX {
        return None;
    }
    let mut total = INPUT_REP_HEAD;
    for ev in events {
        // 先界后乘（pointer_event_len 单源：越帽 None）——调用方可构造的野
        // history_len 在累加期即拒，绝不乘加溢出（encode_pointer_event 同序）。
        total += pointer_event_len(ev.history_len)?;
    }
    if total > INPUT_REP_MAX {
        return None;
    }
    let m = out.get_mut(..total)?;
    m[0] = ST_OK;
    m[1] = events.len() as u8;
    m[2] = 0;
    m[3] = 0;
    let mut off = INPUT_REP_HEAD;
    for ev in events {
        off += encode_pointer_event(&mut m[off..], ev)?;
    }
    debug_assert_eq!(off, total);
    Some(total)
}

/// INPUT_POLL 应答借用视图（事件逐个惰性重解析——零分配）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputEventsRep<'a> {
    pub(crate) buf: &'a [u8],
    pub(crate) count: u8,
}

impl<'a> InputEventsRep<'a> {
    /// 事件数（1..=INPUT_EVENTS_MAX——成功形 count ≥ 1，空批走 1B EAGAIN）。
    pub fn count(&self) -> usize {
        self.count as usize
    }

    /// 取第 i 个事件（i ≥ count → None；事件流已整体校验，逐项重解析）。
    pub fn event(&self, i: usize) -> Option<PointerEvent> {
        if i >= self.count as usize {
            return None;
        }
        let mut off = 0usize;
        for k in 0..=i {
            let span = event_span(self.buf, off)?;
            let end = off.checked_add(span)?;
            if k == i {
                return parse_pointer_event(self.buf.get(off..end)?);
            }
            off = end;
        }
        None // 不可达（i < count 已检）
    }
}

/// 解析 INPUT_POLL 应答——**三态分离**（fsproto「撒谎长度拒」+ netdproto
/// 「1B 错误应答合法态」合成）：
/// - `None`：畸形（截断/尾随/事件边界撒谎/count 0 或越帽/1B OK 形/非 OK
///   携数据——成功必携 count ≥ 1，「无事件」走 1B `[ST_EAGAIN]` 形）；
/// - `Some(Err(st))`：合法 1B 错误应答（st ≠ OK 且在册）；
/// - `Some(Ok(rep))`：事件批。
pub fn parse_input_events_rep(buf: &[u8]) -> Option<Result<InputEventsRep<'_>, u8>> {
    let st = *buf.first()?;
    if !st_known(st) {
        return None;
    }
    if buf.len() == 1 {
        if st == ST_OK {
            return None; // 1B OK 形非规范（成功必携事件）
        }
        return Some(Err(st));
    }
    if st != ST_OK {
        return None; // 烘焙线：非 OK 恒 1B 不携数据
    }
    if buf.len() < INPUT_REP_HEAD {
        return None; // 2B/3B OK 形非法
    }
    let count = buf[1] as usize;
    if count == 0 || count > INPUT_EVENTS_MAX {
        return None;
    }
    let mut off = INPUT_REP_HEAD;
    for _ in 0..count {
        let span = event_span(buf, off)?;
        let end = off.checked_add(span)?;
        parse_pointer_event(buf.get(off..end)?)?; // 值域 + 恰长复检
        off = end;
    }
    if off != buf.len() {
        return None; // 尾随字节 = 野值
    }
    Some(Ok(InputEventsRep {
        buf: buf.get(INPUT_REP_HEAD..)?,
        count: count as u8,
    }))
}

// ---------- hdi 域 ----------

/// 编码 REG_VBLANK 请求（恰 4B `[op][enable][r16]`，随行 1 个 Event
/// handle；enable 布尔域 0/1——野值 = 调用方错，assert）。
pub fn encode_reg_vblank_req(out: &mut [u8], enable: u8) -> usize {
    assert!(enable <= 1, "guiproto: 野 enable");
    assert!(out.len() >= 4, "guiproto: reg vblank buf 不足");
    out[0] = OP_REG_VBLANK;
    out[1] = enable;
    out[2] = 0;
    out[3] = 0;
    4
}

/// 解析 REG_VBLANK 请求：恰 4B + enable ∈ {0,1}。
pub fn parse_reg_vblank_req(buf: &[u8]) -> Option<u8> {
    if buf.len() != 4 || buf[0] != OP_REG_VBLANK {
        return None;
    }
    let e = buf[1];
    if e > 1 {
        return None;
    }
    Some(e)
}

/// 编码 VBLANK_WAIT 请求（恰 4B `[op][r][r16]`，无参；解析面
/// [`parse_vblank_wait_req`]——GUI-2 段③ 消费侧首刀起在册）。
pub fn encode_vblank_wait_req(out: &mut [u8]) -> usize {
    assert!(out.len() >= 4, "guiproto: vblank wait buf 不足");
    out[0] = OP_VBLANK_WAIT;
    out[1] = 0;
    out[2] = 0;
    out[3] = 0;
    4
}

/// 解析 VBLANK_WAIT 请求：恰 4B + op 位（无参；保留域恒不校验——
/// GETINFO 无参面同款）。
pub fn parse_vblank_wait_req(buf: &[u8]) -> Option<()> {
    if buf.len() != 4 || buf[0] != OP_VBLANK_WAIT {
        return None;
    }
    Some(())
}

/// VBLANK_WAIT 应答（阻塞应答：`[st=0][r][r16][seq u32][ts_ns u64]`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VblankRep {
    /// vblank 序号。
    pub seq: u32,
    /// vblank 时刻。
    pub ts_ns: u64,
}

/// 编码 VBLANK_WAIT 应答（恰 16B；buf 不足 = 调用方错，assert）。
pub fn encode_vblank_rep(out: &mut [u8], rep: &VblankRep) -> usize {
    assert!(out.len() >= VBLANK_REP_LEN, "guiproto: vblank rep buf 不足");
    out[0] = ST_OK;
    out[1] = 0;
    out[2] = 0;
    out[3] = 0;
    out[4..8].copy_from_slice(&rep.seq.to_le_bytes());
    out[8..16].copy_from_slice(&rep.ts_ns.to_le_bytes());
    VBLANK_REP_LEN
}

/// 解析 VBLANK_WAIT 应答：恰 16B + st=ST_OK。
pub fn parse_vblank_rep(buf: &[u8]) -> Option<VblankRep> {
    if buf.len() != VBLANK_REP_LEN || buf[0] != ST_OK {
        return None;
    }
    Some(VblankRep {
        seq: le32(buf, 4)?,
        ts_ns: le64(buf, 8)?,
    })
}

/// PREPARE 请求（20B + 随行 1 个 buffer VMO handle）。format 是 FMT_*
/// **值**非位域；不在协商集 → ST_UNSUPPORTED 是**服务端**拒面（wire 层
/// 任意 u32 合法帧——编码/解析不拦，§3.5-6）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrepareReq {
    /// v1 恒 0（双侧执法）——含预留位 [`PREPARE_F_SERVER_SAMPLABLE`]（bit0
    /// 已认领、语义冻结 0 不可采样，见其 doc；bit1..=7 未认领仍属「恒 0」
    /// 整体执法面）。
    pub flags: u8,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: u32,
}

/// 编码 PREPARE 请求（恰 20B `[op][flags][r16][w u32][h u32][stride u32]
/// [format u32]`；flags ≠ 0（含预留位 SERVER_SAMPLABLE——v1 冻结 0 不可
/// 采样）/ buf 不足 = 调用方错，assert）。
pub fn encode_prepare_req(out: &mut [u8], req: &PrepareReq) -> usize {
    assert!(req.flags == 0, "guiproto: prepare flags v1 恒 0");
    assert!(out.len() >= PREPARE_REQ_LEN, "guiproto: prepare req buf 不足");
    out[0] = OP_PREPARE;
    out[1] = req.flags;
    out[2] = 0;
    out[3] = 0;
    out[4..8].copy_from_slice(&req.width.to_le_bytes());
    out[8..12].copy_from_slice(&req.height.to_le_bytes());
    out[12..16].copy_from_slice(&req.stride.to_le_bytes());
    out[16..20].copy_from_slice(&req.format.to_le_bytes());
    PREPARE_REQ_LEN
}

/// 解析 PREPARE 请求：恰 20B + flags == 0（v1——含预留位
/// [`PREPARE_F_SERVER_SAMPLABLE`] 冻结 0，置位帧拒）；format 任意 u32 合法。
pub fn parse_prepare_req(buf: &[u8]) -> Option<PrepareReq> {
    if buf.len() != PREPARE_REQ_LEN || buf[0] != OP_PREPARE {
        return None;
    }
    let flags = buf[1];
    if flags != 0 {
        return None;
    }
    Some(PrepareReq {
        flags,
        width: le32(buf, 4)?,
        height: le32(buf, 8)?,
        stride: le32(buf, 12)?,
        format: le32(buf, 16)?,
    })
}

/// 编码 PREPARE 应答（恰 4B `[st=0][slot u8][r16]`，随行 1 个 fence
/// Event handle；slot 域 0..HDI_SLOTS_MAX-1——越帽 = 调用方错，assert）。
pub fn encode_prepare_rep(out: &mut [u8], slot: u8) -> usize {
    assert!(slot < HDI_SLOTS_MAX, "guiproto: slot 越帽");
    assert!(out.len() >= 4, "guiproto: prepare rep buf 不足");
    out[0] = ST_OK;
    out[1] = slot;
    out[2] = 0;
    out[3] = 0;
    4
}

/// 解析 PREPARE 应答：恰 4B + st=ST_OK + slot < [`HDI_SLOTS_MAX`]。
pub fn parse_prepare_rep(buf: &[u8]) -> Option<u8> {
    if buf.len() != 4 || buf[0] != ST_OK {
        return None;
    }
    let slot = buf[1];
    if slot >= HDI_SLOTS_MAX {
        return None;
    }
    Some(slot)
}

/// 编码 COMMIT 请求（恰 12B `[op][slot u8][r16][target u64]`，target =
/// 期望呈现 ns、0 = 尽快；slot 越帽 = 调用方错，assert）。
pub fn encode_commit_req(out: &mut [u8], slot: u8, target_ns: u64) -> usize {
    assert!(slot < HDI_SLOTS_MAX, "guiproto: slot 越帽");
    assert!(out.len() >= COMMIT_REQ_LEN, "guiproto: commit req buf 不足");
    out[0] = OP_COMMIT;
    out[1] = slot;
    out[2] = 0;
    out[3] = 0;
    out[4..12].copy_from_slice(&target_ns.to_le_bytes());
    COMMIT_REQ_LEN
}

/// 解析 COMMIT 请求：恰 12B + slot < [`HDI_SLOTS_MAX`] → (slot, target)。
pub fn parse_commit_req(buf: &[u8]) -> Option<(u8, u64)> {
    if buf.len() != COMMIT_REQ_LEN || buf[0] != OP_COMMIT {
        return None;
    }
    let slot = buf[1];
    if slot >= HDI_SLOTS_MAX {
        return None;
    }
    Some((slot, le64(buf, 4)?))
}

/// 率域模型二类（规范 §3.2）：Tiered = 离散档位表；FreeRange = 连续区间。
pub const RATE_MODEL_TIERED: u8 = 0;
pub const RATE_MODEL_FREERANGE: u8 = 1;

/// PANEL_CAPS flags 位（规范 §4-4）：per_frame = FreeRange 逐帧变节拍
///（§7-P6）；hold = 面板内容自保持（停帧物理前提）；self_refresh = PSR；
/// beat_owner = 节拍归属面板（panel-driven，v3 硬件 TE 位）。
pub const PANEL_FLAG_PER_FRAME: u8 = 1 << 0;
pub const PANEL_FLAG_HOLD: u8 = 1 << 1;
pub const PANEL_FLAG_SELF_REFRESH: u8 = 1 << 2;
pub const PANEL_FLAG_BEAT_OWNER: u8 = 1 << 3;

/// 档位 class（规范 §3.1 族列）：产品 / 测试（非测试模式禁选）/ LTPO。
pub const PANEL_CLASS_PRODUCT: u8 = 0;
pub const PANEL_CLASS_TEST: u8 = 1;
pub const PANEL_CLASS_LTPO: u8 = 2;

/// vrr 三态（DRM vrr_capable 形状）。
pub const PANEL_VRR_NONE: u8 = 0;
pub const PANEL_VRR_CAPABLE: u8 = 1;
pub const PANEL_VRR_SUPPORTED_OFF: u8 = 2;

/// 编码 PANEL_CAPS 请求（恰 4B 无参 `[op][r][r16]`，VBLANK_WAIT 同形）。
pub fn encode_panel_caps_req(out: &mut [u8]) -> usize {
    assert!(out.len() >= 4, "guiproto: panel caps buf 不足");
    out[0] = OP_PANEL_CAPS;
    out[1] = 0;
    out[2] = 0;
    out[3] = 0;
    4
}

/// 解析 PANEL_CAPS 请求：恰 4B + op 位（无参；保留域恒不校验）。
pub fn parse_panel_caps_req(buf: &[u8]) -> Option<()> {
    if buf.len() != 4 || buf[0] != OP_PANEL_CAPS {
        return None;
    }
    Some(())
}

/// 档位表条目（8B wire `[hz u16][class u8][stage u8][period_ns u32]`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelTier {
    pub hz: u16,
    /// PANEL_CLASS_*（0=产品 1=测试 2=LTPO——规范 §3.1）。
    pub class: u8,
    /// softpanel::STAGE_* 首启阶段（规范 §3.1 阶段列；v2 起在册——v1 应答
    /// 此位恒 0，解析面前向透传）。
    pub stage: u8,
    /// 周期 ns = 档位表单源值（规范 §3.4：round(1e9/hz)）。
    pub period_ns: u32,
}

/// PANEL_CAPS 应答体（变长 = 32B 头 + 8B×n_tiers；解析面执法长度恰等）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelCapsRep {
    /// 应答格式版本（v1 = 1）。
    pub version: u8,
    /// RATE_MODEL_*（0=Tiered 1=FreeRange——规范 §3.2 二类）。
    pub rate_model: u8,
    /// PANEL_FLAG_* 位或。
    pub flags: u8,
    /// Tiered = 档位表首尾；FreeRange = 区间边界。
    pub min_hz: u16,
    pub max_hz: u16,
    /// 连续域粒度（Tiered 恒 0 = 无意义；FreeRange 默认 1Hz）。
    pub granularity_hz: u16,
    /// PANEL_VRR_* 三态（缺属性 = 缺支持 ≠ 支持但关闭）。
    pub vrr: u8,
    pub current_hz: u16,
    pub current_period_ns: u32,
    /// 当前相位 ns（v1 恒 0——FREE 自由钟起点即相位零）。
    pub current_phase_ns: u32,
    /// 档位表定长槽 + n_tiers 计数（帽 [`PANEL_TIERS_MAX`]）。
    pub tiers: [PanelTier; PANEL_TIERS_MAX],
    pub n_tiers: u8,
}

/// 编码 PANEL_CAPS 应答（32B 头 + 8B×n_tiers；buf 不足 / 档位越帽 =
/// 调用方错，assert）。头布局：`[st][ver][model][flags][n][vrr][r×2]
/// [min u16][max u16][gran u16][r16][cur_hz u16][r16][cur_period u32]
/// [cur_phase u32][r u32]`。
pub fn encode_panel_caps_rep(out: &mut [u8], rep: &PanelCapsRep) -> usize {
    let n = rep.n_tiers as usize;
    assert!(n <= PANEL_TIERS_MAX, "guiproto: panel tiers 越帽");
    let len = PANEL_CAPS_REP_HEAD + PANEL_TIER_LEN * n;
    assert!(out.len() >= len, "guiproto: panel caps rep buf 不足");
    out[0] = ST_OK;
    out[1] = rep.version;
    out[2] = rep.rate_model;
    out[3] = rep.flags;
    out[4] = rep.n_tiers;
    out[5] = rep.vrr;
    out[6] = 0;
    out[7] = 0;
    out[8..10].copy_from_slice(&rep.min_hz.to_le_bytes());
    out[10..12].copy_from_slice(&rep.max_hz.to_le_bytes());
    out[12..14].copy_from_slice(&rep.granularity_hz.to_le_bytes());
    out[14] = 0;
    out[15] = 0;
    out[16..18].copy_from_slice(&rep.current_hz.to_le_bytes());
    out[18] = 0;
    out[19] = 0;
    out[20..24].copy_from_slice(&rep.current_period_ns.to_le_bytes());
    out[24..28].copy_from_slice(&rep.current_phase_ns.to_le_bytes());
    out[28] = 0;
    out[29] = 0;
    out[30] = 0;
    out[31] = 0;
    for (i, t) in rep.tiers[..n].iter().enumerate() {
        let o = PANEL_CAPS_REP_HEAD + i * PANEL_TIER_LEN;
        out[o..o + 2].copy_from_slice(&t.hz.to_le_bytes());
        out[o + 2] = t.class;
        out[o + 3] = t.stage;
        out[o + 4..o + 8].copy_from_slice(&t.period_ns.to_le_bytes());
    }
    len
}

/// 解析 PANEL_CAPS 应答：st=ST_OK + 长度恰 = 头 + 8B×n + n ≤ 帽
///（尾随拒）；model/flags/vrr 前向不校验（未知值透传——add-only 纪律）。
pub fn parse_panel_caps_rep(buf: &[u8]) -> Option<PanelCapsRep> {
    if buf.len() < PANEL_CAPS_REP_HEAD || buf[0] != ST_OK {
        return None;
    }
    let n = buf[4] as usize;
    if n > PANEL_TIERS_MAX || buf.len() != PANEL_CAPS_REP_HEAD + PANEL_TIER_LEN * n {
        return None;
    }
    let mut tiers = [PanelTier { hz: 0, class: 0, stage: 0, period_ns: 0 }; PANEL_TIERS_MAX];
    for (i, t) in tiers[..n].iter_mut().enumerate() {
        let o = PANEL_CAPS_REP_HEAD + i * PANEL_TIER_LEN;
        *t = PanelTier {
            hz: le16(buf, o)?,
            class: buf[o + 2],
            stage: buf[o + 3],
            period_ns: le32(buf, o + 4)?,
        };
    }
    Some(PanelCapsRep {
        version: buf[1],
        rate_model: buf[2],
        flags: buf[3],
        min_hz: le16(buf, 8)?,
        max_hz: le16(buf, 10)?,
        granularity_hz: le16(buf, 12)?,
        vrr: buf[5],
        current_hz: le16(buf, 16)?,
        current_period_ns: le32(buf, 20)?,
        current_phase_ns: le32(buf, 24)?,
        tiers,
        n_tiers: buf[4],
    })
}

// ---------- OP_VBLANK_TIMING：vblank 拍点三元组（刷新率体系规范 §4-4 事件面）----------

/// 编码 VBLANK_TIMING 请求（恰 4B 无参 `[op][r][r16]`，VBLANK_WAIT 同形）。
pub fn encode_vblank_timing_req(out: &mut [u8]) -> usize {
    assert!(out.len() >= 4, "guiproto: vblank timing buf 不足");
    out[0] = OP_VBLANK_TIMING;
    out[1] = 0;
    out[2] = 0;
    out[3] = 0;
    4
}

/// 解析 VBLANK_TIMING 请求：恰 4B + op 位（无参；保留域恒不校验）。
pub fn parse_vblank_timing_req(buf: &[u8]) -> Option<()> {
    if buf.len() != 4 || buf[0] != OP_VBLANK_TIMING {
        return None;
    }
    Some(())
}

/// VBLANK_TIMING 应答（阻塞应答 24B：`[st=0][r][r16][seq u64][ts_ns u64]
/// [refresh_ns u32]`——事件面三元组；VblankRep 16B 是 GOLDEN 钉板面，
/// 三元组不入彼帧）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VblankTimingRep {
    /// vblank 序号（软面板全点序；丢弃点消耗序号——客户端见跳号 = 诚实
    /// 丢帧信号）。
    pub seq: u64,
    /// vblank 时刻 ns（FREE = 标称点；DET = 虚拟钟精确步进）。
    pub ts_ns: u64,
    /// 本拍刷新周期 ns（切档生效拍起报新周期）。
    pub refresh_ns: u32,
}

/// 编码 VBLANK_TIMING 应答（恰 24B；buf 不足 = 调用方错，assert）。
pub fn encode_vblank_timing_rep(out: &mut [u8], rep: &VblankTimingRep) -> usize {
    assert!(out.len() >= VBLANK_TIMING_REP_LEN, "guiproto: vblank timing rep buf 不足");
    out[0] = ST_OK;
    out[1] = 0;
    out[2] = 0;
    out[3] = 0;
    out[4..12].copy_from_slice(&rep.seq.to_le_bytes());
    out[12..20].copy_from_slice(&rep.ts_ns.to_le_bytes());
    out[20..24].copy_from_slice(&rep.refresh_ns.to_le_bytes());
    VBLANK_TIMING_REP_LEN
}

/// 解析 VBLANK_TIMING 应答：恰 24B + st=ST_OK。
pub fn parse_vblank_timing_rep(buf: &[u8]) -> Option<VblankTimingRep> {
    if buf.len() != VBLANK_TIMING_REP_LEN || buf[0] != ST_OK {
        return None;
    }
    Some(VblankTimingRep {
        seq: le64(buf, 4)?,
        ts_ns: le64(buf, 12)?,
        refresh_ns: le32(buf, 20)?,
    })
}

/// 软面板纯核（刷新率体系规范 §5 四接口的能力/事件/控制/故障注入面的
/// 可宿测部分）：档位周期表单源（§3.4——表的家自 guifbd `mod panel`
/// 迁入，规范 §13「按概念迁移不按文件形态」；活设备半件留 guifbd 调用
/// 侧）+ boot 配置域解包 + 拍点状态机（FREE 零扰动 / DET 虚拟钟 / 故障
/// 旋钮全确定）。控制面 wire 化（切档 op）在刀3 仲裁器——本模块先立
/// 内部面 + host 回放门。
pub mod softpanel {
    use super::{PANEL_CLASS_LTPO, PANEL_CLASS_PRODUCT, PANEL_CLASS_TEST, RATE_MODEL_FREERANGE};

    /// 首启阶段（规范 §3.1 阶段列）：档位表随分期解锁。
    pub const STAGE_V1: u8 = 1;
    pub const STAGE_V2: u8 = 2;
    pub const STAGE_V3: u8 = 3;

    /// 档位表条目（单源；wire 面 [`super::PanelTier`] 由 guifbd 装配）。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct TierDef {
        pub hz: u16,
        /// 周期 ns = round(1e9/hz)。
        pub period_ns: u64,
        /// PANEL_CLASS_*（测试档非测试模式禁选归刀3 仲裁器过滤——面板边
        /// 只验档位成员制）。
        pub class: u8,
        /// STAGE_*。
        pub stage: u8,
    }

    /// 档位周期表单源（规范 §3.1 全表：产品 5 + 测试 2 + LTPO 2）。
    pub const TIERS: [TierDef; 9] = [
        TierDef { hz: 30, period_ns: 33_333_333, class: PANEL_CLASS_PRODUCT, stage: STAGE_V1 },
        TierDef { hz: 60, period_ns: 16_666_667, class: PANEL_CLASS_PRODUCT, stage: STAGE_V1 },
        TierDef { hz: 120, period_ns: 8_333_333, class: PANEL_CLASS_PRODUCT, stage: STAGE_V1 },
        TierDef { hz: 240, period_ns: 4_166_667, class: PANEL_CLASS_PRODUCT, stage: STAGE_V2 },
        TierDef { hz: 480, period_ns: 2_083_333, class: PANEL_CLASS_PRODUCT, stage: STAGE_V2 },
        TierDef { hz: 165, period_ns: 6_060_606, class: PANEL_CLASS_TEST, stage: STAGE_V2 },
        TierDef { hz: 180, period_ns: 5_555_556, class: PANEL_CLASS_TEST, stage: STAGE_V2 },
        TierDef { hz: 1, period_ns: 1_000_000_000, class: PANEL_CLASS_LTPO, stage: STAGE_V3 },
        TierDef { hz: 10, period_ns: 100_000_000, class: PANEL_CLASS_LTPO, stage: STAGE_V3 },
    ];

    /// Tiered 档位成员校验（表外 → None = 调用方 loud 回退面）。
    pub fn resolve(hz: u16) -> Option<(u16, u64)> {
        TIERS.iter().find(|t| t.hz == hz).map(|t| (t.hz, t.period_ns))
    }

    /// 周期单点换算（§3.4 唯一换算点）：表内直取；表外半取整
    /// `round(1e9/hz)`——FreeRange 任意 hz 与表外请求共用。hz=0 → 0
    ///（退化值；调用方档位门在先）。
    pub fn period_of(hz: u16) -> u64 {
        match resolve(hz) {
            Some((_, p)) => p,
            None if hz > 0 => (1_000_000_000 + hz as u64 / 2) / hz as u64,
            None => 0,
        }
    }

    /// FreeRange 仿真宣告区间（§3.2：1..=480Hz 连续）。
    pub const FREERANGE_MIN_HZ: u16 = 1;
    pub const FREERANGE_MAX_HZ: u16 = 480;
    /// 连续域粒度（默认 1Hz——量化即钳制；粒度面留位给未来非 1 面板）。
    pub const FREERANGE_GRAN_HZ: u16 = 1;

    /// FreeRange 请求量化：钳区间 + 粒度取整。
    pub fn freerange_quantize(hz: u16) -> u16 {
        let hz = hz.max(FREERANGE_MIN_HZ).min(FREERANGE_MAX_HZ);
        hz - hz % FREERANGE_GRAN_HZ
    }

    /// 控制面模式（§5；boot 固定，运行期不切换）。
    pub const MODE_FREE: u8 = 0;
    /// 宿主锁（刀3 仲裁器立法后接入；刀2 预留在册不生效）。
    pub const MODE_HOST_LOCK: u8 = 1;
    /// 确定性钟：t0 由 seed 派生、ts = t0 + k·period 精确步进，墙钟无关
    ///（§10 T2 回放门——同输入序列 → 位元相等 (seq, ts_ns)）。DET 态关
    /// 追赶（每醒恰一点）：追赶计数依赖墙钟滞后量，会破回放。
    pub const MODE_DETERMINISTIC: u8 = 2;

    /// boot info VMO 尾插域 7/8 的解包形（§5 配置面）。零域 = 缺省
    /// Tiered/FREE/无故障（旧内核 zero 尾 → 缺省态，add-only 尾插纪律）。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PanelCfg {
        /// RATE_MODEL_*。
        pub model: u8,
        /// MODE_*。
        pub mode: u8,
        /// DET 钟基派生 + LCG 种子（FREE 态仅作后者）。
        pub seed: u32,
        /// 丢帧率千分比（0..=1000；0 = 无丢帧）。
        pub drop_permille: u16,
        /// 拍点 ts 抖动幅度 ns（仅扰上报 ts，不扰调度与钟基）。
        pub jitter_ns: u32,
        /// 切档生效拍起丢弃帧数（面板重配伪影）。
        pub sw_drop: u8,
        /// P6 变节拍（§7-P6，刀6）：FreeRange 逐帧扫描形态（拍点 =
        /// max(上一扫描 + min_interval, target)——帧就绪即上墙）。仅
        /// FreeRange 有意义（Tiered 档位制无逐帧语义，位被忽略）。d7
        /// bit48（保留位 add-only——旧内核零域 → false 缺省兼容）。
        pub per_frame: bool,
        /// PANEL_VRR 三态（§6.3 A8 的门位；d7 bits49-50 add-only）。
        /// FreeRange 仿真恒 CAPABLE（宣告与仲裁门同源）；Tiered 仿真缺省
        /// NONE，`tiered:vrr` boot 旋钮抬 CAPABLE（LFC guest 活证用）。
        pub vrr: u8,
    }

    impl PanelCfg {
        /// 缺省（零域）形。
        pub const DEFAULT: PanelCfg = PanelCfg {
            model: super::RATE_MODEL_TIERED,
            mode: MODE_FREE,
            seed: 0,
            drop_permille: 0,
            jitter_ns: 0,
            sw_drop: 0,
            per_frame: false,
            vrr: super::PANEL_VRR_NONE,
        };

        /// 解包 LE u64 域对（布局见 [`PanelCfg::pack_domains`]——kernel 打包
        /// 手镜像，host 对拍钉板）。
        pub fn from_domains(d7: u64, d8: u64) -> PanelCfg {
            PanelCfg {
                model: (d7 & 0xFF) as u8,
                mode: ((d7 >> 8) & 0xFF) as u8,
                seed: (d7 >> 16) as u32,
                drop_permille: (d8 & 0xFFFF) as u16,
                jitter_ns: ((d8 >> 16) & 0xFFFF_FFFF) as u32,
                sw_drop: ((d8 >> 48) & 0xFF) as u8,
                per_frame: (d7 >> 48) & 1 == 1,
                vrr: ((d7 >> 49) & 0b11) as u8,
            }
        }

        /// 打包 LE u64 域对：域 7 = `[model u8][mode u8][seed u32]
        /// [per_frame u1][vrr u2][r13]`；域 8 = `[drop_pm u16][jitter_ns
        /// u32][sw_drop u8][r u8]`。
        pub fn pack_domains(&self) -> (u64, u64) {
            let d7 = (self.model as u64)
                | ((self.mode as u64) << 8)
                | ((self.seed as u64) << 16)
                | ((self.per_frame as u64) << 48)
                | (((self.vrr & 0b11) as u64) << 49);
            let d8 = (self.drop_permille as u64)
                | ((self.jitter_ns as u64) << 16)
                | ((self.sw_drop as u64) << 48);
            (d7, d8)
        }
    }

    /// 故障裁决 LCG（Knuth MMIX 常数；seed 派生初态）。
    fn lcg_step(x: &mut u64) -> u64 {
        *x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        *x >> 33
    }

    /// 软面板拍点状态机。FREE 无故障态 = 现状零扰动面（ts 直通标称点）；
    /// DET 态虚拟钟墙钟无关；故障旋钮（丢帧/抖动/切档丢帧）LCG 裁决全确定。
    pub struct SoftPanel {
        cfg: PanelCfg,
        hz: u16,
        period_ns: u64,
        /// 全点序（丢弃点也消耗——面板拍点存在、事件未投递）。
        seq: u64,
        /// DET 虚拟钟：ts = det_base + det_k·period（切档生效拍重锚）。
        det_base_ns: u64,
        det_k: u64,
        /// LCG 状态。
        rng: u64,
        /// 在途切档 (新 hz, 新周期, 距生效帧数)。
        pending: Option<(u16, u64, u32)>,
        /// 切档生效拍起待丢帧数。
        sw_drop_left: u8,
        /// 最近一次切档生效 ACK（无切档 = None）。
        last_ack: Option<SwitchAck>,
        /// P6 DET 虚拟钟累进：上一扫描墙钟（0 = 未见首扫）。
        p6_last_wall_ns: u64,
        /// P6 DET 虚拟钟已流逝 ns（ts = det_base + 本值——按扫描间隔累进，
        /// 同输入序列 → 同 ts 链，T2 回放门 P6 变体的钟基）。
        p6_det_elapsed_ns: u64,
    }

    /// 切档 ACK（§5 控制面；生效拍拍出）。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SwitchAck {
        /// 生效拍 ts（抖动前标称值——抖动是量测噪声不入钟基）。
        pub effective_ns: u64,
        /// 生效后周期。
        pub new_refresh_ns: u32,
    }

    impl SoftPanel {
        /// 由 boot 配置 + 初始档构造（初始档解析归调用方——Tiered 表外
        /// loud 回退是 guifbd 活设备面）。
        pub fn new(cfg: PanelCfg, hz: u16) -> SoftPanel {
            SoftPanel {
                cfg,
                hz,
                period_ns: period_of(hz),
                seq: 0,
                det_base_ns: 1_000_000_000 + cfg.seed as u64 * 6_700_417,
                det_k: 0,
                rng: 0x9E37_79B9_7F4A_7C15 ^ (cfg.seed as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9),
                pending: None,
                sw_drop_left: 0,
                last_ack: None,
                p6_last_wall_ns: 0,
                p6_det_elapsed_ns: 0,
            }
        }

        pub fn hz(&self) -> u16 {
            self.hz
        }

        pub fn period_ns(&self) -> u64 {
            self.period_ns
        }

        /// 下一将拍点的全点序（呈现归属拍查询——刀4 P3 回执 seq 源：本帧
        /// 落在当前拍间隙 → 归属下一拍 = `seq + 1`；与 on_point 产出的
        /// 事件 seq 同域，T6 一号到底）。
        pub fn next_seq(&self) -> u64 {
            self.seq + 1
        }

        pub fn mode(&self) -> u8 {
            self.cfg.mode
        }

        /// boot 配置透出（PANEL_CAPS 模型分形等消费面）。
        pub fn cfg(&self) -> PanelCfg {
            self.cfg
        }

        /// 最近切档 ACK（刀3 仲裁器查询面）。
        pub fn last_ack(&self) -> Option<SwitchAck> {
            self.last_ack
        }

        /// 在途那次切档的去向档位（没有在途是 None）。请求被拒时调用方按它对齐裁决档：
        /// 面板两拍内会落到这一档；对到现行档的话，在途落地之后两者就对不上。
        pub fn pending_hz(&self) -> Option<u16> {
            self.pending.map(|(hz, _, _)| hz)
        }

        /// P6 逐帧扫描形态在席（`freerange:per_frame` boot——§7-P6 刀6）。
        pub fn per_frame(&self) -> bool {
            self.cfg.per_frame
        }

        /// P6 面板最小重扫间隔（max_hz 帧率帽的周期形态——480Hz 仿真）。
        pub fn min_interval_ns(&self) -> u64 {
            period_of(FREERANGE_MAX_HZ)
        }

        /// P6 自刷新重扫上界（min_hz 周期——1Hz 仿真；超窗无新帧 = 重扫
        /// 上一帧，停帧语义（A7）不在本面——无人观察时零拍点）。
        pub fn max_interval_ns(&self) -> u64 {
            period_of(FREERANGE_MIN_HZ)
        }

        /// P6 扫描点裁决（§7-P6 纯函数）：`max(上一扫描开始 + min_interval,
        /// target)`——帧就绪即上墙，仅让面板帧率帽。target=0（无目标域）
        /// = 尽快语义退化 `last + min_interval`。
        pub fn scan_point(&self, last_scan_ns: u64, target_ns: u64) -> u64 {
            let floor = last_scan_ns.saturating_add(self.min_interval_ns());
            floor.max(target_ns)
        }

        /// 当前全点序（P2/P6 latch 在拍点取归属 seq 用——含被故障旋钮
        /// 丢弃的点：丢弃点拍在、事件未投递，帧仍归属它）。
        pub fn seq_now(&self) -> u64 {
            self.seq
        }

        /// FREE 族追赶在席（DET 关——见 MODE_DETERMINISTIC 注）。
        pub fn catchup(&self) -> bool {
            self.cfg.mode != MODE_DETERMINISTIC
        }

        /// 切档请求（§5 控制面，受理排 2 帧生效窗）：Tiered = 档位表成员
        /// 制（class 过滤归刀3 仲裁器）；FreeRange = 钳制量化。零档/表外/没有在途
        /// 时的同档/在途更快或同速 → None（拒）；**在途更慢放行抢占**（换目标重开 2 帧窗）；
        /// **与现行同档而有在途 → 撤回在途**（见下）——输入 boost 必须拉回正要睡的面板：
        /// per_frame 空闲态生效窗按 1Hz 重扫走 ~2s，run7 k6-p6f arb1 实证 boost 撞未落地的
        /// LFC 降档在途窗被吞（触摸抢占语义——更慢不得反过来打断升路）。
        ///
        /// 请求与面板**现行**周期相同时，有在途就是撤回那一次切档——放行，清掉在途，
        /// 面板停在同一档，不生生效拍。此前这样的请求被拒（在途更慢时落到同档检查上，
        /// 在途更快时落在在途检查上），调用方按「被拒」把裁决档写回面板现行档，等在途
        /// 的那次切档落地两者就对不上——脉冲落在降档在途窗里就会这样
        /// （`softpanel_switch_inflight_slower_cancelled`、
        /// `arb_exec_seq_pulse_during_dwell_inflight_stays_in_sync`）；升档在途时请求现行档
        /// 是反过来的一形（`softpanel_switch_inflight_faster_cancelled`）。
        pub fn request_refresh(&mut self, hz: u16) -> Option<()> {
            if hz == 0 {
                return None;
            }
            let (hz, p) = match self.cfg.model {
                RATE_MODEL_FREERANGE => {
                    let q = freerange_quantize(hz);
                    (q, period_of(q))
                }
                _ => resolve(hz)?,
            };
            if p == 0 {
                return None;
            }
            if let Some((_, pending_p, _)) = self.pending {
                if p == self.period_ns {
                    self.pending = None;
                    return Some(());
                }
                if p < pending_p {
                    self.pending = Some((hz, p, 2));
                    return Some(());
                }
                return None;
            }
            if p == self.period_ns {
                return None;
            }
            self.pending = Some((hz, p, 2));
            Some(())
        }

        /// 拍点裁决：`free_nominal_ns` = FREE 态标称点（调用方调度面值；
        /// DET 态忽略）。返回 None = 本拍丢弃（seq 仍消耗）。
        pub fn on_point(&mut self, free_nominal_ns: u64) -> Option<super::VblankTimingRep> {
            self.seq = self.seq.wrapping_add(1);
            // ts：FREE = 标称点直通；DET = 虚拟钟精确步进。
            let nominal = if self.cfg.mode == MODE_DETERMINISTIC {
                let t = self.det_base_ns.wrapping_add(self.det_k.wrapping_mul(self.period_ns));
                self.det_k = self.det_k.wrapping_add(1);
                t
            } else {
                free_nominal_ns
            };
            self.emit(nominal, false)
        }

        /// P6 扫描拍点裁决（`on_point` 的逐帧形态——seq/抖动/切档窗/丢帧
        /// 全共用；ts：FREE = 扫描点墙钟直通、DET = 虚拟钟按扫描间隔累进
        /// ——同输入序列（同 target 链）→ 同 ts 序列，T2 回放门 P6 变体）。
        pub fn on_scan(&mut self, wall_scan_ns: u64) -> Option<super::VblankTimingRep> {
            self.seq = self.seq.wrapping_add(1);
            let nominal = if self.cfg.mode == MODE_DETERMINISTIC {
                if self.p6_last_wall_ns != 0 {
                    self.p6_det_elapsed_ns = self
                        .p6_det_elapsed_ns
                        .saturating_add(wall_scan_ns.saturating_sub(self.p6_last_wall_ns));
                }
                self.p6_last_wall_ns = wall_scan_ns;
                self.det_base_ns.wrapping_add(self.p6_det_elapsed_ns)
            } else {
                wall_scan_ns
            };
            self.emit(nominal, true)
        }

        /// 拍点共尾：抖动旋钮 → 切档生效窗 → 丢帧裁决 → 载荷。`p6` = 逐帧
        /// 形态（DET 切档重锚面分岔）。
        fn emit(&mut self, nominal: u64, p6: bool) -> Option<super::VblankTimingRep> {
            // 抖动旋钮：仅扰上报 ts（绘制顺序固定——jitter 抽签恒先于丢帧
            // 抽签，两旋钮并存时序列仍确定）。
            let mut ts = nominal;
            if self.cfg.jitter_ns > 0 {
                let j = self.cfg.jitter_ns as u64;
                let d = (lcg_step(&mut self.rng) % (2 * j + 1)) as i64 - j as i64;
                ts = ts.wrapping_add(d as u64);
            }
            // 切档生效窗：受理后第 2 拍 = 生效拍（ts 按旧钟出、refresh 自
            // 本拍报新周期、DET 钟基重锚）。
            if let Some((hz, p, left)) = self.pending {
                if left <= 1 {
                    self.pending = None;
                    self.hz = hz;
                    self.period_ns = p;
                    self.last_ack = Some(SwitchAck {
                        effective_ns: nominal,
                        new_refresh_ns: p as u32,
                    });
                    if self.cfg.sw_drop > 0 {
                        self.sw_drop_left = self.cfg.sw_drop;
                    }
                    if self.cfg.mode == MODE_DETERMINISTIC {
                        if p6 {
                            // P6 重锚：本拍 ts = 新基（累进清零、墙钟链不断）。
                            self.det_base_ns = nominal;
                            self.p6_det_elapsed_ns = 0;
                        } else {
                            self.det_base_ns = nominal;
                            self.det_k = 1;
                        }
                    }
                } else {
                    self.pending = Some((hz, p, left - 1));
                }
            }
            // 丢帧裁决：切档丢帧优先，常丢帧 LCG 千分比。
            if self.sw_drop_left > 0 {
                self.sw_drop_left -= 1;
                return None;
            }
            if self.cfg.drop_permille > 0
                && lcg_step(&mut self.rng) % 1000 < self.cfg.drop_permille as u64
            {
                return None;
            }
            Some(super::VblankTimingRep {
                seq: self.seq,
                ts_ns: ts,
                refresh_ns: self.period_ns as u32,
            })
        }
    }
}

// ---------- arbiter 域（刀3 §6：票簿 + A 规则裁决——纯核，guifbd 活面接线）----------
//
// 设计照 softpanel 同款：裁决状态机纯核（时钟一律入参注入——host 可测、
// 零墙依赖），活设备面（RPC 钩 / 证据行 / 调度执行）在 guifbd。v1 单客户
// 户端单票槽（§6.4 多客户端合并刀前不动——A2/A4 已按集合语义书写，扩容
// 点 = `Ballot` 槽换切片 + 优先级取 max）。
//
// 规范锚（刷新率体系规范 v1.0 §6.3）：A1 票生命周期（v1 简化 = 单槽替换 +
// 断连清空——「随下一张票失效」在单槽下即替换语义；sticky 的跨内容存活
// 是多内容面，v1 无内容概念）；A2 全局区间 + 无解安全档；A3 候选集（Tiered
// 产品档 ∩ G，测试档仅 DET 测试模式可入；FreeRange 连续区间）；A4 选档；
// A5 迟滞非对称（升 2 拍 / 降驻留 1s，DIM 降一档）；A6 触摸加速（500ms 窗
// 立即升）；A7 静止停帧（票/damage/armed 三条件——guifbd 零唤醒不变量
// 的法定化身）；A9 切档执行（决策 → softpanel 控制面）；A11 平台兜底。
//
// **A11 无票缺省 = boot 档（平台 fw_cfg 表达）而非硬编 60**：`display=@30`
// 是平台明示档，无票时裁决回 boot 档（缺省 boot 即 60——两读一致）；硬编
// 60 会与刀1 的 @30 boot 语义自相残杀。Unspecified 票（无偏好贡献）同路。

pub mod arbiter {
    use super::softpanel::{self, PanelCfg};
    use super::Intent;

    // Intent 判别值（crate 根单源转发 berry-manifest——cast 定值防手抄，
    // 比较位/匹配位两用）。
    const I_UNSPEC: u8 = Intent::Unspecified as u8;
    const I_LATENCY: u8 = Intent::LatencyCritical as u8;
    const I_INTERACTIVE: u8 = Intent::Interactive as u8;
    const I_UTILITY: u8 = Intent::Utility as u8;
    const I_BG: u8 = Intent::Background as u8;

    /// A2 平台底线（Hz）。
    pub const PLATFORM_FLOOR_HZ: u16 = 30;
    /// A5 降档驻留判据窗（ns）。
    pub const T_DOWN_DWELL_NS: u64 = 1_000_000_000;
    /// A6 触摸加速窗（ns）。
    pub const T_TOUCH_BOOST_NS: u64 = 500_000_000;
    /// A5 升档确认拍数（连续 2 拍）。
    pub const UP_CONFIRM_TICKS: u8 = 2;
    /// A6 boost 目标基准档（Hz）。
    pub const BOOST_HZ: u16 = 120;
    /// A2 无解安全档（Hz；Tiered 表内产品档）。
    pub const SAFE_HZ: u16 = 60;
    /// A6 可观测窗（ns）：一次输入脉冲之后，没有新脉冲也没有新票时，面板停在
    /// 加速档至少这么久——加速窗 [`T_TOUCH_BOOST_NS`] 加降档驻留
    /// [`T_DOWN_DWELL_NS`]（窗到期后先落降档驻留的锚，再过一秒才切回）。
    /// 反过来读它：相隔不足一个窗的两次脉冲，前一次处理完到后一次处理完之间
    /// 面板回降不了；窗内补的脉冲是空操作，窗从它重新起算。探针「两个拍点 →
    /// 补一个脉冲 → 读回」的读数是不是证据，靠 [`a6_read_class`] 按这个窗判。
    /// 不变量由 `arb_a6_observe_window_invariant` 与
    /// `arb_a6_rearm_within_observe_window` 钉着。
    pub const A6_OBSERVE_NS: u64 = T_TOUCH_BOOST_NS + T_DOWN_DWELL_NS;

    /// A6 探针一次读数的判法（[`a6_read_class`]）。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum A6Read {
        /// 读到了期望的加速档：加速起了作用，并且已经落地。
        Boost,
        /// 读到了别的档，这一读又有效：仲裁没把面板切上去，或没在两个拍点内落地。
        Miss,
        /// 读到了别的档，但这一读不作数：两个脉冲之间或读回之前，面板可能已经
        /// 按设计回降过。
        Late,
    }

    /// A6 探针读数的判法。探针的每一回是「两个拍点 → 补一个脉冲 → 读回」。
    /// `arm_ns` 是上一个脉冲发出到这一个脉冲应答的时长；`read_ns` 是这一个
    /// 脉冲发出到读回应答的时长（都是探针自己量的单调钟，与仲裁器同一只）；
    /// `hz` 是读回的现行档；`expect_hz` 是期望的加速档。
    ///
    /// 两者都不足 [`A6_OBSERVE_NS`] 时这一读有效：上一个脉冲处理完到这一个
    /// 脉冲处理完不足一个窗，中间回降不了；这一个脉冲重开了窗，读回处理完之前
    /// 又不足一个窗。有效的一读里读到别的档算 [`A6Read::Miss`]；读到期望档
    /// 一律算 [`A6Read::Boost`]（读晚了也算读到）；其余读到别的档的读数算
    /// [`A6Read::Late`]。
    pub fn a6_read_class(arm_ns: u64, read_ns: u64, hz: u16, expect_hz: u16) -> A6Read {
        if hz == expect_hz {
            A6Read::Boost
        } else if arm_ns < A6_OBSERVE_NS && read_ns < A6_OBSERVE_NS {
            A6Read::Miss
        } else {
            A6Read::Late
        }
    }

    /// 票面值形（wire `PresentReq::Vote` 五域转递；intent = berry_intent
    /// 判别值 0x00..=0x05）。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Ballot {
        pub sticky: bool,
        pub intent: u8,
        pub min_hz: u16,
        pub max_hz: u16,
        pub preferred_hz: u16,
    }

    /// 决策源（证据行与测试判别；Down 提交恒记 Dwell——A5 规则面）。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Src {
        Vote,
        Dwell,
        Boost,
        Dim,
        Platform,
        Fallback,
        /// A8 LFC 进入（整数倍重发面——内容节拍裁决的稳态迁移）。
        Lfc,
    }

    /// 裁决输出。guifbd 执行面：`Switch` → `panel.request_refresh(hz)` +
    /// 证据行（在飞切档被拒 → [`Arbiter::on_switch_rejected`] 回滚重裁）；
    /// `StopFrame` / `Resume` → A7 证据行（调度面归 guifbd 零唤醒基线）。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Decision {
        Stay,
        Switch { hz: u16, src: Src },
        StopFrame,
        Resume,
    }

    /// 评估时机（A5 判据的拍/事件/时钟三分——升档 streak 只随**拍**积累）。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Kind {
        /// 软面板拍点后（streak 递增）。
        Tick,
        /// serve 环时钟醒（只推进降档驻留与 boost 到期——不积 streak）。
        Time,
        /// 状态变更事件（票/脉冲/PM——不积 streak；A6 起臂拍走 BoostArm）。
        Event,
        /// A6 脉冲起臂（立即升——绕过 streak，规范「立即」）。
        BoostArm,
        /// A10 预告升档（密集预告 ∧ 票非背景类——立即升，绕 streak，
        /// 消「升档迟一帧」；目标仍走 target() 链，src 不新设）。
        Hint,
    }

    /// 仲裁器纯核。
    pub struct Arbiter {
        model: u8,
        /// DET 测试模式 → 测试档可入候选（A3——仅测试拓扑）。
        det_test: bool,
        /// 显示电源四态（POWER_NORMAL / POWER_DIM / POWER_AOD / POWER_OFF——默认 NORMAL）。
        power_mode: u8,
        dim: bool,
        /// A11 无票缺省档 = boot 档。
        no_vote_hz: u16,
        cur_hz: u16,
        ballot: Option<Ballot>,
        // —— A5 迟滞 ——
        up_target: Option<u16>,
        up_streak: u8,
        down: Option<(u16, u64)>,
        // —— A6 ——
        boost_until: u64,
        // —— A7 ——
        stopped: bool,
        /// A2 无解记号（证据/遥测代理——读侧消费即清）。
        warn_no_g: bool,
        // —— A8 LFC ——
        /// 资格折算（构造时 = vrr capable ∧ 面板 max ≥ 2×min；per_frame
        /// 形态 LFC 天然内含——调用方 per_frame 面不走 LFC 裁决）。
        lfc_capable: bool,
        /// 当前置倍数（0 = 未激活——证据面读；内容率 ≥ G_min 即复位）。
        lfc_k: u32,
        /// A8 禁用告警记号（整数倍越 G_max / 档空 = 振荡护栏——读即清）。
        warn_lfc_off: bool,
    }

    impl Arbiter {
        /// 由面板配置 + boot 档构造（boot 档 = A11 无票缺省）。
        pub fn new(cfg: &PanelCfg, boot_hz: u16) -> Arbiter {
            // A8 面板能力门：vrr capable ∧ max ≥ 2×min（FreeRange 仿真
            // 区间 1..=480、Tiered 仿真档表极值——两 sim 面均过倍率门，
            // 真门 = vrr 位）。
            let (pmin, pmax) = if cfg.model == super::RATE_MODEL_FREERANGE {
                (softpanel::FREERANGE_MIN_HZ, softpanel::FREERANGE_MAX_HZ)
            } else {
                let mut lo = u16::MAX;
                let mut hi = 0u16;
                for t in softpanel::TIERS.iter() {
                    lo = lo.min(t.hz);
                    hi = hi.max(t.hz);
                }
                (lo, hi)
            };
            Arbiter {
                model: cfg.model,
                det_test: cfg.mode == softpanel::MODE_DETERMINISTIC,
                power_mode: super::POWER_NORMAL,
                dim: false,
                no_vote_hz: boot_hz,
                cur_hz: boot_hz,
                ballot: None,
                up_target: None,
                up_streak: 0,
                down: None,
                boost_until: 0,
                stopped: false,
                warn_no_g: false,
                lfc_capable: cfg.vrr == super::PANEL_VRR_CAPABLE && pmax >= 2 * pmin,
                lfc_k: 0,
                warn_lfc_off: false,
            }
        }

        pub fn hz(&self) -> u16 {
            self.cur_hz
        }

        pub fn stopped(&self) -> bool {
            self.stopped
        }

        /// 当前显示电源模式（`POWER_NORMAL` / `POWER_DIM` / `POWER_AOD` / `POWER_OFF`）。
        pub fn power_mode(&self) -> u8 {
            self.power_mode
        }

        /// A6 boost 窗内在席（guifbd 静默汇拢面——boost 窗内禁停帧）。
        pub fn boost_active(&self, now: u64) -> bool {
            self.boost_until != 0 && now < self.boost_until
        }

        /// A2 无解告警消费（读即清——证据行单发）。
        pub fn take_warn_no_g(&mut self) -> bool {
            let w = self.warn_no_g;
            self.warn_no_g = false;
            w
        }

        /// A8 资格透出（PANEL_CAPS 宣告与裁决门同源——guifbd 宣告面用）。
        pub fn lfc_capable(&self) -> bool {
            self.lfc_capable
        }

        /// A8 当前置倍数（0 = 未激活——`PANELARB lfc` 证据行载荷面）。
        pub fn lfc_k(&self) -> u32 {
            self.lfc_k
        }

        /// A8 禁用告警消费（读即清——禁用条件到席即振荡护栏证据）。
        pub fn take_warn_lfc_off(&mut self) -> bool {
            let w = self.warn_lfc_off;
            self.warn_lfc_off = false;
            w
        }

        /// A8：内容节拍更新（guifbd 在呈现面量得的稳态内容 hz；0 = 无内
        /// 容/未知——LFC 复位不迁移）。内容率 ≥ G_min → LFC 无关（k=0 复
        /// 位，正常仲裁接管）；跌破 G_min → 面板率 = k×内容率（k =
        /// ceil(G_min/内容率)）：Tiered 对齐 ≥ target 的最小产品档（测试档
        /// 禁入——LFC 是稳态不是测试拓扑）、FreeRange 区间直取（粒度对齐
        /// 归 softpanel 受理面）。k×内容率越 G_max / 档空 → 禁用 + 告警记
        /// 号（A8 振荡护栏原文）。立即执行（内容节拍是慢变量，非拍积
        /// streak 面——进入/退出都是稳态迁移）。
        pub fn on_content_cadence(&mut self, content_hz: u16) -> Decision {
            if self.power_mode == super::POWER_OFF || self.power_mode == super::POWER_AOD {
                self.lfc_k = 0;
                return Decision::Stay;
            }
            let (gmin, gmax, solvable) = self.g_range();
            if !self.lfc_capable || !solvable || content_hz == 0 || content_hz >= gmin {
                self.lfc_k = 0;
                return Decision::Stay;
            }
            let k = (gmin + content_hz - 1) / content_hz; // ceil ≥ 1
            let target = k as u32 * content_hz as u32; // u32 域防 16 位积溢
            if target > gmax as u32 {
                self.warn_lfc_off = true;
                self.lfc_k = 0;
                return Decision::Stay;
            }
            let target = target as u16;
            let final_hz = if self.model == super::RATE_MODEL_FREERANGE {
                target
            } else {
                let mut best: Option<u16> = None;
                for t in softpanel::TIERS.iter() {
                    if t.class != super::PANEL_CLASS_PRODUCT {
                        continue;
                    }
                    if t.hz < gmin || t.hz > gmax {
                        continue;
                    }
                    if t.hz >= target && best.map_or(true, |b: u16| t.hz < b) {
                        best = Some(t.hz);
                    }
                }
                match best {
                    Some(hz) => hz,
                    None => {
                        self.warn_lfc_off = true;
                        self.lfc_k = 0;
                        return Decision::Stay;
                    }
                }
            };
            self.lfc_k = k as u32;
            if final_hz == self.cur_hz {
                return Decision::Stay;
            }
            self.commit(final_hz, Src::Lfc)
        }

        /// A1：新票入槽（单槽替换）+ 即时裁决。
        pub fn on_vote(&mut self, now: u64, quiet: bool, b: Ballot) -> Decision {
            self.ballot = Some(b);
            self.evaluate(now, quiet, Kind::Event)
        }

        /// A1：断连撤票（sticky 同撤——断连即撤无差别）+ 重仲裁。
        pub fn on_disconnect(&mut self, now: u64, quiet: bool) -> Decision {
            self.ballot = None;
            self.evaluate(now, quiet, Kind::Event)
        }

        /// 显示电源四态仲裁（B2 收敛：与 `software_ltpo_hz` 及《刷新率体系规范》§3.3 对齐）：
        /// - `POWER_OFF`：强制停帧（`stopped = true`，拒绝 `on_activity` 与后台重绘唤醒，直至切离 `POWER_OFF`）；
        /// - `POWER_AOD`：冻结面板支持最低档（LTPO 1Hz / FreeRange `FREERANGE_MIN_HZ`），不因触摸升档；
        /// - `POWER_DIM`：保持既有 `self.dim = true` 整体偏好降一档语义零变更；
        /// - `POWER_NORMAL`：恢复常规仲裁。
        pub fn on_power_mode(&mut self, now: u64, quiet: bool, mode: u8) -> Decision {
            if !super::mode_known(mode) {
                return Decision::Stay;
            }
            self.power_mode = mode;
            self.dim = mode == super::POWER_DIM;
            if mode == super::POWER_NORMAL && self.stopped {
                return Decision::Stay;
            }
            self.evaluate(now, quiet, Kind::Event)
        }

        pub fn on_physical_wake(&mut self, now: u64) -> Decision {
            if self.power_mode == super::POWER_OFF || !self.stopped { return Decision::Stay; }
            self.stopped = false;
            let _ = now;
            Decision::Resume
        }

        /// 脉冲即活动：停帧态先破停（Resume 证据由调用方经 [`Arbiter::on_activity`]
        /// 先行取走——guifbd 接线序 = on_activity → on_input_pulse）。
        /// `POWER_OFF` 拒唤醒、`POWER_AOD` 冻结低刷档不因触摸升档。
        pub fn on_input_pulse(&mut self, now: u64, quiet: bool) -> Decision {
            if self.power_mode == super::POWER_OFF || self.power_mode == super::POWER_AOD {
                return Decision::Stay;
            }
            self.stopped = false;
            self.boost_until = now + T_TOUCH_BOOST_NS;
            self.evaluate(now, quiet, Kind::BoostArm)
        }

        /// A10：呈现预告（SUBMIT `rate_hint`/`target_present_ns` 的
        /// notifyExpectedPresent 面）——预告密集 ∧ 票 Intent 非背景类 →
        /// 升档决策立即完成（Kind::Hint 绕 streak，消「升档迟一帧」）。
        /// 密集判定归调用方（两域任一指示节拍快于现档）。资格 = 偏好承载
        /// 三档（LatencyCritical/Interactive/Utility——§6.2 偏好档 > 30 的
        /// 非背景类；Maintenance/Background/Unspecified 无高帧偏好，预告
        /// 不构成升档意图，且过门会经 evaluate 起降档驻留锚——预告面禁
        /// 降档副作用，结构排除）。不合格 → Stay（零裁决副作用——damage
        /// 活动面归 [`Arbiter::on_activity`]，停帧资格不因预告翻转）；
        /// 资格三档结构性排除停帧路（A7 资格 = 无票 ∨ 背景类），evaluate
        /// 的 StopFrame 分支不可达。
        pub fn on_present_hint(&mut self, now: u64, quiet: bool, dense: bool) -> Decision {
            if self.power_mode == super::POWER_OFF || self.power_mode == super::POWER_AOD {
                return Decision::Stay;
            }
            let qualifying = dense
                && match self.ballot {
                    Some(b) => {
                        b.intent == I_LATENCY || b.intent == I_INTERACTIVE || b.intent == I_UTILITY
                    }
                    None => false,
                };
            if !qualifying {
                return Decision::Stay;
            }
            self.evaluate(now, quiet, Kind::Hint)
        }

        /// A7：活动破除（damage / armed / parked——停帧→恢复；运行期活动
        /// 无裁决输出）。`POWER_OFF` 下强制拒绝后台重绘与活动唤醒直至切离。
        pub fn on_activity(&mut self, now: u64) -> Decision {
            if self.power_mode == super::POWER_OFF {
                return Decision::Stay;
            }
            if self.stopped {
                self.stopped = false;
                return Decision::Resume;
            }
            let _ = now;
            Decision::Stay
        }

        /// 拍点后评估（A5 streak 积累 + 停帧入判）。
        pub fn on_tick(&mut self, now: u64, quiet: bool) -> Decision {
            self.evaluate(now, quiet, Kind::Tick)
        }

        /// serve 环时钟醒（降档驻留 / boost 到期推进——Kind::Time）。
        pub fn on_time(&mut self, now: u64, quiet: bool) -> Decision {
            self.evaluate(now, quiet, Kind::Time)
        }

        /// 切档请求被拒（softpanel 在飞窗/同档）后回滚重裁：`actual` = 面板的去向
        /// ——有在途是在途那一档（`SoftPanel::pending_hz`），没有在途才是现档
        /// （下一轮评估按真值重走迟滞——升路 streak 清零重数，降路驻留侧重计时：
        /// commit 已清 down，被拒即等同降档意图重发起点）。
        pub fn on_switch_rejected(&mut self, actual_hz: u16) {
            self.cur_hz = actual_hz;
            self.up_target = None;
            self.up_streak = 0;
        }

        /// 下一醒时刻（serve deadline 的 min 臂候选）：降档驻留到点 / boost
        /// 窗到点（到期回落的降档驻留须重新计时）；停帧态零醒（A7）。
        pub fn next_wake(&self, now: u64) -> Option<u64> {
            if self.stopped {
                return None;
            }
            let mut w = None;
            if let Some((_, t0)) = self.down {
                let d = t0 + T_DOWN_DWELL_NS;
                if d > now {
                    w = Some(d);
                }
            }
            if self.boost_until > now && self.boost_until > w.unwrap_or(0) {
                w = Some(self.boost_until);
            }
            w
        }

        // —— 内部 ——

        /// A7 停帧资格：无票或全票 ∈ {Background, Unspecified} 且静默
        ///（armed/parked/damage 由调用方 quiet 布尔汇拢——damage 破除走
        /// on_activity 的 Resume 面，此判不重复计活动）。
        fn stop_eligible(&self, quiet: bool) -> bool {
            if !quiet {
                return false;
            }
            match self.ballot {
                None => true,
                Some(b) => b.intent == I_BG || b.intent == I_UNSPEC,
            }
        }

        /// 面板支持最低档（`POWER_AOD` 冻结目标）：FreeRange 取 `FREERANGE_MIN_HZ`，
        /// Tiered 取 `softpanel::TIERS` 全表最低档（LTPO 1Hz）。
        fn aod_hz(&self) -> u16 {
            if self.model == super::RATE_MODEL_FREERANGE {
                softpanel::FREERANGE_MIN_HZ
            } else {
                let mut lo = u16::MAX;
                for t in softpanel::TIERS.iter() {
                    lo = lo.min(t.hz);
                }
                if lo == u16::MAX { PLATFORM_FLOOR_HZ } else { lo }
            }
        }

        fn evaluate(&mut self, now: u64, quiet: bool, kind: Kind) -> Decision {
            // 显示电源四态优先于 A7 与常规迟滞：
            // - POWER_OFF：强制停帧、清空迟滞/boost 窗、拒一切唤醒直至切离。
            if self.power_mode == super::POWER_OFF {
                self.up_target = None;
                self.up_streak = 0;
                self.down = None;
                self.boost_until = 0;
                self.lfc_k = 0;
                if !self.stopped {
                    self.stopped = true;
                    return Decision::StopFrame;
                }
                return Decision::Stay;
            }
            // - POWER_AOD：冻结面板支持最低档，不因触摸/票面升档。
            if self.power_mode == super::POWER_AOD {
                self.up_target = None;
                self.up_streak = 0;
                self.down = None;
                self.boost_until = 0;
                self.lfc_k = 0;
                let aod = self.aod_hz();
                if self.stopped {
                    self.stopped = false;
                    if self.cur_hz != aod {
                        return self.commit(aod, Src::Platform);
                    }
                    return Decision::Resume;
                }
                if self.cur_hz != aod {
                    return self.commit(aod, Src::Platform);
                }
                return Decision::Stay;
            }
            // A7 先于迟滞：停帧即静默（判据缓存清空）。
            if self.stop_eligible(quiet) {
                self.up_target = None;
                self.up_streak = 0;
                self.down = None;
                if !self.stopped {
                    self.stopped = true;
                    return Decision::StopFrame;
                }
                return Decision::Stay;
            }
            if self.stopped {
                // 条件破除（票偏好化 / 活动到）——恢复当前档（档位不动）。
                self.stopped = false;
                // 递归一次走正常裁决（事件本身可能同时携升档判据）。
                return Decision::Resume;
            }
            let (target, src) = self.target(now);
            if src == Src::Fallback {
                self.warn_no_g = true;
            }
            if target == self.cur_hz {
                self.up_target = None;
                self.up_streak = 0;
                self.down = None;
                return Decision::Stay;
            }
            if target > self.cur_hz {
                self.down = None;
                if self.up_target != Some(target) {
                    self.up_target = Some(target);
                    self.up_streak = 0;
                }
                match kind {
                    Kind::BoostArm | Kind::Hint => return self.commit(target, src),
                    Kind::Tick => self.up_streak += 1,
                    Kind::Time | Kind::Event => {}
                }
                if self.up_streak >= UP_CONFIRM_TICKS {
                    return self.commit(target, src);
                }
                return Decision::Stay;
            }
            // 降档：驻留判据（A5——目标变更重计时）。
            self.up_target = None;
            self.up_streak = 0;
            match self.down {
                Some((hz, t0)) if hz == target => {
                    if now.saturating_sub(t0) >= T_DOWN_DWELL_NS {
                        return self.commit(target, Src::Dwell);
                    }
                }
                _ => self.down = Some((target, now)),
            }
            Decision::Stay
        }

        fn commit(&mut self, hz: u16, src: Src) -> Decision {
            self.cur_hz = hz;
            self.up_target = None;
            self.up_streak = 0;
            self.down = None;
            Decision::Switch { hz, src }
        }

        /// 目标档（A2 → A6 → A4 链）。
        fn target(&self, now: u64) -> (u16, Src) {
            let (gmin, gmax, solvable) = self.g_range();
            if !solvable {
                // A2 无解：安全档 60（Tiered 表内产品档；FreeRange 直值）
                // + 告警记号——禁空转不裁决。
                return (self.safe_hz(), Src::Fallback);
            }
            // A6 boost 窗内：min(BOOST_HZ, G_max)，立即语义由 BoostArm 承担。
            if self.boost_active(now) {
                let b = BOOST_HZ.min(gmax);
                return (self.select(b, gmin, gmax), Src::Boost);
            }
            match self.ballot {
                Some(b) if b.intent != I_UNSPEC => {
                    let mut pref = if b.preferred_hz != 0 {
                        b.preferred_hz
                    } else {
                        intent_default(b.intent)
                    };
                    if self.dim {
                        pref = dim_down(pref);
                        let r = self.select(pref, gmin, gmax);
                        return (r, Src::Dim);
                    }
                    (self.select(pref, gmin, gmax), Src::Vote)
                }
                // 无票/Unspecified 票（无偏好贡献）：A11 boot 档过 select——
                // Unspecified 票的 min/max 仍是 A2 约束（约束≠偏好）。
                _ => (self.select(self.no_vote_hz, gmin, gmax), Src::Platform),
            }
        }

        /// A2 全局区间：`[max(票 min ∪ {平台底线}), min(票 max ∪ {面板 max})]`；
        /// 票域 0 = 不设界。返回 (gmin, gmax, 可解)。
        fn g_range(&self) -> (u16, u16, bool) {
            let panel_max = if self.model == super::RATE_MODEL_FREERANGE {
                softpanel::FREERANGE_MAX_HZ
            } else {
                panel_tier_max()
            };
            let mut gmin = PLATFORM_FLOOR_HZ;
            let mut gmax = panel_max;
            if let Some(b) = self.ballot {
                if b.min_hz != 0 {
                    gmin = gmin.max(b.min_hz);
                }
                if b.max_hz != 0 {
                    gmax = gmax.min(b.max_hz);
                }
            }
            (gmin, gmax, gmin <= gmax)
        }

        /// A4 选档（Tiered 查表 / FreeRange 连续钳制）。
        fn select(&self, pref: u16, gmin: u16, gmax: u16) -> u16 {
            if self.model == super::RATE_MODEL_FREERANGE {
                // 连续区间直取 + 越界最近侧钳制（粒度对齐归 softpanel）。
                return pref.clamp(
                    gmin.max(softpanel::FREERANGE_MIN_HZ),
                    gmax.min(softpanel::FREERANGE_MAX_HZ),
                );
            }
            // Tiered：候选 = 档位表内合法族 ∩ G（测试档仅 DET 测试模式）。
            let mut best: Option<u16> = None; // pref 命中或 ≥ pref 最小
            let mut top: Option<u16> = None; // 候选最高档
            for t in softpanel::TIERS.iter() {
                if !self.tier_admissible(t) {
                    continue;
                }
                if t.hz < gmin || t.hz > gmax {
                    continue;
                }
                top = Some(top.map_or(t.hz, |m: u16| m.max(t.hz)));
                if t.hz >= pref && best.map_or(true, |b: u16| t.hz < b) {
                    best = Some(t.hz);
                }
            }
            match best.or(top) {
                Some(hz) => hz,
                // 候选空（G 排空合法族）→ A2 安全档路径兜底（理论经 solvable
                // 预过滤后仍可达：G 全落在测试档带上且非 DET）。
                None => self.safe_hz(),
            }
        }

        fn tier_admissible(&self, t: &softpanel::TierDef) -> bool {
            match t.class {
                super::PANEL_CLASS_PRODUCT => true,
                super::PANEL_CLASS_TEST => self.det_test,
                _ => false, // LTPO 档 v1 不入候选（AOD 组合拳归刀7）
            }
        }

        fn safe_hz(&self) -> u16 {
            if self.model == super::RATE_MODEL_FREERANGE {
                return SAFE_HZ.clamp(
                    softpanel::FREERANGE_MIN_HZ,
                    softpanel::FREERANGE_MAX_HZ,
                );
            }
            SAFE_HZ
        }
    }

    /// Tiered 面板宣告上限（档位表最大 hz——含测试族；A2 的「面板 max_hz」）。
    fn panel_tier_max() -> u16 {
        let mut m = 0u16;
        for t in softpanel::TIERS.iter() {
            m = m.max(t.hz);
        }
        m
    }

    /// §6.2 法定表：preferred_hz 缺省（0）时按 Intent 映射。
    fn intent_default(intent: u8) -> u16 {
        match intent {
            I_LATENCY => panel_tier_max(),
            I_INTERACTIVE => 120,
            I_UTILITY => SAFE_HZ,
            // Maintenance / Background → 30（Background 另有停帧候选路 A7）。
            _ => PLATFORM_FLOOR_HZ,
        }
    }

    /// A5 DIM 降一档：偏好降到严格次低产品档（Tiered 阶梯 notion 对
    /// FreeRange 同样适用——「档」的共享语义）；已最低则不动。
    fn dim_down(pref: u16) -> u16 {
        let mut below = 0u16;
        for t in softpanel::TIERS.iter() {
            if t.class == super::PANEL_CLASS_PRODUCT && t.hz < pref && t.hz > below {
                below = t.hz;
            }
        }
        if below != 0 {
            below
        } else {
            pref
        }
    }
}

// ---------- wm 域（GUI-5：gui-wmd 窗口守护——权威窗口表 + 命中分发）----------
//
// 十组编解码对：GETINFO req/rep、CREATE req/ack、DESTROY req、SET req、
// TABLE_GET req、TABLE_WAIT req、快照应答（TABLE_GET/TABLE_WAIT 共用
// `encode_wm_snapshot_rep`/`parse_wm_snapshot_rep`）+ DESTROY/SET 的 1B OK
// 成功应答（复用 `encode_status_rep`/`parse_status_rep`）。ST_* 七码零新增
// （Q18）：id/parent 无效 → ST_NOENT、表满 → ST_FULL、layer/mask/flags/vis
// 野值 → ST_BAD（wire 层 None——值域执法在 parse/encode，引用存在性是
// 服务端策略面）；ST_BUSY 预留多客户端刀（v1 串行深 1 不可达）。

/// 编码 WM_GETINFO 请求（恰 4B `[op][r][r16]`，无参；`encode_vblank_wait_req`
/// 同款 assert 形）。
pub fn encode_wm_getinfo_req(out: &mut [u8]) -> usize {
    assert!(out.len() >= 4, "guiproto: wm getinfo req buf 不足");
    out[0] = OP_WM_GETINFO;
    out[1] = 0;
    out[2] = 0;
    out[3] = 0;
    4
}

/// 解析 WM_GETINFO 请求：恰 4B + op 位（保留域恒不校验——无参面同款）。
pub fn parse_wm_getinfo_req(buf: &[u8]) -> Option<()> {
    if buf.len() != 4 || buf[0] != OP_WM_GETINFO {
        return None;
    }
    Some(())
}

/// WM_GETINFO 应答（解析产物；12B 布局见 `encode_wm_getinfo_rep`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WmGetinfoRep {
    pub version_wm: u8,
    /// ≤ [`WM_WINDOWS_MAX`]（双侧执法——镜像 max_credits ≤ CREDITS_MAX）。
    pub windows_max: u8,
    /// 显示几何（wmd 启动期一次缓存；真值源 present GETINFO 逐调用中继
    /// 非自答——wmd 不持第二份 present 常量副本，Q15）。
    pub disp_w: u16,
    pub disp_h: u16,
}

/// 编码 WM_GETINFO 应答（恰 12B `[st=0][version_wm][windows_max][r]
/// [disp_w u16][disp_h u16][r u32]`；buf 不足 / windows_max 越帽 = 调用方
/// 错，assert——`encode_getinfo_rep` 先例）。
pub fn encode_wm_getinfo_rep(out: &mut [u8], rep: &WmGetinfoRep) -> usize {
    assert!(out.len() >= WM_GETINFO_REP_LEN, "guiproto: wm getinfo buf 不足");
    assert!(rep.windows_max as usize <= WM_WINDOWS_MAX, "guiproto: windows_max 越帽");
    out[0] = ST_OK;
    out[1] = rep.version_wm;
    out[2] = rep.windows_max;
    out[3] = 0;
    out[4..6].copy_from_slice(&rep.disp_w.to_le_bytes());
    out[6..8].copy_from_slice(&rep.disp_h.to_le_bytes());
    out[8..12].copy_from_slice(&0u32.to_le_bytes()); // r 恒 0
    WM_GETINFO_REP_LEN
}

/// 解析 WM_GETINFO 应答：恰 12B + st=ST_OK + windows_max ≤
/// [`WM_WINDOWS_MAX`]；保留位（off 3/8..12）恒不校验。
pub fn parse_wm_getinfo_rep(buf: &[u8]) -> Option<WmGetinfoRep> {
    if buf.len() != WM_GETINFO_REP_LEN || buf[0] != ST_OK {
        return None;
    }
    let windows_max = buf[2];
    if windows_max as usize > WM_WINDOWS_MAX {
        return None;
    }
    Some(WmGetinfoRep {
        version_wm: buf[1],
        windows_max,
        disp_w: le16(buf, 4)?,
        disp_h: le16(buf, 6)?,
    })
}

/// WM_CREATE 请求（解析产物）。x/y/w/h = **申请几何**（表项回显的是避让
/// 裁剪后的有效几何——申请值不回显，`WmEntry` doc 注对拍口径）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WmCreateReq {
    /// [`WM_LAYER_APP`]/[`WM_LAYER_SYSTEM`]（值域双侧执法）。
    pub layer: u8,
    /// [`WM_CREATE_F_AVOID_SYS`] 位域（未知位双侧拒）。
    pub flags: u8,
    /// 父窗 id（0 = 无父——QNX 缝安全域聚合，v1 字段缝先占）。
    pub parent: u16,
    /// 组 id（APP 层窗 v1 恒 0 合法，字段缝）；**SYSTEM 层窗在此携带系统窗角色**
    /// [`WM_SYS_ROLE_NONE`]（0）/ [`WM_SYS_ROLE_STATUS`]（1）/ [`WM_SYS_ROLE_NAV`]（2）/
    /// [`WM_SYS_ROLE_OVERLAY`]（3）——wmd 据此推导安全区（2026-12-03 起有意义，
    /// 老窗恒 0 = 无角色）。
    pub group: u8,
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

/// 编码 WM_CREATE 请求（恰 16B `[op][layer][flags][r][parent u16][group][r]
/// [x u16][y u16][w u16][h u16]`；layer/flags 野值 / out 不足 → None）。
pub fn encode_wm_create_req(out: &mut [u8], req: &WmCreateReq) -> Option<usize> {
    if !wm_layer_known(req.layer) || !wm_create_flags_known(req.flags) {
        return None;
    }
    let m = out.get_mut(..WM_CREATE_REQ_LEN)?;
    m[0] = OP_WM_CREATE;
    m[1] = req.layer;
    m[2] = req.flags;
    m[3] = 0;
    m[4..6].copy_from_slice(&req.parent.to_le_bytes());
    m[6] = req.group;
    m[7] = 0;
    m[8..10].copy_from_slice(&req.x.to_le_bytes());
    m[10..12].copy_from_slice(&req.y.to_le_bytes());
    m[12..14].copy_from_slice(&req.w.to_le_bytes());
    m[14..16].copy_from_slice(&req.h.to_le_bytes());
    Some(WM_CREATE_REQ_LEN)
}

/// 解析 WM_CREATE 请求：恰 16B + op + layer/flags 值域对称拒；保留位
/// （off 3/7）恒不校验。
pub fn parse_wm_create_req(buf: &[u8]) -> Option<WmCreateReq> {
    if buf.len() != WM_CREATE_REQ_LEN || buf[0] != OP_WM_CREATE {
        return None;
    }
    let layer = buf[1];
    let flags = buf[2];
    if !wm_layer_known(layer) || !wm_create_flags_known(flags) {
        return None;
    }
    Some(WmCreateReq {
        layer,
        flags,
        parent: le16(buf, 4)?,
        group: buf[6],
        x: le16(buf, 8)?,
        y: le16(buf, 10)?,
        w: le16(buf, 12)?,
        h: le16(buf, 14)?,
    })
}

/// 编码 WM_CREATE 应答（恰 8B `[st=0][r][r16][window_id u16][r16]`——
/// SUBMIT ack 同形 u16 缩宽；buf 不足 = 调用方错，assert）。
pub fn encode_wm_create_ack(out: &mut [u8], window_id: u16) -> usize {
    assert!(out.len() >= WM_CREATE_ACK_LEN, "guiproto: wm create ack buf 不足");
    out[0] = ST_OK;
    out[1] = 0;
    out[2] = 0;
    out[3] = 0;
    out[4..6].copy_from_slice(&window_id.to_le_bytes());
    out[6..8].copy_from_slice(&0u16.to_le_bytes());
    WM_CREATE_ACK_LEN
}

/// 解析 WM_CREATE 应答：恰 8B + st=ST_OK → window_id（id≠0 由 wmd 分配
/// 策略保证——gfxdemo 建窗断言面，wire 层不执法）。
pub fn parse_wm_create_ack(buf: &[u8]) -> Option<u16> {
    if buf.len() != WM_CREATE_ACK_LEN || buf[0] != ST_OK {
        return None;
    }
    le16(buf, 4)
}

/// 编码 WM_DESTROY 请求（恰 8B `[op][r][r16][window_id u16][r16]`；buf
/// 不足 = 调用方错，assert）。应答 1B OK——`encode_status_rep` 复用。
pub fn encode_wm_destroy_req(out: &mut [u8], window_id: u16) -> usize {
    assert!(out.len() >= WM_DESTROY_REQ_LEN, "guiproto: wm destroy buf 不足");
    out[0] = OP_WM_DESTROY;
    out[1] = 0;
    out[2] = 0;
    out[3] = 0;
    out[4..6].copy_from_slice(&window_id.to_le_bytes());
    out[6..8].copy_from_slice(&0u16.to_le_bytes());
    WM_DESTROY_REQ_LEN
}

/// 解析 WM_DESTROY 请求：恰 8B + op → window_id（存在性 = 服务端 ST_NOENT
/// 策略面，wire 不拦）。
pub fn parse_wm_destroy_req(buf: &[u8]) -> Option<u16> {
    if buf.len() != WM_DESTROY_REQ_LEN || buf[0] != OP_WM_DESTROY {
        return None;
    }
    le16(buf, 4)
}

/// WM_SET 请求（解析产物；20B 掩码式，Q17）。移动+缩放+可见+Z 同帧原子
/// 生效（表版本恰 +1，inputd 恰醒一次收一张快照）。masked-out 槽位值无
/// 语义仍编入（定长 +「编什么收什么」——禁实现侧偷偷清零，解析对称回显）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WmSetReq {
    /// [`WM_SET_F_GEOM`]/[`WM_SET_F_VIS`]/[`WM_SET_F_Z`] 位域（mask=0 /
    /// 未知位双侧拒）。
    pub mask: u8,
    pub window_id: u16,
    /// 几何槽（GEOM 位选中才生效——申请几何，有效几何推导在 wmd）。
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    /// 可见槽（[`WM_VIS_HIDE`]/[`WM_VIS_SHOW`]——值域无条件双侧执法，Q18；
    /// VIS 位选中才生效）。
    pub vis: u8,
    /// Z 槽（任意 u8——z 平铺客户端自选语义，Q5）。
    pub z: u8,
}

/// 编码 WM_SET 请求（恰 20B `[op][mask][r16][window_id u16][r16][x u16]
/// [y u16][w u16][h u16][vis][z][r16]`；mask=0/未知位、vis 野值 / out
/// 不足 → None）。
pub fn encode_wm_set_req(out: &mut [u8], req: &WmSetReq) -> Option<usize> {
    if !wm_set_mask_known(req.mask) || !wm_vis_known(req.vis) {
        return None;
    }
    let m = out.get_mut(..WM_SET_REQ_LEN)?;
    m[0] = OP_WM_SET;
    m[1] = req.mask;
    m[2] = 0;
    m[3] = 0;
    m[4..6].copy_from_slice(&req.window_id.to_le_bytes());
    m[6] = 0;
    m[7] = 0;
    m[8..10].copy_from_slice(&req.x.to_le_bytes());
    m[10..12].copy_from_slice(&req.y.to_le_bytes());
    m[12..14].copy_from_slice(&req.w.to_le_bytes());
    m[14..16].copy_from_slice(&req.h.to_le_bytes());
    m[16] = req.vis;
    m[17] = req.z;
    m[18] = 0;
    m[19] = 0;
    Some(WM_SET_REQ_LEN)
}

/// 解析 WM_SET 请求：恰 20B + op + mask/vis 值域对称拒；保留位（off
/// 2..4/6..8/18..20）恒不校验；masked-out 槽位照收不清零。
pub fn parse_wm_set_req(buf: &[u8]) -> Option<WmSetReq> {
    if buf.len() != WM_SET_REQ_LEN || buf[0] != OP_WM_SET {
        return None;
    }
    let mask = buf[1];
    let vis = buf[16];
    if !wm_set_mask_known(mask) || !wm_vis_known(vis) {
        return None;
    }
    Some(WmSetReq {
        mask,
        window_id: le16(buf, 4)?,
        x: le16(buf, 8)?,
        y: le16(buf, 10)?,
        w: le16(buf, 12)?,
        h: le16(buf, 14)?,
        vis,
        z: buf[17],
    })
}

/// 编码 WM_TABLE_GET 请求（恰 4B `[op][r][r16]`，无参非阻塞；buf 不足 =
/// 调用方错，assert）。
pub fn encode_wm_table_get_req(out: &mut [u8]) -> usize {
    assert!(out.len() >= 4, "guiproto: wm table get buf 不足");
    out[0] = OP_WM_TABLE_GET;
    out[1] = 0;
    out[2] = 0;
    out[3] = 0;
    4
}

/// 解析 WM_TABLE_GET 请求：恰 4B + op 位（保留域恒不校验）。
pub fn parse_wm_table_get_req(buf: &[u8]) -> Option<()> {
    if buf.len() != 4 || buf[0] != OP_WM_TABLE_GET {
        return None;
    }
    Some(())
}

/// 编码 WM_TABLE_WAIT 请求（恰 8B `[op][r][r16][last_seen u32]`——**库内
/// 首个带参阻塞请求**：wmd park 至表版本新于 last_seen 应答快照，表已新
/// 立即答（last_seen=0 = 冷启动恒立即答——version 恒 ≥1）；buf 不足 =
/// 调用方错，assert）。
pub fn encode_wm_table_wait_req(out: &mut [u8], last_seen: u32) -> usize {
    assert!(out.len() >= WM_TABLE_WAIT_REQ_LEN, "guiproto: wm table wait buf 不足");
    out[0] = OP_WM_TABLE_WAIT;
    out[1] = 0;
    out[2] = 0;
    out[3] = 0;
    out[4..8].copy_from_slice(&last_seen.to_le_bytes());
    WM_TABLE_WAIT_REQ_LEN
}

/// 解析 WM_TABLE_WAIT 请求：恰 8B + op → last_seen（任意 u32 合法——纪元
/// 回退角由消费侧超龄 WAIT(0) 重探测兜底，Q3）。
pub fn parse_wm_table_wait_req(buf: &[u8]) -> Option<u32> {
    if buf.len() != WM_TABLE_WAIT_REQ_LEN || buf[0] != OP_WM_TABLE_WAIT {
        return None;
    }
    le32(buf, 4)
}

/// 窗口表项（快照 16B 定宽，Q5）。x/y/w/h = **有效几何域**——避让裁剪后的
/// 实际可用矩形（wmd 不变量式重推导维护，任何 CREATE/DESTROY/SET 触发受
/// 影响表项重算）；申请几何不回显（v1 无系统层重叠时有效 == 申请，GUI-8
/// 加系统窗时客户端对拍断言须随改）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WmEntry {
    /// 窗口 id（wmd 分配；id≠0 由分配策略保证，wire 层任意 u16 合法帧）。
    pub id: u16,
    /// 父窗 id（0 = 无父）。
    pub parent: u16,
    /// 组 id（APP 层窗 v1 恒 0，字段缝）；SYSTEM 层窗 = 系统窗角色
    /// （[`WM_SYS_ROLE_*`]，见 [`wm_win_sys_role`]）。
    pub group: u8,
    /// 有效几何（半开矩形 `[x, x+w) × [y, y+h)`，整数物理像素）。
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    /// [`WM_LAYER_APP`]/[`WM_LAYER_SYSTEM`]（两层窗 v1 下即类型优先级一维
    /// 表，规划 :234 WMM 参照裁语；值域双侧执法）。
    pub layer: u8,
    /// 同层 Z 序（客户端自选平铺；服务端归一化 = VER_WM 升版面）。
    pub z: u8,
    /// [`WM_WIN_F_VISIBLE`]/[`WM_WIN_F_FOCUSED`] 等位域（未知位双侧拒；2026-12-03
    /// 起位 3..5 = 铺到边能力与系统栏墨色，位 6..7 仍未知）。
    pub flags: u8,
}

/// 窗口表快照（TABLE_GET/TABLE_WAIT 共用应答形；owned 定容数组 + count
/// ——模块头注惯例）。version u32 = `(epoch u8 << 24) | counter u24`，
/// counter ∈ 1..=0xFFFFFF 跳 0 ⇒ 服务端恒发 ≥1（WAIT(0) = 冷启动立即答）；
/// epoch 取 wmd 启动 CNTVCT 派生——无持久化下唯一跨启动区分源（「新于
/// last_seen」为大概率非必然，纪元回退由消费侧超龄 WAIT(0) 重探测兜底，
/// Q3；wire 层 version 任意 u32 合法不执法）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WmSnapshot {
    /// G5 刀 1：当前布局形态——快照头 `m[2]`（原零保留字节；`Fullscreen=0` 时逐字节零漂移）。
    pub layout: WmLayout,
    pub version: u32,
    /// 显示几何域（与 WM_GETINFO 缓存同源——inputd 命中坐标系对齐锚）。
    pub disp_w: u16,
    pub disp_h: u16,
    /// 窗口表（前 `count` 项有效，表序 = 平局裁决序）。
    pub entries: [WmEntry; WM_WINDOWS_MAX],
    /// 表项数（0 = 合法空表——窗口表空是真实初始态，区别于 INPUT_POLL
    /// count 0 拒（空批有 1B EAGAIN 替代形），Q15）。
    pub count: usize,
}

/// 编码窗口表快照应答（TABLE_GET/TABLE_WAIT 共用；12B 头 `[st=0][count u8]
/// [r16][version u32][disp_w u16][disp_h u16]` + count×16B 表项，总长 ≤
/// [`WM_REP_MAX`]；count 越帽 / 表项 layer·flags 野值 / out 不足 → None，
/// 不截断）。
pub fn encode_wm_snapshot_rep(out: &mut [u8], snap: &WmSnapshot) -> Option<usize> {
    if snap.count > WM_WINDOWS_MAX {
        return None;
    }
    for e in snap.entries.iter().take(snap.count) {
        if !wm_layer_known(e.layer) || !wm_win_flags_known(e.flags) {
            return None;
        }
    }
    let total = WM_SNAP_HEAD + snap.count * WM_ENTRY_LEN;
    let m = out.get_mut(..total)?;
    m[0] = ST_OK;
    m[1] = snap.count as u8;
    m[2] = snap.layout as u8;
    m[3] = 0;
    m[4..8].copy_from_slice(&snap.version.to_le_bytes());
    m[8..10].copy_from_slice(&snap.disp_w.to_le_bytes());
    m[10..12].copy_from_slice(&snap.disp_h.to_le_bytes());
    let mut off = WM_SNAP_HEAD;
    for e in snap.entries.iter().take(snap.count) {
        m[off..off + 2].copy_from_slice(&e.id.to_le_bytes());
        m[off + 2..off + 4].copy_from_slice(&e.parent.to_le_bytes());
        m[off + 4] = e.group;
        m[off + 5..off + 7].copy_from_slice(&e.x.to_le_bytes());
        m[off + 7..off + 9].copy_from_slice(&e.y.to_le_bytes());
        m[off + 9..off + 11].copy_from_slice(&e.w.to_le_bytes());
        m[off + 11..off + 13].copy_from_slice(&e.h.to_le_bytes());
        m[off + 13] = e.layer;
        m[off + 14] = e.z;
        m[off + 15] = e.flags;
        off += WM_ENTRY_LEN;
    }
    Some(total)
}

/// 解析窗口表快照应答——**三态分离**（`parse_input_events_rep` 同形）：
/// - `None`：畸形（截断/尾随/count 越帽/表项 layer·flags 野值/1B OK 形/
///   非 OK 携数据）；
/// - `Some(Err(st))`：合法 1B 错误应答（wmd 未上线/降级面 `[ST_EAGAIN]` 等）；
/// - `Some(Ok(snap))`：快照（count=0 = 合法空表）。
pub fn parse_wm_snapshot_rep(buf: &[u8]) -> Option<Result<WmSnapshot, u8>> {
    let st = *buf.first()?;
    if !st_known(st) {
        return None;
    }
    if buf.len() == 1 {
        if st == ST_OK {
            return None; // 1B OK 形非规范（成功必携 12B 头——空表也是头形）
        }
        return Some(Err(st));
    }
    if st != ST_OK {
        return None; // 烘焙线：非 OK 恒 1B 不携数据
    }
    if buf.len() < WM_SNAP_HEAD {
        return None; // 2..12B OK 形非法
    }
    let count = buf[1] as usize;
    if count > WM_WINDOWS_MAX {
        return None;
    }
    if buf.len() != WM_SNAP_HEAD + count * WM_ENTRY_LEN {
        return None; // 恰长（尾随/截断一并拒）
    }
    let mut entries = [WmEntry {
        id: 0,
        parent: 0,
        group: 0,
        x: 0,
        y: 0,
        w: 0,
        h: 0,
        layer: 0,
        z: 0,
        flags: 0,
    }; WM_WINDOWS_MAX];
    for i in 0..count {
        let off = WM_SNAP_HEAD + i * WM_ENTRY_LEN;
        let layer = buf[off + 13];
        let flags = buf[off + 15];
        if !wm_layer_known(layer) || !wm_win_flags_known(flags) {
            return None;
        }
        entries[i] = WmEntry {
            id: le16(buf, off)?,
            parent: le16(buf, off + 2)?,
            group: buf[off + 4],
            x: le16(buf, off + 5)?,
            y: le16(buf, off + 7)?,
            w: le16(buf, off + 9)?,
            h: le16(buf, off + 11)?,
            layer,
            z: buf[off + 14],
            flags,
        };
    }
    Some(Ok(WmSnapshot {
        // 未知 layout 值折到 Fullscreen（前向兼容——`wm_reserved_wild_forward_compat`：
        // 旧客户端读新 wmd 的快照，不认识的形态当全屏，不拒整张快照）。
        layout: wm_layout_from_u8(buf[2]).unwrap_or(WmLayout::Fullscreen),
        version: le32(buf, 4)?,
        disp_w: le16(buf, 8)?,
        disp_h: le16(buf, 10)?,
        entries,
        count,
    }))
}

/// 窗口命中测试（纯函数，**单源**——wmd 权威面与 inputd 快照面共用本实现，
/// 禁两处手写：算法挨着 `WmEntry` 数据类型随 wire 同刀演进，Q9 裁决）。
///
/// 选举序：仅 [`WM_WIN_F_VISIBLE`] 置位项参选 → layer 降序（系统层压应用
/// 层）→ z 降序（同层高位在上）→ 持焦者优先（与显示面叠序「聚焦者在上」
/// 对齐——GUI 根修第二轮）→ 点入有效矩形（半开 `[x, x+w) × [y, y+h)`
/// ——w=0/h=0 恒不中）；四者双平局取表序靠前。坐标 x/y 为 u32
/// （PointerEvent 口径），表项几何 u16 提升比较（u16+u16 ⊂ u32 无溢出）。
pub fn wm_hit_test(entries: &[WmEntry], x: u32, y: u32) -> Option<u16> {
    let mut best: Option<&WmEntry> = None;
    for e in entries {
        if e.flags & WM_WIN_F_VISIBLE == 0 {
            continue; // 隐藏窗不参选（让击穿由「不参选」自然发生）
        }
        let hit = x >= e.x as u32
            && x < e.x as u32 + e.w as u32
            && y >= e.y as u32
            && y < e.y as u32 + e.h as u32;
        if !hit {
            continue;
        }
        best = match best {
            // 严格大于：平局保表序靠前（先见者胜）。
            Some(b) if e.layer > b.layer || (e.layer == b.layer && e.z > b.z) => Some(e),
            // layer 与 z 双平局：持焦者在上（同层同 z 的两枚窗叠放时点击归聚焦
            // 的那枚——显示面叠序同律）。
            Some(b)
                if e.layer == b.layer
                    && e.z == b.z
                    && e.flags & WM_WIN_F_FOCUSED != 0
                    && b.flags & WM_WIN_F_FOCUSED == 0 =>
            {
                Some(e)
            }
            Some(b) => Some(b),
            None => Some(e),
        };
    }
    best.map(|e| e.id)
}

/// 前台真值（GUI 根修契约 C3 单源——wmd 表、svcmgr、输入服务、启动器一律
/// 以 wmd 窗表为唯一权威）：**表里有可见的非桌面 APP 层窗 = 有应用在前台**。
/// 本函数是快照持有方（启动器、guifbd、inputd）从 TABLE_GET 快照推答案的
/// 表外形；wmd 表内以 `is_app_win`、svcmgr 经会话面（`OP_WM_SESSION` 的
/// n_vis——svcmgr 不拉快照）各是同一定义的表内形。参选位 = [`WM_LAYER_APP`]
/// ∧ [`WM_WIN_F_VISIBLE`] ∧ 不带 [`WM_WIN_F_DESKTOP`] ∧ **有效几何非空**
/// （`w > 0 ∧ h > 0`——GUI 根修第二轮后半 SV-7：与显示服务 `fg_app_count`
/// 同口径；有效几何是 wmd 按 AVOID_SYS 避让系统层窗之后的回显面，被系统
/// 窗全覆盖的应用窗 w/h 为 0、屏上没有它一个像素，不算在前台——两边口径
/// 不一致时启动器按「有应用在前台」不进前台态、显示服务却按前台为假放行
/// 启动器整帧，真值分裂）；wm_srv 直达的 APP 层窗（boot 自验件形——也
/// 算：它不挂会话、快照分不出，且只在启动器起来之前的那一小段存在，那时
/// 没有消费方）。选举序 = 持焦者优先、否则表序首枚。返回前台应用窗 id；
/// `None` = 没有应用在前台（桌面态——空表、只有桌面壳窗、应用窗全被收起
/// 或全无面积）。
pub fn wm_foreground_app(entries: &[WmEntry]) -> Option<u16> {
    let is_app = |e: &WmEntry| {
        e.layer == WM_LAYER_APP
            && e.flags & WM_WIN_F_VISIBLE != 0
            && e.flags & WM_WIN_F_DESKTOP == 0
            && e.w > 0
            && e.h > 0
    };
    entries
        .iter()
        .find(|e| is_app(e) && e.flags & WM_WIN_F_FOCUSED != 0)
        .or_else(|| entries.iter().find(|e| is_app(e)))
        .map(|e| e.id)
}

// ---------- 波2 输入焦点协议编解码（add-only——见 OP_WM_FOCUS 块注） ----------

/// WM_FOCUS 请求帧长（`[op][win u16][r16]`）。
pub const WM_FOCUS_REQ_LEN: usize = 8;
/// WM_FOCUS 请求帧帽（= 请求帧长——帽一致性族同形）。
pub const WM_FOCUS_REQ_MAX: usize = WM_FOCUS_REQ_LEN;
/// WM_BACK 请求帧长（`[op][r24]`）。
pub const WM_BACK_REQ_LEN: usize = 8;
/// WM_BACK 请求帧帽。
pub const WM_BACK_REQ_MAX: usize = WM_BACK_REQ_LEN;
/// INPUT_INJECT 帧长基（`[op][dev_kind]` + 载荷 ≤ 24 字节 + 尾 r16）。
pub const INPUT_INJECT_REQ_MAX: usize = 28;

/// 编码 WM_FOCUS 请求：`win` = 目标窗 id（0 = 让出焦点——本窗失焦不动
/// 他窗）。buf 不足 = 调用方错 assert（域内既有编码器同律）。
pub fn encode_wm_focus_req(out: &mut [u8], win: u16) -> usize {
    assert!(out.len() >= WM_FOCUS_REQ_LEN, "guiproto: wm focus buf 不足");
    out[0] = OP_WM_FOCUS;
    out[1..3].copy_from_slice(&win.to_le_bytes());
    out[3] = 0;
    out[4..8].copy_from_slice(&[0; 4]);
    WM_FOCUS_REQ_LEN
}

/// 解析 WM_FOCUS 请求：恰 8B + op → win（任意 u16 合法）。
pub fn parse_wm_focus_req(buf: &[u8]) -> Option<u16> {
    if buf.len() != WM_FOCUS_REQ_LEN || buf[0] != OP_WM_FOCUS {
        return None;
    }
    Some(u16::from_le_bytes([buf[1], buf[2]]))
}

/// 编码 WM_BACK 请求（无参——导航键触发，wmd 查表路由到焦点窗）。
pub fn encode_wm_back_req(out: &mut [u8]) -> usize {
    assert!(out.len() >= WM_BACK_REQ_LEN, "guiproto: wm back buf 不足");
    out[0] = OP_WM_BACK;
    out[1..8].fill(0);
    WM_BACK_REQ_LEN
}

/// 解析 WM_BACK 请求：恰 8B + op → true。
pub fn parse_wm_back_req(buf: &[u8]) -> Option<()> {
    if buf.len() != WM_BACK_REQ_LEN || buf[0] != OP_WM_BACK {
        return None;
    }
    Some(())
}

// ---------- 波3 wm 事件通道编解码（add-only——见 OP_WM_SUBSCRIBE 块注） ----------

/// WM_SUBSCRIBE 请求帧长（`[op][r][r16]`——TABLE_GET 同形）。
pub const WM_SUBSCRIBE_REQ_LEN: usize = 4;
/// WM_EVT_BACK 帧长（`[kind][wid u16][r]`）。
pub const WM_EVT_BACK_LEN: usize = 4;
/// WM_EVT_TABLE 帧长（`[kind][version u32]`）。
pub const WM_EVT_TABLE_LEN: usize = 5;
/// WM_EVT_BACK_ACK 帧长（`[kind]`——1B 回程帧）。
pub const WM_BACK_ACK_LEN: usize = 1;
/// [`WM_EVT_BACK_HANDLED`] 帧长（1B 无域）。
pub const WM_BACK_HANDLED_LEN: usize = 1;

/// 编码 WM_SUBSCRIBE 请求（无域）。buf 不足 = 调用方错 assert。
pub fn encode_wm_subscribe_req(out: &mut [u8]) -> usize {
    assert!(out.len() >= WM_SUBSCRIBE_REQ_LEN, "guiproto: wm subscribe buf 不足");
    out[0] = OP_WM_SUBSCRIBE;
    out[1] = 0;
    out[2] = 0;
    out[3] = 0;
    WM_SUBSCRIBE_REQ_LEN
}

/// 解析 WM_SUBSCRIBE 请求：恰 4B + op（保留位解析侧恒不校验——前向兼容
/// 锚同 GETINFO/TABLE_GET 族）。
pub fn parse_wm_subscribe_req(buf: &[u8]) -> Option<()> {
    if buf.len() != WM_SUBSCRIBE_REQ_LEN || buf[0] != OP_WM_SUBSCRIBE {
        return None;
    }
    Some(())
}

/// 编码 WM_EVT_BACK 事件帧：`wid` = 返回键路由目标窗。尾 r 解析侧恒不
/// 校验（前向兼容锚）。
pub fn encode_wm_evt_back(out: &mut [u8], wid: u16) -> usize {
    assert!(out.len() >= WM_EVT_BACK_LEN, "guiproto: wm evt back buf 不足");
    out[0] = WM_EVT_BACK;
    out[1..3].copy_from_slice(&wid.to_le_bytes());
    out[3] = 0;
    WM_EVT_BACK_LEN
}

/// 解析 WM_EVT_BACK 事件帧：恰 4B + kind → wid（任意 u16——存在性归
/// wmd 策略面）。
pub fn parse_wm_evt_back(buf: &[u8]) -> Option<u16> {
    if buf.len() != WM_EVT_BACK_LEN || buf[0] != WM_EVT_BACK {
        return None;
    }
    Some(u16::from_le_bytes([buf[1], buf[2]]))
}

/// 编码 WM_EVT_TABLE 事件帧：`version` = 表版本（u32 任意值——「恒 ≥1」
/// 是服务端不变量非 wire 执法，Q3 同款）。
pub fn encode_wm_evt_table(out: &mut [u8], version: u32) -> usize {
    assert!(out.len() >= WM_EVT_TABLE_LEN, "guiproto: wm evt table buf 不足");
    out[0] = WM_EVT_TABLE;
    out[1..5].copy_from_slice(&version.to_le_bytes());
    WM_EVT_TABLE_LEN
}

/// 解析 WM_EVT_TABLE 事件帧：恰 5B + kind → version。
pub fn parse_wm_evt_table(buf: &[u8]) -> Option<u32> {
    if buf.len() != WM_EVT_TABLE_LEN || buf[0] != WM_EVT_TABLE {
        return None;
    }
    Some(u32::from_le_bytes([buf[1], buf[2], buf[3], buf[4]]))
}

/// 编码 WM_EVT_BACK_ACK 回程帧（1B 无域）。
pub fn encode_wm_back_ack(out: &mut [u8]) -> usize {
    assert!(out.len() >= WM_BACK_ACK_LEN, "guiproto: wm back ack buf 不足");
    out[0] = WM_EVT_BACK_ACK;
    WM_BACK_ACK_LEN
}

/// 解析 WM_EVT_BACK_ACK 回程帧：恰 1B + kind。
pub fn parse_wm_back_ack(buf: &[u8]) -> Option<()> {
    if buf.len() != WM_BACK_ACK_LEN || buf[0] != WM_EVT_BACK_ACK {
        return None;
    }
    Some(())
}

/// 编码 WM_EVT_BACK_HANDLED 回程帧（1B 无域）：应用在应用内消费了这一次返回键。
pub fn encode_wm_back_handled(out: &mut [u8]) -> usize {
    assert!(out.len() >= WM_BACK_HANDLED_LEN, "guiproto: wm back handled buf 不足");
    out[0] = WM_EVT_BACK_HANDLED;
    WM_BACK_HANDLED_LEN
}

/// 解析 WM_EVT_BACK_HANDLED 回程帧：恰 1B + kind。
pub fn parse_wm_back_handled(buf: &[u8]) -> Option<()> {
    if buf.len() != WM_BACK_HANDLED_LEN || buf[0] != WM_EVT_BACK_HANDLED {
        return None;
    }
    Some(())
}

/// 事件通道帧统一判别（消费侧单入口——属主端收 BACK/TABLE、wmd 端收
/// BACK_ACK、BACK_HANDLED 共用；错帧型 None 交调用方策略）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WmEvt {
    Back(u16), Table(u32), BackAck, BackHandled, Vis(u16, u8), ScrollTop(u16), Style(WmStyle),
    Configure(WmConfigureMetrics), DisplayMetrics(WmDisplayMetrics),
}

/// 解析事件通道帧 → [`WmEvt`]（帧型互斥判别面——各单帧解析器的收口）。
pub fn parse_wm_evt(buf: &[u8]) -> Option<WmEvt> {
    match buf.first() {
        Some(&WM_EVT_BACK) => parse_wm_evt_back(buf).map(WmEvt::Back),
        Some(&WM_EVT_TABLE) => parse_wm_evt_table(buf).map(WmEvt::Table),
        Some(&WM_EVT_BACK_ACK) => parse_wm_back_ack(buf).map(|_| WmEvt::BackAck),
        Some(&WM_EVT_VIS) => parse_wm_evt_vis(buf).map(|(w, v)| WmEvt::Vis(w, v)),
        Some(&WM_EVT_SCROLL_TOP) => parse_wm_evt_scroll_top(buf).map(WmEvt::ScrollTop),
        Some(&WM_EVT_STYLE) => parse_wm_evt_style(buf).map(WmEvt::Style),
        Some(&WM_EVT_CONFIGURE) => parse_wm_evt_configure(buf).map(WmEvt::Configure),
        Some(&WM_EVT_DISPLAY_METRICS) => parse_wm_evt_display_metrics(buf).map(WmEvt::DisplayMetrics),
        Some(&WM_EVT_BACK_HANDLED) => parse_wm_back_handled(buf).map(|_| WmEvt::BackHandled),
        _ => None,
    }
}

/// WM_EVT_SCROLL_TOP 帧长（`[kind][wid u16 LE][r]`）。
pub const WM_EVT_SCROLL_TOP_LEN: usize = 4;

/// 编码 WM_EVT_SCROLL_TOP（恰 4B）。buf 不足 = 调用方错，assert。
pub fn encode_wm_evt_scroll_top(out: &mut [u8], wid: u16) -> usize {
    assert!(out.len() >= WM_EVT_SCROLL_TOP_LEN, "guiproto: wm evt scroll_top buf short");
    out[0] = WM_EVT_SCROLL_TOP;
    out[1..3].copy_from_slice(&wid.to_le_bytes());
    out[3] = 0;
    WM_EVT_SCROLL_TOP_LEN
}

/// 解析 WM_EVT_SCROLL_TOP：恰 4B + kind → wid（保留位不校验）。
pub fn parse_wm_evt_scroll_top(buf: &[u8]) -> Option<u16> {
    if buf.len() != WM_EVT_SCROLL_TOP_LEN || buf[0] != WM_EVT_SCROLL_TOP {
        return None;
    }
    le16(buf, 1)
}

// ---------- 界面样式契约（2026-12-04 显示适配与设计令牌底座第 4 步——add-only） ----------

/// 界面样式（[`OP_WM_STYLE`] 的载荷、[`WM_EVT_STYLE`] 的帧体）：主题档、显示密度（已含用户的显示
/// 比例）、全局字号比例与主题圆角系数。wmd 持有唯一一份，启动器、显示服务与应用都从它取。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WmStyle {
    /// 暗色主题。
    pub dark: bool,
    /// 显示密度的分子与分母（每 vp 的像素数；都不为 0）。
    pub density_num: u16,
    pub density_den: u16,
    /// 全局字号比例（千分比，[`WM_STYLE_FONT_PERMILLE_MIN`]..=[`WM_STYLE_FONT_PERMILLE_MAX`]）。
    pub font_permille: u16,
    /// 全局圆角系数（千分比，0..=[`WM_STYLE_RADIUS_PERMILLE_MAX`]）。
    pub radius_permille: u16,
}

impl WmStyle {
    /// 给定显示密度下的缺省样式：亮色、两个比例都是 1000。
    pub const fn at_density(density: Density) -> WmStyle {
        WmStyle {
            dark: false,
            density_num: density.num,
            density_den: density.den,
            font_permille: 1000,
            radius_permille: 1000,
        }
    }

    /// 取值合法：密度的分子分母都不为 0、两个比例在范围内。
    pub const fn valid(&self) -> bool {
        self.density_num != 0
            && self.density_den != 0
            && self.font_permille >= WM_STYLE_FONT_PERMILLE_MIN
            && self.font_permille <= WM_STYLE_FONT_PERMILLE_MAX
            && self.radius_permille <= WM_STYLE_RADIUS_PERMILLE_MAX
    }

    /// 显示密度（恒约分）。
    pub const fn density(&self) -> Density {
        Density::new(self.density_num, self.density_den)
    }
}

/// 编码样式体（恰 [`WM_STYLE_BODY_LEN`]；取值不合法或 out 不足 → None）。
pub fn encode_wm_style_body(out: &mut [u8], style: &WmStyle) -> Option<usize> {
    if !style.valid() {
        return None;
    }
    let m = out.get_mut(..WM_STYLE_BODY_LEN)?;
    m[0] = if style.dark { WM_STYLE_F_DARK } else { 0 };
    m[1..3].copy_from_slice(&style.density_num.to_le_bytes());
    m[3..5].copy_from_slice(&style.density_den.to_le_bytes());
    m[5..7].copy_from_slice(&style.font_permille.to_le_bytes());
    m[7..9].copy_from_slice(&style.radius_permille.to_le_bytes());
    Some(WM_STYLE_BODY_LEN)
}

/// 解析样式体（恰 [`WM_STYLE_BODY_LEN`]；旗标未知位、密度为 0、比例越界 → None）。
pub fn parse_wm_style_body(buf: &[u8]) -> Option<WmStyle> {
    if buf.len() != WM_STYLE_BODY_LEN || buf[0] & !WM_STYLE_F_DARK != 0 {
        return None;
    }
    let style = WmStyle {
        dark: buf[0] & WM_STYLE_F_DARK != 0,
        density_num: le16(buf, 1)?,
        density_den: le16(buf, 3)?,
        font_permille: le16(buf, 5)?,
        radius_permille: le16(buf, 7)?,
    };
    style.valid().then_some(style)
}

/// 编码 [`OP_WM_STYLE`] 请求：`set` 为 `None` 是查询（恰 4B `[op][GET][r16]`），`Some` 是设置
/// （恰 [`WM_STYLE_SET_REQ_LEN`] `[op][SET][r16][样式体]`）；样式不合法或 buf 不足 → None。
pub fn encode_wm_style_req(out: &mut [u8], set: Option<&WmStyle>) -> Option<usize> {
    match set {
        None => {
            let m = out.get_mut(..4)?;
            m.fill(0);
            m[0] = OP_WM_STYLE;
            m[1] = WM_STYLE_GET;
            Some(4)
        }
        Some(style) => {
            let m = out.get_mut(..WM_STYLE_SET_REQ_LEN)?;
            m.fill(0);
            m[0] = OP_WM_STYLE;
            m[1] = WM_STYLE_SET;
            encode_wm_style_body(&mut m[4..], style)?;
            Some(WM_STYLE_SET_REQ_LEN)
        }
    }
}

/// 解析 [`OP_WM_STYLE`] 请求：`None` = 畸形（op、动作字节、长度不对或样式不合法）；
/// `Some(None)` = 查询；`Some(Some(style))` = 设置。
pub fn parse_wm_style_req(buf: &[u8]) -> Option<Option<WmStyle>> {
    if buf.first() != Some(&OP_WM_STYLE) {
        return None;
    }
    match *buf.get(1)? {
        WM_STYLE_GET if buf.len() == 4 => Some(None),
        WM_STYLE_SET if buf.len() == WM_STYLE_SET_REQ_LEN => parse_wm_style_body(&buf[4..]).map(Some),
        _ => None,
    }
}

/// G5 刀 1：布局查询/设置请求编码。`set == None` = GET（4B）；`Some(l)` = SET（8B）。
/// OP_WM_HINGE 请求体：`[x u16][y u16][w u16][angle_deg u16]`（LE）。
pub fn encode_wm_hinge_req(out: &mut [u8], h: &Hinge) -> Option<usize> {
    let m = out.get_mut(..9)?;
    m[0] = OP_WM_HINGE;
    m[1..3].copy_from_slice(&h.x.to_le_bytes());
    m[3..5].copy_from_slice(&h.y.to_le_bytes());
    m[5..7].copy_from_slice(&h.w.to_le_bytes());
    m[7..9].copy_from_slice(&h.angle_deg.to_le_bytes());
    Some(9)
}

/// OP_WM_HINGE 请求体解析：恰 8B；`h` 置 0（线上不带）。
pub fn parse_wm_hinge_req(buf: &[u8]) -> Option<Hinge> {
    if buf.first() != Some(&OP_WM_HINGE) || buf.len() != 9 {
        return None;
    }
    Some(Hinge { x: le16(buf, 1)?, y: le16(buf, 3)?, w: le16(buf, 5)?, h: 0, angle_deg: le16(buf, 7)? })
}

pub fn encode_wm_layout_req(out: &mut [u8], set: Option<WmLayout>) -> Option<usize> {
    match set {
        None => {
            let m = out.get_mut(..4)?;
            m.fill(0);
            m[0] = OP_WM_LAYOUT;
            m[1] = WM_LAYOUT_GET;
            Some(4)
        }
        Some(l) => {
            let m = out.get_mut(..WM_LAYOUT_SET_REQ_LEN)?;
            m.fill(0);
            m[0] = OP_WM_LAYOUT;
            m[1] = WM_LAYOUT_SET;
            m[4] = l as u8;
            Some(WM_LAYOUT_SET_REQ_LEN)
        }
    }
}

/// 解析布局请求：`Some(None)` = GET；`Some(Some(l))` = SET；`None` = 畸形。
pub fn parse_wm_layout_req(buf: &[u8]) -> Option<Option<WmLayout>> {
    if buf.first() != Some(&OP_WM_LAYOUT) {
        return None;
    }
    match *buf.get(1)? {
        WM_LAYOUT_GET if buf.len() == 4 => Some(None),
        WM_LAYOUT_SET if buf.len() == WM_LAYOUT_SET_REQ_LEN => {
            Some(Some(wm_layout_from_u8(*buf.get(4)?)?))
        }
        _ => None,
    }
}

/// G5 刀 2b：拖拽落点 → 建议布局（手势的决策核——不含手势识别本身）。
///
/// 规则（照 iPad/Android 分屏拖拽）：落点在屏**边缘带**（`EDGE_FRAC` = 屏宽/高的 1/8）内——
/// 左/右带 → `SplitV`（左右分），上/下带 → `SplitH`（上下分）；带外（屏中央）→ `Fullscreen`
/// （取消分屏）。`to == None`（拖拽未开始/已取消）→ `None`（不建议）。
///
/// `from == None` = 不知起点（如从多任务卡片直接拖出）——只看落点。`from` 有值时**起点在
/// 带内不算**（从边缘开始拖是要滑出手势，不是要分屏）——起点所在带从建议里排除。
///
/// 不依赖窗口可拖（刀 3）——Launcher/壳可用任何拖拽（多任务卡片、Dock 图标）问它。
pub const SPLIT_EDGE_FRAC_NUM: u32 = 1;
pub const SPLIT_EDGE_FRAC_DEN: u32 = 8;

pub fn split_edge_hint(
    from: Option<(i32, i32)>,
    to: Option<(i32, i32)>,
    disp: (u32, u32),
) -> Option<WmLayout> {
    let (tx, ty) = to?;
    let (dw, dh) = (disp.0.max(1) as i32, disp.1.max(1) as i32);
    if tx < 0 || ty < 0 || tx >= dw || ty >= dh {
        return Some(WmLayout::Fullscreen); // 拖出屏 = 取消
    }
    let band_w = dw / SPLIT_EDGE_FRAC_DEN as i32;
    let band_h = dh / SPLIT_EDGE_FRAC_DEN as i32;
    let in_left = tx < band_w;
    let in_right = tx >= dw - band_w;
    let in_top = ty < band_h;
    let in_bottom = ty >= dh - band_h;
    // 四角：水平带优先（左右分比上下分更常见——横屏/平板）。无带命中 = 中央 = Fullscreen。
    let (mut want_v, mut want_h) = (in_left || in_right, in_top || in_bottom);
    if let Some((fx, fy)) = from {
        // 起点所在带排除——起点也在带内时该方向的建议作废
        let f_left = fx < band_w;
        let f_right = fx >= dw - band_w;
        let f_top = fy < band_h;
        let f_bottom = fy >= dh - band_h;
        if f_left || f_right {
            want_v = false;
        }
        if f_top || f_bottom {
            want_h = false;
        }
    }
    Some(match (want_v, want_h) {
        (true, _) => WmLayout::SplitV,
        (false, true) => WmLayout::SplitH,
        (false, false) => WmLayout::Fullscreen,
    })
}

/// 布局查询应答：`[st=0][layout u8][r][r]`。
pub fn encode_wm_layout_rep(out: &mut [u8], layout: WmLayout) -> Option<usize> {
    let m = out.get_mut(..WM_LAYOUT_REP_LEN)?;
    m.fill(0);
    m[0] = ST_OK;
    m[1] = layout as u8;
    Some(WM_LAYOUT_REP_LEN)
}

pub fn parse_wm_layout_rep(buf: &[u8]) -> Option<Result<WmLayout, u8>> {
    let st = *buf.first()?;
    if !st_known(st) {
        return None;
    }
    if st != ST_OK {
        return if buf.len() == 1 { Some(Err(st)) } else { None };
    }
    if buf.len() != WM_LAYOUT_REP_LEN || buf[2] != 0 || buf[3] != 0 {
        return None;
    }
    Some(Ok(wm_layout_from_u8(buf[1])?))
}

/// 编码 [`OP_WM_STYLE`] 查询成功应答（恰 [`WM_STYLE_REP_LEN`] `[st=0][样式体]`；样式不合法 → None）。
pub fn encode_wm_style_rep(out: &mut [u8], style: &WmStyle) -> Option<usize> {
    let m = out.get_mut(..WM_STYLE_REP_LEN)?;
    m[0] = ST_OK;
    encode_wm_style_body(&mut m[1..], style)?;
    Some(WM_STYLE_REP_LEN)
}

/// 解析 [`OP_WM_STYLE`] 应答——三态分离：`None` = 畸形（短成功形、样式不合法、状态码野值）；
/// `Some(Err(st))` = 1B 错误应答；`Some(Ok(style))` = 成功。
pub fn parse_wm_style_rep(buf: &[u8]) -> Option<Result<WmStyle, u8>> {
    let st = *buf.first()?;
    if !st_known(st) {
        return None;
    }
    if st != ST_OK {
        return if buf.len() == 1 { Some(Err(st)) } else { None };
    }
    if buf.len() != WM_STYLE_REP_LEN {
        return None;
    }
    parse_wm_style_body(&buf[1..]).map(Ok)
}

/// 编码 [`WM_EVT_STYLE`]（恰 [`WM_EVT_STYLE_LEN`]；样式不合法 → None；buf 不足 = 调用方错，assert）。
pub fn encode_wm_evt_style(out: &mut [u8], style: &WmStyle) -> Option<usize> {
    assert!(out.len() >= WM_EVT_STYLE_LEN, "guiproto: wm evt style buf short");
    out[0] = WM_EVT_STYLE;
    encode_wm_style_body(&mut out[1..WM_EVT_STYLE_LEN], style)?;
    Some(WM_EVT_STYLE_LEN)
}

/// 解析 [`WM_EVT_STYLE`]（恰 [`WM_EVT_STYLE_LEN`]）。
pub fn parse_wm_evt_style(buf: &[u8]) -> Option<WmStyle> {
    if buf.len() != WM_EVT_STYLE_LEN || buf[0] != WM_EVT_STYLE {
        return None;
    }
    parse_wm_style_body(&buf[1..])
}

/// WM_EVT_VIS 帧长（`[kind][wid u16 LE][vis u8]`）。
pub const WM_EVT_VIS_LEN: usize = 4;

/// 编码 WM_EVT_VIS（恰 4B；`vis` 原样编入——值域由发送侧保证为
/// [`WM_VIS_HIDE`]/[`WM_VIS_SHOW`]）。buf 不足 = 调用方错，assert。
pub fn encode_wm_evt_vis(out: &mut [u8], wid: u16, vis: u8) -> usize {
    assert!(out.len() >= WM_EVT_VIS_LEN, "guiproto: wm evt vis buf 不足");
    out[0] = WM_EVT_VIS;
    out[1..3].copy_from_slice(&wid.to_le_bytes());
    out[3] = vis;
    WM_EVT_VIS_LEN
}

/// 解析 WM_EVT_VIS：恰 4B + op + vis 值域 → `(wid, vis)`。
pub fn parse_wm_evt_vis(buf: &[u8]) -> Option<(u16, u8)> {
    if buf.len() != WM_EVT_VIS_LEN || buf[0] != WM_EVT_VIS || !wm_vis_known(buf[3]) {
        return None;
    }
    Some((le16(buf, 1)?, buf[3]))
}

// ---------- per-app wm 通道编解码（K1——add-only，见 OP_WM_ATTACH 块注） ----------

/// WM_ATTACH 请求帧长（恰 `[op]` 1B——随行恰 1 handle 的执法在 wmd
/// on_wm 分发层，不在本 codec）。
pub const WM_ATTACH_REQ_LEN: usize = 1;
/// WM_DETACH 请求帧长（`[op][srv_handle u32 LE]`）。
pub const WM_DETACH_REQ_LEN: usize = 5;

/// 编码 WM_ATTACH 请求（无域）。buf 不足 = 调用方错 assert。
pub fn encode_wm_attach_req(out: &mut [u8]) -> usize {
    assert!(out.len() >= WM_ATTACH_REQ_LEN, "guiproto: wm attach buf 不足");
    out[0] = OP_WM_ATTACH;
    WM_ATTACH_REQ_LEN
}

/// 解析 WM_ATTACH 请求：恰 1B + op（随行面归分发层执法）。
pub fn parse_wm_attach_req(buf: &[u8]) -> Option<()> {
    if buf.len() != WM_ATTACH_REQ_LEN || buf[0] != OP_WM_ATTACH {
        return None;
    }
    Some(())
}

/// 编码 WM_DETACH 请求：`srv_handle` = 寻址值（任意 u32——存在性归 wmd
/// 策略面）。
pub fn encode_wm_detach_req(out: &mut [u8], srv_handle: u32) -> usize {
    assert!(out.len() >= WM_DETACH_REQ_LEN, "guiproto: wm detach buf 不足");
    out[0] = OP_WM_DETACH;
    out[1..5].copy_from_slice(&srv_handle.to_le_bytes());
    WM_DETACH_REQ_LEN
}

/// 解析 WM_DETACH 请求：恰 5B + op → srv_handle。
pub fn parse_wm_detach_req(buf: &[u8]) -> Option<u32> {
    if buf.len() != WM_DETACH_REQ_LEN || buf[0] != OP_WM_DETACH {
        return None;
    }
    Some(u32::from_le_bytes([buf[1], buf[2], buf[3], buf[4]]))
}

// ---------- 带角色挂接 + 会话寻址（GUI 根修 svc 车道——add-only） ----------

/// WM_ATTACH_ROLE 请求帧长（恰 `[op][role u8]`——随行恰 1 handle 的执法在
/// wmd on_wm 分发层，同 0x69）。
pub const WM_ATTACH_ROLE_REQ_LEN: usize = 2;
/// WM_ATTACH_ROLE 应答帧长（`[st=0][session u16 LE][r]`——随行恰 1 handle）。
pub const WM_ATTACH_ROLE_REP_LEN: usize = 4;
/// OP_WM_SESSION 请求帧长（`[op][r][session u16 LE][act u8][r16]`）。
pub const WM_SESSION_REQ_LEN: usize = 8;
/// OP_WM_SESSION 应答帧长（`[st=0][n_wins u8][n_vis u8][r]`——非 OK 恒 1B）。
pub const WM_SESSION_REP_LEN: usize = 4;
/// OP_WM_SNAPSHOT 请求帧长（`[op][sid u16 LE][0]`）。
pub const WM_SNAP_REQ_LEN: usize = 4;
/// OP_WM_SNAPSHOT 应答帧长（`[st=0][wid][x][y][w][h][disp_w][disp_h][flags][0]`）。
pub const WM_SNAP_REP_LEN: usize = 18;
/// [`WmSnapRep`] 旗标：应答随行一枚可读帧缓冲 VMO 句柄。
pub const WM_SNAP_F_FRAME: u8 = 1 << 0;
/// [`WmSnapRep`] 旗标：该应用窗此刻可见。
pub const WM_SNAP_F_VISIBLE: u8 = 1 << 1;

/// 挂接角色值域：[`WM_ROLE_APP`]/[`WM_ROLE_SHELL`]。
const fn wm_role_known(r: u8) -> bool {
    r == WM_ROLE_APP || r == WM_ROLE_SHELL
}

/// 会话动作值域：[`WM_SESSION_QUERY`]/[`WM_SESSION_SHOW`]。
const fn wm_session_act_known(a: u8) -> bool {
    a == WM_SESSION_QUERY || a == WM_SESSION_SHOW
}

/// 编码 WM_ATTACH_ROLE 请求（恰 2B）；角色野值 / buf 不足 → None。
pub fn encode_wm_attach_role_req(out: &mut [u8], role: u8) -> Option<usize> {
    if !wm_role_known(role) {
        return None;
    }
    let m = out.get_mut(..WM_ATTACH_ROLE_REQ_LEN)?;
    m[0] = OP_WM_ATTACH_ROLE;
    m[1] = role;
    Some(WM_ATTACH_ROLE_REQ_LEN)
}

/// 解析 WM_ATTACH_ROLE 请求：恰 2B + op + 角色值域对称拒 → role。
pub fn parse_wm_attach_role_req(buf: &[u8]) -> Option<u8> {
    if buf.len() != WM_ATTACH_ROLE_REQ_LEN || buf[0] != OP_WM_ATTACH_ROLE || !wm_role_known(buf[1]) {
        return None;
    }
    Some(buf[1])
}

/// 编码 WM_ATTACH_ROLE 应答（恰 4B，成功形）；buf 不足 = 调用方错，assert。
pub fn encode_wm_attach_role_rep(out: &mut [u8], session: u16) -> usize {
    assert!(out.len() >= WM_ATTACH_ROLE_REP_LEN, "guiproto: wm attach role rep buf 不足");
    out[0] = ST_OK;
    out[1..3].copy_from_slice(&session.to_le_bytes());
    out[3] = 0;
    WM_ATTACH_ROLE_REP_LEN
}

/// 解析 WM_ATTACH_ROLE 应答——三态分离（`parse_wm_snapshot_rep` 同形）：
/// `None` = 畸形；`Some(Err(st))` = 1B 错误应答（ST_FULL 等）；`Some(Ok(session))`
/// = 成功（session ≠ 0 由 wmd 签发策略保证）。
pub fn parse_wm_attach_role_rep(buf: &[u8]) -> Option<Result<u16, u8>> {
    let st = *buf.first()?;
    if !st_known(st) {
        return None;
    }
    if st != ST_OK {
        return if buf.len() == 1 { Some(Err(st)) } else { None };
    }
    if buf.len() != WM_ATTACH_ROLE_REP_LEN {
        return None;
    }
    Some(Ok(le16(buf, 1)?))
}

/// 编码 OP_WM_SESSION 请求（恰 8B）；动作野值 / buf 不足 → None。`session`
/// 任意 u16 合法（0 恒不认识——wmd 签发跳 0）。
pub fn encode_wm_session_req(out: &mut [u8], session: u16, act: u8) -> Option<usize> {
    if !wm_session_act_known(act) {
        return None;
    }
    let m = out.get_mut(..WM_SESSION_REQ_LEN)?;
    m[0] = OP_WM_SESSION;
    m[1] = 0;
    m[2..4].copy_from_slice(&session.to_le_bytes());
    m[4] = act;
    m[5..8].fill(0);
    Some(WM_SESSION_REQ_LEN)
}

/// 解析 OP_WM_SESSION 请求：恰 8B + op + 动作值域对称拒 → `(session, act)`
/// （保留位 off 1 与 5..8 恒不校验——「编什么收什么」）。
pub fn parse_wm_session_req(buf: &[u8]) -> Option<(u16, u8)> {
    if buf.len() != WM_SESSION_REQ_LEN || buf[0] != OP_WM_SESSION || !wm_session_act_known(buf[4]) {
        return None;
    }
    Some((le16(buf, 2)?, buf[4]))
}

/// 编码 OP_WM_SESSION 成功应答（恰 4B）；buf 不足 = 调用方错，assert。
pub fn encode_wm_session_rep(out: &mut [u8], n_wins: u8, n_vis: u8) -> usize {
    assert!(out.len() >= WM_SESSION_REP_LEN, "guiproto: wm session rep buf 不足");
    out[0] = ST_OK;
    out[1] = n_wins;
    out[2] = n_vis;
    out[3] = 0;
    WM_SESSION_REP_LEN
}

/// 解析 OP_WM_SESSION 应答——三态分离：`None` = 畸形；`Some(Err(st))` = 1B
/// 错误应答（会话号不认识 = ST_NOENT）；`Some(Ok((n_wins, n_vis)))` = 成功。
pub fn parse_wm_session_rep(buf: &[u8]) -> Option<Result<(u8, u8), u8>> {
    let st = *buf.first()?;
    if !st_known(st) {
        return None;
    }
    if st != ST_OK {
        return if buf.len() == 1 { Some(Err(st)) } else { None };
    }
    if buf.len() != WM_SESSION_REP_LEN || buf[3] != 0 {
        return None;
    }
    Some(Ok((buf[1], buf[2])))
}

/// [`OP_WM_SNAPSHOT`] 应答载荷：该会话最上一枚应用窗的 id、有效矩形、显示尺寸与状态旗标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WmSnapRep {
    pub wid: u16,
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub disp_w: u16,
    pub disp_h: u16,
    pub has_frame: bool,
    pub visible: bool,
}

/// 编码 OP_WM_SNAPSHOT 请求（恰 4B）；sid=0 或 buf 不足返 None。
pub fn encode_wm_snap_req(out: &mut [u8], sid: u16) -> Option<usize> {
    if sid == 0 {
        return None;
    }
    let m = out.get_mut(..WM_SNAP_REQ_LEN)?;
    m[0] = OP_WM_SNAPSHOT;
    m[1..3].copy_from_slice(&sid.to_le_bytes());
    m[3] = 0;
    Some(WM_SNAP_REQ_LEN)
}

/// 解析 OP_WM_SNAPSHOT 请求：恰 4B、保留位为 0、sid != 0 → sid。
pub fn parse_wm_snap_req(buf: &[u8]) -> Option<u16> {
    if buf.len() != WM_SNAP_REQ_LEN || buf[0] != OP_WM_SNAPSHOT || buf[3] != 0 {
        return None;
    }
    let sid = u16::from_le_bytes([buf[1], buf[2]]);
    (sid != 0).then_some(sid)
}

/// 编码 OP_WM_SNAPSHOT 成功应答（恰 18B）。
pub fn encode_wm_snap_rep(out: &mut [u8], r: &WmSnapRep) -> usize {
    assert!(out.len() >= WM_SNAP_REP_LEN, "guiproto: wm snap rep buf too short");
    out[0] = ST_OK;
    out[1..3].copy_from_slice(&r.wid.to_le_bytes());
    out[3..5].copy_from_slice(&r.x.to_le_bytes());
    out[5..7].copy_from_slice(&r.y.to_le_bytes());
    out[7..9].copy_from_slice(&r.w.to_le_bytes());
    out[9..11].copy_from_slice(&r.h.to_le_bytes());
    out[11..13].copy_from_slice(&r.disp_w.to_le_bytes());
    out[13..15].copy_from_slice(&r.disp_h.to_le_bytes());
    let mut flags = 0u8;
    if r.has_frame {
        flags |= WM_SNAP_F_FRAME;
    }
    if r.visible {
        flags |= WM_SNAP_F_VISIBLE;
    }
    out[15] = flags;
    out[16] = 0;
    out[17] = 0;
    WM_SNAP_REP_LEN
}

/// 解析 OP_WM_SNAPSHOT 应答：1B 非 OK 状态 → `Some(Err(st))`；18B 成功 → `Some(Ok(WmSnapRep))`；
/// 畸形/保留位非零/未知旗标 → `None`。
pub fn parse_wm_snap_rep(buf: &[u8]) -> Option<Result<WmSnapRep, u8>> {
    let st = *buf.first()?;
    if st != ST_OK {
        return (buf.len() == 1).then_some(Err(st));
    }
    if buf.len() != WM_SNAP_REP_LEN || buf[16] != 0 || buf[17] != 0 {
        return None;
    }
    let flags = buf[15];
    if flags & !(WM_SNAP_F_FRAME | WM_SNAP_F_VISIBLE) != 0 {
        return None;
    }
    Some(Ok(WmSnapRep {
        wid: u16::from_le_bytes([buf[1], buf[2]]),
        x: u16::from_le_bytes([buf[3], buf[4]]),
        y: u16::from_le_bytes([buf[5], buf[6]]),
        w: u16::from_le_bytes([buf[7], buf[8]]),
        h: u16::from_le_bytes([buf[9], buf[10]]),
        disp_w: u16::from_le_bytes([buf[11], buf[12]]),
        disp_h: u16::from_le_bytes([buf[13], buf[14]]),
        has_frame: flags & WM_SNAP_F_FRAME != 0,
        visible: flags & WM_SNAP_F_VISIBLE != 0,
    }))
}

// ---------- 系统栏与安全区契约（2026-12-03——add-only，见 OP_WM_INSETS 块注） ----------

/// 动态安全区（像素；[`OP_WM_INSETS`] 应答的解析产物）。四边 = 被系统界面盖住、
/// 应用内容不该落进的量——由 wmd 按在场可见的 SYSTEM 窗实时推导（状态栏窗
/// 推 `status_top`、导航带窗推 `nav_bottom`；挖孔与输入法无生产者恒 0）。
/// `src` = 来源位域（[`INSETS_SRC_*`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WmInsets {
    pub status_top: u16,
    pub nav_bottom: u16,
    pub cutout_left: u16,
    pub cutout_right: u16,
    pub ime_bottom: u16,
    pub src: u8,
    pub hinge: Hinge,
}

/// 铰链带（G3 刀 1——折叠态中间不可用的那条带，屏坐标 px）。`h == 0` = 无铰链
/// （[`HINGE_NONE`]）。触摸落在带内不路由；布局把带当"中间 cutout"——两半各自是
/// 可用区。`angle_deg` 0 = 完全折叠、180 = 完全展开——刀 1 只透传，刀 2 由
/// `MotionSink` 按角度驱动布局。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hinge {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub angle_deg: u16,
}

pub const HINGE_NONE: Hinge = Hinge { x: 0, y: 0, w: 0, h: 0, angle_deg: 180 };

impl Hinge {
    /// WM 线上只有带宽，h=0 表示贯通全高；本地有厚度的带按长轴分区。
    pub const fn vertical_band(&self) -> bool {
        self.w != 0 && (self.h == 0 || self.h >= self.w)
    }
}

/// 折叠姿态（G3 刀 2 的布局侧半边）：由铰链角判定。无铰链 = Flat。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldPosture {
    /// 展平（≥ 170°）：单整屏，铰链带只是条缝——布局不分裂。
    Flat,
    /// 半开（15° < 角 < 170°，帐篷/书姿态）：两半各自可用，中间带不可用——布局按两半分裂。
    Half,
    /// 合上（≤ 15°）：内屏藏起——本屏不该出布局，应切到外屏规格；返回 None 让调用方换屏。
    Closed,
}

/// 阈值：≥ 165° 当展平、≤ 15° 当合上（关于 90° 对称——半开中点恰是半带；与 berry-ui 同一组数）。
pub const FOLD_FLAT_DEG: u16 = 165;
pub const FOLD_CLOSED_DEG: u16 = 15;

/// 角度约定换算（过渡用——berry-ui 已统一为同一口径后此函数只剩历史意义）：本面（`Hinge.angle_deg`）按 Linux input / Android 口径——**0 = 合上、180 = 展开**；
/// `berry-ui::display_area::FoldState` 目前是反的（0 = 全开、180 = 全合，阈值 30/150）。两边经此换算
/// （`180 − open_deg`）才能对上；带阈值也不对称（本面 170/15 对应 berry-ui 的 10/165），**带内也不等价**
/// ——集成前须统一约定（建议全栈改成 0 = 合上、180 = 展开，berry-ui 侧翻转 `FoldState` 映射）。
pub const fn fold_angle_from_open_deg(open_deg: u16) -> u16 {
    if open_deg >= 180 {
        0
    } else {
        180 - open_deg
    }
}

/// 铰链角 → 姿态。无铰链（w == 0 **且** h == 0）→ Flat——线上块只带 w、h 由消费者按屏算，
/// 竖带常常以 h == 0 出现，不能把它当"无铰链"。
pub const fn fold_posture(h: &Hinge) -> FoldPosture {
    if (h.w == 0 && h.h == 0) || h.angle_deg >= FOLD_FLAT_DEG {
        FoldPosture::Flat
    } else if h.angle_deg <= FOLD_CLOSED_DEG {
        FoldPosture::Closed
    } else {
        FoldPosture::Half
    }
}

/// 一个可用矩形（屏坐标 px）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pane {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

/// 半开姿态的两半：竖带 → 左右两半，横带 → 上下两半；带外夹取，空半（带贴边）返回 None。
/// Flat → None（整屏一块，不分裂）；Closed → None（内屏不出布局）；带越界 → None。
pub fn half_panes(screen_w: u16, screen_h: u16, h: &Hinge) -> Option<(Option<Pane>, Option<Pane>)> {
    if fold_posture(h) != FoldPosture::Half || h.x >= screen_w || h.y >= screen_h {
        return None;
    }
    // 线上块只带 w（h 由消费者算）：h == 0 的带是贯通全屏高的竖带；w == 0 的带是贯通全屏宽的横带。
    if h.vertical_band() {
        let x1 = h.x.min(screen_w);
        let x2 = h.x.saturating_add(h.w).min(screen_w);
        let left = (x1 > 0).then(|| Pane { x: 0, y: 0, w: x1, h: screen_h });
        let right = (x2 < screen_w).then(|| Pane { x: x2, y: 0, w: screen_w - x2, h: screen_h });
        Some((left, right))
    } else {
        let y1 = h.y.min(screen_h);
        let y2 = h.y.saturating_add(h.h).min(screen_h);
        let top = (y1 > 0).then(|| Pane { x: 0, y: 0, w: screen_w, h: y1 });
        let bottom = (y2 < screen_h).then(|| Pane { x: 0, y: y2, w: screen_w, h: screen_h - y2 });
        Some((top, bottom))
    }
}

/// 全零安全区（无系统栏在场）。
pub const WM_INSETS_ZERO: WmInsets = WmInsets {
    status_top: 0,
    nav_bottom: 0,
    cutout_left: 0,
    cutout_right: 0,
    ime_bottom: 0,
    src: 0,
    hinge: HINGE_NONE,
};

/// OP_WM_INSETS 无铰链成功应答恰长 13B（非 OK 恒 1B）；带铰链时为 21B。
pub const WM_INSETS_REP_LEN: usize = 13;

/// 编码 OP_WM_INSETS 请求（恰 4B `[op][r][r16]`，无参非阻塞；buf 不足 =
/// 调用方错，assert）。
pub fn encode_wm_insets_req(out: &mut [u8]) -> usize {
    assert!(out.len() >= 4, "guiproto: wm insets req buf short");
    out[0] = OP_WM_INSETS;
    out[1] = 0;
    out[2] = 0;
    out[3] = 0;
    4
}

/// 解析 OP_WM_INSETS 请求：恰 4B + op 位（保留域恒不校验）。
pub fn parse_wm_insets_req(buf: &[u8]) -> Option<()> {
    if buf.len() != 4 || buf[0] != OP_WM_INSETS {
        return None;
    }
    Some(())
}

/// 编码 OP_WM_INSETS 成功应答（恰 13B `[st=0][status_top u16][nav_bottom u16]
/// [cutout_left u16][cutout_right u16][ime_bottom u16][src][r]`；`src` 未知位 /
/// out 不足 → None）。
pub fn encode_wm_insets_rep(out: &mut [u8], ins: &WmInsets) -> Option<usize> {
    if !wm_insets_src_known(ins.src) {
        return None;
    }
    let has_hinge = ins.hinge != HINGE_NONE;
    let len = if has_hinge { WM_INSETS_REP_MAX_LEN } else { WM_INSETS_REP_LEN };
    let m = out.get_mut(..len)?;
    m[0] = ST_OK;
    m[1..3].copy_from_slice(&ins.status_top.to_le_bytes());
    m[3..5].copy_from_slice(&ins.nav_bottom.to_le_bytes());
    m[5..7].copy_from_slice(&ins.cutout_left.to_le_bytes());
    m[7..9].copy_from_slice(&ins.cutout_right.to_le_bytes());
    m[9..11].copy_from_slice(&ins.ime_bottom.to_le_bytes());
    m[11] = ins.src;
    // m[12]：bit0 = 铰链块（8B）跟在 13B 之后。旧解析器按 len==13 读、忽略尾部；
    // 新解析器按 bit0 读块。无铰链时保持 13B（V1 逐字节零漂移）。
    m[12] = has_hinge as u8;
    if has_hinge {
        m[13..15].copy_from_slice(&ins.hinge.x.to_le_bytes());
        m[15..17].copy_from_slice(&ins.hinge.y.to_le_bytes());
        m[17..19].copy_from_slice(&ins.hinge.w.to_le_bytes());
        m[19..21].copy_from_slice(&ins.hinge.angle_deg.to_le_bytes());
    }
    Some(len)
}

/// 铰链块（8B）：`[x u16][y u16][w u16][angle_deg u16]`——h 由消费者按屏高算
/// （带总在竖直中缝：h = 屏高 − 2y），不传。
pub const WM_INSETS_HINGE_BLK_LEN: usize = 8;
/// 最大 OP_WM_INSETS 成功应答长度（13B 基础 + 8B 铰链块）。
pub const WM_INSETS_REP_MAX_LEN: usize = WM_INSETS_REP_LEN + WM_INSETS_HINGE_BLK_LEN;

/// 解析 OP_WM_INSETS 应答——三态分离：`None` = 畸形（短成功形、`src` 未知位、
/// 状态码野值）；`Some(Err(st))` = 1B 错误应答；`Some(Ok(insets))` = 成功。
/// 保留位（off 12）恒不校验。
pub fn parse_wm_insets_rep(buf: &[u8]) -> Option<Result<WmInsets, u8>> {
    let st = *buf.first()?;
    if !st_known(st) {
        return None;
    }
    if st != ST_OK {
        return if buf.len() == 1 { Some(Err(st)) } else { None };
    }
    let has_hinge = buf.len() == WM_INSETS_REP_LEN + WM_INSETS_HINGE_BLK_LEN;
    if (buf.len() != WM_INSETS_REP_LEN && !has_hinge) || !wm_insets_src_known(buf[11]) {
        return None;
    }
    // flags bit0 必须和实际长度一致——不一致 = 畸形包。
    if (buf[12] & 1 == 1) != has_hinge {
        return None;
    }
    let hinge = if has_hinge {
        Hinge { x: le16(buf, 13)?, y: le16(buf, 15)?, w: le16(buf, 17)?, h: 0, angle_deg: le16(buf, 19)? }
    } else {
        HINGE_NONE
    };
    Some(Ok(WmInsets {
        status_top: le16(buf, 1)?,
        nav_bottom: le16(buf, 3)?,
        cutout_left: le16(buf, 5)?,
        cutout_right: le16(buf, 7)?,
        ime_bottom: le16(buf, 9)?,
        src: buf[11],
        hinge,
    }))
}

/// OP_WM_BAR_STYLE 请求恰长 8B。
pub const WM_BAR_STYLE_REQ_LEN: usize = 8;

/// 编码 OP_WM_BAR_STYLE 请求（恰 8B `[op][r][r16][window_id u16][bar_flags][r]`；
/// `bar_flags` 未知位 / buf 不足 → None）。
pub fn encode_wm_bar_style_req(out: &mut [u8], window_id: u16, bar_flags: u8) -> Option<usize> {
    if !wm_bar_flags_known(bar_flags) {
        return None;
    }
    let m = out.get_mut(..WM_BAR_STYLE_REQ_LEN)?;
    m[0] = OP_WM_BAR_STYLE;
    m[1] = 0;
    m[2..4].copy_from_slice(&window_id.to_le_bytes());
    m[4] = bar_flags;
    m[5..8].fill(0);
    Some(WM_BAR_STYLE_REQ_LEN)
}

/// 解析 OP_WM_BAR_STYLE 请求：恰 8B + op + `bar_flags` 值域 → `(window_id,
/// bar_flags)`（保留位恒不校验）。
pub fn parse_wm_bar_style_req(buf: &[u8]) -> Option<(u16, u8)> {
    if buf.len() != WM_BAR_STYLE_REQ_LEN || buf[0] != OP_WM_BAR_STYLE || !wm_bar_flags_known(buf[4]) {
        return None;
    }
    Some((le16(buf, 2)?, buf[4]))
}

/// 编码 OP_WM_SCROLL_TOP 请求（恰 4B `[op][r][r16]`；buf 不足 = 调用方错，assert）。
pub fn encode_wm_scroll_top_req(out: &mut [u8]) -> usize {
    assert!(out.len() >= 4, "guiproto: wm scroll_top req buf short");
    out[0] = OP_WM_SCROLL_TOP;
    out[1] = 0;
    out[2] = 0;
    out[3] = 0;
    4
}

/// 解析 OP_WM_SCROLL_TOP 请求：恰 4B + op 位（保留域恒不校验）。
pub fn parse_wm_scroll_top_req(buf: &[u8]) -> Option<()> {
    if buf.len() != 4 || buf[0] != OP_WM_SCROLL_TOP {
        return None;
    }
    Some(())
}

/// 快照表项的铺到边能力位（[`WM_WIN_F_EDGE_TO_EDGE`]）。
pub fn wm_win_edge_to_edge(e: &WmEntry) -> bool {
    e.flags & WM_WIN_F_EDGE_TO_EDGE != 0
}

/// 快照表项的系统窗角色（承载在 `group`；非 SYSTEM 层恒 [`WM_SYS_ROLE_NONE`]）。
pub fn wm_win_sys_role(e: &WmEntry) -> u8 {
    if e.layer == WM_LAYER_SYSTEM {
        e.group & 0x03
    } else {
        WM_SYS_ROLE_NONE
    }
}

/// 快照表项的系统栏墨色位域（与 [`WM_BAR_F_STATUS_DARK_INK`]/
/// [`WM_BAR_F_NAV_DARK_INK`] 同位序）。
pub fn wm_win_ink(e: &WmEntry) -> u8 {
    let mut f = 0u8;
    if e.flags & WM_WIN_F_STATUS_DARK_INK != 0 {
        f |= WM_BAR_F_STATUS_DARK_INK;
    }
    if e.flags & WM_WIN_F_NAV_DARK_INK != 0 {
        f |= WM_BAR_F_NAV_DARK_INK;
    }
    f
}

/// 编码 INPUT_INJECT 请求：`dev_kind` ∈ {DEV_POINTER, DEV_KEYBOARD,
/// DEV_TEXT}；`payload` ≤ 24B（键盘 = 1B key code；文本 = ASCII 串）。
/// 野 dev_kind / 载荷越帽 / buf 不足 → None（调用方可构造面——assert
/// 面仅 buf 不足）。
pub fn encode_input_inject_req(
    out: &mut [u8],
    dev_kind: u8,
    payload: &[u8],
) -> Option<usize> {
    if payload.len() > 24 {
        return None;
    }
    let total = 2 + payload.len() + 2;
    if out.len() < total {
        return None;
    }
    out[0] = OP_INPUT_INJECT;
    out[1] = dev_kind;
    out[2..2 + payload.len()].copy_from_slice(payload);
    out[total - 2..total].fill(0);
    Some(total)
}

/// 解析 INPUT_INJECT 请求：op + dev_kind ∈ 三值域 → (dev_kind, payload)。
pub fn parse_input_inject_req<'a>(buf: &'a [u8]) -> Option<(u8, &'a [u8])> {
    if buf.len() < 4 || buf[0] != OP_INPUT_INJECT {
        return None;
    }
    let dk = buf[1];
    if dk > DEV_TEXT {
        return None;
    }
    Some((dk, &buf[2..buf.len() - 2]))
}

// ---------- 帽一致性 const assert（§3.1/§8.1-5；改帽必炸）----------

const _: () = assert!(PRESENT_REQ_MAX == 24 + 16 * DAMAGE_MAX);
const _: () = assert!(PRESENT_REP_MAX == 24);
const _: () = assert!(INPUT_EVT_MAX_LEN == 32 + 16 * (INPUT_SAMPLES_MAX - 1));
const _: () = assert!(INPUT_REP_MAX == 4 + INPUT_EVENTS_MAX * INPUT_EVT_MAX_LEN);
const _: () = assert!(HDI_REQ_MAX == 20);
const _: () = assert!(HDI_REP_MAX == 16);
// 一切帧帽 ≤ CHAN_MSG_MAX = 256（kernel/src/channel.rs 单一事实源）。
const _: () = assert!(PRESENT_REQ_MAX <= 256);
const _: () = assert!(PRESENT_REP_MAX <= 256);
const _: () = assert!(INPUT_EVT_MAX_LEN <= 256);
const _: () = assert!(INPUT_REP_MAX <= 256);
const _: () = assert!(HDI_REQ_MAX <= 256);
const _: () = assert!(HDI_REP_MAX <= 256);
// wm 域帧算术（§7 Q5：快照单帧 12 + 15×16 = 252 ≤ CHAN_MSG_MAX 硬约束）。
const _: () = assert!(WM_WINDOWS_MAX == 15);
const _: () = assert!(WM_REQ_MAX == 20);
const _: () = assert!(WM_REP_MAX == 12 + 15 * 16);
const _: () = assert!(WM_REP_MAX == WM_SNAP_HEAD + WM_WINDOWS_MAX * WM_ENTRY_LEN);
const _: () = assert!(WM_REQ_MAX <= 256);
const _: () = assert!(WM_REP_MAX <= 256);

#[cfg(test)]
mod tests {
    // ── 折叠姿态（G3 刀 2 布局侧）──────────────────────────────────────────
    #[test]
    fn fold_posture_thresholds_and_no_hinge() {
        assert_eq!(fold_posture(&HINGE_NONE), FoldPosture::Flat, "无铰链 = 展平");
        let v = |angle: u16| Hinge { x: 530, y: 0, w: 20, h: 1920, angle_deg: angle };
        assert_eq!(fold_posture(&v(180)), FoldPosture::Flat);
        assert_eq!(fold_posture(&v(165)), FoldPosture::Flat, "阈值含端点");
        assert_eq!(fold_posture(&v(166)), FoldPosture::Flat);
        assert_eq!(fold_posture(&v(164)), FoldPosture::Half);
        assert_eq!(fold_posture(&v(90)), FoldPosture::Half, "书姿态");
        assert_eq!(fold_posture(&v(16)), FoldPosture::Half);
        assert_eq!(fold_posture(&v(15)), FoldPosture::Closed, "阈值含端点");
        assert_eq!(fold_posture(&v(0)), FoldPosture::Closed);
        // 角度约定换算：berry-ui 的 open_deg（0 = 全开）→ 本面（0 = 合上）。
        assert_eq!(fold_angle_from_open_deg(0), 180, "berry-ui 全开 = 本面展平");
        assert_eq!(fold_angle_from_open_deg(180), 0, "berry-ui 全合 = 本面合上");
        assert_eq!(fold_angle_from_open_deg(90), 90, "中点同");
        assert_eq!(fold_angle_from_open_deg(200), 0, "超界夹到合上");
        // 带全零尺寸（没在 NONE 常量里）也当展平。
        assert_eq!(fold_posture(&Hinge { x: 0, y: 0, w: 0, h: 0, angle_deg: 90 }), FoldPosture::Flat);
        // 线上形：只有 w、h == 0 的竖带（半开）→ Half，两半按全屏高算。
        let wire = Hinge { x: 530, y: 0, w: 20, h: 0, angle_deg: 90 };
        assert_eq!(fold_posture(&wire), FoldPosture::Half, "h == 0 不是无铰链");
        let (l, r) = half_panes(1080, 1920, &wire).unwrap();
        assert_eq!((l, r), (Some(Pane { x: 0, y: 0, w: 530, h: 1920 }), Some(Pane { x: 550, y: 0, w: 530, h: 1920 })));
    }

    #[test]
    fn half_panes_split_by_band_orientation() {
        let edge = Hinge { x: 64000, y: 0, w: 3200, h: 0, angle_deg: 90 };
        let (a, b) = half_panes(65000, 1080, &edge).unwrap();
        assert_eq!((a.unwrap().w, b), (64000, None));
        let edge = Hinge { x: 0, y: 64000, w: 0, h: 3200, angle_deg: 90 };
        let (a, b) = half_panes(1080, 65000, &edge).unwrap();
        assert_eq!((a.unwrap().h, b), (64000, None));
        // 竖带 x=530 w=20：左 [0,530)、右 [550,1080)。
        let v = Hinge { x: 530, y: 0, w: 20, h: 1920, angle_deg: 90 };
        let (l, r) = half_panes(1080, 1920, &v).unwrap();
        assert_eq!(l, Some(Pane { x: 0, y: 0, w: 530, h: 1920 }));
        assert_eq!(r, Some(Pane { x: 550, y: 0, w: 530, h: 1920 }));
        // 横带 y=500 h=30：上 [0,500)、下 [530,1920)。
        let h = Hinge { x: 0, y: 500, w: 1080, h: 30, angle_deg: 90 };
        let (t, b) = half_panes(1080, 1920, &h).unwrap();
        assert_eq!(t, Some(Pane { x: 0, y: 0, w: 1080, h: 500 }));
        assert_eq!(b, Some(Pane { x: 0, y: 530, w: 1080, h: 1390 }));
        // 带贴左沿：左半为空，右半仍在。
        let edge = Hinge { x: 0, y: 0, w: 40, h: 1920, angle_deg: 90 };
        let (l2, r2) = half_panes(1080, 1920, &edge).unwrap();
        assert_eq!((l2, r2), (None, Some(Pane { x: 40, y: 0, w: 1040, h: 1920 })));
        // 展平 / 合上 → None；带越界 → None。
        assert!(half_panes(1080, 1920, &Hinge { angle_deg: 180, ..v }).is_none(), "展平不分裂");
        assert!(half_panes(1080, 1920, &Hinge { angle_deg: 5, ..v }).is_none(), "合上换屏");
        assert!(half_panes(1080, 1920, &Hinge { x: 2000, y: 0, w: 20, h: 1920, angle_deg: 90 }).is_none(), "带越界");
    }


    // ── G5 3b-2 刀 c：形态 → 窗口布局缺省 ──────────────────────────────────────────
    #[test]
    fn default_wm_layout_for_shell() {
        assert_eq!(default_wm_layout_for(0), WmLayout::Fullscreen, "未声明零漂移");
        assert_eq!(default_wm_layout_for(1), WmLayout::Fullscreen, "Watch 单窗口");
        assert_eq!(default_wm_layout_for(2), WmLayout::Fullscreen, "Phone 单窗口 + 壳导航");
        assert_eq!(default_wm_layout_for(3), WmLayout::SplitV, "Tablet 上下分屏");
        assert_eq!(default_wm_layout_for(4), WmLayout::Free, "Desktop 自由窗口");
        assert_eq!(default_wm_layout_for(9), WmLayout::Fullscreen, "未知零漂移");
    }


    // —— G5 刀 2b：split_edge_hint——拖拽落点 → 建议布局 ——
    #[test]
    fn split_edge_hint_four_edges_center_and_offscreen() {
        let d = (1088u32, 1920u32);
        use WmLayout::{Fullscreen, SplitH, SplitV};
        // 四边带（1/8 = 136px / 240px）——无起点
        assert_eq!(split_edge_hint(None, Some((10, 960)), d), Some(SplitV), "左带");
        assert_eq!(split_edge_hint(None, Some((1078, 960)), d), Some(SplitV), "右带");
        assert_eq!(split_edge_hint(None, Some((544, 10)), d), Some(SplitH), "上带");
        assert_eq!(split_edge_hint(None, Some((544, 1910)), d), Some(SplitH), "下带");
        // 带边界：band_w = 136——x=135 左带、x=136 非带
        assert_eq!(split_edge_hint(None, Some((135, 960)), d), Some(SplitV));
        assert_eq!(split_edge_hint(None, Some((136, 960)), d), Some(Fullscreen), "x=136 出左带");
        // 中央 → Fullscreen（取消分屏）
        assert_eq!(split_edge_hint(None, Some((544, 960)), d), Some(Fullscreen), "中央");
        // 四角：水平优先
        assert_eq!(split_edge_hint(None, Some((10, 10)), d), Some(SplitV), "左上角 → SplitV");
        assert_eq!(split_edge_hint(None, Some((1078, 1910)), d), Some(SplitV), "右下角 → SplitV");
        // 出屏 → Fullscreen（取消）
        assert_eq!(split_edge_hint(None, Some((-1, 960)), d), Some(Fullscreen), "出左");
        assert_eq!(split_edge_hint(None, Some((1088, 960)), d), Some(Fullscreen), "出右（= dw）");
        // to = None → None（不建议）
        assert_eq!(split_edge_hint(Some((544, 960)), None, d), None, "拖拽未落点");
    }

    #[test]
    fn split_edge_hint_excludes_edge_where_drag_started() {
        let d = (1088u32, 1920u32);
        use WmLayout::{Fullscreen, SplitH, SplitV};
        // 起点在左带、落点也在左带 → 左带作废 → Fullscreen（从边缘滑出不是要分屏）
        assert_eq!(split_edge_hint(Some((10, 960)), Some((20, 960)), d), Some(Fullscreen), "起点左带 → 排除左右");
        // 起点在左带、落点在上带 → 左右作废，上下仍可 → SplitH
        assert_eq!(split_edge_hint(Some((10, 960)), Some((544, 10)), d), Some(SplitH), "起点左带落点上带 → SplitH");
        // 起点上带、落点左带 → 上下作废，左右仍可 → SplitV
        assert_eq!(split_edge_hint(Some((544, 10)), Some((10, 960)), d), Some(SplitV), "起点上带落点左带 → SplitV");
        // 起点左带、落点左下角 → 左右作废、上下（下）仍可 → SplitH
        assert_eq!(split_edge_hint(Some((10, 960)), Some((10, 1910)), d), Some(SplitH), "起点左带落点左下角 → SplitH");
        // 起点在中央 → 不排除任何带
        assert_eq!(split_edge_hint(Some((544, 960)), Some((10, 960)), d), Some(SplitV), "起点中央落点左带 → SplitV");
    }

    #[test]
    fn split_edge_hint_tiny_display_degenerates_gracefully() {
        // 1×1 屏：band_w = 0 → 任何 x 都 ≥ 0 = 出带 → 全 Fullscreen（不 panic、不越界）
        assert_eq!(split_edge_hint(None, Some((0, 0)), (1, 1)), Some(WmLayout::Fullscreen));
        // dw = 7：band = 0；dw = 8：band = 1——x=0 左带
        assert_eq!(split_edge_hint(None, Some((0, 0)), (8, 8)), Some(WmLayout::SplitV), "8px 屏 x=0 在 1px 左带");
        assert_eq!(split_edge_hint(None, Some((7, 7)), (8, 8)), Some(WmLayout::SplitV), "右下角 → 水平优先");
    }

    use super::*;

    /// 测试样本事件（history_len ∈ 0..=3，采样值随 seed 区分防静默错位）。
    fn sample_ev(history_len: usize, seed: u64) -> PointerEvent {
        let mut history = [Sample { timestamp_ns: 0, x: 0, y: 0 }; INPUT_SAMPLES_MAX - 1];
        for (i, s) in history.iter_mut().enumerate().take(history_len) {
            *s = Sample {
                timestamp_ns: seed + i as u64,
                x: 10 + i as u32,
                y: 20 + i as u32,
            };
        }
        PointerEvent {
            phase: PHASE_MOVE,
            device_id: 1,
            buttons: BUTTON_L,
            flags: PE_FL_RESAMPLED,
            pointer_id: 7,
            timestamp_ns: 0x0102_0304_0506_0708,
            x: 400,
            y: 300,
            pressure: 500,
            contact_major: 0,
            contact_minor: 0,
            history,
            history_len,
        }
    }

    /// 测试样本 SUBMIT（rect_count/flags 参数化；rect 首项 {1,2,3,4}，尾槽
    /// 置零与解析产物规范形对齐——wire 只携 count 内槽）。
    fn submit_req(rect_count: usize, flags: u8) -> PresentReq {
        let mut rects = [Rect { x: 0, y: 0, w: 0, h: 0 }; DAMAGE_MAX];
        for r in rects.iter_mut().take(rect_count) {
            *r = Rect { x: 1, y: 2, w: 3, h: 4 };
        }
        PresentReq::Submit {
            surface_id: 7,
            buffer_id: 9,
            flags,
            rate_hint: 60,
            target_present_ns: 0x0102_0304_0506_0708,
            rects,
            rect_count,
        }
    }

    // ===== 1. 帽钉板（§8.1-5：改帽必炸——const assert 的可见镜像）=====

    #[test]
    fn const_frame_caps_pinned() {
        assert_eq!(DAMAGE_MAX, 8);
        assert_eq!(RELEASE_MAX, 4);
        assert_eq!(CREDITS_MAX, 2);
        assert_eq!(INPUT_SAMPLES_MAX, 4);
        assert_eq!(INPUT_EVENTS_MAX, 3);
        assert_eq!(HDI_SLOTS_MAX, 2);
        assert_eq!(PRESENT_REQ_MAX, 152);
        assert_eq!(PRESENT_REP_MAX, 24);
        assert_eq!(INPUT_EVT_MAX_LEN, 80);
        assert_eq!(INPUT_REP_MAX, 244);
        assert_eq!(HDI_REQ_MAX, 20);
        assert_eq!(HDI_REP_MAX, 16);
        // 随行 handle 面钉板（服务端 recv 容量按「协议定值 + 富余」给）。
        assert_eq!(ATTACH_SUBMIT, 1);
        assert_eq!(ATTACH_REG_VBLANK, 1);
        assert_eq!(ATTACH_PREPARE, 1);
        assert_eq!(REPLY_ATTACH_PREPARE, 1);
        assert_eq!(REPLY_ATTACH_RELEASE_MAX, 4);
        // 重采样常量单源（§3.6：消费侧 import，不长第二套）。
        assert_eq!(RESAMPLE_LATENCY_MS, 5);
        assert_eq!(RESAMPLE_MIN_DELTA_MS, 2);
        assert_eq!(RESAMPLE_MAX_DELTA_MS, 20);
        assert_eq!(RESAMPLE_MAX_PREDICTION_MS, 8);
        // 域版本钉板（hdi v3 = 刀2 OP_VBLANK_TIMING + PANEL_CAPS v2 stage；
        // present v2 = 刀4 OP_FRAME_TIMING）。
        assert_eq!((VER_PRESENT, VER_INPUT, VER_HDI), (2, 1, 3));
        // wm 域帽钉板（GUI-5 §7 Q5——wm const assert 的可见镜像）。
        assert_eq!(WM_WINDOWS_MAX, 15);
        assert_eq!(WM_REQ_MAX, 20);
        assert_eq!(WM_REP_MAX, 252);
        assert_eq!(VER_WM, 1);
    }

    // ===== 2. present 域 =====

    #[test]
    fn getinfo_roundtrip_and_wire_golden() {
        // 版本三元组取相异值 (1,2,3)——相邻同型字段互换必炸（C-2a「钉板
        // 要钉全」纪律；全 1 形态下偏移互换字节相同、黄金测恒绿）。
        let rep = GetinfoRep {
            version_present: 1,
            version_input: 2,
            version_hdi: 3,
            format_bits: FMT_XRGB8888 | FMT_RGB565,
            display_w: 800,
            display_h: 600,
            max_credits: 2,
        };
        let mut buf = [0u8; PRESENT_REP_MAX];
        let n = encode_getinfo_rep(&mut buf, &rep);
        assert_eq!(n, 24);
        // 黄金字节钉板（改布局 = 此测必炸）。
        let want: [u8; 24] = [
            0, 1, 2, 3, //
            0, 0, 0, 0, //
            0x05, 0, 0, 0, //
            0x20, 0x03, 0, 0, //
            0x58, 0x02, 0, 0, //
            2, 0, 0, 0,
        ];
        assert_eq!(&buf[..n], &want[..]);
        assert_eq!(parse_getinfo_rep(&buf[..n]), Some(rep));
        // format_bits 未知位前向兼容不拒（v2 加格式不改旧读端）。
        let mut rep2 = rep;
        rep2.format_bits |= 1 << 31;
        let mut b2 = [0u8; PRESENT_REP_MAX];
        encode_getinfo_rep(&mut b2, &rep2);
        assert_eq!(parse_getinfo_rep(&b2[..24]), Some(rep2));
    }

    #[test]
    fn getinfo_rejects_truncation_and_domain() {
        let mut buf = [0u8; PRESENT_REP_MAX];
        encode_getinfo_rep(
            &mut buf,
            &GetinfoRep {
                version_present: 1,
                version_input: 1,
                version_hdi: 1,
                format_bits: FMT_XRGB8888,
                display_w: 800,
                display_h: 600,
                max_credits: 2,
            },
        );
        // 定长帧截断每切点全拒。
        for cut in 0..PRESENT_REP_MAX {
            assert_eq!(parse_getinfo_rep(&buf[..cut]), None, "截断 @{cut} 应拒");
        }
        // 尾随字节。
        let mut tail = [0u8; PRESENT_REP_MAX + 1];
        tail[..PRESENT_REP_MAX].copy_from_slice(&buf);
        assert_eq!(parse_getinfo_rep(&tail), None);
        // st 坏 / credits 越帽。
        let mut bad = buf;
        bad[0] = ST_BAD;
        assert_eq!(parse_getinfo_rep(&bad), None);
        let mut over = buf;
        over[20] = CREDITS_MAX + 1;
        assert_eq!(parse_getinfo_rep(&over), None);
    }

    #[test]
    #[allow(deprecated)] // Vote scene 沿用退役 SCENE_ANIMATED——老值在新域仍合法（跨版本兼容面）
    fn present_req_all_ops_roundtrip() {
        let reqs = [
            PresentReq::Getinfo,
            PresentReq::Submit {
                surface_id: 7,
                buffer_id: 9,
                flags: SUBMIT_F_DAMAGE_FULL | SUBMIT_F_UNSQUASHABLE,
                rate_hint: 120,
                target_present_ns: u64::MAX,
                rects: [Rect { x: 1, y: 2, w: 3, h: 4 }; DAMAGE_MAX],
                rect_count: DAMAGE_MAX,
            },
            PresentReq::FrameCallback { frame_token: u32::MAX },
            PresentReq::ReleaseWait,
            PresentReq::Vote {
                sticky: 1,
                scene: SCENE_ANIMATED,
                min_hz: 1,
                max_hz: 120,
                preferred_hz: 60,
            },
            PresentReq::PowerMode { mode: POWER_AOD },
        ];
        for req in &reqs {
            let mut buf = [0u8; PRESENT_REQ_MAX];
            let n = encode_present_req(&mut buf, req).expect("合法请求应编出");
            assert_eq!(parse_present_req(&buf[..n]), Some(*req));
        }
    }

    #[test]
    fn submit_k_boundaries() {
        let mut buf = [0u8; PRESENT_REQ_MAX];
        // K=0 无 DAMAGE_FULL：wire 合法帧（「K>0 或 FULL 二取一」是服务端
        // ST_BAD 拒面，§3.5-1——协议层不拦）。
        let k0 = submit_req(0, 0);
        let n0 = encode_present_req(&mut buf, &k0).unwrap();
        assert_eq!(n0, 24);
        assert_eq!(parse_present_req(&buf[..n0]), Some(k0));
        // K=DAMAGE_MAX 恰满帽 = PRESENT_REQ_MAX。
        let k8 = submit_req(DAMAGE_MAX, 0);
        let n8 = encode_present_req(&mut buf, &k8).unwrap();
        assert_eq!(n8, PRESENT_REQ_MAX);
        assert_eq!(parse_present_req(&buf[..n8]), Some(k8));
    }

    #[test]
    fn submit_wire_golden() {
        let req = submit_req(1, 0);
        let mut buf = [0u8; PRESENT_REQ_MAX];
        let n = encode_present_req(&mut buf, &req).unwrap();
        assert_eq!(n, 40);
        let want: [u8; 40] = [
            2, 0, 0, 0, //
            7, 0, 0, 0, //
            9, 0, 0, 0, //
            0, 60, 0, 0, //
            0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, //
            1, 0, 0, 0, //
            2, 0, 0, 0, //
            3, 0, 0, 0, //
            4, 0, 0, 0,
        ];
        assert_eq!(&buf[..n], &want[..]);
        // LE 钉板：target_present_ns 首字节 = 最低位字节。
        assert_eq!(buf[16], 0x08);
    }

    #[test]
    fn submit_reject_matrix() {
        let mut buf = [0u8; PRESENT_REQ_MAX + 16];
        // 编码拒绝面：K 越帽 / 未知 flags 位。
        assert_eq!(encode_present_req(&mut buf, &submit_req(DAMAGE_MAX + 1, 0)), None);
        assert_eq!(
            encode_present_req(&mut buf, &submit_req(1, SUBMIT_F_DAMAGE_FULL | 0x04)),
            None
        );
        // 基准帧 K=1。
        let n = encode_present_req(&mut buf, &submit_req(1, 0)).unwrap();
        assert_eq!(n, 40);
        // 截断每切点拒——cut=24 除外（恰是合法 K=0 形：定长头即完整帧）。
        for cut in 0..n {
            if cut == 24 {
                continue;
            }
            assert_eq!(parse_present_req(&buf[..cut]), None, "截断 @{cut} 应拒");
        }
        // 尾随字节。
        assert_eq!(parse_present_req(&buf[..n + 1]), None);
        // 16B 对齐尾数（25B）。
        assert_eq!(parse_present_req(&buf[..25]), None);
        // K 越帽（24 + 9×16 = 168B 合成帧）。
        let mut over = [0u8; 24 + (DAMAGE_MAX + 1) * 16];
        over[0] = OP_SUBMIT;
        assert_eq!(parse_present_req(&over), None);
        // 未知 flags 位（0x80）。
        let mut fl = buf;
        fl[12] = 0x80;
        assert_eq!(parse_present_req(&fl[..n]), None);
        // 未知 op（0x1F——远离 present 1..=8 与 input 0x20+ 两域分配）。
        assert_eq!(parse_present_req(&[0x1F, 0, 0, 0]), None);
        assert_eq!(parse_present_req(&[]), None);
    }

    #[test]
    fn frame_done_roundtrip_golden_and_rejects() {
        let rep = FrameDoneRep {
            status: FRAME_PRESENTED,
            credits: 2,
            present_seq: 0xA1B2_C3D4,
            presented_ns: 0x1122_3344_5566_7788,
        };
        let mut buf = [0u8; 16];
        let n = encode_frame_done_rep(&mut buf, &rep);
        assert_eq!(n, 16);
        // 黄金字节钉板。
        let want: [u8; 16] = [
            0, 1, 2, 0, //
            0xD4, 0xC3, 0xB2, 0xA1, //
            0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11,
        ];
        assert_eq!(&buf[..n], &want[..]);
        assert_eq!(parse_frame_done_rep(&buf[..n]), Some(rep));
        // DISCARDED 终态 + 顶格值。
        let rep2 = FrameDoneRep {
            status: FRAME_DISCARDED,
            credits: 0,
            present_seq: u32::MAX,
            presented_ns: u64::MAX,
        };
        encode_frame_done_rep(&mut buf, &rep2);
        assert_eq!(parse_frame_done_rep(&buf[..16]), Some(rep2));
        // 截断每切点 / 尾随 / st 坏 / status 0 或 3 / credits 越帽。
        encode_frame_done_rep(&mut buf, &rep);
        for cut in 0..16 {
            assert_eq!(parse_frame_done_rep(&buf[..cut]), None, "截断 @{cut} 应拒");
        }
        let mut t = [0u8; 17];
        t[..16].copy_from_slice(&buf);
        assert_eq!(parse_frame_done_rep(&t), None); // 17B 拒
        let mut bad = buf;
        bad[0] = ST_BAD;
        assert_eq!(parse_frame_done_rep(&bad), None);
        let mut st0 = buf;
        st0[1] = 0;
        assert_eq!(parse_frame_done_rep(&st0), None);
        let mut st3 = buf;
        st3[1] = 3;
        assert_eq!(parse_frame_done_rep(&st3), None);
        let mut cr = buf;
        cr[2] = CREDITS_MAX + 1;
        assert_eq!(parse_frame_done_rep(&cr), None);
    }

    #[test]
    fn frame_timing_wire_roundtrip_golden_and_rejects() {
        // 0x08 8B 请求面（与 FRAME_CALLBACK 同形）。
        assert_eq!(OP_FRAME_TIMING, 8);
        assert_eq!(VER_PRESENT, 2, "present 域 v2 = 刀4 OP_FRAME_TIMING");
        let mut buf = [0u8; 8];
        let n = encode_present_req(&mut buf, &PresentReq::FrameTiming { frame_token: 7 }).unwrap();
        assert_eq!(n, 8);
        assert_eq!(&buf[..8], &[OP_FRAME_TIMING, 0, 0, 0, 7, 0, 0, 0]);
        assert_eq!(parse_present_req(&buf[..8]), Some(PresentReq::FrameTiming { frame_token: 7 }));
        assert_eq!(parse_present_req(&buf[..7]), None, "截断拒");
        let mut trail = [0u8; 9];
        trail[..8].copy_from_slice(&buf);
        assert_eq!(parse_present_req(&trail), None, "尾随拒");
        assert_eq!(encode_present_req(&mut buf[..7], &PresentReq::FrameTiming { frame_token: 7 }), None);
        // 28B 应答黄金字节钉板：`[st=0][flags][r16][token][presented][seq]
        // [refresh]`——LE 低位在前。
        let rep = FrameTimingRep {
            frame_token: 0xA1B2_C3D4,
            presented_ns: 0x1122_3344_5566_7788,
            seq: 0xFEDC_BA98_7654_3210,
            refresh_ns: 8_333_333,
            flags: FRAME_TIMING_F_PRESENTED | FRAME_TIMING_F_FULL,
        };
        let mut out = [0u8; 28];
        let n = encode_frame_timing_rep(&mut out, &rep);
        assert_eq!(n, 28);
        let want: [u8; 28] = [
            0, 0x03, 0, 0, //
            0xD4, 0xC3, 0xB2, 0xA1, //
            0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11, //
            0x10, 0x32, 0x54, 0x76, 0x98, 0xBA, 0xDC, 0xFE, //
            0x15, 0x28, 0x7F, 0x00,
        ];
        assert_eq!(&out[..n], &want[..]);
        assert_eq!(parse_frame_timing_rep(&out[..n]), Some(rep));
        // 顶格值 + flags=0 合法（无位集——保留给 DISCARDED 语义刀）。
        let rep2 = FrameTimingRep {
            frame_token: u32::MAX,
            presented_ns: u64::MAX,
            seq: u64::MAX,
            refresh_ns: u32::MAX,
            flags: 0,
        };
        encode_frame_timing_rep(&mut out, &rep2);
        assert_eq!(parse_frame_timing_rep(&out[..28]), Some(rep2));
        // 截断每切点 / 尾随 / st 坏 / encode 野 flags 位 assert 面。
        encode_frame_timing_rep(&mut out, &rep);
        for cut in 0..28 {
            assert_eq!(parse_frame_timing_rep(&out[..cut]), None, "截断 @{cut} 应拒");
        }
        let mut t = [0u8; 29];
        t[..28].copy_from_slice(&out);
        assert_eq!(parse_frame_timing_rep(&t), None); // 29B 拒
        let mut bad = out;
        bad[0] = ST_BAD;
        assert_eq!(parse_frame_timing_rep(&bad), None);
        // 未知 flags 位：parse 前向兼容不拒（v2 加位不改旧读端）。
        let mut fut = out;
        fut[1] = 0x80;
        assert_eq!(parse_frame_timing_rep(&fut).map(|r| r.flags), Some(0x80));
    }

    #[test]
    #[should_panic(expected = "guiproto")]
    fn frame_timing_encode_wild_flags_panics() {
        let rep = FrameTimingRep {
            frame_token: 1,
            presented_ns: 2,
            seq: 3,
            refresh_ns: 4,
            flags: 0x80,
        };
        let mut sink = [0u8; 28];
        let _ = encode_frame_timing_rep(&mut sink, &rep);
    }

    #[test]
    fn release_rep_roundtrip_and_boundaries() {
        // count 0..=RELEASE_MAX 全边界往返。
        for k in 0..=RELEASE_MAX {
            let ids: Vec<u32> = (0..k).map(|i| 0x100 + i as u32).collect();
            let mut buf = [0u8; 4 + RELEASE_MAX * 4];
            let n = encode_release_rep(&mut buf, &ids).unwrap();
            assert_eq!(n, 4 + k * 4);
            let rep = parse_release_rep(&buf[..n]).unwrap();
            assert_eq!(rep.count, k);
            for i in 0..k {
                assert_eq!(rep.buffer_ids[i], ids[i]);
            }
        }
        // 编码拒绝面：越帽。
        let five = [1u32; RELEASE_MAX + 1];
        let mut buf = [0u8; 4 + (RELEASE_MAX + 1) * 4];
        assert_eq!(encode_release_rep(&mut buf, &five), None);
        // 解析拒绝面：count 越帽 / 截断每切点 / 尾随 / 非 OK 形（烘焙线：
        // 错误应答是 1B status 形，不进本解析器）。
        assert_eq!(parse_release_rep(&[ST_OK, 5, 0, 0]), None);
        let ids = [7u32, 9];
        let mut b2 = [0u8; 12];
        let n = encode_release_rep(&mut b2, &ids).unwrap();
        for cut in 0..n {
            assert_eq!(parse_release_rep(&b2[..cut]), None, "截断 @{cut} 应拒");
        }
        let mut tail = [0u8; 13];
        tail[..n].copy_from_slice(&b2);
        assert_eq!(parse_release_rep(&tail), None);
        assert_eq!(parse_release_rep(&[ST_BAD]), None);
    }

    #[test]
    #[allow(deprecated)] // 黄金字节沿退役 SCENE_DRAG(=2)——跨版本流钉板（值在 intent 域内合法）
    fn vote_roundtrip_domain_and_golden() {
        let req = PresentReq::Vote {
            sticky: 1,
            scene: SCENE_DRAG,
            min_hz: 30,
            max_hz: 120,
            preferred_hz: 60,
        };
        let mut buf = [0u8; VOTE_REQ_LEN];
        let n = encode_present_req(&mut buf, &req).unwrap();
        assert_eq!(n, 12);
        // 黄金字节钉板。
        let want: [u8; 12] = [
            5, 1, 2, 0, //
            0x1E, 0x00, //
            0x78, 0x00, //
            0x3C, 0x00, //
            0, 0,
        ];
        assert_eq!(&buf[..n], &want[..]);
        assert_eq!(parse_present_req(&buf[..n]), Some(req));
        // 全值域往返：intent 六档 0x00..=0x05（GUI-8 §4 段①起 scene 位携
        // 六档值；退役 SCENE 值 0..=4 含于其内——跨版本兼容面）。
        for s in 0..=Intent::Maintenance as u8 {
            let r = PresentReq::Vote {
                sticky: 0,
                scene: s,
                min_hz: 0,
                max_hz: u16::MAX,
                preferred_hz: u16::MAX,
            };
            let n = encode_present_req(&mut buf, &r).unwrap();
            assert_eq!(parse_present_req(&buf[..n]), Some(r));
        }
        // 值域拒绝：sticky 2 / scene 6（intent 保留段 0x06.. 首——编码 +
        // 解析对称；scene 5 = INTENT_MAINTENANCE GUI-8 起入域，旧拒点 5
        // 让位 6）。
        let bad_sticky = PresentReq::Vote {
            sticky: 2,
            scene: SCENE_NORMAL,
            min_hz: 0,
            max_hz: 0,
            preferred_hz: 0,
        };
        assert_eq!(encode_present_req(&mut buf, &bad_sticky), None);
        let mut f = want;
        f[1] = 2;
        assert_eq!(parse_present_req(&f), None);
        let bad_scene = PresentReq::Vote {
            sticky: 0,
            scene: Intent::Maintenance as u8 + 1,
            min_hz: 0,
            max_hz: 0,
            preferred_hz: 0,
        };
        assert_eq!(encode_present_req(&mut buf, &bad_scene), None);
        let mut f2 = want;
        f2[2] = Intent::Maintenance as u8 + 1;
        assert_eq!(parse_present_req(&f2), None);
        // 截断每切点。
        for cut in 0..VOTE_REQ_LEN {
            assert_eq!(parse_present_req(&buf[..cut]), None);
        }
    }

    #[test]
    #[allow(deprecated)] // 源域 = 退役 SCENE 词表（折算面本体——停发 ≠ 禁读）
    fn scene_to_intent_folds_full_domain() {
        // 交互谱系四值 → INTERACTIVE(0x02)。
        for s in [SCENE_NORMAL, SCENE_SCROLL, SCENE_DRAG, SCENE_ANIMATED] {
            assert_eq!(scene_to_intent(s), Some(Intent::Interactive as u8), "scene={}", s);
        }
        // IDLE → BACKGROUND(0x04)。
        assert_eq!(scene_to_intent(SCENE_IDLE), Some(Intent::Background as u8));
        // 未知值 None loud：0x05..=0xFF 全拒（0x05 = INTENT_MAINTENANCE
        // 非 SCENE 源值；0x06.. = intent 保留段；高位段同拒）。
        for v in Intent::Maintenance as u8..=u8::MAX {
            assert_eq!(scene_to_intent(v), None, "scene={}", v);
        }
        // 折算产物全部落 wire 合法域（scene_known）——发送面闭环。
        for s in [SCENE_NORMAL, SCENE_SCROLL, SCENE_DRAG, SCENE_ANIMATED, SCENE_IDLE] {
            assert!(scene_known(scene_to_intent(s).unwrap()), "scene={}", s);
        }
        // 判别值与 sched/intent.rs 冻结面对账（镜像链锚—— berry-manifest
        // 侧 intent_discriminants_pinned 的对偶断言面）。
        assert_eq!(Intent::Unspecified as u8, 0x00);
        assert_eq!(Intent::LatencyCritical as u8, 0x01);
        assert_eq!(Intent::Interactive as u8, 0x02);
        assert_eq!(Intent::Utility as u8, 0x03);
        assert_eq!(Intent::Background as u8, 0x04);
        assert_eq!(Intent::Maintenance as u8, 0x05);
    }

    #[test]
    fn power_mode_roundtrip_and_domain() {
        let mut buf = [0u8; 4];
        for m in [POWER_NORMAL, POWER_DIM, POWER_AOD, POWER_OFF] {
            let r = PresentReq::PowerMode { mode: m };
            let n = encode_present_req(&mut buf, &r).unwrap();
            assert_eq!(n, 4);
            assert_eq!(parse_present_req(&buf[..n]), Some(r));
        }
        // 值域拒绝：mode 4（编码 + 解析对称）。
        assert_eq!(
            encode_present_req(&mut buf, &PresentReq::PowerMode { mode: POWER_OFF + 1 }),
            None
        );
        assert_eq!(parse_present_req(&[OP_POWER_MODE, 4, 0, 0]), None);
        // 尾随 / 截断。
        assert_eq!(parse_present_req(&[OP_POWER_MODE, 0, 0, 0, 0]), None);
        assert_eq!(parse_present_req(&[OP_POWER_MODE, 0]), None);
    }

    #[test]
    fn status_rep_domain_and_baking_line() {
        let mut out = [0u8; 1];
        for st in [ST_OK, ST_BAD, ST_EAGAIN, ST_BUSY, ST_NOENT, ST_FULL, ST_UNSUPPORTED] {
            assert_eq!(encode_status_rep(&mut out, st), 1);
            assert_eq!(parse_status_rep(&out), Some(st));
        }
        // 烘焙线：一切错误应答恒 1B、不携数据——多字节非 OK 形在
        // input_events_rep 面单独钉板（见 three_state 测试）。
        assert_eq!(parse_status_rep(&[ST_UNSUPPORTED + 1]), None);
        assert_eq!(parse_status_rep(&[ST_OK, 0]), None);
        assert_eq!(parse_status_rep(&[]), None);
    }

    #[test]
    #[should_panic(expected = "guiproto")]
    fn encode_status_rep_rejects_unknown_st() {
        let mut out = [0u8; 1];
        encode_status_rep(&mut out, ST_UNSUPPORTED + 1);
    }

    #[test]
    fn submit_ack_roundtrip_and_rejects() {
        let mut buf = [0u8; 8];
        let n = encode_submit_ack(&mut buf, 0xDEAD_BEEF);
        assert_eq!(n, 8);
        assert_eq!(parse_submit_ack(&buf[..n]), Some(0xDEAD_BEEF));
        assert_eq!(parse_submit_ack(&buf[..7]), None);
        let mut t = [0u8; 9];
        t[..8].copy_from_slice(&buf);
        assert_eq!(parse_submit_ack(&t), None);
        let mut bad = buf;
        bad[0] = ST_BAD; // 8B 非 OK 形不存在（错误恒 1B）。
        assert_eq!(parse_submit_ack(&bad), None);
        assert_eq!(parse_submit_ack(&[ST_FULL]), None); // 1B 错误形走 status 解析器
    }

    // ===== 3. PointerEvent / input 域 =====

    #[test]
    fn pointer_event_len_domain() {
        assert_eq!(pointer_event_len(0), Some(32));
        assert_eq!(pointer_event_len(INPUT_SAMPLES_MAX - 1), Some(INPUT_EVT_MAX_LEN));
        assert_eq!(pointer_event_len(INPUT_SAMPLES_MAX), None);
        assert_eq!(pointer_event_len(9), None);
    }

    #[test]
    fn pointer_event_roundtrip_all_sample_counts() {
        for hl in 0..INPUT_SAMPLES_MAX {
            let ev = sample_ev(hl, 99);
            let mut buf = [0u8; INPUT_EVT_MAX_LEN];
            let n = encode_pointer_event(&mut buf, &ev).unwrap();
            assert_eq!(n, 32 + hl * 16);
            assert_eq!(pointer_event_len(hl), Some(n));
            assert_eq!(parse_pointer_event(&buf[..n]), Some(ev));
        }
        // 全 phase 值域往返。
        let mut buf = [0u8; INPUT_EVT_MAX_LEN];
        for p in [
            PHASE_DOWN,
            PHASE_MOVE,
            PHASE_UP,
            PHASE_CANCEL,
            PHASE_HOVER_ENTER,
            PHASE_HOVER_MOVE,
            PHASE_HOVER_EXIT,
        ] {
            let mut ev = sample_ev(0, 1);
            ev.phase = p;
            let n = encode_pointer_event(&mut buf, &ev).unwrap();
            assert_eq!(parse_pointer_event(&buf[..n]), Some(ev));
        }
        // 按键位域 + flags 位域全组合。
        let mut ev = sample_ev(1, 2);
        ev.buttons = BUTTON_L | BUTTON_R | BUTTON_M;
        ev.flags = PE_FL_RESAMPLED | PE_FL_SYNTHESIZED;
        let n = encode_pointer_event(&mut buf, &ev).unwrap();
        assert_eq!(parse_pointer_event(&buf[..n]), Some(ev));
        // 压力哨兵 + 值域边界（0 / 1000 毫单位）往返（消费侧折叠语义不入
        // wire；越域拒绝面见 reject 矩阵）。
        let mut ev2 = sample_ev(0, 3);
        ev2.pressure = PRESSURE_UNAVAILABLE;
        let n = encode_pointer_event(&mut buf, &ev2).unwrap();
        assert_eq!(parse_pointer_event(&buf[..n]), Some(ev2));
        for pr in [0u16, 1000] {
            let mut evp = sample_ev(0, 6);
            evp.pressure = pr;
            let n = encode_pointer_event(&mut buf, &evp).unwrap();
            assert_eq!(parse_pointer_event(&buf[..n]), Some(evp));
        }
        // 编码拒绝面：history_len 越帽 / out 不足。
        let mut ev3 = sample_ev(0, 4);
        ev3.history_len = INPUT_SAMPLES_MAX;
        assert_eq!(encode_pointer_event(&mut buf, &ev3), None);
        let ev4 = sample_ev(1, 5);
        let mut small = [0u8; 47];
        assert_eq!(encode_pointer_event(&mut small, &ev4), None);
    }

    #[test]
    fn pointer_event_wire_golden_le_pin() {
        let mut ev = sample_ev(1, 0);
        ev.phase = PHASE_MOVE;
        ev.device_id = 0;
        ev.buttons = BUTTON_L;
        ev.flags = PE_FL_RESAMPLED;
        ev.pointer_id = 0x1234;
        ev.history[0] = Sample {
            timestamp_ns: 99,
            x: 11,
            y: 22,
        };
        let mut buf = [0u8; INPUT_EVT_MAX_LEN];
        let n = encode_pointer_event(&mut buf, &ev).unwrap();
        assert_eq!(n, 48);
        let want: [u8; 48] = [
            2, 0, 1, 1, //
            0x34, 0x12, 0, 0, //
            0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, //
            0x90, 0x01, 0, 0, //
            0x2C, 0x01, 0, 0, //
            0xF4, 0x01, 0, 0, //
            0, 0, //
            2, 0, //
            99, 0, 0, 0, 0, 0, 0, 0, //
            11, 0, 0, 0, //
            22, 0, 0, 0,
        ];
        assert_eq!(&buf[..n], &want[..]);
        // LE 钉板：ts 首字节 = 最低位字节；sample_count = 32+16 编码位。
        assert_eq!(buf[8], 0x08);
        assert_eq!(buf[30], 2);
        // contact_major/minor（off 26/28）恒 0：v1 双侧执法（非 0 拒，见
        // reject 矩阵）——合法帧上两对字节恒 0，对内互换在 v1 接口面不可
        // 区分且无语义；v2 赋义时随 input 版本域升级并以相异值重钉。
    }

    #[test]
    fn pointer_event_reject_matrix() {
        let base = sample_ev(1, 7); // 48B（n=2）
        let mut buf = [0u8; INPUT_EVT_MAX_LEN];
        let n = encode_pointer_event(&mut buf, &base).unwrap();
        assert_eq!(n, 48);
        // 截断每切点全拒。
        for cut in 0..n {
            assert_eq!(parse_pointer_event(&buf[..cut]), None, "截断 @{cut} 应拒");
        }
        // 尾随字节。
        let mut tail = vec![0u8; n + 1];
        tail[..n].copy_from_slice(&buf[..n]);
        assert_eq!(parse_pointer_event(&tail), None);
        // sample_count = 0 / 越帽。
        let mut sc0 = buf;
        sc0[30] = 0;
        assert_eq!(parse_pointer_event(&sc0[..32]), None);
        let mut sc5 = vec![0u8; 32 + 4 * 16];
        sc5[0] = PHASE_MOVE;
        sc5[30] = 5;
        assert_eq!(parse_pointer_event(&sc5), None);
        // 值域拒绝：phase 0/8、未知 flags 位、未知 buttons 位。
        let mut ph0 = buf;
        ph0[0] = 0;
        assert_eq!(parse_pointer_event(&ph0[..n]), None);
        let mut ph8 = buf;
        ph8[0] = 8;
        assert_eq!(parse_pointer_event(&ph8[..n]), None);
        let mut fl = buf;
        fl[3] = 0xFC;
        assert_eq!(parse_pointer_event(&fl[..n]), None);
        let mut bt = buf;
        bt[2] = 0x08;
        assert_eq!(parse_pointer_event(&bt[..n]), None);
        // 值域拒绝（§3.3 双侧执法）：pressure 1001 / 0x7FFF / 0x8001、
        // contact_major/minor 非 0——编码 + 解析对称。
        for bad in [1001u16, 0x7FFF, 0x8001] {
            let mut p = base;
            p.pressure = bad;
            assert_eq!(encode_pointer_event(&mut buf, &p), None, "pressure {bad:#x} 编码应拒");
            let mut f = buf; // buf 始终持合法基准帧（拒绝路径零写入）
            f[24] = (bad & 0xFF) as u8;
            f[25] = (bad >> 8) as u8;
            assert_eq!(parse_pointer_event(&f[..n]), None, "pressure {bad:#x} 解析应拒");
        }
        let mut cm = base;
        cm.contact_major = 7;
        assert_eq!(encode_pointer_event(&mut buf, &cm), None);
        let mut cn = base;
        cn.contact_minor = 9;
        assert_eq!(encode_pointer_event(&mut buf, &cn), None);
        let _ = encode_pointer_event(&mut buf, &base).unwrap();
        let mut fm = buf;
        fm[26] = 7; // contact_major
        assert_eq!(parse_pointer_event(&fm[..n]), None);
        let mut fn_ = buf;
        fn_[28] = 9; // contact_minor
        assert_eq!(parse_pointer_event(&fn_[..n]), None);
        // 空。
        assert_eq!(parse_pointer_event(&[]), None);
    }

    #[test]
    fn input_sub_roundtrip_and_rejects() {
        let mut buf = [0u8; 4];
        for d in [DELIVERY_BATCHED, DELIVERY_IMMEDIATE] {
            let n = encode_input_sub_req(&mut buf, d);
            assert_eq!(n, 4);
            assert_eq!(parse_input_sub_req(&buf[..n]), Some(d));
        }
        // 值域拒绝：delivery 2。
        assert_eq!(parse_input_sub_req(&[OP_INPUT_SUBSCRIBE, 2, 0, 0]), None);
        // 恰长：截断 / 尾随 / 错 op。
        assert_eq!(parse_input_sub_req(&[OP_INPUT_SUBSCRIBE, 0, 0]), None);
        assert_eq!(parse_input_sub_req(&[OP_INPUT_SUBSCRIBE, 0, 0, 0, 0]), None);
        assert_eq!(parse_input_sub_req(&[OP_INPUT_POLL, 0, 0, 0]), None);
    }

    #[test]
    fn input_poll_req_domain() {
        let mut buf = [0u8; 4];
        for m in 1..=INPUT_EVENTS_MAX as u8 {
            let n = encode_input_poll_req(&mut buf, m);
            assert_eq!(n, 4);
            assert_eq!(parse_input_poll_req(&buf[..n]), Some(m));
        }
        // 值域拒绝：0（「拉零个事件」非法）与越帽 4。
        assert_eq!(parse_input_poll_req(&[OP_INPUT_POLL, 0, 0, 0]), None);
        assert_eq!(
            parse_input_poll_req(&[OP_INPUT_POLL, INPUT_EVENTS_MAX as u8 + 1, 0, 0]),
            None
        );
        // 尾随 / 错 op。
        assert_eq!(parse_input_poll_req(&[OP_INPUT_POLL, 1, 0, 0, 0]), None);
        assert_eq!(parse_input_poll_req(&[OP_INPUT_SUBSCRIBE, 1, 0, 0]), None);
    }

    /// 应用通知请求（设置应用报时区 / 卡片排布）：往返带小端序、时区值域两端与 i16 两端；
    /// 长度（短一字节、多一字节）、op、键（0 与 4 未分配）三面拒；与 INPUT_POLL 请求互不串门。
    #[test]
    fn host_notify_req_domain() {
        let mut buf = [0u8; 8];
        for v in [-720i16, -45, 0, 1, 480, 840, i16::MIN, i16::MAX] {
            let n = encode_host_notify_req(&mut buf, HOST_NOTIFY_TZ, v);
            assert_eq!(n, 4);
            assert_eq!(buf[0], OP_HOST_NOTIFY);
            assert_eq!(buf[1], HOST_NOTIFY_TZ);
            // 小端：低字节在前（480 = 0x01E0）。
            if v == 480 {
                assert_eq!(&buf[2..4], &[0xE0, 0x01]);
            }
            assert_eq!(parse_host_notify_req(&buf[..n]), Some((HOST_NOTIFY_TZ, v)));
            assert_eq!(parse_host_notify(&buf[..n]), Some(HostNotify::Tz(v)));
        }
        let n = encode_host_notify_req(&mut buf, HOST_NOTIFY_TZ, 480);
        assert_eq!(parse_host_notify_req(&buf[..n - 1]), None, "one byte short");
        assert_eq!(parse_host_notify_req(&buf[..n + 1]), None, "one byte long");
        assert_eq!(parse_host_notify(&buf[..n - 1]), None, "one byte short");
        assert_eq!(parse_host_notify(&buf[..n + 1]), None, "one byte long");
        assert_eq!(
            parse_host_notify_req(&[OP_INPUT_POLL, HOST_NOTIFY_TZ, 0xE0, 0x01]),
            None,
            "wrong op"
        );
        assert_eq!(parse_host_notify_req(&[OP_HOST_NOTIFY, 0, 0, 0]), None, "key 0 unassigned");
        assert_eq!(parse_host_notify_req(&[OP_HOST_NOTIFY, 3, 0, 0]), None, "tz-only parser takes key 1 only");
        assert_eq!(parse_host_notify(&[OP_HOST_NOTIFY, 0, 0, 0]), None, "key 0 unassigned");
        assert_eq!(parse_host_notify(&[OP_HOST_NOTIFY, 4, 0, 0]), None, "key 4 unassigned");
        assert_eq!(parse_host_notify(&[OP_HOST_NOTIFY, HOST_NOTIFY_RECENTS, 0, 1]), None, "reserved byte");
        // The 4-byte encoder takes both 4-byte keys (device catch: the first build still asserted key 1 only
        // and the settings app aborted on its first recents report).
        let mut r4 = [0u8; 4];
        assert_eq!(encode_host_notify_req(&mut r4, HOST_NOTIFY_RECENTS, 1), 4);
        assert_eq!(parse_host_notify(&r4), Some(HostNotify::Recents(1)));
        // The tz-only parser does not take the locale key (its frame is longer).
        let locale = HostLocaleNotify { hour: 1, lang: HOST_LANG_EN, region: *b"US", zone: 3 };
        let m = encode_host_locale_notify_req(&mut buf, &locale);
        assert_eq!(parse_host_notify_req(&buf[..m]), None, "tz parser rejects the locale key");
        assert_eq!(parse_host_notify(&[OP_HOST_NOTIFY, HOST_NOTIFY_RECENTS, 0, 0]), Some(HostNotify::Recents(0)));
        assert_eq!(parse_host_notify(&[OP_HOST_NOTIFY, HOST_NOTIFY_RECENTS, 1, 0]), Some(HostNotify::Recents(1)));
        assert_eq!(parse_host_notify(&[OP_HOST_NOTIFY, HOST_NOTIFY_RECENTS, 2, 0]), None);
        // 同一条通道上的两种请求互不串门。
        assert!(parse_input_poll_req(&buf[..n]).is_none());
        let m2 = encode_input_poll_req(&mut buf, 3);
        assert!(parse_host_notify(&buf[..m2]).is_none());
    }

    /// 语言与地区通知（键 2）：往返；帧长恰 8 字节；保留字节、时间制、语言、地区代码四面拒；
    /// `zone` 原样带回（255 与各序号都合法）；op 不对与 INPUT_POLL 请求互不串门。
    #[test]
    fn host_locale_notify_roundtrip_and_domain() {
        let mut buf = [0u8; 8];
        let v = HostLocaleNotify { hour: 2, lang: HOST_LANG_ZH_HANS, region: *b"CN", zone: HOST_ZONE_DEFAULT };
        let n = encode_host_locale_notify_req(&mut buf, &v);
        assert_eq!(n, HOST_LOCALE_NOTIFY_LEN);
        assert_eq!(buf, [OP_HOST_NOTIFY, HOST_NOTIFY_LOCALE, 2, HOST_LANG_ZH_HANS, b'C', b'N', HOST_ZONE_DEFAULT, 0]);
        assert_eq!(parse_host_locale_notify_req(&buf[..n]), Some(v));
        assert_eq!(parse_host_notify(&buf[..n]), Some(HostNotify::Locale(v)));
        for zone in [0u8, 1, 29, 254, HOST_ZONE_DEFAULT] {
            let v = HostLocaleNotify { hour: 0, lang: HOST_LANG_EN, region: *b"US", zone };
            let n = encode_host_locale_notify_req(&mut buf, &v);
            assert_eq!(parse_host_locale_notify_req(&buf[..n]), Some(v), "zone {zone}");
        }
        for hour in 0u8..=2 {
            let v = HostLocaleNotify { hour, lang: HOST_LANG_EN, region: *b"DE", zone: HOST_ZONE_DEFAULT };
            let n = encode_host_locale_notify_req(&mut buf, &v);
            assert_eq!(parse_host_locale_notify_req(&buf[..n]), Some(v), "hour {hour}");
        }
        assert_eq!(parse_host_locale_notify_req(&buf[..n - 1]), None, "one byte short");
        let mut long = [0u8; HOST_LOCALE_NOTIFY_LEN + 1];
        long[..n].copy_from_slice(&buf[..n]);
        assert_eq!(parse_host_locale_notify_req(&long), None, "one byte long");
        for (i, bad) in [(2usize, 3u8), (3, 2), (4, b'c'), (5, b'1'), (7, 1)] {
            let mut w = buf;
            w[i] = bad;
            assert_eq!(parse_host_locale_notify_req(&w), None, "byte {i} = {bad}");
            assert_eq!(parse_host_notify(&w), None, "byte {i} = {bad}");
        }
        let mut w = buf;
        w[0] = OP_INPUT_POLL;
        assert_eq!(parse_host_locale_notify_req(&w), None, "wrong op");
        let m = encode_input_poll_req(&mut w, 3);
        assert_eq!(parse_host_locale_notify_req(&w[..m]), None, "input poll is not a notify");
    }

    #[test]
    fn input_events_rep_roundtrip_and_accessor() {
        // 混合采样数三事件批（0/1/3 历史）往返 + 逐项访问器。
        let events = [sample_ev(0, 100), sample_ev(1, 200), sample_ev(3, 300)];
        let mut buf = [0u8; INPUT_REP_MAX];
        let n = encode_input_events_rep(&mut buf, &events).unwrap();
        assert_eq!(n, 4 + 32 + 48 + 80);
        let rep = parse_input_events_rep(&buf[..n]).unwrap().ok().unwrap();
        assert_eq!(rep.count(), 3);
        for (i, want) in events.iter().enumerate() {
            assert_eq!(rep.event(i), Some(*want), "事件 {i} 往返漂移");
        }
        assert_eq!(rep.event(3), None); // 越界访问器
        // 空批 / 越帽批编码拒绝（空批走 1B EAGAIN 形）。
        assert_eq!(encode_input_events_rep(&mut buf, &[]), None);
        let four = [sample_ev(0, 1); INPUT_EVENTS_MAX + 1];
        assert_eq!(encode_input_events_rep(&mut buf, &four), None);
        // out 不足拒绝。
        let mut small = vec![0u8; n - 1];
        assert_eq!(encode_input_events_rep(&mut small, &events), None);
        // 野 history_len（公有字段调用方可构造）：总长累加先界后乘
        // （pointer_event_len 单源）→ None 非 panic——debug 构建同样
        // （编码器 None 契约，编码期溢出 = 违约）。
        let mut wild = sample_ev(0, 7);
        wild.history_len = usize::MAX / 16;
        assert_eq!(encode_input_events_rep(&mut buf, &[wild]), None);
    }

    #[test]
    fn input_events_rep_three_state_and_baking_line() {
        // 三态之一：合法 1B 错误应答（非 OK 且在册）→ Err(st)。
        assert_eq!(parse_input_events_rep(&[ST_EAGAIN]), Some(Err(ST_EAGAIN)));
        assert_eq!(parse_input_events_rep(&[ST_BUSY]), Some(Err(ST_BUSY)));
        // 烘焙线：非 OK 携数据 = 畸形（None——「超时了但带数据」线上不存在）。
        assert_eq!(parse_input_events_rep(&[ST_BUSY, 1, 0, 0]), None);
        assert_eq!(parse_input_events_rep(&[ST_FULL, 0xEE]), None);
        // 未知 st / 1B OK 形（成功必携 count ≥ 1）/ 空帧 → None。
        assert_eq!(parse_input_events_rep(&[ST_UNSUPPORTED + 1]), None);
        assert_eq!(parse_input_events_rep(&[ST_OK]), None);
        assert_eq!(parse_input_events_rep(&[]), None);
        // count 0 / 越帽 / 头截断。
        assert_eq!(parse_input_events_rep(&[ST_OK, 0, 0, 0]), None);
        assert_eq!(parse_input_events_rep(&[ST_OK, 4, 0, 0]), None);
        assert_eq!(parse_input_events_rep(&[ST_OK, 1]), None);
        // count=1 但事件流截断。
        assert_eq!(parse_input_events_rep(&[ST_OK, 1, 0, 0, 2]), None);
    }

    #[test]
    fn input_events_rep_truncation_and_cap_boundary() {
        // 单事件帧截断每切点全拒（多事件帧的事件边界切点 = 合法短帧，
        // 故用单事件做全切点扫描）。
        let events = [sample_ev(1, 42)];
        let mut buf = [0u8; INPUT_REP_MAX];
        let n = encode_input_events_rep(&mut buf, &events).unwrap();
        assert_eq!(n, 4 + 48);
        for cut in 0..n {
            assert_eq!(
                parse_input_events_rep(&buf[..cut]),
                None,
                "截断 @{cut} 应拒"
            );
        }
        // 尾随字节。
        let mut tail = vec![0u8; n + 1];
        tail[..n].copy_from_slice(&buf[..n]);
        assert_eq!(parse_input_events_rep(&tail), None);
        // 帽边界恰满：3 事件 × 3 历史 = 4 + 3×80 = INPUT_REP_MAX。
        let full = [sample_ev(3, 1), sample_ev(3, 2), sample_ev(3, 3)];
        let mut big = [0u8; INPUT_REP_MAX];
        let m = encode_input_events_rep(&mut big, &full).unwrap();
        assert_eq!(m, INPUT_REP_MAX);
        let rep = parse_input_events_rep(&big[..m]).unwrap().ok().unwrap();
        assert_eq!(rep.count(), INPUT_EVENTS_MAX);
        assert_eq!(rep.event(2), Some(full[2]));
    }

    // ===== 4. hdi 域 =====

    #[test]
    fn reg_vblank_roundtrip_and_rejects() {
        let mut buf = [0u8; 4];
        for e in [0u8, 1] {
            let n = encode_reg_vblank_req(&mut buf, e);
            assert_eq!(n, 4);
            assert_eq!(parse_reg_vblank_req(&buf[..n]), Some(e));
        }
        // 值域拒绝：enable 2。
        assert_eq!(parse_reg_vblank_req(&[OP_REG_VBLANK, 2, 0, 0]), None);
        // 恰长 / 错 op。
        assert_eq!(parse_reg_vblank_req(&[OP_REG_VBLANK, 1, 0]), None);
        assert_eq!(parse_reg_vblank_req(&[OP_REG_VBLANK, 1, 0, 0, 0]), None);
        assert_eq!(parse_reg_vblank_req(&[OP_VBLANK_WAIT, 1, 0, 0]), None);
    }

    #[test]
    fn vblank_wait_req_roundtrip_and_rejects() {
        // 无参请求：roundtrip + 黄金字节钉板。
        let mut buf = [0u8; 4];
        let n = encode_vblank_wait_req(&mut buf);
        assert_eq!(n, 4);
        assert_eq!(&buf[..n], &[OP_VBLANK_WAIT, 0, 0, 0][..]);
        assert_eq!(parse_vblank_wait_req(&buf[..n]), Some(()));
        // 保留位 r/r16 解析侧恒不校验（前向兼容锚——GETINFO 无参同款）。
        let mut wild = buf;
        wild[1] = 0xEE;
        wild[2] = 0xEE;
        wild[3] = 0xEE;
        assert_eq!(parse_vblank_wait_req(&wild), Some(()));
        // 截断每切点 / 长尾 / 错 op。
        for cut in 0..4 {
            assert_eq!(parse_vblank_wait_req(&buf[..cut]), None, "截断 @{cut} 应拒");
        }
        assert_eq!(parse_vblank_wait_req(&[OP_VBLANK_WAIT, 0, 0, 0, 0]), None);
        assert_eq!(parse_vblank_wait_req(&[OP_REG_VBLANK, 0, 0, 0]), None);
    }

    #[test]
    fn vblank_rep_roundtrip_golden_and_rejects() {
        let rep = VblankRep {
            seq: 0xDEAD_BEEF,
            ts_ns: 12345,
        };
        let mut buf = [0u8; VBLANK_REP_LEN];
        let n = encode_vblank_rep(&mut buf, &rep);
        assert_eq!(n, 16);
        // 黄金字节钉板。
        let want: [u8; 16] = [
            0, 0, 0, 0, //
            0xEF, 0xBE, 0xAD, 0xDE, //
            0x39, 0x30, 0, 0, 0, 0, 0, 0,
        ];
        assert_eq!(&buf[..n], &want[..]);
        assert_eq!(parse_vblank_rep(&buf[..n]), Some(rep));
        // 顶格值往返。
        let top = VblankRep {
            seq: u32::MAX,
            ts_ns: u64::MAX,
        };
        encode_vblank_rep(&mut buf, &top);
        assert_eq!(parse_vblank_rep(&buf), Some(top));
        // 截断每切点 / 尾随 / st 坏。
        encode_vblank_rep(&mut buf, &rep);
        for cut in 0..VBLANK_REP_LEN {
            assert_eq!(parse_vblank_rep(&buf[..cut]), None, "截断 @{cut} 应拒");
        }
        let mut tail = [0u8; 17];
        tail[..16].copy_from_slice(&buf);
        assert_eq!(parse_vblank_rep(&tail), None);
        let mut bad = buf;
        bad[0] = ST_BUSY;
        assert_eq!(parse_vblank_rep(&bad), None);
    }

    #[test]
    fn prepare_req_roundtrip_golden_and_rejects() {
        let req = PrepareReq {
            flags: 0,
            width: 800,
            height: 600,
            stride: 3200,
            format: FMT_XRGB8888,
        };
        let mut buf = [0u8; PREPARE_REQ_LEN];
        let n = encode_prepare_req(&mut buf, &req);
        assert_eq!(n, 20);
        // 黄金字节钉板。
        let want: [u8; 20] = [
            0x42, 0, 0, 0, //
            0x20, 0x03, 0, 0, //
            0x58, 0x02, 0, 0, //
            0x80, 0x0C, 0, 0, //
            1, 0, 0, 0,
        ];
        assert_eq!(&buf[..n], &want[..]);
        assert_eq!(parse_prepare_req(&buf[..n]), Some(req));
        // format 任意 u32 合法（不在协商集 → 服务端 ST_UNSUPPORTED 拒面）。
        let mut odd = req;
        odd.format = 0xFFFF_FFFF;
        let n = encode_prepare_req(&mut buf, &odd);
        assert_eq!(parse_prepare_req(&buf[..n]), Some(odd));
        // flags ≠ 0 拒（v1 恒 0，双侧执法）——预留位 SERVER_SAMPLABLE
        // （bit0）同面：冻结语义=0 不可采样，置位帧解析 None（编码 assert
        // 面见 should_panic 测试；Veda 启示八预留，激活 = 值域收宽）。
        let mut b2 = [0u8; PREPARE_REQ_LEN];
        encode_prepare_req(&mut b2, &req);
        b2[1] = PREPARE_F_SERVER_SAMPLABLE;
        assert_eq!(parse_prepare_req(&b2), None);
        // 预留位钉板：认领 bit0；flags=0 默认形上面已往返 = 新位默认 0
        // 不可采样（与帧率意图位同批的伙伴位，GUI-2 消费侧已实施）。
        assert_eq!(PREPARE_F_SERVER_SAMPLABLE, 1 << 0);
        assert_eq!(req.flags & PREPARE_F_SERVER_SAMPLABLE, 0);
        // 截断每切点 / 尾随 / 错 op。
        encode_prepare_req(&mut buf, &req);
        for cut in 0..PREPARE_REQ_LEN {
            assert_eq!(parse_prepare_req(&buf[..cut]), None, "截断 @{cut} 应拒");
        }
        let mut tail = [0u8; 21];
        tail[..20].copy_from_slice(&buf);
        assert_eq!(parse_prepare_req(&tail), None);
        assert_eq!(parse_prepare_req(&[OP_COMMIT, 0, 0, 0]), None);
    }

    #[test]
    #[should_panic(expected = "guiproto")]
    fn prepare_encode_rejects_server_samplable_frozen_zero() {
        // 预留位 v1 冻结 0：置位编码 = 调用方程序员错，assert 炸响——
        // 双侧执法的编码侧一半（解析侧 None 面在 roundtrip 测试钉板）。
        let req = PrepareReq {
            flags: PREPARE_F_SERVER_SAMPLABLE,
            width: 800,
            height: 600,
            stride: 3200,
            format: FMT_XRGB8888,
        };
        let mut buf = [0u8; PREPARE_REQ_LEN];
        encode_prepare_req(&mut buf, &req);
    }

    #[test]
    fn prepare_rep_domain() {
        let mut buf = [0u8; 4];
        for slot in 0..HDI_SLOTS_MAX {
            let n = encode_prepare_rep(&mut buf, slot);
            assert_eq!(n, 4);
            assert_eq!(parse_prepare_rep(&buf[..n]), Some(slot));
        }
        // slot 越帽拒（解析面；编码面 assert 同契约）。
        assert_eq!(parse_prepare_rep(&[ST_OK, HDI_SLOTS_MAX, 0, 0]), None);
        assert_eq!(parse_prepare_rep(&[ST_OK, 255, 0, 0]), None);
        // st 坏 / 尾随。
        assert_eq!(parse_prepare_rep(&[ST_NOENT, 0, 0, 0]), None);
        assert_eq!(parse_prepare_rep(&[ST_OK, 0, 0, 0, 0]), None);
    }

    #[test]
    fn commit_req_roundtrip_and_rejects() {
        let mut buf = [0u8; COMMIT_REQ_LEN];
        let n = encode_commit_req(&mut buf, 0, 0);
        assert_eq!(n, 12);
        assert_eq!(parse_commit_req(&buf[..n]), Some((0, 0)));
        let n = encode_commit_req(&mut buf, HDI_SLOTS_MAX - 1, u64::MAX);
        assert_eq!(parse_commit_req(&buf[..n]), Some((HDI_SLOTS_MAX - 1, u64::MAX)));
        // slot 越帽拒。
        assert_eq!(parse_commit_req(&[OP_COMMIT, HDI_SLOTS_MAX, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]), None);
        // 截断每切点 / 尾随 / 错 op。
        encode_commit_req(&mut buf, 1, 12345);
        for cut in 0..COMMIT_REQ_LEN {
            assert_eq!(parse_commit_req(&buf[..cut]), None, "截断 @{cut} 应拒");
        }
        let mut tail = [0u8; 13];
        tail[..12].copy_from_slice(&buf);
        assert_eq!(parse_commit_req(&tail), None);
        assert_eq!(parse_commit_req(&[OP_PREPARE, 0, 0, 0]), None);
    }

    #[test]
    fn panel_caps_req_domain() {
        let mut buf = [0u8; 8];
        let n = encode_panel_caps_req(&mut buf);
        assert_eq!(n, 4);
        assert_eq!(parse_panel_caps_req(&buf[..n]), Some(()));
        // 截断 / 尾随 / 错 op。
        assert_eq!(parse_panel_caps_req(&buf[..3]), None);
        assert_eq!(parse_panel_caps_req(&[OP_PANEL_CAPS, 0, 0, 0, 0]), None);
        assert_eq!(parse_panel_caps_req(&[OP_COMMIT, 0, 0, 0]), None);
    }

    #[test]
    fn panel_caps_rep_roundtrip_and_rejects() {
        // Tiered 全表 9 档（规范 §3.1——period_ns = round(1e9/hz) 单源值；
        // stage 自 softpanel::TIERS 单源镜像——v2 应答形）。
        let src = [
            (30u16, PANEL_CLASS_PRODUCT, softpanel::STAGE_V1, 33_333_333u32),
            (60, PANEL_CLASS_PRODUCT, softpanel::STAGE_V1, 16_666_667),
            (120, PANEL_CLASS_PRODUCT, softpanel::STAGE_V1, 8_333_333),
            (240, PANEL_CLASS_PRODUCT, softpanel::STAGE_V2, 4_166_667),
            (480, PANEL_CLASS_PRODUCT, softpanel::STAGE_V2, 2_083_333),
            (165, PANEL_CLASS_TEST, softpanel::STAGE_V2, 6_060_606),
            (180, PANEL_CLASS_TEST, softpanel::STAGE_V2, 5_555_556),
            (1, PANEL_CLASS_LTPO, softpanel::STAGE_V3, 1_000_000_000),
            (10, PANEL_CLASS_LTPO, softpanel::STAGE_V3, 100_000_000),
        ];
        let mut tiers = [PanelTier { hz: 0, class: 0, stage: 0, period_ns: 0 }; PANEL_TIERS_MAX];
        for (i, &(hz, class, stage, p)) in src.iter().enumerate() {
            tiers[i] = PanelTier { hz, class, stage, period_ns: p };
        }
        let rep = PanelCapsRep {
            version: 2,
            rate_model: RATE_MODEL_TIERED,
            flags: 0,
            min_hz: 1,
            max_hz: 480,
            granularity_hz: 0,
            vrr: PANEL_VRR_NONE,
            current_hz: 30,
            current_period_ns: 33_333_333,
            current_phase_ns: 0,
            tiers,
            n_tiers: src.len() as u8,
        };
        let mut buf = [0u8; PANEL_CAPS_REP_MAX];
        let n = encode_panel_caps_rep(&mut buf, &rep);
        assert_eq!(n, PANEL_CAPS_REP_HEAD + PANEL_TIER_LEN * 9);
        assert_eq!(parse_panel_caps_rep(&buf[..n]), Some(rep));
        // 档位行第 4 字节 = stage（v1 此位恒 0，v2 起在册）。
        assert_eq!(buf[PANEL_CAPS_REP_HEAD + 3], softpanel::STAGE_V1);
        // FreeRange 形（空档位表 = 头恰 32B；per_frame + vrr capable；
        // tiers 槽清零——n_tiers 外的槽位解析面恒零，比对同形）。
        let mut fr = rep;
        fr.rate_model = RATE_MODEL_FREERANGE;
        fr.flags = PANEL_FLAG_PER_FRAME | PANEL_FLAG_SELF_REFRESH;
        fr.granularity_hz = 1;
        fr.vrr = PANEL_VRR_CAPABLE;
        fr.n_tiers = 0;
        fr.tiers = [PanelTier { hz: 0, class: 0, stage: 0, period_ns: 0 }; PANEL_TIERS_MAX];
        let nf = encode_panel_caps_rep(&mut buf, &fr);
        assert_eq!(nf, PANEL_CAPS_REP_HEAD);
        assert_eq!(parse_panel_caps_rep(&buf[..nf]), Some(fr));
        // st 坏 / n 与长度不符 / n 越帽 / 截断每切点 / 尾随。
        let mut bad = [0u8; PANEL_CAPS_REP_MAX + 1];
        bad[..n].copy_from_slice(&buf[..n]);
        bad[0] = ST_NOENT;
        assert_eq!(parse_panel_caps_rep(&bad[..n]), None);
        bad[0] = ST_OK;
        bad[4] = 8; // n=8 ≠ 实际 9 → 长度错拒
        assert_eq!(parse_panel_caps_rep(&bad[..n]), None);
        bad[4] = PANEL_TIERS_MAX as u8 + 1; // 越帽（长度同时不符双拒）
        assert_eq!(parse_panel_caps_rep(&bad[..PANEL_CAPS_REP_MAX]), None);
        bad[4] = 9;
        for cut in 0..n {
            assert_eq!(parse_panel_caps_rep(&bad[..cut]), None, "截断 @{cut} 应拒");
        }
        assert_eq!(parse_panel_caps_rep(&bad[..n + 1]), None);
    }

    #[test]
    fn vblank_timing_req_rep_codecs() {
        // 请求恰 4B 无参（VBLANK_WAIT 同形、op 位别）。
        let mut buf = [0u8; 32];
        let n = encode_vblank_timing_req(&mut buf);
        assert_eq!(n, 4);
        assert_eq!(&buf[..n], &[OP_VBLANK_TIMING, 0, 0, 0][..]);
        assert_eq!(parse_vblank_timing_req(&buf[..n]), Some(()));
        assert_eq!(parse_vblank_timing_req(&buf[..3]), None);
        assert_eq!(parse_vblank_timing_req(&[OP_VBLANK_TIMING, 0, 0, 0, 0]), None);
        assert_eq!(parse_vblank_timing_req(&[OP_VBLANK_WAIT, 0, 0, 0]), None);
        // 应答 24B 三元组往返 + 域取相异值（C-2a 钉板要钉全）。
        let rep = VblankTimingRep { seq: 0x0102_0304_0506_0708, ts_ns: 0x1111_2222_3333_4444, refresh_ns: 8_333_333 };
        let n = encode_vblank_timing_rep(&mut buf, &rep);
        assert_eq!(n, 24);
        assert_eq!(parse_vblank_timing_rep(&buf[..n]), Some(rep));
        // 16B GOLDEN 面不混帧：VBLANK_WAIT 解析拒 24B、TIMING 解析拒 16B。
        let mut vb = [0u8; VBLANK_REP_LEN];
        let nvb = encode_vblank_rep(&mut vb, &VblankRep { seq: 7, ts_ns: 99 });
        assert_eq!(parse_vblank_timing_rep(&vb[..nvb]), None);
        assert_eq!(parse_vblank_rep(&buf[..n]), None);
        // st 坏 / 截断每切点 / 尾随。
        assert_eq!(parse_vblank_timing_rep(&{ let mut b = buf; b[0] = ST_NOENT; b }[..n]), None);
        for cut in 0..n {
            assert_eq!(parse_vblank_timing_rep(&buf[..cut]), None, "截断 @{cut} 应拒");
        }
        assert_eq!(parse_vblank_timing_rep(&buf[..n + 1]), None);
    }

    // ===== softpanel 纯核（刷新率体系规范 §5；§10 T2 回放门）=====

    #[test]
    fn softpanel_tier_table_single_source() {
        // §3.1 全表钉板：(hz, period_ns, class, stage)。
        assert_eq!(softpanel::TIERS.len(), 9);
        let expect = [
            (30u16, 33_333_333u64, PANEL_CLASS_PRODUCT, softpanel::STAGE_V1),
            (60, 16_666_667, PANEL_CLASS_PRODUCT, softpanel::STAGE_V1),
            (120, 8_333_333, PANEL_CLASS_PRODUCT, softpanel::STAGE_V1),
            (240, 4_166_667, PANEL_CLASS_PRODUCT, softpanel::STAGE_V2),
            (480, 2_083_333, PANEL_CLASS_PRODUCT, softpanel::STAGE_V2),
            (165, 6_060_606, PANEL_CLASS_TEST, softpanel::STAGE_V2),
            (180, 5_555_556, PANEL_CLASS_TEST, softpanel::STAGE_V2),
            (1, 1_000_000_000, PANEL_CLASS_LTPO, softpanel::STAGE_V3),
            (10, 100_000_000, PANEL_CLASS_LTPO, softpanel::STAGE_V3),
        ];
        for (t, e) in softpanel::TIERS.iter().zip(expect) {
            assert_eq!((t.hz, t.period_ns, t.class, t.stage), e);
        }
    }

    #[test]
    fn softpanel_period_of_and_quantize() {
        assert_eq!(softpanel::resolve(60), Some((60, 16_666_667)));
        assert_eq!(softpanel::resolve(77), None);
        // 表内直取 / 表外半取整单点换算（§3.4 唯一换算点）。
        assert_eq!(softpanel::period_of(30), 33_333_333);
        assert_eq!(softpanel::period_of(77), 12_987_013);
        assert_eq!(softpanel::period_of(50), 20_000_000);
        assert_eq!(softpanel::period_of(1), 1_000_000_000);
        assert_eq!(softpanel::period_of(0), 0);
        // FreeRange 钳制（粒度 1 → 钳制即量化）。
        assert_eq!(softpanel::freerange_quantize(0), 1);
        assert_eq!(softpanel::freerange_quantize(300), 300);
        assert_eq!(softpanel::freerange_quantize(500), 480);
    }

    #[test]
    fn softpanel_domain_pack_roundtrip() {
        // 零域 = 缺省（旧内核 zero 尾 → Tiered/FREE/无故障）。
        assert_eq!(softpanel::PanelCfg::from_domains(0, 0), softpanel::PanelCfg::DEFAULT);
        // 全字段往返 + 位布局钉板（kernel 打包手镜像对拍面）。
        let cfg = softpanel::PanelCfg {
            model: RATE_MODEL_FREERANGE,
            mode: softpanel::MODE_DETERMINISTIC,
            seed: 0xDEAD_BEEF,
            drop_permille: 137,
            jitter_ns: 250_000,
            sw_drop: 2,
            per_frame: true,
            vrr: PANEL_VRR_CAPABLE,
        };
        let (d7, d8) = cfg.pack_domains();
        // 域 7 = [model u8][mode u8][seed u32][per_frame u1][vrr u2][r13]。
        assert_eq!(d7 & 0xFF, RATE_MODEL_FREERANGE as u64);
        assert_eq!((d7 >> 8) & 0xFF, softpanel::MODE_DETERMINISTIC as u64);
        assert_eq!((d7 >> 16) as u32, 0xDEAD_BEEF);
        assert_eq!((d7 >> 48) & 0b111, 0b011); // per_frame=1 + vrr=CAPABLE(01)
        assert_eq!(d7 >> 51, 0);
        // 域 8 = [drop_pm u16][jitter_ns u32][sw_drop u8][r u8]。
        assert_eq!(d8 & 0xFFFF, 137);
        assert_eq!((d8 >> 16) as u32, 250_000);
        assert_eq!((d8 >> 48) & 0xFF, 2);
        assert_eq!(d8 >> 56, 0);
        assert_eq!(softpanel::PanelCfg::from_domains(d7, d8), cfg);
    }

    #[test]
    fn softpanel_free_passthrough_zero_disturbance() {
        // FREE 无故障 = 现状零改动面：ts 直通标称点、seq 自 1 连续、
        // refresh = 当前档周期、追赶在席。
        let mut p = softpanel::SoftPanel::new(softpanel::PanelCfg::DEFAULT, 60);
        assert!(p.catchup());
        let mut nominal = 10_000_000_000u64;
        for i in 1..=3u64 {
            let t = p.on_point(nominal).unwrap();
            assert_eq!((t.seq, t.ts_ns, t.refresh_ns), (i, nominal, 16_666_667));
            nominal += 16_666_667;
        }
    }

    #[test]
    fn softpanel_det_replay() {
        // T2 回放门：DET 同 seed → 位元相等 (seq, ts_ns, refresh_ns)，
        // 与墙钟输入序列完全无关。
        let run = |seed: u32, walls: &[u64]| -> Vec<(u64, u64, u32)> {
            let cfg = softpanel::PanelCfg { mode: softpanel::MODE_DETERMINISTIC, seed, ..softpanel::PanelCfg::DEFAULT };
            let mut p = softpanel::SoftPanel::new(cfg, 60);
            walls
                .iter()
                .map(|&w| {
                    let t = p.on_point(w).unwrap();
                    (t.seq, t.ts_ns, t.refresh_ns)
                })
                .collect()
        };
        let a = run(42, &[0, 5, 999, 123_456]);
        let b = run(42, &[7_777_777, 3, 80, 1_000_000_000]);
        assert_eq!(a, b, "同 seed 异墙钟 → 必位元相等");
        // 序列钉板：t0 = 1e9 + seed·6700417、间距恰一周期。
        assert_eq!(a[0].1, 1_000_000_000u64 + 42 * 6_700_417);
        assert!(a.windows(2).all(|w| w[1].1 - w[0].1 == 16_666_667));
        // 异 seed → 异钟基（非巧合等序）。
        assert_ne!(run(43, &[0])[0].1, a[0].1);
        // DET 关追赶。
        let p = softpanel::SoftPanel::new(
            softpanel::PanelCfg { mode: softpanel::MODE_DETERMINISTIC, ..softpanel::PanelCfg::DEFAULT },
            60,
        );
        assert!(!p.catchup());
    }

    #[test]
    fn softpanel_switch_two_frame_window() {
        // 受理 → 第 1 拍旧节拍、第 2 拍 = 生效拍（ts 旧钟、refresh 新周期、
        // ACK 出席）、第 3 拍起新节拍。
        let mut p = softpanel::SoftPanel::new(softpanel::PanelCfg::DEFAULT, 60);
        assert_eq!(p.request_refresh(120), Some(()));
        let t1 = p.on_point(10_000_000_000).unwrap();
        assert_eq!((t1.refresh_ns, p.hz()), (16_666_667, 60));
        assert_eq!(p.last_ack(), None);
        let t2 = p.on_point(10_016_666_667).unwrap();
        assert_eq!(t2.refresh_ns, 8_333_333);
        let ack = p.last_ack().unwrap();
        assert_eq!((ack.effective_ns, ack.new_refresh_ns), (t2.ts_ns, 8_333_333));
        let t3 = p.on_point(10_033_333_334).unwrap();
        assert_eq!(t3.refresh_ns, 8_333_333);
        // Tiered 表外拒（档位成员制）；零档/同档/在途重复拒。
        let mut q = softpanel::SoftPanel::new(softpanel::PanelCfg::DEFAULT, 60);
        assert_eq!(q.request_refresh(77), None);
        assert_eq!(q.request_refresh(0), None);
        assert_eq!(q.request_refresh(60), None);
        assert_eq!(q.request_refresh(120), Some(()));
        assert_eq!(q.request_refresh(30), None, "在途重复请求应拒");
        // FreeRange：表外受理（钳制量化——500 → 480）。
        let mut f = softpanel::SoftPanel::new(
            softpanel::PanelCfg { model: RATE_MODEL_FREERANGE, ..softpanel::PanelCfg::DEFAULT },
            60,
        );
        assert_eq!(f.request_refresh(500), Some(()));
        f.on_point(1).unwrap();
        let t = f.on_point(2).unwrap();
        assert_eq!((t.refresh_ns, f.hz()), (2_083_333, 480));
    }

    #[test]
    fn softpanel_switch_inflight_faster_preempts() {
        // 在途抢占方向性（run7 k6-p6f arb1 回归钉）：未落地的降档可被
        // 「更快」请求换目标重开 2 帧生效窗（输入 boost 抢占正要睡的
        // 面板）；同速在途重复仍拒；更慢打断由上测 30-撞-在途-120 钉。
        let mut p = softpanel::SoftPanel::new(softpanel::PanelCfg::DEFAULT, 60);
        assert_eq!(p.request_refresh(30), Some(())); // 在途降档 60→30
        assert_eq!(p.request_refresh(30), None, "同速在途重复仍拒");
        assert_eq!(p.request_refresh(120), Some(()), "更快抢占在途降档");
        // 抢占后生效窗重开：第 1 拍旧钟、第 2 拍生效（120Hz）。
        let t1 = p.on_point(10_000_000_000).unwrap();
        assert_eq!(t1.refresh_ns, 16_666_667);
        let t2 = p.on_point(10_016_666_667).unwrap();
        assert_eq!((t2.refresh_ns, p.hz()), (8_333_333, 120));
    }

    #[test]
    fn softpanel_switch_inflight_slower_cancelled() {
        // 面板现行 120、降到 60 的切档在途、再请求 120：请求与面板现行周期相同，
        // 是「撤回在途的降档」——放行。撤回之后没有在途，也就没有生效拍：此后的拍点
        // 一个不丢（切档丢帧窗不重开）、last_ack 仍是空、DET 的钟不重锚。此前它落到
        // 同档检查上被拒，仲裁核与面板失步一秒半（脉冲落在降档在途窗里）。FREE 与 DET
        // 都走，切档丢帧旋钮开着：撤回若重开两拍窗，空提交那一拍起会丢两拍。
        for det in [false, true] {
            let c = softpanel::PanelCfg {
                mode: if det { softpanel::MODE_DETERMINISTIC } else { softpanel::MODE_FREE },
                sw_drop: 2,
                ..softpanel::PanelCfg::DEFAULT
            };
            let mut p = softpanel::SoftPanel::new(c, 120);
            assert_eq!(p.request_refresh(60), Some(()), "在途降档 120→60");
            assert_eq!(p.request_refresh(120), Some(()), "撤回在途的降档：与现行周期相同也放行");
            assert_eq!(p.last_ack(), None, "撤回没有生效拍");
            let t0 = p.on_point(10_000_000_000).unwrap();
            let t1 = p.on_point(10_008_333_333).unwrap();
            let t2 = p.on_point(10_016_666_666).unwrap();
            let t3 = p.on_point(10_025_000_000).unwrap();
            assert_eq!(
                (t0.refresh_ns, t1.refresh_ns, t2.refresh_ns, t3.refresh_ns, p.hz(), p.period_ns()),
                (8_333_333, 8_333_333, 8_333_333, 8_333_333, 120, 8_333_333),
                "撤回之后档没动，拍点都在"
            );
            assert_eq!(p.last_ack(), None, "撤回之后没有空提交");
            for (a, b) in [(t0, t1), (t1, t2), (t2, t3)] {
                // DET 的虚拟钟每拍走一个周期（8_333_333）；FREE 腿的标称点是手填的，末一段差
                // 一纳秒。两腿的拍距都落在这两个值之间。
                assert!((8_333_333..=8_333_334).contains(&(b.ts_ns - a.ts_ns)), "ts 链不断：{} 到 {}", a.ts_ns, b.ts_ns);
            }
        }
        // 自由量程、从逐帧形态的拍点入口 `on_scan` 进（`per_frame` 位软面板只上报不分支，
        // FREE 态下 `on_scan` 与 `on_point` 同尾——这一腿是入口与量程两面的冒烟，不是逐帧
        // 形态本身；逐帧形态的实抓在 k6-p6f 那一靴）：同一件事再走一遍。
        let c = softpanel::PanelCfg { model: RATE_MODEL_FREERANGE, ..softpanel::PanelCfg::DEFAULT };
        let mut p = softpanel::SoftPanel::new(c, 120);
        assert_eq!(p.request_refresh(60), Some(()), "逐帧：在途降档 120→60");
        assert_eq!(p.request_refresh(120), Some(()), "逐帧：撤回在途的降档");
        assert_eq!(p.pending_hz(), None, "撤回之后没有在途");
        let t0 = p.on_scan(10_000_000_000).unwrap();
        let t1 = p.on_scan(11_000_000_000).unwrap();
        let t2 = p.on_scan(12_000_000_000).unwrap();
        assert_eq!(
            (t0.refresh_ns, t1.refresh_ns, t2.refresh_ns, p.hz(), p.last_ack()),
            (8_333_333, 8_333_333, 8_333_333, 120, None),
            "逐帧：撤回之后档没动，没有生效拍"
        );
        let mut p = softpanel::SoftPanel::new(softpanel::PanelCfg::DEFAULT, 120);
        p.request_refresh(60);
        p.request_refresh(120);
        // 撤回之后没有在途：同档请求照旧拒；更慢的降档当即受理，不必等窗走完。
        assert_eq!(p.request_refresh(120), None, "没有在途可撤时同档照旧拒");
        assert_eq!(p.request_refresh(60), Some(()), "撤回之后降档当即受理");
        assert_eq!(p.request_refresh(30), None, "更慢打断不了在途的 60");
        assert_eq!(p.request_refresh(60), None, "同速在途重复仍拒");
        p.on_point(10_000_000_000).unwrap();
        let t = p.on_point(10_008_333_333).unwrap();
        assert_eq!((t.refresh_ns, p.hz()), (16_666_667, 60), "降档照常两拍生效");
    }

    #[test]
    fn softpanel_switch_inflight_faster_cancelled() {
        // 反过来的一形：面板现行 60、升到 120 的切档在途、再请求 60。请求与面板现行周期
        // 相同就是撤回在途的升档——放行，面板停在 60。此前它按「在途更快」被拒，等在途
        // 的升档落地，面板是 120、调用方记的是 60。FREE 与 DET 都走。
        let p60 = softpanel::period_of(60);
        for det in [false, true] {
            let c = softpanel::PanelCfg {
                mode: if det { softpanel::MODE_DETERMINISTIC } else { softpanel::MODE_FREE },
                ..softpanel::PanelCfg::DEFAULT
            };
            let mut p = softpanel::SoftPanel::new(c, 60);
            assert_eq!(p.request_refresh(120), Some(()), "在途升档 60→120");
            p.on_point(10_000_000_000).unwrap();
            assert_eq!(p.request_refresh(60), Some(()), "撤回在途的升档：与现行周期相同也放行");
            let t1 = p.on_point(10_000_000_000 + p60).unwrap();
            let t2 = p.on_point(10_000_000_000 + 2 * p60).unwrap();
            let t3 = p.on_point(10_000_000_000 + 3 * p60).unwrap();
            assert_eq!(
                (t1.refresh_ns, t2.refresh_ns, t3.refresh_ns, p.hz()),
                (p60 as u32, p60 as u32, p60 as u32, 60),
                "撤回之后档没动"
            );
            assert_eq!(p.last_ack(), None, "撤回没有生效拍");
            assert_eq!(p.request_refresh(120), Some(()), "撤回之后升档当即受理");
            p.on_point(10_000_000_000 + 4 * p60).unwrap();
            let t5 = p.on_point(10_000_000_000 + 5 * p60).unwrap();
            assert_eq!((t5.refresh_ns, p.hz()), (8_333_333, 120), "升档照常两拍生效");
        }
    }

    /// 照 guifbd `arb_exec` 的执行序走第三形：降档在途时又提交了一个更慢的降档，请求
    /// 被拒。被拒之后裁决档要对到面板的去向（在途的那一档），不是它的现行档——对到
    /// 现行档的话，在途落地之后裁决与面板就对不上，这期间的输入脉冲是空操作，要等下一次
    /// 裁决才对得上。FREE 与 DET 两种面板形态都走。
    #[test]
    fn arb_exec_seq_rejected_while_inflight_resyncs_to_inflight() {
        fn exec(a: &mut Arbiter, p: &mut softpanel::SoftPanel, d: Decision) {
            if let Decision::Switch { hz, .. } = d {
                if p.request_refresh(hz).is_none() {
                    a.on_switch_rejected(p.pending_hz().unwrap_or(p.hz()));
                }
            }
        }
        for det in [false, true] {
            let c = if det {
                softpanel::PanelCfg { mode: softpanel::MODE_DETERMINISTIC, ..softpanel::PanelCfg::DEFAULT }
            } else {
                softpanel::PanelCfg::DEFAULT
            };
            let mut a = Arbiter::new(&c, 120);
            let mut p = softpanel::SoftPanel::new(c, 120);
            // Interactive 票：降到 60。先落降档驻留的锚，一秒后提交，在途。
            a.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 60));
            let d = a.on_time(1_000_000_000, false);
            assert_eq!(d, Decision::Switch { hz: 60, src: Src::Dwell });
            exec(&mut a, &mut p, d);
            assert_eq!((a.hz(), p.hz(), p.pending_hz()), (60, 120, Some(60)), "降档提交：在途 60");
            // 两拍之内换了 Maintenance 票：目标 30，驻留满后提交，比在途的 60 更慢——被拒。
            // 逐帧形态两拍的在途窗约两秒，一秒的驻留满得了；周期形态拍点八到十七毫秒一拍，
            // 这一形到不了，所以这里不推拍点。
            a.on_vote(1_000_000_001, false, bal(Intent::Maintenance as u8, 0, 0, 0));
            let d = a.on_time(2_000_000_001, false);
            assert_eq!(d, Decision::Switch { hz: 30, src: Src::Dwell });
            exec(&mut a, &mut p, d);
            assert_eq!((a.hz(), p.hz(), p.pending_hz()), (60, 120, Some(60)), "被拒：裁决档对到在途的 60，不是现行的 120");
            // 在途落地：两者都在 60（对到现行档的话这里裁决 120、面板 60）。
            p.on_point(10_000_000_000).unwrap();
            let tick = p.on_point(10_016_666_667).unwrap();
            assert_eq!((tick.refresh_ns, p.hz(), a.hz()), (16_666_667, 60, 60), "在途落地之后对得上");
            // 落地之后来了输入脉冲：照常起臂（裁决是 120 的话它是空操作）。
            let d = a.on_input_pulse(2_000_000_002, false);
            assert_eq!(d, Decision::Switch { hz: 120, src: Src::Boost });
            exec(&mut a, &mut p, d);
            assert_eq!((a.hz(), p.hz(), p.pending_hz()), (120, 60, Some(120)), "升档提交：在途 120");
            p.on_point(10_033_333_334).unwrap();
            let tick = p.on_point(10_041_666_667).unwrap();
            assert_eq!((tick.refresh_ns, p.hz(), a.hz()), (8_333_333, 120, 120), "两拍后两者都在 120");
        }
    }

    /// 照 guifbd `arb_exec` 的执行序（Switch → `request_refresh`，被拒就把裁决档对到
    /// 面板的去向）走一遍：降档提交在途时来了一个输入脉冲。升档请求必须受理，
    /// 裁决档与面板生效档才对得上。FREE 与 DET 两种面板形态都走。
    #[test]
    fn arb_exec_seq_pulse_during_dwell_inflight_stays_in_sync() {
        fn exec(a: &mut Arbiter, p: &mut softpanel::SoftPanel, d: Decision) {
            if let Decision::Switch { hz, .. } = d {
                if p.request_refresh(hz).is_none() {
                    a.on_switch_rejected(p.pending_hz().unwrap_or(p.hz()));
                }
            }
        }
        fn cfg(det: bool) -> softpanel::PanelCfg {
            if det {
                softpanel::PanelCfg { mode: softpanel::MODE_DETERMINISTIC, ..softpanel::PanelCfg::DEFAULT }
            } else {
                softpanel::PanelCfg::DEFAULT
            }
        }
        for det in [false, true] {
            let c = cfg(det);
            let mut a = Arbiter::new(&c, 60);
            let mut p = softpanel::SoftPanel::new(c, 60);
            let mut t = 10_000_000_000u64;
            let d = a.on_input_pulse(t, false);
            exec(&mut a, &mut p, d);
            assert_eq!((a.hz(), p.hz()), (120, 60), "升档提交：裁决 120、生效要等两拍");
            p.on_point(t).unwrap();
            t += 16_666_667;
            let tick = p.on_point(t).unwrap();
            assert_eq!((tick.refresh_ns, p.hz(), a.hz()), (8_333_333, 120, 120), "第 2 拍生效");
            // 加速窗到期（500ms）加降档驻留（1s）：降档提交，在途。窗到期后的第一次醒
            // 只落降档驻留的锚，一秒后再醒才提交。
            t += 2_000_000_000;
            let d = a.on_time(t, false);
            assert_eq!(d, Decision::Stay, "窗到期后的第一次醒只落锚");
            t += 1_000_000_000;
            let d = a.on_time(t, false);
            exec(&mut a, &mut p, d);
            assert_eq!((a.hz(), p.hz()), (60, 120), "降档提交：裁决 60、生效还是 120");
            // 就在这两拍之内来了一个输入脉冲。
            let d = a.on_input_pulse(t + 1, false);
            exec(&mut a, &mut p, d);
            assert_eq!(a.hz(), 120, "升档请求受理，裁决档没被写回");
            p.on_point(t).unwrap();
            t += 16_666_667;
            let tick = p.on_point(t).unwrap();
            assert_eq!((tick.refresh_ns, p.hz(), a.hz()), (8_333_333, 120, 120), "两拍后两者都在 120");
            // 没有新脉冲时的降档照旧：窗走完、落锚、一秒后提交，两拍后生效。
            t += 2_000_000_000;
            let d = a.on_time(t, false);
            assert_eq!(d, Decision::Stay, "只落锚");
            t += 1_000_000_000;
            let d = a.on_time(t, false);
            exec(&mut a, &mut p, d);
            assert_eq!((a.hz(), p.hz()), (60, 120), "降档提交");
            p.on_point(t).unwrap();
            t += 16_666_667;
            let tick = p.on_point(t).unwrap();
            assert_eq!((tick.refresh_ns, p.hz(), a.hz()), (16_666_667, 60, 60));
        }
    }

    /// 探针那一颗牙的根据：一次受理的切档，第 2 个拍点的应答里 refresh 就是新周期
    ///（第 1 个拍点还是旧钟）。FREE 与 DET 都走；gfxdemo 的 arb1 段第二个等拍的应答
    /// 读的就是这个周期（上界是一个请求往返，见那段注释）。
    #[test]
    fn softpanel_second_tick_reports_new_refresh() {
        for det in [false, true] {
            let c = if det {
                softpanel::PanelCfg { mode: softpanel::MODE_DETERMINISTIC, ..softpanel::PanelCfg::DEFAULT }
            } else {
                softpanel::PanelCfg::DEFAULT
            };
            let mut p = softpanel::SoftPanel::new(c, 60);
            assert_eq!(p.request_refresh(120), Some(()));
            let t1 = p.on_point(10_000_000_000).unwrap();
            assert_eq!((t1.refresh_ns, p.hz()), (16_666_667, 60), "第 1 拍报旧周期");
            let t2 = p.on_point(10_016_666_667).unwrap();
            assert_eq!((t2.refresh_ns, p.hz()), (8_333_333, 120), "第 2 拍报新周期");
        }
    }

    #[test]
    fn softpanel_fault_knobs() {
        // drop=1000‰ → 全丢（seq 仍消耗——面板拍点在、事件不投递）。
        let cfg = softpanel::PanelCfg { drop_permille: 1000, ..softpanel::PanelCfg::DEFAULT };
        let mut p = softpanel::SoftPanel::new(cfg, 60);
        for i in 1..=3u64 {
            let t = p.on_point(i);
            assert_eq!(t, None);
        }
        // drop 后投递面 seq 单调且见跳号（诚实丢帧信号）。
        let cfg = softpanel::PanelCfg { drop_permille: 500, seed: 7, ..softpanel::PanelCfg::DEFAULT };
        let mut p = softpanel::SoftPanel::new(cfg, 60);
        let seqs: Vec<u64> = (0..200u64).filter_map(|i| p.on_point(i).map(|t| t.seq)).collect();
        assert!(!seqs.is_empty() && seqs.windows(2).all(|w| w[1] > w[0]));
        assert!(seqs.len() < 200, "drop=500‰ 200 拍全过 = LCG 未生效");
        assert!(seqs.windows(2).any(|w| w[1] - w[0] > 1), "无跳号 = 丢帧未耗 seq");
        // jitter：|ts - nominal| ≤ 幅度；同输入序列 → 位元相等。
        let cfg = softpanel::PanelCfg { jitter_ns: 1000, seed: 9, ..softpanel::PanelCfg::DEFAULT };
        let mut p = softpanel::SoftPanel::new(cfg, 60);
        let mut snaps = Vec::new();
        for i in 0..50u64 {
            let nom = 1_000_000_000 + i * 16_666_667;
            let t = p.on_point(nom).unwrap();
            let delta = (t.ts_ns as i64 - nom as i64).abs();
            assert!(delta <= 1000, "jitter 越幅 @{i}: {delta}");
            snaps.push(t);
        }
        let mut p2 = softpanel::SoftPanel::new(cfg, 60);
        for (i, s) in snaps.iter().enumerate() {
            let nom = 1_000_000_000 + i as u64 * 16_666_667;
            assert_eq!(p2.on_point(nom).unwrap(), *s, "jitter 序列不确定 @{i}");
        }
        // sw_drop：切档生效拍起丢 N 拍，恢复后 seq 连续于全点序。
        let cfg = softpanel::PanelCfg { sw_drop: 2, ..softpanel::PanelCfg::DEFAULT };
        let mut p = softpanel::SoftPanel::new(cfg, 60);
        p.request_refresh(120).unwrap();
        p.on_point(1).unwrap(); // 旧节拍拍
        assert!(p.on_point(2).is_none()); // 生效拍丢 1/2
        assert!(p.on_point(3).is_none()); // 丢 2/2
        let t = p.on_point(4).unwrap(); // 恢复投递（新节拍）
        assert_eq!((t.seq, t.refresh_ns), (4, 8_333_333));
    }

    // ===== 5. 前向兼容锚：保留位解析侧恒不校验 =====

    #[test]
    fn reserved_fields_forward_compat_anchors() {
        // 头 a/b/r（GETINFO 无参 → 全保留）：塞 0xEE 仍解析。
        assert_eq!(
            parse_present_req(&[OP_GETINFO, 0xEE, 0xEE, 0xEE]),
            Some(PresentReq::Getinfo)
        );
        // SUBMIT 头 r（off 1）与 r16（off 14/15）。
        let mut buf = [0u8; PRESENT_REQ_MAX];
        let req = submit_req(1, 0);
        let n = encode_present_req(&mut buf, &req).unwrap();
        buf[1] = 0xEE;
        buf[14] = 0xEE;
        buf[15] = 0xEE;
        assert_eq!(parse_present_req(&buf[..n]), Some(req));
        // PointerEvent rsv（off 6/7、31）。
        let ev = sample_ev(1, 9);
        let mut b2 = [0u8; INPUT_EVT_MAX_LEN];
        let m = encode_pointer_event(&mut b2, &ev).unwrap();
        b2[6] = 0xEE;
        b2[7] = 0xEE;
        b2[31] = 0xEE;
        assert_eq!(parse_pointer_event(&b2[..m]), Some(ev));
        // GETINFO 应答保留区（off 4..8、21、22..24）。
        let rep = GetinfoRep {
            version_present: 1,
            version_input: 1,
            version_hdi: 1,
            format_bits: FMT_XRGB8888,
            display_w: 800,
            display_h: 600,
            max_credits: 2,
        };
        let mut b3 = [0u8; PRESENT_REP_MAX];
        encode_getinfo_rep(&mut b3, &rep);
        for i in 4..8 {
            b3[i] = 0xFF;
        }
        b3[21] = 0xFF;
        b3[22] = 0xFF;
        b3[23] = 0xFF;
        assert_eq!(parse_getinfo_rep(&b3), Some(rep));
        // FRAME_CALLBACK 应答 r（off 3）。
        let fr = FrameDoneRep {
            status: FRAME_PRESENTED,
            credits: 1,
            present_seq: 5,
            presented_ns: 6,
        };
        let mut b4 = [0u8; 16];
        encode_frame_done_rep(&mut b4, &fr);
        b4[3] = 0xEE;
        assert_eq!(parse_frame_done_rep(&b4), Some(fr));
    }

    #[test]
    fn submit_ack_wire_golden() {
        // SUBMIT 应答黄金字节（8B 定长）。
        let mut buf = [0u8; 8];
        let n = encode_submit_ack(&mut buf, 0x0102_0304);
        assert_eq!(n, 8);
        assert_eq!(&buf[..n], &[0, 0, 0, 0, 0x04, 0x03, 0x02, 0x01][..]);
    }

    // ===== 6. wm 域（GUI-5——13 条 wire 义务 + wm_hit_test 五组）=====

    /// 测试样本快照（count 项，每项字段相异值随 i 递变防互换静绿——版本
    /// 三元组 (1,2,3) 先例同纪律）。
    fn wm_snap_sample(count: usize) -> WmSnapshot {
        let mut entries = [WmEntry {
            id: 0,
            parent: 0,
            group: 0,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            layer: 0,
            z: 0,
            flags: 0,
        }; WM_WINDOWS_MAX];
        for (i, e) in entries.iter_mut().enumerate().take(count) {
            *e = WmEntry {
                id: 0x10 + i as u16,
                parent: 0x20 + i as u16,
                group: i as u8,
                x: (100 + i) as u16,
                y: (200 + i) as u16,
                w: (50 + i) as u16,
                h: (60 + i) as u16,
                layer: WM_LAYER_APP,
                z: i as u8,
                flags: WM_WIN_F_VISIBLE,
            };
        }
        WmSnapshot {
            layout: WmLayout::Fullscreen,
            version: 0x0A00_0001,
            disp_w: 800,
            disp_h: 600,
            entries,
            count,
        }
    }

    #[test]
    fn wm_all_ops_roundtrip() {
        let mut buf = [0u8; WM_REP_MAX];
        // GETINFO req / rep。
        let n = encode_wm_getinfo_req(&mut buf);
        assert_eq!(n, 4);
        assert_eq!(parse_wm_getinfo_req(&buf[..n]), Some(()));
        let gi = WmGetinfoRep {
            version_wm: VER_WM,
            windows_max: 15,
            disp_w: 800,
            disp_h: 600,
        };
        let n = encode_wm_getinfo_rep(&mut buf, &gi);
        assert_eq!(n, 12);
        assert_eq!(parse_wm_getinfo_rep(&buf[..n]), Some(gi));
        // CREATE req（相异值）/ ack。
        let cr = WmCreateReq {
            layer: WM_LAYER_SYSTEM,
            flags: WM_CREATE_F_AVOID_SYS,
            parent: 3,
            group: 4,
            x: 5,
            y: 6,
            w: 7,
            h: 8,
        };
        let n = encode_wm_create_req(&mut buf, &cr).unwrap();
        assert_eq!(n, 16);
        assert_eq!(parse_wm_create_req(&buf[..n]), Some(cr));
        let n = encode_wm_create_ack(&mut buf, 0x1234);
        assert_eq!(n, 8);
        assert_eq!(parse_wm_create_ack(&buf[..n]), Some(0x1234));
        // DESTROY req。
        let n = encode_wm_destroy_req(&mut buf, 0x5678);
        assert_eq!(n, 8);
        assert_eq!(parse_wm_destroy_req(&buf[..n]), Some(0x5678));
        // SET req：全 mask 相异值 + masked-out 槽照编照收（仅 Z 位——几何/
        // vis 槽携带值无语义原样往返，禁偷清零）。
        let sr = WmSetReq {
            mask: WM_SET_F_GEOM | WM_SET_F_VIS | WM_SET_F_Z,
            window_id: 9,
            x: 10,
            y: 11,
            w: 12,
            h: 13,
            vis: WM_VIS_SHOW,
            z: 14,
        };
        let n = encode_wm_set_req(&mut buf, &sr).unwrap();
        assert_eq!(n, 20);
        assert_eq!(parse_wm_set_req(&buf[..n]), Some(sr));
        let partial = WmSetReq {
            mask: WM_SET_F_Z,
            window_id: 2,
            x: 0xFFFF,
            y: 0xFFFF,
            w: 0xFFFF,
            h: 0xFFFF,
            vis: WM_VIS_SHOW,
            z: 0xAB,
        };
        let n = encode_wm_set_req(&mut buf, &partial).unwrap();
        assert_eq!(parse_wm_set_req(&buf[..n]), Some(partial));
        // TABLE_GET req / TABLE_WAIT req（0 与顶格 last_seen——纪元回退角
        // 由消费侧兜底，wire 层任意 u32 合法）。
        let n = encode_wm_table_get_req(&mut buf);
        assert_eq!(n, 4);
        assert_eq!(parse_wm_table_get_req(&buf[..n]), Some(()));
        for ls in [0u32, 0x0A00_0001, u32::MAX] {
            let n = encode_wm_table_wait_req(&mut buf, ls);
            assert_eq!(n, 8);
            assert_eq!(parse_wm_table_wait_req(&buf[..n]), Some(ls));
        }
        // 快照应答（TABLE_GET/TABLE_WAIT 共用）。
        let snap = wm_snap_sample(2);
        let n = encode_wm_snapshot_rep(&mut buf, &snap).unwrap();
        assert_eq!(n, 12 + 2 * 16);
        assert_eq!(parse_wm_snapshot_rep(&buf[..n]).unwrap().ok().unwrap(), snap);
        // DESTROY/SET 成功应答 = 1B status 面（第十组，复用）。
        let n = encode_status_rep(&mut buf, ST_OK);
        assert_eq!(parse_status_rep(&buf[..n]), Some(ST_OK));
    }

    #[test]
    fn wm_wire_golden() {
        // 黄金字节钉板（改布局 = 此测必炸——C-2a 纪律）。全帧 LE。
        let mut buf = [0u8; WM_REP_MAX];
        // GETINFO rep 12B。
        let gi = WmGetinfoRep {
            version_wm: 1,
            windows_max: 15,
            disp_w: 800,
            disp_h: 600,
        };
        let n = encode_wm_getinfo_rep(&mut buf, &gi);
        assert_eq!(n, 12);
        assert_eq!(
            &buf[..n],
            &[0, 1, 15, 0, 0x20, 0x03, 0x58, 0x02, 0, 0, 0, 0][..]
        );
        // GETINFO req 4B。
        let n = encode_wm_getinfo_req(&mut buf);
        assert_eq!(&buf[..n], &[0x60, 0, 0, 0][..]);
        // CREATE req 16B。
        let cr = WmCreateReq {
            layer: 1,
            flags: 1,
            parent: 3,
            group: 4,
            x: 5,
            y: 6,
            w: 7,
            h: 8,
        };
        let n = encode_wm_create_req(&mut buf, &cr).unwrap();
        assert_eq!(n, 16);
        assert_eq!(
            &buf[..n],
            &[0x61, 1, 1, 0, 3, 0, 4, 0, 5, 0, 6, 0, 7, 0, 8, 0][..]
        );
        // CREATE ack 8B。
        let n = encode_wm_create_ack(&mut buf, 0x1234);
        assert_eq!(&buf[..n], &[0, 0, 0, 0, 0x34, 0x12, 0, 0][..]);
        // DESTROY req 8B。
        let n = encode_wm_destroy_req(&mut buf, 0x5678);
        assert_eq!(&buf[..n], &[0x62, 0, 0, 0, 0x78, 0x56, 0, 0][..]);
        // SET req 20B。
        let sr = WmSetReq {
            mask: 7,
            window_id: 9,
            x: 10,
            y: 11,
            w: 12,
            h: 13,
            vis: 1,
            z: 14,
        };
        let n = encode_wm_set_req(&mut buf, &sr).unwrap();
        assert_eq!(n, 20);
        assert_eq!(
            &buf[..n],
            &[0x63, 7, 0, 0, 9, 0, 0, 0, 10, 0, 11, 0, 12, 0, 13, 0, 1, 14, 0, 0][..]
        );
        // TABLE_GET req 4B / TABLE_WAIT req 8B。
        let n = encode_wm_table_get_req(&mut buf);
        assert_eq!(&buf[..n], &[0x64, 0, 0, 0][..]);
        let n = encode_wm_table_wait_req(&mut buf, 0x0102_0304);
        assert_eq!(&buf[..n], &[0x65, 0, 0, 0, 0x04, 0x03, 0x02, 0x01][..]);
        // LE 钉板：TABLE_WAIT last_seen 首字节 = 最低位字节。
        assert_eq!(buf[4], 0x04);
        // 快照 1 项 = 12B 头 + 16B 表项。
        let snap = wm_snap_sample(1);
        let n = encode_wm_snapshot_rep(&mut buf, &snap).unwrap();
        assert_eq!(n, 28);
        assert_eq!(
            &buf[..n],
            &[
                0, 1, 0, 0, // 头：st/count/r16
                0x01, 0, 0, 0x0A, // version 0x0A000001 LE
                0x20, 0x03, 0x58, 0x02, // disp_w/disp_h
                0x10, 0, 0x20, 0, 0, // 表项：id/parent/group
                0x64, 0, 0xC8, 0, 0x32, 0, 0x3C, 0, // x/y/w/h
                0, 0, 1, // layer/z/flags
            ][..]
        );
        // LE 钉板：version 首字节 = 最低位字节（counter 段）。
        assert_eq!(buf[4], 0x01);
        assert_eq!(buf[7], 0x0A);
        // ATTACH req 1B（K1 per-app 通道——随行恰 1 面在 wmd 分发层执法）。
        let n = encode_wm_attach_req(&mut buf);
        assert_eq!(&buf[..n], &[0x69][..]);
        // DETACH req 5B（srv_handle u32 LE）。
        let n = encode_wm_detach_req(&mut buf, 0x0102_0304);
        assert_eq!(&buf[..n], &[0x6A, 0x04, 0x03, 0x02, 0x01][..]);
        // LE 钉板：srv_handle 首字节 = 最低位字节。
        assert_eq!(buf[1], 0x04);
        // 帧型带隔离核证（K1 §1.1）：0x69/0x6A 与 0x90 族事件帧带外双向
        // 互不认领（新 codec 拒事件帧首字节；parse_wm_evt 拒两新 op）。
        assert_eq!(parse_wm_attach_req(&[WM_EVT_TABLE, 0, 0, 0, 0]), None);
        assert_eq!(parse_wm_detach_req(&[WM_EVT_BACK, 0, 0, 0]), None);
        assert_eq!(parse_wm_evt(&[OP_WM_ATTACH]), None);
        assert_eq!(parse_wm_evt(&[OP_WM_DETACH, 0, 0, 0, 0]), None);
    }

    #[test]
    fn wm_truncation_and_trailing_rejects() {
        // 定长帧截断每切点全拒 + 尾随拒（count 在头内——快照短前缀不构成
        // 合法小帧）。
        let mut buf = [0u8; WM_REP_MAX];
        let mut frames: Vec<Vec<u8>> = Vec::new();
        let n = encode_wm_getinfo_req(&mut buf);
        frames.push(buf[..n].to_vec());
        let n = encode_wm_getinfo_rep(
            &mut buf,
            &WmGetinfoRep { version_wm: 1, windows_max: 15, disp_w: 800, disp_h: 600 },
        );
        frames.push(buf[..n].to_vec());
        let n = encode_wm_create_req(
            &mut buf,
            &WmCreateReq {
                layer: WM_LAYER_APP,
                flags: 0,
                parent: 0,
                group: 0,
                x: 1,
                y: 2,
                w: 3,
                h: 4,
            },
        )
        .unwrap();
        frames.push(buf[..n].to_vec());
        let n = encode_wm_create_ack(&mut buf, 1);
        frames.push(buf[..n].to_vec());
        let n = encode_wm_destroy_req(&mut buf, 1);
        frames.push(buf[..n].to_vec());
        let n = encode_wm_set_req(
            &mut buf,
            &WmSetReq {
                mask: WM_SET_F_GEOM,
                window_id: 1,
                x: 1,
                y: 2,
                w: 3,
                h: 4,
                vis: WM_VIS_HIDE,
                z: 0,
            },
        )
        .unwrap();
        frames.push(buf[..n].to_vec());
        let n = encode_wm_table_get_req(&mut buf);
        frames.push(buf[..n].to_vec());
        let n = encode_wm_table_wait_req(&mut buf, 7);
        frames.push(buf[..n].to_vec());
        let n = encode_wm_snapshot_rep(&mut buf, &wm_snap_sample(1)).unwrap();
        frames.push(buf[..n].to_vec());
        let n = encode_wm_attach_req(&mut buf);
        frames.push(buf[..n].to_vec());
        let n = encode_wm_detach_req(&mut buf, 0x1234_5678);
        frames.push(buf[..n].to_vec());

        // 帧序号分派解析器（十一帧型 → 统一 Option<()> 拒面）。
        fn dispatch(fi: usize, b: &[u8]) -> Option<()> {
            match fi {
                0 => parse_wm_getinfo_req(b).map(|_| ()),
                1 => parse_wm_getinfo_rep(b).map(|_| ()),
                2 => parse_wm_create_req(b).map(|_| ()),
                3 => parse_wm_create_ack(b).map(|_| ()),
                4 => parse_wm_destroy_req(b).map(|_| ()),
                5 => parse_wm_set_req(b).map(|_| ()),
                6 => parse_wm_table_get_req(b).map(|_| ()),
                7 => parse_wm_table_wait_req(b).map(|_| ()),
                9 => parse_wm_attach_req(b).map(|_| ()),
                10 => parse_wm_detach_req(b).map(|_| ()),
                _ => match parse_wm_snapshot_rep(b) {
                    Some(Ok(_)) | Some(Err(_)) => Some(()),
                    None => None,
                },
            }
        }
        for (fi, frame) in frames.iter().enumerate() {
            for cut in 0..frame.len() {
                assert_eq!(dispatch(fi, &frame[..cut]), None, "帧 {fi} 截断 @{cut} 应拒");
            }
            let mut tail = frame.clone();
            tail.push(0xEE);
            assert_eq!(dispatch(fi, &tail), None, "帧 {fi} 尾随应拒");
        }
    }

    #[test]
    fn wm_value_domain_reject_matrix() {
        // 值域拒矩阵（编码 + 解析对称；相异野值防互换静绿）。
        let mut buf = [0u8; WM_REP_MAX];
        // CREATE：layer 野值 3（波3 收宽：SERVICE=2 入域，拒点移钉 3）/
        // flags 未知位 0x02。
        let good_create = WmCreateReq {
            layer: WM_LAYER_APP,
            flags: 0,
            parent: 3,
            group: 4,
            x: 5,
            y: 6,
            w: 7,
            h: 8,
        };
        let bad_layer = WmCreateReq { layer: 3, ..good_create };
        assert_eq!(encode_wm_create_req(&mut buf, &bad_layer), None);
        let mut f = [0u8; WM_CREATE_REQ_LEN];
        let _ = encode_wm_create_req(&mut f, &good_create).unwrap();
        f[1] = 3;
        assert_eq!(parse_wm_create_req(&f), None);
        let bad_flags = WmCreateReq { flags: WM_CREATE_F_AVOID_SYS | 0x10, ..good_create };
        assert_eq!(encode_wm_create_req(&mut buf, &bad_flags), None);
        let mut f = [0u8; WM_CREATE_REQ_LEN];
        let _ = encode_wm_create_req(&mut f, &good_create).unwrap();
        f[2] = 0x10;
        assert_eq!(parse_wm_create_req(&f), None);
        // SET：mask=0 / mask 未知位 0x08 / vis 野值 2（vis 无条件执法——
        // masked-out 也拒，Q18）。
        let good = WmSetReq {
            mask: WM_SET_F_GEOM,
            window_id: 1,
            x: 2,
            y: 3,
            w: 4,
            h: 5,
            vis: WM_VIS_HIDE,
            z: 6,
        };
        let n = encode_wm_set_req(&mut buf, &good).unwrap();
        let patches: [(usize, u8, &str); 3] = [
            (1, 0, "mask=0"),
            (1, 0x08, "mask 未知位"),
            (16, 2, "vis 野值"),
        ];
        for (off, val, why) in patches {
            let mut f = buf;
            f[off] = val;
            assert_eq!(parse_wm_set_req(&f[..n]), None, "{why} 解析应拒");
        }
        assert_eq!(encode_wm_set_req(&mut buf, &WmSetReq { mask: 0, ..good }), None);
        assert_eq!(
            encode_wm_set_req(&mut buf, &WmSetReq { mask: 0x08 | WM_SET_F_Z, ..good }),
            None
        );
        assert_eq!(encode_wm_set_req(&mut buf, &WmSetReq { vis: 2, ..good }), None);
        // 快照表项：layer 野值 3（波3 收宽同 CREATE）/ flags 未知位 0x40（off 头+15；
        // 0x08..0x20 自系统栏契约起是 EDGE_TO_EDGE/STATUS_DARK_INK/NAV_DARK_INK——
        // 未知位样本顺移到 bit 6，「未知位双侧拒」断言本身不变）。
        let n = encode_wm_snapshot_rep(&mut buf, &wm_snap_sample(1)).unwrap();
        let mut f = buf;
        f[WM_SNAP_HEAD + 13] = 3;
        assert_eq!(parse_wm_snapshot_rep(&f[..n]), None);
        let mut f = buf;
        f[WM_SNAP_HEAD + 15] = 0x40;
        assert_eq!(parse_wm_snapshot_rep(&f[..n]), None);
        let mut bad_snap = wm_snap_sample(1);
        bad_snap.entries[0].flags = WM_WIN_F_FOCUSED | 0x40;
        assert_eq!(encode_wm_snapshot_rep(&mut buf, &bad_snap), None);
        bad_snap.entries[0].layer = 3;
        assert_eq!(encode_wm_snapshot_rep(&mut buf, &bad_snap), None);
        // GETINFO rep：windows_max 越帽 16（解析面；编码面 assert 见
        // should_panic 测试）。
        let n = encode_wm_getinfo_rep(
            &mut buf,
            &WmGetinfoRep { version_wm: 1, windows_max: 15, disp_w: 800, disp_h: 600 },
        );
        let mut f = buf;
        f[2] = 16;
        assert_eq!(parse_wm_getinfo_rep(&f[..n]), None);
    }

    #[test]
    fn wm_cap_boundary_and_empty_table() {
        // 帽边界恰满：15 项 = 12 + 15×16 = WM_REP_MAX 顶格。
        let full = wm_snap_sample(WM_WINDOWS_MAX);
        let mut buf = [0u8; WM_REP_MAX];
        let n = encode_wm_snapshot_rep(&mut buf, &full).unwrap();
        assert_eq!(n, WM_REP_MAX);
        let got = parse_wm_snapshot_rep(&buf[..n]).unwrap().ok().unwrap();
        assert_eq!(got.count, WM_WINDOWS_MAX);
        assert_eq!(got.entries[WM_WINDOWS_MAX - 1], full.entries[WM_WINDOWS_MAX - 1]);
        // 越帽：16 项编码 None；count=16 解析 None（合成头）。
        let mut over = wm_snap_sample(WM_WINDOWS_MAX);
        over.count = WM_WINDOWS_MAX + 1;
        assert_eq!(encode_wm_snapshot_rep(&mut buf, &over), None);
        let mut f = buf;
        f[1] = WM_WINDOWS_MAX as u8 + 1;
        assert_eq!(parse_wm_snapshot_rep(&f[..n]), None);
        // count=0 = 合法空表钉（12B 头恰帧——区别于 INPUT_POLL count 0 拒：
        // 空批有 1B EAGAIN 替代形，窗口表空 = 真实初始态，Q15）。
        let empty = wm_snap_sample(0);
        let n = encode_wm_snapshot_rep(&mut buf, &empty).unwrap();
        assert_eq!(n, 12);
        let got = parse_wm_snapshot_rep(&buf[..n]).unwrap().ok().unwrap();
        assert_eq!(got.count, 0);
        assert_eq!(got, empty);
    }

    #[test]
    fn wm_snapshot_three_state_and_baking_line() {
        // 三态之一：合法 1B 错误应答（wmd 未上线/降级面）→ Err(st)。
        assert_eq!(parse_wm_snapshot_rep(&[ST_EAGAIN]), Some(Err(ST_EAGAIN)));
        assert_eq!(parse_wm_snapshot_rep(&[ST_BUSY]), Some(Err(ST_BUSY)));
        // 烘焙线：非 OK 携数据 = 畸形（None）。
        assert_eq!(parse_wm_snapshot_rep(&[ST_BAD, 0, 0, 0]), None);
        assert_eq!(parse_wm_snapshot_rep(&[ST_FULL, 0xEE]), None);
        // 未知 st / 1B OK 形（成功必携 12B 头）/ 空帧 → None。
        assert_eq!(parse_wm_snapshot_rep(&[ST_UNSUPPORTED + 1]), None);
        assert_eq!(parse_wm_snapshot_rep(&[ST_OK]), None);
        assert_eq!(parse_wm_snapshot_rep(&[]), None);
        // 头截断（2..12B OK 形非法）/ count=1 表项截断。
        assert_eq!(parse_wm_snapshot_rep(&[ST_OK, 0]), None);
        assert_eq!(parse_wm_snapshot_rep(&[ST_OK, 0, 0, 0]), None);
        assert_eq!(parse_wm_snapshot_rep(&[ST_OK, 1, 0, 0, 1]), None);
    }

    #[test]
    fn wm_reserved_wild_forward_compat() {
        // 保留位解析侧恒不校验（前向兼容锚——0xEE 塞槽仍解析）。
        let mut buf = [0u8; WM_REP_MAX];
        // GETINFO req r/r16。
        assert_eq!(parse_wm_getinfo_req(&[OP_WM_GETINFO, 0xEE, 0xEE, 0xEE]), Some(()));
        // TABLE_GET req r/r16。
        assert_eq!(parse_wm_table_get_req(&[OP_WM_TABLE_GET, 0xEE, 0xEE, 0xEE]), Some(()));
        // TABLE_WAIT req r/r16（off 1..4）。
        let n = encode_wm_table_wait_req(&mut buf, 5);
        buf[1] = 0xEE;
        buf[2] = 0xEE;
        buf[3] = 0xEE;
        assert_eq!(parse_wm_table_wait_req(&buf[..n]), Some(5));
        // CREATE req r（off 3/7）。
        let cr = WmCreateReq {
            layer: WM_LAYER_APP,
            flags: 0,
            parent: 1,
            group: 2,
            x: 3,
            y: 4,
            w: 5,
            h: 6,
        };
        let n = encode_wm_create_req(&mut buf, &cr).unwrap();
        buf[3] = 0xEE;
        buf[7] = 0xEE;
        assert_eq!(parse_wm_create_req(&buf[..n]), Some(cr));
        // SET req r16（off 2..4/6..8/18..20）。
        let sr = WmSetReq {
            mask: WM_SET_F_GEOM | WM_SET_F_Z,
            window_id: 1,
            x: 2,
            y: 3,
            w: 4,
            h: 5,
            vis: WM_VIS_SHOW,
            z: 6,
        };
        let n = encode_wm_set_req(&mut buf, &sr).unwrap();
        for i in [2usize, 3, 6, 7, 18, 19] {
            buf[i] = 0xEE;
        }
        assert_eq!(parse_wm_set_req(&buf[..n]), Some(sr));
        // GETINFO rep r（off 3）/ r u32（off 8..12）。
        let gi = WmGetinfoRep {
            version_wm: 1,
            windows_max: 15,
            disp_w: 800,
            disp_h: 600,
        };
        let n = encode_wm_getinfo_rep(&mut buf, &gi);
        buf[3] = 0xFF;
        for i in 8..12 {
            buf[i] = 0xFF;
        }
        assert_eq!(parse_wm_getinfo_rep(&buf[..n]), Some(gi));
        // CREATE ack r/r16（off 1..4、6..8）。
        let n = encode_wm_create_ack(&mut buf, 9);
        buf[1] = 0xEE;
        buf[6] = 0xEE;
        buf[7] = 0xEE;
        assert_eq!(parse_wm_create_ack(&buf[..n]), Some(9));
        // 快照头 r16（off 2..4）。
        let snap = wm_snap_sample(1);
        let n = encode_wm_snapshot_rep(&mut buf, &snap).unwrap();
        buf[2] = 0xEE;
        buf[3] = 0xEE;
        assert_eq!(
            parse_wm_snapshot_rep(&buf[..n]).unwrap().ok().unwrap(),
            snap
        );
    }

    #[test]
    fn wm_open_value_fields_not_rejected() {
        // 开放值域不拒：z/group/parent/version/last_seen 任意值合法帧（值域
        // 执法只钉钦定位域——SET mask 与 CREATE flags 的未知位拒是**值域面**
        // 非「未知位不拒」保留面，两纪律分立注记）。
        let mut buf = [0u8; WM_REP_MAX];
        let wild = WmSetReq {
            mask: WM_SET_F_Z,
            window_id: 0,
            x: 0xFFFF,
            y: 0xFFFF,
            w: 0xFFFF,
            h: 0xFFFF,
            vis: WM_VIS_HIDE,
            z: 0xFF,
        };
        let n = encode_wm_set_req(&mut buf, &wild).unwrap();
        assert_eq!(parse_wm_set_req(&buf[..n]), Some(wild));
        let wild_c = WmCreateReq {
            layer: WM_LAYER_APP,
            flags: 0,
            parent: 0xFFFF,
            group: 0xEE,
            x: 0xFFFF,
            y: 0xFFFF,
            w: 0xFFFF,
            h: 0xFFFF,
        };
        let n = encode_wm_create_req(&mut buf, &wild_c).unwrap();
        assert_eq!(parse_wm_create_req(&buf[..n]), Some(wild_c));
        // 快照 version 任意 u32（含 0——「恒 ≥1」是服务端不变量非 wire 执法，
        // Q3）；id=0 引用存在性归服务端 ST_NOENT 策略面（Q18 分工）。
        for v in [0u32, u32::MAX] {
            let mut s = wm_snap_sample(1);
            s.version = v;
            let n = encode_wm_snapshot_rep(&mut buf, &s).unwrap();
            assert_eq!(parse_wm_snapshot_rep(&buf[..n]).unwrap().ok().unwrap(), s);
        }
        let n = encode_wm_destroy_req(&mut buf, 0);
        assert_eq!(parse_wm_destroy_req(&buf[..n]), Some(0));
    }

    #[test]
    fn wm_wrong_op_confusion_rejects() {
        // 错 op 混淆拒：拿 0x01/0x20/0x40 投 wm 解析器必 None（0x60 带互斥，
        // Q1——结构性防错投）。
        assert_eq!(parse_wm_getinfo_req(&[OP_GETINFO, 0, 0, 0]), None);
        assert_eq!(parse_wm_getinfo_req(&[OP_INPUT_POLL, 0, 0, 0]), None);
        assert_eq!(parse_wm_table_get_req(&[OP_REG_VBLANK, 0, 0, 0]), None);
        for wrong in [OP_GETINFO, OP_INPUT_SUBSCRIBE, OP_COMMIT] {
            let mut f = [0u8; WM_CREATE_REQ_LEN];
            f[0] = wrong;
            assert_eq!(parse_wm_create_req(&f), None);
            let mut f = [0u8; WM_SET_REQ_LEN];
            f[0] = wrong;
            assert_eq!(parse_wm_set_req(&f), None);
            let mut f = [0u8; WM_TABLE_WAIT_REQ_LEN];
            f[0] = wrong;
            assert_eq!(parse_wm_table_wait_req(&f), None);
            let mut f = [0u8; WM_DESTROY_REQ_LEN];
            f[0] = wrong;
            assert_eq!(parse_wm_destroy_req(&f), None);
        }
        // 反向：wm op 投三既有域解析器必 None（既有面零改动的防错投证明）。
        assert_eq!(parse_present_req(&[OP_WM_CREATE, 0, 0, 0]), None);
        assert_eq!(parse_input_poll_req(&[OP_WM_TABLE_GET, 1, 0, 0]), None);
        assert_eq!(parse_reg_vblank_req(&[OP_WM_GETINFO, 0, 0, 0]), None);
        assert_eq!(parse_vblank_wait_req(&[OP_WM_SET, 0, 0, 0]), None);
    }

    #[test]
    #[should_panic(expected = "guiproto")]
    fn wm_encode_getinfo_rep_rejects_cap_overflow() {
        // assert 契约：windows_max 越帽 = 调用方程序员错，炸响不静默。
        let mut buf = [0u8; WM_GETINFO_REP_LEN];
        encode_wm_getinfo_rep(
            &mut buf,
            &WmGetinfoRep {
                version_wm: 1,
                windows_max: WM_WINDOWS_MAX as u8 + 1,
                disp_w: 800,
                disp_h: 600,
            },
        );
    }

    #[test]
    fn wm_encode_none_contract() {
        // None 契约（netdproto 同款——含空 out 切片，不截断不 panic）。
        let mut buf = [0u8; WM_REP_MAX];
        let cr = WmCreateReq {
            layer: WM_LAYER_APP,
            flags: 0,
            parent: 0,
            group: 0,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
        let sr = WmSetReq {
            mask: WM_SET_F_VIS,
            window_id: 1,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            vis: WM_VIS_SHOW,
            z: 0,
        };
        // 值域野值（已在 reject 矩阵钉过——此处 None 面）与 out 不足。
        assert_eq!(encode_wm_create_req(&mut buf, &cr), Some(16));
        assert_eq!(encode_wm_create_req(&mut [], &cr), None);
        assert_eq!(encode_wm_set_req(&mut [], &sr), None);
        let mut small = [0u8; 19];
        assert_eq!(encode_wm_set_req(&mut small, &sr), None);
        let snap = wm_snap_sample(1);
        assert_eq!(encode_wm_snapshot_rep(&mut [], &snap), None);
        let mut small = [0u8; 27];
        assert_eq!(encode_wm_snapshot_rep(&mut small, &snap), None);
    }

    #[test]
    fn wm_hit_test_groups() {
        // 组①空表 → None。
        assert_eq!(wm_hit_test(&[], 400, 300), None);
        let base = WmEntry {
            id: 7,
            parent: 0,
            group: 0,
            x: 100,
            y: 200,
            w: 50,
            h: 60,
            layer: WM_LAYER_APP,
            z: 0,
            flags: WM_WIN_F_VISIBLE,
        };
        // 组②表边界：半开 [x, x+w) × [y, y+h)——左/上界含、右/下界不含；
        // w=0/h=0 恒不中。
        let table = [base];
        assert_eq!(wm_hit_test(&table, 100, 200), Some(7)); // 左上角恰中
        assert_eq!(wm_hit_test(&table, 149, 259), Some(7)); // 右下内界
        assert_eq!(wm_hit_test(&table, 150, 250), None); // 右界外
        assert_eq!(wm_hit_test(&table, 140, 260), None); // 下界外
        assert_eq!(wm_hit_test(&table, 99, 250), None); // 左界外
        assert_eq!(wm_hit_test(&[WmEntry { w: 0, ..base }], 100, 200), None);
        assert_eq!(wm_hit_test(&[WmEntry { h: 0, ..base }], 100, 200), None);
        // 组③Z 遮盖：同层高 z 压低 z（表序无关）；系统层压应用层任意 z；
        // layer/z 双平局取表序靠前。
        let low = WmEntry { id: 1, x: 0, y: 0, w: 800, h: 600, z: 1, ..base };
        let high = WmEntry { id: 2, x: 0, y: 0, w: 800, h: 600, z: 9, ..base };
        let sys = WmEntry { id: 3, x: 0, y: 0, w: 800, h: 30, layer: WM_LAYER_SYSTEM, ..base };
        assert_eq!(wm_hit_test(&[low, high], 400, 300), Some(2));
        assert_eq!(wm_hit_test(&[high, low], 400, 300), Some(2));
        assert_eq!(wm_hit_test(&[low, sys], 400, 10), Some(3)); // 层压 z
        let tie_b = WmEntry { id: 5, ..low };
        let tie_a_table = [WmEntry { id: 4, ..low }, tie_b];
        assert_eq!(wm_hit_test(&tie_a_table, 400, 300), Some(4)); // 平局表序靠前
        // 组③b（GUI 根修第二轮）：layer/z 双平局时持焦者优先——同层同 z 两枚
        // 窗叠放，点击归聚焦的那枚（与显示面叠序对齐）；焦点不越级：低 z 的
        // 持焦窗仍输给高 z 的非持焦窗。
        let foc = WmEntry { id: 5, flags: WM_WIN_F_VISIBLE | WM_WIN_F_FOCUSED, ..low };
        let unf = WmEntry { id: 4, ..low };
        assert_eq!(wm_hit_test(&[unf, foc], 400, 300), Some(5), "后见的持焦窗压过先见的同层同 z 窗");
        assert_eq!(wm_hit_test(&[foc, unf], 400, 300), Some(5));
        let foc_low = WmEntry { flags: WM_WIN_F_VISIBLE | WM_WIN_F_FOCUSED, ..low };
        assert_eq!(wm_hit_test(&[foc_low, high], 400, 300), Some(2), "z 高者仍在上");
        // 组④避让带：系统状态栏占 y∈[0,30)，app 有效几何自 y=30 起（避让
        // 已重推导进表项）——带内命中系统窗；系统窗缺席则带内无命中（app
        // 有效矩形不覆盖 = 击穿出表）。
        let app = WmEntry { id: 6, x: 0, y: 30, w: 800, h: 570, ..base };
        assert_eq!(wm_hit_test(&[app, sys], 400, 10), Some(3));
        assert_eq!(wm_hit_test(&[app], 400, 10), None);
        assert_eq!(wm_hit_test(&[app], 400, 300), Some(6));
        // 组⑤隐藏窗让击穿：F_VISIBLE 未置位不参选——点穿到下层；全隐藏 None。
        let hidden = WmEntry { id: 8, flags: 0, ..high };
        assert_eq!(wm_hit_test(&[hidden, low], 400, 300), Some(1));
        assert_eq!(wm_hit_test(&[hidden], 400, 300), None);
    }

    // —— 波2 输入焦点协议（add-only）：FOCUS/BACK/INJECT 往返 + 拒面 ——

    #[test]
    fn wm_focus_back_roundtrip_and_rejects() {
        let mut buf = [0u8; 32];
        let n = encode_wm_focus_req(&mut buf, 0x0304);
        assert_eq!(&buf[..n], &[OP_WM_FOCUS, 0x04, 0x03, 0, 0, 0, 0, 0][..]);
        assert_eq!(parse_wm_focus_req(&buf[..n]), Some(0x0304));
        // 让出（win=0）合法。
        let n = encode_wm_focus_req(&mut buf, 0);
        assert_eq!(parse_wm_focus_req(&buf[..n]), Some(0));
        // 拒面：长度不符 / 错 op。
        assert_eq!(parse_wm_focus_req(&buf[..n - 1]), None);
        assert_eq!(parse_wm_focus_req(&[OP_WM_BACK, 0, 0, 0, 0, 0, 0, 0]), None);
        // BACK。
        let n = encode_wm_back_req(&mut buf);
        assert_eq!(&buf[..n], &[OP_WM_BACK, 0, 0, 0, 0, 0, 0, 0][..]);
        assert_eq!(parse_wm_back_req(&buf[..n]), Some(()));
        assert_eq!(parse_wm_back_req(&buf[..n + 1]), None);
        // 新 op 不与既有 wm 带冲突（互斥带内新值——add-only 不改旧值）。
        assert_ne!(OP_WM_FOCUS, OP_WM_BACK);
        assert!(OP_WM_FOCUS > OP_WM_TABLE_WAIT && OP_WM_BACK > OP_WM_TABLE_WAIT);
    }

    #[test]
    fn input_inject_roundtrip_and_rejects() {
        let mut buf = [0u8; 64];
        // 键盘单键。
        let n = encode_input_inject_req(&mut buf, DEV_KEYBOARD, &[b'a']).unwrap();
        assert_eq!(parse_input_inject_req(&buf[..n]), Some((DEV_KEYBOARD, &[b'a'][..])));
        // 文本串。
        let n = encode_input_inject_req(&mut buf, DEV_TEXT, b"hello").unwrap();
        assert_eq!(parse_input_inject_req(&buf[..n]), Some((DEV_TEXT, &b"hello"[..])));
        // 拒面：载荷越帽（25B）/ buf 不足 / 野 dev_kind。
        assert_eq!(encode_input_inject_req(&mut buf, DEV_TEXT, &[0u8; 25]), None);
        let mut tiny = [0u8; 3];
        assert_eq!(encode_input_inject_req(&mut tiny, DEV_KEYBOARD, &[b'a']), None);
        let n = encode_input_inject_req(&mut buf, DEV_TEXT, b"xy").unwrap();
        let mut bad = buf[..n].to_vec();
        bad[1] = DEV_TEXT + 1;
        assert_eq!(parse_input_inject_req(&bad), None, "野 dev_kind 拒");
        assert_eq!(parse_input_inject_req(&[OP_INPUT_POLL, 0, 0, 0]), None, "错 op 拒");
        assert_eq!(WM_LAYER_SERVICE, 2, "服务层值域在 SYSTEM 之上");
    }

    // —— 波3 wm 事件通道 + SERVICE 层收宽（add-only 消费侧测试） ——

    #[test]
    fn wm_layer_service_create_and_snapshot_legal() {
        // SERVICE=2 入域（波2 R1「拒点从 2 移钉 3」落地）：CREATE/快照双侧
        // 编解码对称收 2。
        let mut buf = [0u8; WM_REP_MAX];
        let svc = WmCreateReq {
            layer: WM_LAYER_SERVICE,
            flags: 0,
            parent: 0,
            group: 0,
            x: 0,
            y: 400,
            w: 800,
            h: 200,
        };
        let n = encode_wm_create_req(&mut buf, &svc).unwrap();
        assert_eq!(parse_wm_create_req(&buf[..n]), Some(svc));
        let mut snap = wm_snap_sample(1);
        snap.entries[0].layer = WM_LAYER_SERVICE;
        let n = encode_wm_snapshot_rep(&mut buf, &snap).unwrap();
        assert_eq!(parse_wm_snapshot_rep(&buf[..n]).unwrap().ok().unwrap(), snap);
    }

    #[test]
    fn wm_hit_test_service_layer_precedence() {
        // 层降序天然覆盖 SERVICE>SYSTEM>APP（layer 数值序即层序——零算法
        // 改动，波2 冻结口径的波3 消费侧钉板）。
        let base = WmEntry {
            id: 7,
            parent: 0,
            group: 0,
            x: 0,
            y: 0,
            w: 800,
            h: 600,
            layer: WM_LAYER_APP,
            z: 0,
            flags: WM_WIN_F_VISIBLE,
        };
        let sys = WmEntry { id: 3, h: 30, layer: WM_LAYER_SYSTEM, ..base };
        let svc = WmEntry {
            id: 9,
            y: 560,
            h: 40,
            layer: WM_LAYER_SERVICE,
            z: 0,
            ..base
        };
        // SERVICE 压 SYSTEM 任意 z（软键盘暂态压顶语义）。
        assert_eq!(wm_hit_test(&[sys, svc], 400, 575), Some(9));
        assert_eq!(wm_hit_test(&[svc, sys], 400, 575), Some(9));
        // SERVICE 窗外仍中 SYSTEM。
        assert_eq!(wm_hit_test(&[sys, svc], 400, 10), Some(3));
        // APP 恒垫底：带外点穿到 APP、带内点中 SYSTEM。
        assert_eq!(wm_hit_test(&[base, sys, svc], 400, 10), Some(3));
        assert_eq!(wm_hit_test(&[base, sys, svc], 400, 300), Some(7));
        assert_eq!(wm_hit_test(&[base, svc], 400, 300), Some(7));
    }

    #[test]
    fn wm_subscribe_roundtrip_and_rejects() {
        let mut buf = [0u8; 8];
        let n = encode_wm_subscribe_req(&mut buf);
        assert_eq!(&buf[..n], &[OP_WM_SUBSCRIBE, 0, 0, 0][..]);
        assert_eq!(parse_wm_subscribe_req(&buf[..n]), Some(()));
        // 拒面：长度不符 / 错 op（含 TABLE_GET 同形邻值）。
        assert_eq!(parse_wm_subscribe_req(&buf[..n - 1]), None);
        assert_eq!(parse_wm_subscribe_req(&buf[..n + 1]), None);
        assert_eq!(parse_wm_subscribe_req(&[OP_WM_TABLE_GET, 0, 0, 0]), None);
        // op 带位：wm 域 0x60..=0x7F 内 TABLE_WAIT 之后的互斥新值。
        assert!(OP_WM_SUBSCRIBE > OP_WM_BACK && OP_WM_BACK > OP_WM_FOCUS);
    }

    #[test]
    fn wm_metrics_events_roundtrip_and_reject_matrix() {
        let c = WmConfigureMetrics { window_id: 0x1234, width_vp: 800, height_vp: 1280, safe_top: 1, safe_bottom: 2, safe_left: 3, safe_right: 4, safe_ime: 5, src_bits: 1 };
        let mut b = [0u8; 32]; let n = encode_wm_evt_configure(&mut b, c).unwrap();
        assert_eq!(n, 22); assert_eq!(&b[..3], &[0x97, 0x34, 0x12]); assert_eq!(parse_wm_evt_configure(&b[..n]), Some(c));
        assert_eq!(parse_wm_evt_configure(&b[..n-1]), None); assert_eq!(parse_wm_evt_configure(&b[..n+1]), None);
        let mut bad = b[..n].to_vec(); bad[21] = 4; assert_eq!(parse_wm_evt_configure(&bad), None);
        let d = WmDisplayMetrics { shell_kind: 2, density_q8: 512, input_caps: 3 };
        let m = encode_wm_evt_display_metrics(&mut b, d).unwrap(); assert_eq!(m, 11); assert_eq!(parse_wm_evt_display_metrics(&b[..m]), Some(d));
        assert_eq!(parse_wm_evt_display_metrics(&b[..m-1]), None); assert_eq!(parse_wm_evt_display_metrics(&b[..m+1]), None);
        let mut bad = b[..m].to_vec(); bad[10] = 1; assert_eq!(parse_wm_evt_display_metrics(&bad), None);
        assert_eq!(parse_wm_evt(&b[..m]), Some(WmEvt::DisplayMetrics(d)));
    }
    #[test]
    fn wm_evt_frames_roundtrip_and_rejects() {
        let mut buf = [0u8; 8];
        // BACK 事件：`[kind][wid u16][r]` 恰 4B；尾 r 解析侧恒不校验。
        let n = encode_wm_evt_back(&mut buf, 0x0304);
        assert_eq!(&buf[..n], &[WM_EVT_BACK, 0x04, 0x03, 0][..]);
        assert_eq!(parse_wm_evt_back(&buf[..n]), Some(0x0304));
        buf[3] = 0xEE;
        assert_eq!(parse_wm_evt_back(&buf[..n]), Some(0x0304));
        assert_eq!(parse_wm_evt_back(&buf[..n - 1]), None);
        assert_eq!(parse_wm_evt_back(&buf[..n + 1]), None);
        // TABLE 事件：`[kind][version u32]` 恰 5B；version 任意 u32 合法
        // （「恒 ≥1」是服务端不变量非 wire 执法，Q3 同款）。
        let n = encode_wm_evt_table(&mut buf, 0x1122_3344);
        assert_eq!(&buf[..n], &[WM_EVT_TABLE, 0x44, 0x33, 0x22, 0x11][..]);
        assert_eq!(parse_wm_evt_table(&buf[..n]), Some(0x1122_3344));
        for v in [0u32, u32::MAX] {
            let n = encode_wm_evt_table(&mut buf, v);
            assert_eq!(parse_wm_evt_table(&buf[..n]), Some(v));
        }
        assert_eq!(parse_wm_evt_table(&buf[..4]), None);
        assert_eq!(parse_wm_evt_table(&buf[..6]), None);
        // BACK_ACK：恰 1B。
        let n = encode_wm_back_ack(&mut buf);
        assert_eq!(&buf[..n], &[WM_EVT_BACK_ACK][..]);
        assert_eq!(parse_wm_back_ack(&buf[..n]), Some(()));
        assert_eq!(parse_wm_back_ack(&[]), None);
        assert_eq!(parse_wm_back_ack(&[WM_EVT_BACK, 0]), None);
    }

    #[test]
    fn wm_evt_unified_parse_and_band_isolation() {
        // 统一判别面：三帧型互斥收口。
        let mut buf = [0u8; 8];
        let n = encode_wm_evt_back(&mut buf, 9);
        assert_eq!(parse_wm_evt(&buf[..n]), Some(WmEvt::Back(9)));
        let n = encode_wm_evt_table(&mut buf, 5);
        assert_eq!(parse_wm_evt(&buf[..n]), Some(WmEvt::Table(5)));
        let n = encode_wm_back_ack(&mut buf);
        assert_eq!(parse_wm_evt(&buf[..n]), Some(WmEvt::BackAck));
        // 错帧型/截断/空 → None。
        assert_eq!(parse_wm_evt(&[0x00]), None);
        assert_eq!(parse_wm_evt(&[WM_EVT_BACK, 0x01]), None);
        assert_eq!(parse_wm_evt(&[]), None);
        // 帧型带隔离：0x90..=0x92 落在全部 op 带（present 1..=6 / input
        // 0x20..=0x22 / hdi 0x40..=0x43 / wm 0x60..=0x7F）之外——错投任一
        // 请求分发面恒 ST_BAD（结构性防错投，wm 带互斥 Q1 同法）。
        let kinds = [WM_EVT_BACK, WM_EVT_TABLE, WM_EVT_BACK_ACK];
        for k in kinds {
            assert!(k < OP_WM_GETINFO || k > 0x7F, "事件帧型 {} 不得落 wm op 带", k);
            assert!(!(1..=6).contains(&k) && !(0x20..=0x22).contains(&k));
            assert!(!(0x40..=0x43).contains(&k));
            assert!(parse_wm_create_req(&[k, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]) == None);
        }
        assert_ne!(WM_EVT_BACK, WM_EVT_TABLE);
        assert_ne!(WM_EVT_TABLE, WM_EVT_BACK_ACK);
        assert_ne!(WM_EVT_BACK, WM_EVT_BACK_ACK);
    }

    // ---------- 刀3 仲裁器决策表（规范 §6.3 A1-A11——每条一正一负 + 组合钉板）----------
    use super::arbiter::*;

    /// Tiered/FREE boot 档仲裁器（`hz` = boot 档）。
    fn ar_boot(hz: u16) -> Arbiter {
        Arbiter::new(&softpanel::PanelCfg::DEFAULT, hz)
    }
    /// DET 模式（det_test = true——A3 测试档准入）。
    fn ar_det(hz: u16) -> Arbiter {
        Arbiter::new(
            &softpanel::PanelCfg {
                mode: softpanel::MODE_DETERMINISTIC,
                ..softpanel::PanelCfg::DEFAULT
            },
            hz,
        )
    }
    /// FreeRange 模型。
    fn ar_free(hz: u16) -> Arbiter {
        Arbiter::new(
            &softpanel::PanelCfg {
                model: RATE_MODEL_FREERANGE,
                ..softpanel::PanelCfg::DEFAULT
            },
            hz,
        )
    }
    /// 票样本（intent 判别值 × min/max/preferred）。
    fn bal(intent: u8, min: u16, max: u16, pref: u16) -> Ballot {
        Ballot { sticky: false, intent, min_hz: min, max_hz: max, preferred_hz: pref }
    }
    /// 测试时钟：60Hz 拍距。
    const T: u64 = 16_666_667;

    #[test]
    fn arb_wire_input_pulse() {
        // 0x07 4B 无参面：编解码往返 + 截断/尾随/op 错位拒。
        assert_eq!(OP_INPUT_PULSE, 7);
        let mut buf = [0u8; 8];
        let n = encode_present_req(&mut buf, &PresentReq::InputPulse).unwrap();
        assert_eq!(n, 4);
        assert_eq!(&buf[..4], &[OP_INPUT_PULSE, 0, 0, 0]);
        assert_eq!(parse_present_req(&buf[..4]), Some(PresentReq::InputPulse));
        assert_eq!(parse_present_req(&buf[..5]), None, "尾随字节拒");
        assert_eq!(parse_present_req(&[0x09, 0, 0, 0]), None, "未知 op 拒（0x08 已被刀4 FRAME_TIMING 占用）");
        // out 不足 None（无参面同款 None 契约）。
        assert_eq!(encode_present_req(&mut buf[..3], &PresentReq::InputPulse), None);
    }

    #[test]
    fn arb_pins() {
        // 决策常量钉板（规范 §6.3 A5/A6/A2）。
        assert_eq!(PLATFORM_FLOOR_HZ, 30);
        assert_eq!(T_DOWN_DWELL_NS, 1_000_000_000);
        assert_eq!(T_TOUCH_BOOST_NS, 500_000_000);
        assert_eq!(UP_CONFIRM_TICKS, 2);
        assert_eq!(BOOST_HZ, 120);
        assert_eq!(SAFE_HZ, 60);
        // LTPO 档（1/10Hz）结构性出局：平台底线 30 > 全部 LTPO 档位——
        // class 过滤之外 G 区间先排空。
        let ltpo_max = softpanel::TIERS
            .iter()
            .filter(|t| t.class == PANEL_CLASS_LTPO)
            .map(|t| t.hz)
            .max()
            .unwrap();
        assert!(PLATFORM_FLOOR_HZ > ltpo_max);
        // 初态。
        let mut a = ar_boot(60);
        assert_eq!(a.hz(), 60);
        assert!(!a.stopped());
        assert!(!a.take_warn_no_g());
    }

    #[test]
    fn arb_a11_platform_is_boot_tier() {
        // A11 正面：无票缺省 = boot 档（@30 平台表达）而非硬编 60——boost
        // 抬 120 后回落到 30。
        let mut a = ar_boot(30);
        assert_eq!(a.on_input_pulse(0, false), Decision::Switch { hz: 120, src: Src::Boost });
        // boost 窗（500ms）内维持；过期后降档驻留起算。
        assert_eq!(a.on_time(600_000_000, false), Decision::Stay);
        assert_eq!(a.next_wake(600_000_000), Some(1_600_000_000));
        assert_eq!(
            a.on_time(1_600_000_000, false),
            Decision::Switch { hz: 30, src: Src::Dwell },
            "回落 boot 30 而非硬编 60"
        );
        assert_eq!(a.hz(), 30);
        assert_eq!(a.next_wake(1_600_000_000), None);
        // 无票且目标==当前：Stay（不空转切档）。
        let mut b = ar_boot(60);
        assert_eq!(b.on_time(0, false), Decision::Stay);
    }

    #[test]
    fn arb_a2_range_floor_and_constraints() {
        // G = [max(30, min), min(480, max)] ∩ 档位表：pref 120 min 90 max 200
        // → 唯一候选 120（60 在 gmin 之下出局）。
        let mut a = ar_boot(60);
        assert_eq!(
            a.on_vote(0, false, bal(Intent::Interactive as u8, 90, 200, 120)),
            Decision::Stay
        );
        assert_eq!(a.on_tick(T, false), Decision::Stay);
        assert_eq!(
            a.on_tick(2 * T, false),
            Decision::Switch { hz: 120, src: Src::Vote }
        );
        // 平台底线钳制：pref 5 → 最低产品档 30（禁穿地板）。
        let mut f = ar_boot(60);
        f.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 5));
        assert_eq!(f.on_time(T_DOWN_DWELL_NS, false), Decision::Switch { hz: 30, src: Src::Dwell });
        // Unspecified 票的 max 约束仍生效（约束≠偏好——Platform 臂过 select）。
        let mut u = ar_boot(120);
        u.on_vote(0, false, bal(Intent::Unspecified as u8, 0, 60, 0));
        assert_eq!(u.on_time(T, false), Decision::Stay, "驻留起算");
        assert_eq!(
            u.on_time(T + T_DOWN_DWELL_NS, false),
            Decision::Switch { hz: 60, src: Src::Dwell },
            "boot 120 被 Unspecified max=60 约束压回 60"
        );
    }

    #[test]
    fn arb_a2_no_solution_fallback() {
        // 正面：min > max 无解 → 安全档 60 + Fallback 源 + 告警记号（读即清）。
        let mut a = ar_boot(30);
        a.on_vote(0, false, bal(Intent::Interactive as u8, 480, 30, 0));
        assert_eq!(a.on_tick(T, false), Decision::Stay);
        assert_eq!(
            a.on_tick(2 * T, false),
            Decision::Switch { hz: 60, src: Src::Fallback }
        );
        assert!(a.take_warn_no_g(), "A2 无解告警到席");
        assert!(!a.take_warn_no_g(), "读即清");
        // 负面：可解区间不走 Fallback。
        let mut b = ar_boot(30);
        b.on_vote(0, false, bal(Intent::Interactive as u8, 30, 120, 0));
        b.on_tick(T, false);
        assert_eq!(b.on_tick(2 * T, false), Decision::Switch { hz: 120, src: Src::Vote });
        assert!(!b.take_warn_no_g());
    }

    #[test]
    fn arb_a3_candidate_classes() {
        // 正面（DET 准入）：G=[100,200] 测试档 165/180 仅 DET 测试模式入候选
        // ——pref 170 → 180。
        let mut d = ar_det(60);
        d.on_vote(0, false, bal(Intent::Interactive as u8, 100, 200, 170));
        assert_eq!(d.on_tick(T, false), Decision::Stay);
        assert_eq!(
            d.on_tick(2 * T, false),
            Decision::Switch { hz: 180, src: Src::Vote }
        );
        // 负面（FREE 排斥）：同票在 FREE 模式 → 唯一产品候选 120（170 无
        // ≥pref 候选 → 顶档兜底）。
        let mut f = ar_boot(60);
        f.on_vote(0, false, bal(Intent::Interactive as u8, 100, 200, 170));
        assert_eq!(f.on_tick(T, false), Decision::Stay);
        assert_eq!(
            f.on_tick(2 * T, false),
            Decision::Switch { hz: 120, src: Src::Vote }
        );
    }

    #[test]
    fn arb_a4_intent_defaults_six_values() {
        // §6.2 法定表六值钉板（pref=0 走 Intent 映射；升 2 拍/降驻留路径各验）。
        // Unspecified → 无偏好贡献 → Platform boot 档（== cur → Stay）。
        let mut u = ar_boot(60);
        assert_eq!(u.on_vote(0, false, bal(Intent::Unspecified as u8, 0, 0, 0)), Decision::Stay);
        // LatencyCritical → 面板顶档 480。
        let mut l = ar_boot(60);
        l.on_vote(0, false, bal(Intent::LatencyCritical as u8, 0, 0, 0));
        assert_eq!(l.on_tick(T, false), Decision::Stay);
        assert_eq!(
            l.on_tick(2 * T, false),
            Decision::Switch { hz: 480, src: Src::Vote }
        );
        // Interactive → 120。
        let mut i = ar_boot(60);
        i.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 0));
        assert_eq!(i.on_tick(T, false), Decision::Stay);
        assert_eq!(
            i.on_tick(2 * T, false),
            Decision::Switch { hz: 120, src: Src::Vote }
        );
        // Utility → 60（== cur → Stay 负面）。
        let mut ut = ar_boot(60);
        assert_eq!(ut.on_vote(0, false, bal(Intent::Utility as u8, 0, 0, 0)), Decision::Stay);
        // Maintenance → 30（降档驻留）。
        let mut m = ar_boot(60);
        m.on_vote(0, false, bal(Intent::Maintenance as u8, 0, 0, 0));
        assert_eq!(m.on_time(T_DOWN_DWELL_NS, false), Decision::Switch { hz: 30, src: Src::Dwell });
        // Background → 30（非静默面同 Maintenance；静默面走 A7）。
        let mut bg = ar_boot(60);
        bg.on_vote(0, false, bal(Intent::Background as u8, 0, 0, 0));
        assert_eq!(bg.on_time(T_DOWN_DWELL_NS, false), Decision::Switch { hz: 30, src: Src::Dwell });
        // preferred_hz 非零覆盖 Intent 缺省：Interactive + pref 240 → 240。
        let mut p = ar_boot(60);
        p.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 240));
        p.on_tick(T, false);
        assert_eq!(p.on_tick(2 * T, false), Decision::Switch { hz: 240, src: Src::Vote });
    }

    #[test]
    fn arb_a4_freerange_continuous() {
        // 连续区间直取：pref 144 非 Tiered 档位也直落。
        let mut a = ar_free(60);
        a.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 144));
        assert_eq!(a.on_tick(T, false), Decision::Stay);
        assert_eq!(
            a.on_tick(2 * T, false),
            Decision::Switch { hz: 144, src: Src::Vote }
        );
        // 越界最近侧钳制：600 → 480（面板 max）。
        let mut hi = ar_free(60);
        hi.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 600));
        hi.on_tick(T, false);
        assert_eq!(hi.on_tick(2 * T, false), Decision::Switch { hz: 480, src: Src::Vote });
        // 票域钳制：pref 50 ∈ [100,200] → 100（钳后高于 cur 60 → 升路 2 拍）。
        let mut cl = ar_free(60);
        cl.on_vote(0, false, bal(Intent::Interactive as u8, 100, 200, 50));
        assert_eq!(cl.on_tick(T, false), Decision::Stay);
        assert_eq!(cl.on_tick(2 * T, false), Decision::Switch { hz: 100, src: Src::Vote });
        // FreeRange 无候选空集问题：G=[300,400] pref 50 → 连续钳 300（非安全档）。
        let mut fb = ar_free(60);
        fb.on_vote(0, false, bal(Intent::Interactive as u8, 300, 400, 50));
        assert_eq!(fb.on_tick(T, false), Decision::Stay);
        assert_eq!(fb.on_tick(2 * T, false), Decision::Switch { hz: 300, src: Src::Vote });
    }

    #[test]
    fn arb_a5_up_two_tick_streak() {
        // 正面：连续 2 拍确认（票/第一拍均不切）。
        let mut a = ar_boot(60);
        a.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 120));
        assert_eq!(a.on_tick(T, false), Decision::Stay, "第 1 拍不切");
        assert_eq!(a.on_tick(2 * T, false), Decision::Switch { hz: 120, src: Src::Vote });
        // 负面①：事件不积 streak——连续重复投票零拍切不了。
        let mut e = ar_boot(60);
        for _ in 0..5 {
            assert_eq!(
                e.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 120)),
                Decision::Stay
            );
        }
        // 负面②：目标回 cur 清 streak——重投后须满 2 拍（防 1 拍泄漏切档）。
        let mut r = ar_boot(60);
        r.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 120));
        r.on_tick(T, false); // streak 1
        assert_eq!(r.on_vote(2 * T, false, bal(Intent::Utility as u8, 0, 0, 0)), Decision::Stay); // target 60==cur → 清
        r.on_vote(3 * T, false, bal(Intent::Interactive as u8, 0, 0, 120));
        assert_eq!(r.on_tick(4 * T, false), Decision::Stay, "清后第 1 拍不切");
        assert_eq!(r.on_tick(5 * T, false), Decision::Switch { hz: 120, src: Src::Vote });
        // 负面③：目标变更重置 streak——pref 换 240 后重新数 2 拍。
        let mut c = ar_boot(60);
        c.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 120));
        c.on_tick(T, false); // streak 1 @120
        c.on_vote(2 * T, false, bal(Intent::Interactive as u8, 0, 0, 240)); // 目标变更
        assert_eq!(c.on_tick(3 * T, false), Decision::Stay, "变更后第 1 拍不切");
        assert_eq!(c.on_tick(4 * T, false), Decision::Switch { hz: 240, src: Src::Vote });
    }

    #[test]
    fn arb_a5_down_dwell_semantics() {
        // 正面：1s 驻留满才切（999ms 不切 / 1000ms 切）。
        let mut a = ar_boot(60);
        a.on_vote(0, false, bal(Intent::Maintenance as u8, 0, 0, 0));
        assert_eq!(a.on_time(999_999_999, false), Decision::Stay);
        assert_eq!(a.on_time(1_000_000_000, false), Decision::Switch { hz: 30, src: Src::Dwell });
        // 同目标驻留保序：中途同目标事件不重计时（t0 不动）。
        let mut s = ar_boot(60);
        s.on_vote(0, false, bal(Intent::Maintenance as u8, 0, 0, 0));
        s.on_vote(500_000_000, false, bal(Intent::Maintenance as u8, 0, 0, 30)); // pref 显式 30 同目标
        assert_eq!(s.on_time(999_999_999, false), Decision::Stay);
        assert_eq!(s.on_time(1_000_000_000, false), Decision::Switch { hz: 30, src: Src::Dwell });
        // 目标离开清驻留：重降须重新满 1s（t0 重锚）。
        let mut d = ar_boot(60);
        d.on_vote(0, false, bal(Intent::Maintenance as u8, 0, 0, 0)); // down(30, 0)
        d.on_vote(400_000_000, false, bal(Intent::Utility as u8, 0, 0, 0)); // target 60==cur → 清
        d.on_vote(500_000_000, false, bal(Intent::Maintenance as u8, 0, 0, 0)); // 重锚 down(30, 500ms)
        assert_eq!(d.on_time(1_200_000_000, false), Decision::Stay, "700ms < 1s");
        assert_eq!(d.on_time(1_500_000_000, false), Decision::Switch { hz: 30, src: Src::Dwell });
        // next_wake 透视：驻留臂到点。
        let mut w = ar_boot(60);
        w.on_vote(1_000_000_000, false, bal(Intent::Maintenance as u8, 0, 0, 0));
        assert_eq!(w.next_wake(1_000_000_000), Some(2_000_000_000));
    }

    #[test]
    fn arb_a5_dim_one_tier_down() {
        // 正面（Dim 源上行）：boot 30 + Interactive → dim 降一档 60 → 升路携 Dim。
        let mut a = ar_boot(30);
        a.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 120));
        assert_eq!(a.on_power_mode(T, false, POWER_DIM), Decision::Stay, "事件不积 streak");
        assert_eq!(a.on_tick(2 * T, false), Decision::Stay);
        assert_eq!(a.on_tick(3 * T, false), Decision::Switch { hz: 60, src: Src::Dim });
        // 正面（降路）：120 + DIM → 60 走驻留（降路提交源恒 Dwell）。
        let mut d = ar_boot(60);
        d.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 120));
        d.on_tick(T, false);
        d.on_tick(2 * T, false); // 120 到位
        assert_eq!(d.on_power_mode(3 * T, false, POWER_DIM), Decision::Stay);
        assert_eq!(
            d.on_time(3 * T + T_DOWN_DWELL_NS, false),
            Decision::Switch { hz: 60, src: Src::Dwell }
        );
        // 负面：已最低不动（30 无更低产品档）。
        let mut f = ar_boot(30);
        f.on_vote(0, false, bal(Intent::Maintenance as u8, 0, 0, 0)); // target 30 == cur
        assert_eq!(f.on_power_mode(T, false, POWER_DIM), Decision::Stay);
        // 负面：DIM 不动无票 Platform 档（偏好修饰词——无偏好可降）。
        let mut n = ar_boot(60);
        assert_eq!(n.on_power_mode(0, false, POWER_DIM), Decision::Stay);
        // 恢复：PM NORMAL 清 dim → 目标回 120 == cur → 降档驻留被清、1s 后
        // 也不切（DIM 降档意图整体撤销）。
        let mut r = ar_boot(60);
        r.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 120));
        r.on_tick(T, false);
        r.on_tick(2 * T, false); // 120
        r.on_power_mode(3 * T, false, POWER_DIM); // dim → down(60, 3T) 起
        assert_eq!(r.on_power_mode(4 * T, false, POWER_NORMAL), Decision::Stay);
        assert_eq!(r.on_time(4 * T + T_DOWN_DWELL_NS, false), Decision::Stay, "NORMAL 撤销降档意图");
        assert_eq!(r.hz(), 120);
    }

    #[test]
    fn arb_a6_boost_window() {
        // 正面：立即升（绕 streak——零拍切 120）。
        let mut a = ar_boot(60);
        assert_eq!(a.on_input_pulse(0, false), Decision::Switch { hz: 120, src: Src::Boost });
        assert_eq!(a.hz(), 120);
        // 窗内维持：400ms 重臂延窗，700ms 仍在窗（不落降）。
        assert_eq!(a.on_input_pulse(400_000_000, false), Decision::Stay, "已 120 维持");
        assert_eq!(a.on_time(700_000_000, false), Decision::Stay, "延窗内不降");
        // 过窗回落：900ms 过期（boost_until=900ms）→ 驻留起算 → 1.9s 切 60。
        assert_eq!(a.on_time(900_000_000, false), Decision::Stay);
        assert_eq!(
            a.on_time(1_900_000_000, false),
            Decision::Switch { hz: 60, src: Src::Dwell }
        );
        // G 上限：Tiered max=90 → boost 目标量化到 60（== cur → 无升可走）。
        let mut t = ar_boot(60);
        t.on_vote(0, false, bal(Intent::Interactive as u8, 0, 90, 0));
        assert_eq!(t.on_input_pulse(T, false), Decision::Stay, "90 无档可量化——停在 60");
        // FreeRange max=90 → 连续 90 直取。
        let mut f = ar_free(60);
        f.on_vote(0, false, bal(Intent::Interactive as u8, 0, 90, 0));
        assert_eq!(f.on_input_pulse(T, false), Decision::Switch { hz: 90, src: Src::Boost });
        // 停帧态脉冲 = 活动：直接脉冲破停 + boost（Resume 证据归调用方 on_activity 序）。
        let mut s = ar_boot(60);
        assert_eq!(s.on_tick(0, true), Decision::StopFrame);
        assert_eq!(s.on_input_pulse(T, false), Decision::Switch { hz: 120, src: Src::Boost });
    }

    /// A6 可观测窗不变量：脉冲之后、[`A6_OBSERVE_NS`] 之前，不管时钟醒与拍点
    /// 怎么排，仲裁器都不离开加速档、不出切换；窗沿一过才是设计内的回降。
    /// 时钟醒的时刻表取三样：一毫秒一步走满、只醒四次的稀疏表、线性同余生成的
    /// 两百个伪随机时刻；仲裁核的配置取两种：缺省的与 DET 的（DET 只多开测试档
    /// 准入，裁决计时与缺省相同——这一腿是冗余的保险）。探针在这个窗里读到别的
    /// 档，因此只能是仲裁没起作用（[`a6_read_class`] 判 `Miss`）。
    #[test]
    fn arb_a6_observe_window_invariant() {
        assert_eq!(A6_OBSERVE_NS, T_TOUCH_BOOST_NS + T_DOWN_DWELL_NS);
        assert_eq!(A6_OBSERVE_NS, 1_500_000_000);
        let dense: Vec<u64> = (1..1_500).map(|i| i * 1_000_000).collect();
        let sparse: Vec<u64> = vec![499_000_000, 501_000_000, 1_400_000_000, 1_499_999_999];
        let mut lcg: u64 = 0x2545_F491_4F6C_DD1D;
        let mut scattered: Vec<u64> = Vec::new();
        for _ in 0..200 {
            lcg = lcg.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            scattered.push(lcg % A6_OBSERVE_NS);
        }
        scattered.sort_unstable();
        let tables: [(&str, Vec<u64>); 3] = [("密", dense), ("少", sparse), ("散", scattered)];
        // 仲裁核的两种配置都走一遍：缺省的与 DET 的。
        let cfgs: [(&str, fn(u16) -> Arbiter); 2] = [("缺省", ar_boot), ("DET", ar_det)];
        for (cfg, mk) in cfgs {
            for (name, times) in &tables {
                let mut a = mk(60);
                assert_eq!(a.on_input_pulse(0, false), Decision::Switch { hz: 120, src: Src::Boost }, "{cfg}：起臂即升");
                for &t in times {
                    assert_eq!(a.on_time(t, false), Decision::Stay, "{cfg}/{name}表：窗内 {t}ns 的时钟醒不该切换");
                    assert_eq!(a.on_tick(t, false), Decision::Stay, "{cfg}/{name}表：窗内 {t}ns 的拍点不该切换");
                    assert_eq!(a.hz(), 120, "{cfg}/{name}表：窗内 {t}ns 该还在 120");
                }
                // 窗沿上那一次醒可切可不切（看降档驻留的锚落在哪）；最迟到窗沿加
                // 一个降档驻留必切回 60——这是设计内的回降。
                let at_edge = a.on_time(A6_OBSERVE_NS, false);
                let after = if matches!(at_edge, Decision::Switch { .. }) {
                    at_edge
                } else {
                    assert_eq!(at_edge, Decision::Stay);
                    a.on_time(A6_OBSERVE_NS + T_DOWN_DWELL_NS, false)
                };
                assert_eq!(after, Decision::Switch { hz: 60, src: Src::Dwell }, "{cfg}/{name}表：窗后该回降");
                assert_eq!(a.hz(), 60);
            }
            // 界是紧的：一毫秒一步的表在窗沿前一刻仍是 120，窗沿上那一次醒就切回。
            let mut a = mk(60);
            a.on_input_pulse(0, false);
            for i in 1..1_500 {
                a.on_time(i * 1_000_000, false);
                a.on_tick(i * 1_000_000, false);
            }
            assert_eq!(a.hz(), 120, "{cfg}：窗沿前一刻仍在 120");
            assert_eq!(a.on_time(A6_OBSERVE_NS, false), Decision::Switch { hz: 60, src: Src::Dwell }, "{cfg}：窗沿上切回");
        }
    }

    /// A6 探针读数的判法：读到期望档一律算读到；读到别的档时，两个时长
    /// （上一个脉冲到这一个脉冲、这一个脉冲到读回）都不足 [`A6_OBSERVE_NS`]
    /// 才算没加速，否则算读晚了；界本身算读晚了。
    #[test]
    fn arb_a6_read_class_boundaries() {
        let w = A6_OBSERVE_NS;
        assert_eq!(a6_read_class(0, 0, 120, 120), A6Read::Boost);
        assert_eq!(a6_read_class(w, w, 120, 120), A6Read::Boost, "读晚了但读到也算读到");
        assert_eq!(a6_read_class(u64::MAX, u64::MAX, 120, 120), A6Read::Boost);
        assert_eq!(a6_read_class(0, 0, 60, 120), A6Read::Miss);
        assert_eq!(a6_read_class(w - 1, w - 1, 60, 120), A6Read::Miss, "两个时长都在窗内是没加速");
        assert_eq!(a6_read_class(0, w - 1, 30, 120), A6Read::Miss);
        assert_eq!(a6_read_class(w, 0, 60, 120), A6Read::Late, "两次起臂之间隔了一个窗：不作数");
        assert_eq!(a6_read_class(0, w, 60, 120), A6Read::Late, "读回离这一次起臂满了一个窗：不作数");
        assert_eq!(a6_read_class(w - 1, w, 60, 120), A6Read::Late);
        assert_eq!(a6_read_class(w, w - 1, 60, 120), A6Read::Late);
        assert_eq!(a6_read_class(u64::MAX, 0, 30, 120), A6Read::Late);
        assert_eq!(a6_read_class(0, u64::MAX, 30, 120), A6Read::Late);
        // 期望档随面板给（FreeRange 直取 90 那一类）：判法不钉 120。
        assert_eq!(a6_read_class(0, 0, 90, 90), A6Read::Boost);
        assert_eq!(a6_read_class(0, 0, 120, 90), A6Read::Miss);
    }

    /// 窗内补脉冲是空操作，窗从它重新起算：脉冲之后、窗沿之前每隔 50 毫秒取一个
    /// 时刻再发一次脉冲，裁决都是 Stay、面板仍在加速档；这一次脉冲之后满一个窗
    /// 之前不回降（此前落下的降档驻留的锚被它清掉），窗沿上才切回。仲裁核的两种
    /// 配置（缺省与 DET）都走。探针「两个拍点 → 补一个脉冲 → 读回」的读回那一跳，
    /// 靠这一条由补脉冲重开的窗护着。
    #[test]
    fn arb_a6_rearm_within_observe_window() {
        let cfgs: [(&str, fn(u16) -> Arbiter); 2] = [("缺省", ar_boot), ("DET", ar_det)];
        for (cfg, mk) in cfgs {
            let mut r = T_TOUCH_BOOST_NS;
            while r < A6_OBSERVE_NS {
                let mut a = mk(60);
                assert_eq!(a.on_input_pulse(0, false), Decision::Switch { hz: 120, src: Src::Boost });
                assert_eq!(a.on_time(r - 1, false), Decision::Stay);
                assert_eq!(a.hz(), 120);
                assert_eq!(a.on_input_pulse(r, false), Decision::Stay, "{cfg}：{r}ns 再起臂是空操作");
                assert_eq!(a.hz(), 120);
                assert_eq!(a.on_time(r + T_TOUCH_BOOST_NS, false), Decision::Stay, "{cfg}：{r}ns 之后加速窗到期只是落锚");
                assert_eq!(a.on_time(r + A6_OBSERVE_NS - 1, false), Decision::Stay, "{cfg}：{r}ns 之后窗沿前一刻不降");
                assert_eq!(
                    a.on_time(r + A6_OBSERVE_NS, false),
                    Decision::Switch { hz: 60, src: Src::Dwell },
                    "{cfg}：{r}ns 之后窗沿上切回"
                );
                r += 50_000_000;
            }
        }
    }

    #[test]
    fn arb_a10_hint_dense_upshift() {
        // 正面①「不迟一帧」：Interactive pref=120 票 + 当前 60（票落账零拍
        // 未升——Event 不积 streak）→ 密集预告 → 单发即切 120（对照路：无
        // 预告须 2 拍 streak——arb_a5_up_two_tick_streak 钉板）。
        let mut a = ar_boot(60);
        a.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 120));
        assert_eq!(
            a.on_present_hint(T, false, true),
            Decision::Switch { hz: 120, src: Src::Vote },
            "密集预告立即升——绕 streak"
        );
        assert_eq!(a.hz(), 120);
        // 资格三档矩阵：LatencyCritical / Interactive / Utility 均享快路。
        for intent in [Intent::LatencyCritical, Intent::Interactive, Intent::Utility] {
            let mut q = ar_boot(60);
            q.on_vote(0, false, bal(intent as u8, 0, 0, 120));
            assert_eq!(
                q.on_present_hint(T, false, true),
                Decision::Switch { hz: 120, src: Src::Vote },
                "{intent:?} 快路"
            );
        }
        // 负面①：非密集 → Stay 且 streak 面零污染（后续正常 2 拍路完好）。
        let mut n = ar_boot(60);
        n.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 120));
        assert_eq!(n.on_tick(T, false), Decision::Stay, "streak 1");
        assert_eq!(n.on_present_hint(T + 5_000_000, false, false), Decision::Stay);
        assert_eq!(n.on_tick(2 * T, false), Decision::Switch { hz: 120, src: Src::Vote });
        // 负面②：背景类/无高帧偏好 Intent（Background/Unspecified/
        // Maintenance）密集预告 → Stay。
        for intent in [Intent::Background, Intent::Unspecified, Intent::Maintenance] {
            let mut b = ar_boot(60);
            b.on_vote(0, false, bal(intent as u8, 0, 0, 120));
            assert_eq!(b.on_present_hint(T, false, true), Decision::Stay, "{intent:?} 不入快路");
        }
        // 负面③：无票密集预告 → Stay（A10 要偏好承载票——无票走 A11
        // 平台档，预告不构成偏好）。
        let mut nv = ar_boot(60);
        assert_eq!(nv.on_present_hint(T, false, true), Decision::Stay);
        // 动机例（规范 A10）：30Hz 降探后首帧压界——Maintenance 驻留降
        // 30 → 换 Interactive 120 票（Event 不升）→ 密集预告立即升。
        let mut m = ar_boot(60);
        m.on_vote(0, false, bal(Intent::Maintenance as u8, 0, 0, 0));
        assert_eq!(m.on_time(T_DOWN_DWELL_NS, false), Decision::Switch { hz: 30, src: Src::Dwell });
        m.on_vote(1_100_000_000, false, bal(Intent::Interactive as u8, 0, 0, 120));
        assert_eq!(
            m.on_present_hint(1_100_000_000, false, true),
            Decision::Switch { hz: 120, src: Src::Vote },
            "降探后首帧预告即升——消迟一帧"
        );
        // 负面④：预告禁降档快路（target < cur 仍走驻留——Maintenance 票
        // 密集预告不提前降）。
        let mut d = ar_boot(120);
        d.on_vote(0, false, bal(Intent::Maintenance as u8, 0, 0, 0)); // down(30, 0)
        assert_eq!(d.on_present_hint(T, false, true), Decision::Stay, "降目标仍走驻留");
        assert_eq!(
            d.on_time(T + T_DOWN_DWELL_NS, false),
            Decision::Switch { hz: 30, src: Src::Dwell }
        );
        // 负面⑤：G 帽量化后 == cur → Stay（Tiered max=90 → 120 量化 60）。
        let mut g = ar_boot(60);
        g.on_vote(0, false, bal(Intent::Interactive as u8, 0, 90, 120));
        assert_eq!(g.on_present_hint(T, false, true), Decision::Stay, "90 帽内无档可升");
        // DIM ∧ 预告：目标走 Dim 链携 Dim 源（boot 30 + Interactive 120 →
        // dim 60 > 30 = 升路）。
        let mut dm = ar_boot(30);
        dm.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 120));
        dm.on_power_mode(0, false, POWER_DIM);
        assert_eq!(dm.on_present_hint(T, false, true), Decision::Switch { hz: 60, src: Src::Dim });
        // boost 窗内预告：目标已 Boost 面——Hint 直commit 不改写源。
        let mut b = ar_boot(60);
        b.on_input_pulse(0, false); // boost 120 到位
        let mut v = ar_boot(60);
        v.on_vote(0, false, bal(Intent::Utility as u8, 0, 0, 120));
        assert_eq!(v.on_input_pulse(0, false), Decision::Switch { hz: 120, src: Src::Boost });
        assert_eq!(v.on_present_hint(T, false, true), Decision::Stay, "boost 120 == 票目标——维持");
    }

    #[test]
    fn arb_a7_stop_and_resume() {
        // 正面：无票 + 静默 → 停帧（幂等）+ 零醒。
        let mut a = ar_boot(60);
        assert_eq!(a.on_tick(0, true), Decision::StopFrame);
        assert!(a.stopped());
        assert_eq!(a.next_wake(0), None);
        assert_eq!(a.on_tick(T, true), Decision::Stay, "已停保持");
        assert_eq!(a.on_time(2 * T, true), Decision::Stay, "停帧零醒（on_time 无动作）");
        // 负面①：非静默（armed/parked/damage）不停。
        let mut b = ar_boot(60);
        assert_eq!(b.on_tick(0, false), Decision::Stay);
        assert!(!b.stopped());
        // 负面②：非资格 intent 不停（Interactive）。
        let mut i = ar_boot(60);
        i.on_vote(0, true, bal(Intent::Interactive as u8, 0, 0, 0));
        assert_eq!(i.on_tick(T, true), Decision::Stay);
        assert!(!i.stopped());
        // 正面②：Unspecified / Background 静默停（评估含 A7 前置——投票当拍
        // 即停，后继拍 Stay 幂等）。
        let mut u = ar_boot(60);
        assert_eq!(u.on_vote(0, true, bal(Intent::Unspecified as u8, 0, 0, 0)), Decision::StopFrame);
        assert!(u.stopped());
        assert_eq!(u.on_tick(T, true), Decision::Stay);
        let mut bg = ar_boot(60);
        assert_eq!(bg.on_vote(0, true, bal(Intent::Background as u8, 0, 0, 0)), Decision::StopFrame);
        assert!(bg.stopped());
        // A7 先于迟滞：驻留中的票面静默化 → 停帧清驻留，恢复后重锚满窗
        //（Background 资格票——Maintenance 要 30Hz 不入停帧集）。
        let mut h = ar_boot(60);
        h.on_vote(0, false, bal(Intent::Background as u8, 0, 0, 0)); // down(30, 0)
        assert_eq!(h.on_tick(2_000_000_000, true), Decision::StopFrame, "静默即停（驻留 2s 已满也先停）");
        assert_eq!(h.on_activity(2_000_000_000), Decision::Resume);
        assert_eq!(h.on_time(2_500_000_000, false), Decision::Stay, "恢复后重锚 500ms < 1s");
        assert_eq!(h.on_time(3_500_000_000, false), Decision::Switch { hz: 30, src: Src::Dwell });
        // 活动恢复：Resume 一次，后续活动 Stay。
        let mut r = ar_boot(60);
        r.on_tick(0, true); // stop
        assert_eq!(r.on_activity(T), Decision::Resume);
        assert_eq!(r.on_activity(2 * T), Decision::Stay);
        // 票面破坏停帧：停帧态投 Interactive 票 → Resume（单决策面——升档判据
        // 随后继拍积累）。
        let mut v = ar_boot(60);
        v.on_tick(0, true); // stop
        assert_eq!(
            v.on_vote(T, true, bal(Intent::Interactive as u8, 0, 0, 0)),
            Decision::Resume
        );
        assert_eq!(v.hz(), 60, "恢复不改档");
        assert_eq!(v.on_tick(2 * T, true), Decision::Stay);
        assert_eq!(v.on_tick(3 * T, true), Decision::Switch { hz: 120, src: Src::Vote });
    }

    #[test]
    fn arb_a1_ballot_lifecycle() {
        // 单槽替换：后票全量代前票（Utility → Interactive pref 240）。
        let mut a = ar_boot(60);
        a.on_vote(0, false, bal(Intent::Utility as u8, 0, 0, 0)); // target 60 == cur
        a.on_vote(T, false, bal(Intent::Interactive as u8, 0, 0, 240));
        assert_eq!(a.on_tick(2 * T, false), Decision::Stay);
        assert_eq!(a.on_tick(3 * T, false), Decision::Switch { hz: 240, src: Src::Vote });
        // 断连撤票：回落 Platform boot 档（驻留路径）。
        assert_eq!(a.on_disconnect(4 * T, false), Decision::Stay);
        assert_eq!(
            a.on_time(4 * T + T_DOWN_DWELL_NS, false),
            Decision::Switch { hz: 60, src: Src::Dwell }
        );
        // sticky v1 同撤：断连清票无差别（多内容面归 §6.4 刀）。
        let mut s = ar_boot(60);
        s.on_vote(0, false, Ballot { sticky: true, ..bal(Intent::Interactive as u8, 0, 0, 120) });
        s.on_tick(T, false);
        s.on_tick(2 * T, false); // 120
        assert_eq!(s.on_disconnect(3 * T, false), Decision::Stay);
        assert_eq!(
            s.on_time(3 * T + T_DOWN_DWELL_NS, false),
            Decision::Switch { hz: 60, src: Src::Dwell },
            "sticky 票断连同撤"
        );
    }

    #[test]
    fn arb_a9_switch_rejected_rollback() {
        // 升路被拒：回滚真值档 + 清 streak → 重新满 2 拍再发。
        let mut a = ar_boot(60);
        a.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 120));
        a.on_tick(T, false);
        assert_eq!(a.on_tick(2 * T, false), Decision::Switch { hz: 120, src: Src::Vote });
        a.on_switch_rejected(60); // guifbd：在飞窗拒 → 面板真值 60
        assert_eq!(a.hz(), 60);
        assert_eq!(a.on_tick(3 * T, false), Decision::Stay, "streak 已清");
        assert_eq!(a.on_tick(4 * T, false), Decision::Switch { hz: 120, src: Src::Vote });
        // 降路被拒：重走满窗驻留（commit 已清 down——保守侧重计时）。
        let mut d = ar_boot(60);
        d.on_vote(0, false, bal(Intent::Maintenance as u8, 0, 0, 0));
        assert_eq!(d.on_time(T_DOWN_DWELL_NS, false), Decision::Switch { hz: 30, src: Src::Dwell });
        d.on_switch_rejected(60);
        assert_eq!(
            d.on_time(T_DOWN_DWELL_NS + 100_000_000, false),
            Decision::Stay,
            "被拒重锚 100ms < 1s"
        );
        assert_eq!(
            d.on_time(1_100_000_000 + T_DOWN_DWELL_NS, false),
            Decision::Switch { hz: 30, src: Src::Dwell },
            "重锚（1.1s）满窗再发"
        );
    }

    #[test]
    fn arb_t4_switch_smoothness_stack() {
        // T4 叠层门：SoftPanel + Arbiter 全链——单次升档、seq 连续零丢、ACK
        // 一致、仲裁乐观档与面板生效档收敛（guifbd 同款执行序）。
        let cfg = softpanel::PanelCfg::DEFAULT;
        let mut panel = softpanel::SoftPanel::new(cfg, 60);
        let mut arb = Arbiter::new(&cfg, 60);
        let mut now = 0u64;
        let mut last_seq = 0u64;
        let mut switches = 0u64;
        arb.on_vote(now, false, bal(Intent::Interactive as u8, 0, 0, 120));
        for _ in 0..12 {
            if let Some(rep) = panel.on_point(now) {
                assert_eq!(rep.seq, last_seq + 1, "无故障零丢弃——seq 连续");
                last_seq = rep.seq;
            }
            if let Decision::Switch { hz, .. } = arb.on_tick(now, false) {
                if panel.request_refresh(hz).is_none() {
                    arb.on_switch_rejected(panel.pending_hz().unwrap_or(panel.hz()));
                } else {
                    switches += 1;
                }
            }
            now += panel.period_ns();
        }
        assert_eq!(switches, 1, "单次升档（无抖动重复切）");
        assert_eq!(panel.hz(), 120, "面板生效 120");
        assert_eq!(arb.hz(), 120, "仲裁乐观档与面板收敛");
        let ack = panel.last_ack().unwrap();
        assert_eq!(ack.new_refresh_ns as u64, 8_333_333, "ACK 周期 = 120Hz");
        assert_eq!(ack.effective_ns, 3 * T, "生效拍 = 受理后第 2 拍标称点");
        assert_eq!(last_seq, 12, "12 拍全投递（T4 丢 vblank = 0 ≤ 1）");
    }

    // —— 刀6 纯核：P6 逐帧扫描 + A8 LFC ——

    /// A8 专用构造（vrr 位 × 模型 × boot 档可注——lfc_capable 由 vrr 与
    /// 面板极值折算）。
    fn ar_vrr(vrr: u8, model: u8, boot_hz: u16) -> Arbiter {
        Arbiter::new(
            &softpanel::PanelCfg {
                vrr,
                model,
                ..softpanel::PanelCfg::DEFAULT
            },
            boot_hz,
        )
    }

    #[test]
    fn softpanel_p6_scan_point() {
        // P6 逐帧拍点纯函数钉板：地板 = 上一扫描 + min_interval（480Hz 帧率
        // 帽），target 迟于地板 = 锁相（panel follows host），target=0 = 尽快
        // 语义退化到地板。
        let p = softpanel::SoftPanel::new(softpanel::PanelCfg::DEFAULT, 60);
        assert!(!p.per_frame(), "缺省 cfg 非逐帧形态");
        assert_eq!(p.min_interval_ns(), 2_083_333, "min_interval = 480Hz 周期");
        assert_eq!(p.max_interval_ns(), 1_000_000_000, "max_interval = 1Hz 自刷新窗");
        let mi = p.min_interval_ns();
        assert_eq!(p.scan_point(10_000_000_000, 10_000_000_001), 10_000_000_000 + mi);
        assert_eq!(
            p.scan_point(10_000_000_000, 10_000_000_000 + 5 * mi),
            10_000_000_000 + 5 * mi,
            "target 迟于地板 → 锁相"
        );
        assert_eq!(p.scan_point(10_000_000_000, 0), 10_000_000_000 + mi);
        // 饱和防御：last 近 u64 峰值不回绕。
        assert_eq!(p.scan_point(u64::MAX - 1, 0), u64::MAX);
    }

    #[test]
    fn softpanel_p6_det_replay() {
        // T2 P6 变体：同扫描墙钟链 → 同 (seq, ts, refresh) 逐位相等；DET 虚
        // 拟钟 ts = det_base + 累进墙距（非墙钟直通、非固定网格——逐帧锁相
        // 语义，Δts = 墙钟帧距）。
        let mk = || {
            let mut cfg = softpanel::PanelCfg::DEFAULT;
            cfg.mode = softpanel::MODE_DETERMINISTIC;
            cfg.per_frame = true;
            cfg.seed = 7;
            softpanel::SoftPanel::new(cfg, 60)
        };
        // 26fps 帧距墙钟链（38_461_538/…_539ns）。
        let walls = [1_000_000_000u64, 1_038_461_538, 1_076_923_076, 1_115_384_615];
        let mut a = mk();
        let out_a: Vec<_> = walls.iter().map(|w| a.on_scan(*w).unwrap()).collect();
        let mut b = mk();
        let out_b: Vec<_> = walls.iter().map(|w| b.on_scan(*w).unwrap()).collect();
        assert_eq!(
            out_a.iter().map(|r| (r.seq, r.ts_ns, r.refresh_ns)).collect::<Vec<_>>(),
            out_b.iter().map(|r| (r.seq, r.ts_ns, r.refresh_ns)).collect::<Vec<_>>(),
            "同输入 → 逐位相等（T2）"
        );
        assert_eq!(out_a[0].seq, 1);
        // det_base(seed=7) = 1e9 + 7×6_700_417 ≠ 首墙钟——DET 虚拟钟非直通。
        assert_eq!(out_a[0].ts_ns, 1_046_902_919);
        for i in 1..walls.len() {
            assert_eq!(out_a[i].ts_ns - out_a[i - 1].ts_ns, walls[i] - walls[i - 1]);
        }
        // 切档重锚透明性：第 2 扫后受理 120Hz → 第 4 扫生效（受理后第 2
        // 拍），refresh 自该拍报新周期；重锚（基 = 本拍 ts、累进清零）后
        // Δts 仍 = 墙钟帧距——钟链不断不跳。
        let mut c = mk();
        let mut ts_chain = Vec::new();
        for (i, w) in walls.iter().enumerate() {
            if i == 2 {
                assert!(c.request_refresh(120).is_some());
            }
            let r = c.on_scan(*w).unwrap();
            ts_chain.push(r.ts_ns);
            if i == 3 {
                assert_eq!(r.refresh_ns, 8_333_333, "生效拍起报 120Hz 周期");
                assert_eq!(c.last_ack().unwrap().effective_ns, r.ts_ns);
            } else {
                assert_eq!(r.refresh_ns, 16_666_667);
            }
        }
        for i in 1..ts_chain.len() {
            assert_eq!(ts_chain[i] - ts_chain[i - 1], walls[i] - walls[i - 1], "重锚零扰动");
        }
    }

    #[test]
    fn arb_a8_lfc_decision_table() {
        // A8 决策表：正例（Tiered 档对齐 / FreeRange 区间直取 + 稳态 Stay
        // + 回升复位）× 负例（vrr 门 / 越界禁用 / 档空禁用 / 无票 / 内容
        // 0）——禁用两路各出告警记号（读即清）。
        // ① Tiered 正例：boot 120、G=[60,120]，内容 30 → k=2 → 档对齐
        // ≥60 的最小产品档 60（面板随内容降频——LFC 降档主场景）。
        let mut a = ar_vrr(PANEL_VRR_CAPABLE, RATE_MODEL_TIERED, 120);
        a.on_vote(0, false, bal(Intent::Interactive as u8, 60, 120, 120));
        assert!(a.lfc_capable());
        assert_eq!(a.on_content_cadence(30), Decision::Switch { hz: 60, src: Src::Lfc });
        assert_eq!(a.lfc_k(), 2);
        assert_eq!(a.hz(), 60);
        assert_eq!(a.on_content_cadence(30), Decision::Stay, "稳态同节拍不重复切");
        assert_eq!(a.lfc_k(), 2);
        assert_eq!(a.on_content_cadence(90), Decision::Stay, "内容 ≥ G_min → 无关 LFC");
        assert_eq!(a.lfc_k(), 0, "回升复位 k");
        // ② Tiered 低价内容：G=[30,120]、内容 24 → k=2 → 48 → 对齐 60。
        let mut b = ar_vrr(PANEL_VRR_CAPABLE, RATE_MODEL_TIERED, 120);
        b.on_vote(0, false, bal(Intent::Utility as u8, 30, 120, 60));
        assert_eq!(b.on_content_cadence(24), Decision::Switch { hz: 60, src: Src::Lfc });
        assert_eq!(b.lfc_k(), 2);
        // ③ vrr 门负例：NONE / SUPPORTED_OFF 恒 Stay 零迁移。
        let mut n = ar_vrr(PANEL_VRR_NONE, RATE_MODEL_TIERED, 120);
        n.on_vote(0, false, bal(Intent::Interactive as u8, 60, 120, 120));
        assert!(!n.lfc_capable());
        assert_eq!(n.on_content_cadence(30), Decision::Stay);
        assert_eq!(n.lfc_k(), 0);
        let mut o = ar_vrr(PANEL_VRR_SUPPORTED_OFF, RATE_MODEL_TIERED, 120);
        o.on_vote(0, false, bal(Intent::Interactive as u8, 60, 120, 120));
        assert_eq!(o.on_content_cadence(30), Decision::Stay);
        // ④ 整数倍越 G_max：G=[60,60]、内容 50 → k=2 → 100 > 60 → 禁用
        // + 告警（振荡护栏——单发读即清）。
        let mut w = ar_vrr(PANEL_VRR_CAPABLE, RATE_MODEL_TIERED, 60);
        w.on_vote(0, false, bal(Intent::Interactive as u8, 60, 60, 60));
        assert_eq!(w.on_content_cadence(50), Decision::Stay);
        assert!(w.take_warn_lfc_off());
        assert!(!w.take_warn_lfc_off(), "告警读即清");
        // ⑤ 档空禁用：G=[160,190] 全落测试档带（非 DET 产品族空）→ 内容
        // 90 → k=2 → 180 ∈G 但 TEST 禁入 → 告警 Stay。
        let mut e = ar_vrr(PANEL_VRR_CAPABLE, RATE_MODEL_TIERED, 120);
        e.on_vote(0, false, bal(Intent::Interactive as u8, 160, 190, 180));
        assert_eq!(e.on_content_cadence(90), Decision::Stay);
        assert!(e.take_warn_lfc_off(), "档空禁用告警");
        // ⑥ 无票：G=[30,480]（平台底线 × 面板极值），内容 40 ≥ 30 无关；
        // 内容 25 → k=2 → 50 → 对齐 60。
        let mut f = ar_vrr(PANEL_VRR_CAPABLE, RATE_MODEL_TIERED, 120);
        assert_eq!(f.on_content_cadence(40), Decision::Stay);
        assert_eq!(f.lfc_k(), 0);
        assert_eq!(f.on_content_cadence(25), Decision::Switch { hz: 60, src: Src::Lfc });
        assert_eq!(f.lfc_k(), 2);
        // ⑦ FreeRange 正例：区间直取无档对齐（k=ceil(60/35)=2 → 70Hz）；
        // 内容 0 = 无内容复位。
        let mut g = ar_vrr(PANEL_VRR_CAPABLE, RATE_MODEL_FREERANGE, 120);
        g.on_vote(0, false, bal(Intent::Interactive as u8, 60, 120, 120));
        assert_eq!(g.on_content_cadence(35), Decision::Switch { hz: 70, src: Src::Lfc });
        assert_eq!(g.lfc_k(), 2);
        assert_eq!(g.hz(), 70);
        assert_eq!(g.on_content_cadence(0), Decision::Stay, "内容 0 复位不迁移");
        assert_eq!(g.lfc_k(), 0);
    }

    // —— B2 显示电源四态仲裁（POWER_OFF / POWER_AOD / POWER_DIM / POWER_NORMAL） ——

    #[test]
    fn arb_power_off_forces_stop_and_rejects_wakeups() {
        let mut a = ar_vrr(PANEL_VRR_CAPABLE, RATE_MODEL_TIERED, 60);
        assert_eq!(a.power_mode(), POWER_NORMAL);
        // 活跃态 + 触摸加速 + 交互票 → 切 POWER_OFF 立即强制停帧并清 boost/醒点。
        a.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 120));
        assert_eq!(a.on_input_pulse(T, false), Decision::Switch { hz: 120, src: Src::Boost });
        assert!(a.boost_active(2 * T));
        assert_eq!(a.on_power_mode(2 * T, false, POWER_OFF), Decision::StopFrame);
        assert!(a.stopped());
        assert_eq!(a.power_mode(), POWER_OFF);
        assert!(!a.boost_active(2 * T));
        assert_eq!(a.next_wake(2 * T), None);
        // 幂等再发 POWER_OFF：保持 Stay。
        assert_eq!(a.on_power_mode(3 * T, false, POWER_OFF), Decision::Stay);
        // 熄屏期间拒绝一切唤醒：on_activity（后台重绘/damage）、on_input_pulse、
        // 高刷投票、密集预告、拍点、时钟与 LFC 均保持停帧。
        assert_eq!(a.on_activity(4 * T), Decision::Stay);
        assert_eq!(a.on_input_pulse(5 * T, false), Decision::Stay);
        assert_eq!(a.on_vote(6 * T, false, bal(Intent::LatencyCritical as u8, 0, 0, 240)), Decision::Stay);
        assert_eq!(a.on_present_hint(7 * T, false, true), Decision::Stay);
        assert_eq!(a.on_tick(8 * T, false), Decision::Stay);
        assert_eq!(a.on_time(9 * T, false), Decision::Stay);
        assert_eq!(a.on_content_cadence(24), Decision::Stay);
        assert!(a.stopped());
        assert_eq!(a.hz(), 120);
        assert!(!a.boost_active(5 * T));
        assert_eq!(a.next_wake(9 * T), None);
    }

    #[test]
    fn arb_power_aod_locks_lowest_tier_and_ignores_touch() {
        // Tiered 与 FreeRange 面板进入 POWER_AOD 均冻结到最低档 1Hz，且不因触摸/高刷票升档。
        for (model, label) in [(RATE_MODEL_TIERED, "Tiered"), (RATE_MODEL_FREERANGE, "FreeRange")] {
            let cfg = softpanel::PanelCfg { model, vrr: PANEL_VRR_CAPABLE, ..softpanel::PanelCfg::DEFAULT };
            let mut a = Arbiter::new(&cfg, 60);
            let mut panel = softpanel::SoftPanel::new(cfg, 60);
            a.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 120));
            assert_eq!(a.on_input_pulse(T, false), Decision::Switch { hz: 120, src: Src::Boost });
            assert_eq!(
                a.on_power_mode(2 * T, false, POWER_AOD),
                Decision::Switch { hz: 1, src: Src::Platform },
                "{label}: POWER_AOD 应立即锁最低档 1Hz"
            );
            assert_eq!(a.power_mode(), POWER_AOD);
            assert_eq!(a.hz(), 1);
            assert!(!a.stopped());
            assert_eq!(panel.request_refresh(1), Some(()), "{label}: softpanel 受理 1Hz AOD 档");
            // 触摸脉冲、高刷票、预告、连续拍点、LFC 均不得抬高刷新率。
            assert_eq!(a.on_input_pulse(3 * T, false), Decision::Stay);
            assert!(!a.boost_active(3 * T));
            assert_eq!(a.on_vote(4 * T, false, bal(Intent::LatencyCritical as u8, 60, 480, 480)), Decision::Stay);
            assert_eq!(a.on_present_hint(5 * T, false, true), Decision::Stay);
            assert_eq!(a.on_tick(6 * T, false), Decision::Stay);
            assert_eq!(a.on_tick(7 * T, false), Decision::Stay);
            assert_eq!(a.on_content_cadence(24), Decision::Stay);
            assert_eq!(a.hz(), 1, "{label}: AOD 期间恒锁 1Hz");
        }
    }

    #[test]
    fn arb_power_off_to_normal_recovery() {
        // 场景①：活跃态 POWER_OFF → 拒后台唤醒 → 切回 POWER_NORMAL 立即 Resume 并恢复常规仲裁。
        let mut a = ar_boot(60);
        assert_eq!(a.on_power_mode(T, false, POWER_OFF), Decision::StopFrame);
        assert_eq!(a.on_activity(2 * T), Decision::Stay);
        assert!(a.stopped());
        assert_eq!(a.on_power_mode(3 * T, false, POWER_NORMAL), Decision::Stay);
        assert!(a.stopped());
        assert_eq!(a.on_physical_wake(4 * T), Decision::Resume);
        assert!(!a.stopped());
        assert_eq!(a.on_physical_wake(5 * T), Decision::Stay);
        assert_eq!(a.power_mode(), POWER_NORMAL);
        assert_eq!(a.on_input_pulse(4 * T, false), Decision::Switch { hz: 120, src: Src::Boost });
        assert_eq!(a.hz(), 120);

        assert_eq!(a.on_physical_wake(6 * T), Decision::Stay);

        // 场景②：静默态 POWER_OFF → POWER_NORMAL(quiet=true) 仍遵循 A7 静默停帧，但此后 on_activity 恢复生效。
        let mut q = ar_boot(60);
        assert_eq!(q.on_power_mode(T, true, POWER_OFF), Decision::StopFrame);
        assert_eq!(q.on_activity(2 * T), Decision::Stay, "OFF 下拒 on_activity");
        assert_eq!(q.on_power_mode(3 * T, true, POWER_NORMAL), Decision::Stay);
        assert!(q.stopped());
        assert_eq!(q.on_activity(4 * T), Decision::Resume, "离开 OFF 后 on_activity 恢复破停");
        assert!(!q.stopped());

        // 场景③：POWER_OFF → POWER_AOD 直接切至 1Hz，再切 POWER_NORMAL 恢复正常升档。
        let mut b = ar_boot(60);
        assert_eq!(b.on_power_mode(T, true, POWER_OFF), Decision::StopFrame);
        assert_eq!(b.on_power_mode(2 * T, true, POWER_AOD), Decision::Switch { hz: 1, src: Src::Platform });
        assert!(!b.stopped());
        assert_eq!(b.hz(), 1);
        assert_eq!(b.on_power_mode(3 * T, false, POWER_NORMAL), Decision::Stay);
        assert_eq!(b.on_tick(4 * T, false), Decision::Stay);
        assert_eq!(b.on_tick(5 * T, false), Decision::Switch { hz: 60, src: Src::Platform });
    }

    #[test]
    fn arb_physical_wake_boundary_matrix() {
        // 物理唤醒边界：POWER_OFF 下 helper 不能绕过停帧；
        // POWER_NORMAL 的静默停帧可由物理源恢复一次；重复源幂等。
        let mut off = ar_boot(60);
        assert_eq!(off.on_power_mode(T, false, POWER_OFF), Decision::StopFrame);
        assert_eq!(off.on_physical_wake(2 * T), Decision::Stay,
            "仍在 POWER_OFF 时物理 helper 不能越过 OFF 门");
        assert!(off.stopped());
        assert_eq!(off.on_power_mode(3 * T, false, POWER_NORMAL), Decision::Stay);
        assert!(off.stopped(), "软件 NORMAL 请求不应成为唤醒源");
        assert_eq!(off.on_physical_wake(4 * T), Decision::Resume);
        assert!(!off.stopped());
        assert_eq!(off.on_physical_wake(5 * T), Decision::Stay,
            "重复物理源必须幂等");

        // quiet=true 的 A7 停帧：离开 OFF 后仍保持 stopped，只有物理源破停。
        let mut quiet = ar_boot(60);
        assert_eq!(quiet.on_power_mode(T, true, POWER_OFF), Decision::StopFrame);
        assert_eq!(quiet.on_power_mode(2 * T, true, POWER_NORMAL), Decision::Stay);
        assert!(quiet.stopped());
        assert_eq!(quiet.on_physical_wake(3 * T), Decision::Resume);
        assert!(!quiet.stopped());

        // AOD 不是 OFF：物理 helper 不得破坏 1Hz 锁定或制造 Resume。
        let mut aod = ar_boot(60);
        assert_eq!(aod.on_power_mode(T, false, POWER_AOD),
            Decision::Switch { hz: 1, src: Src::Platform });
        assert!(!aod.stopped());
        assert_eq!(aod.on_physical_wake(2 * T), Decision::Stay);
        assert_eq!(aod.power_mode(), POWER_AOD);
        assert_eq!(aod.hz(), 1);

        // DIM 回归：物理 helper 不改变既有降档/触摸路径。
        let mut dim = ar_boot(30);
        dim.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 120));
        assert_eq!(dim.on_power_mode(T, false, POWER_DIM), Decision::Stay);
        assert_eq!(dim.on_physical_wake(2 * T), Decision::Stay);
        assert_eq!(dim.power_mode(), POWER_DIM);
        assert!(!dim.stopped());
        assert_eq!(dim.on_input_pulse(3 * T, false),
            Decision::Switch { hz: 120, src: Src::Boost });
    }

    #[test]
    fn arb_power_dim_regression_preserved() {
        // 既有 POWER_DIM 语义零变更回归：偏好降一档、不强制停帧、不锁 1Hz、触摸与活动照常有效。
        let mut a = ar_boot(30);
        a.on_vote(0, false, bal(Intent::Interactive as u8, 0, 0, 120));
        assert_eq!(a.on_power_mode(T, false, POWER_DIM), Decision::Stay);
        assert_eq!(a.power_mode(), POWER_DIM);
        assert!(!a.stopped());
        assert_eq!(a.on_tick(2 * T, false), Decision::Stay);
        assert_eq!(a.on_tick(3 * T, false), Decision::Switch { hz: 60, src: Src::Dim });
        // DIM 下触摸 boost 与 NORMAL 撤销降档均保持原样。
        assert_eq!(a.on_input_pulse(4 * T, false), Decision::Switch { hz: 120, src: Src::Boost });
        assert_eq!(a.on_power_mode(5 * T, false, POWER_NORMAL), Decision::Stay);
        assert_eq!(a.power_mode(), POWER_NORMAL);
        assert_eq!(a.on_time(5 * T + T_TOUCH_BOOST_NS + T_DOWN_DWELL_NS, false), Decision::Stay);
        assert_eq!(a.hz(), 120);
    }

    // —— GUI 根修 svc 车道：带角色挂接 / 会话寻址 / 桌面旗标 / 前台真值 / 可见性事件 ——

    #[test]
    fn attach_role_and_session_codecs_roundtrip() {
        let mut f = [0u8; 8];
        let n = encode_wm_attach_role_req(&mut f, WM_ROLE_SHELL).unwrap();
        assert_eq!(n, WM_ATTACH_ROLE_REQ_LEN);
        assert_eq!(parse_wm_attach_role_req(&f[..n]), Some(WM_ROLE_SHELL));
        assert_eq!(parse_wm_attach_req(&f[..n]), None, "旧 1B 解析不认新帧");
        assert!(encode_wm_attach_role_req(&mut f, 2).is_none(), "角色野值编码拒");
        let mut bad = f;
        bad[1] = 9;
        assert_eq!(parse_wm_attach_role_req(&bad[..n]), None, "角色野值解析拒");
        assert_eq!(parse_wm_attach_role_req(&f[..1]), None, "长度不符拒");
        let mut r = [0u8; 8];
        let rn = encode_wm_attach_role_rep(&mut r, 0x1234);
        assert_eq!(rn, WM_ATTACH_ROLE_REP_LEN);
        assert_eq!(parse_wm_attach_role_rep(&r[..rn]), Some(Ok(0x1234)));
        assert_eq!(parse_wm_attach_role_rep(&[ST_FULL]), Some(Err(ST_FULL)), "帽满 1B 错误形");
        assert_eq!(parse_wm_attach_role_rep(&[ST_OK]), None, "1B OK 形非规范");
        assert_eq!(parse_wm_attach_role_rep(&r[..rn - 1]), None, "截断拒");

        let sn = encode_wm_session_req(&mut f, 7, WM_SESSION_SHOW).unwrap();
        assert_eq!(sn, WM_SESSION_REQ_LEN);
        assert_eq!(parse_wm_session_req(&f[..sn]), Some((7, WM_SESSION_SHOW)));
        assert!(encode_wm_session_req(&mut f, 7, 5).is_none(), "动作野值编码拒");
        let qn = encode_wm_session_req(&mut f, 0, WM_SESSION_QUERY).unwrap();
        assert_eq!(parse_wm_session_req(&f[..qn]), Some((0, WM_SESSION_QUERY)), "保留位不校验域之外照收");
        let sn2 = encode_wm_session_rep(&mut r, 3, 1);
        assert_eq!(sn2, WM_SESSION_REP_LEN);
        assert_eq!(parse_wm_session_rep(&r[..sn2]), Some(Ok((3, 1))));
        assert_eq!(parse_wm_session_rep(&[ST_NOENT]), Some(Err(ST_NOENT)), "会话不认识 1B NOENT");
        assert_eq!(parse_wm_session_rep(&[ST_OK, 1, 0]), None, "短 OK 形拒");
    }

    #[test]
    fn desktop_flag_in_snapshot_known_and_others_rejected() {
        let base = WmEntry { id: 1, parent: 0, group: 0, x: 0, y: 0, w: 8, h: 8, layer: WM_LAYER_APP, z: 0, flags: 0 };
        let mut snap = WmSnapshot { layout: WmLayout::Fullscreen, version: 1, disp_w: 800, disp_h: 600, entries: [base; WM_WINDOWS_MAX], count: 1 };
        snap.entries[0].flags = WM_WIN_F_VISIBLE | WM_WIN_F_DESKTOP;
        let mut out = [0u8; WM_REP_MAX];
        let n = encode_wm_snapshot_rep(&mut out, &snap).unwrap();
        match parse_wm_snapshot_rep(&out[..n]) {
            Some(Ok(s)) => assert_eq!(s.entries[0].flags, WM_WIN_F_VISIBLE | WM_WIN_F_DESKTOP, "桌面旗标过 wire"),
            other => panic!("带桌面旗标的快照应可解: {:?}", other.map(|r| r.err())),
        }
        snap.entries[0].flags = WM_WIN_F_VISIBLE | (1 << 6);
        assert!(encode_wm_snapshot_rep(&mut out, &snap).is_none(), "bit 6 unknown: encode reject");
        let mut raw = [0u8; WM_SNAP_HEAD + WM_ENTRY_LEN];
        raw[0] = ST_OK;
        raw[1] = 1;
        raw[WM_SNAP_HEAD + 15] = WM_WIN_F_VISIBLE | (1 << 6);
        assert_eq!(parse_wm_snapshot_rep(&raw), None, "bit 6 unknown: parse reject");
    }

    #[test]
    fn foreground_app_truth_table() {
        let mk = |id: u16, layer: u8, flags: u8| WmEntry { id, parent: 0, group: 0, x: 0, y: 0, w: 8, h: 8, layer, z: 0, flags };
        let desk = mk(1, WM_LAYER_APP, WM_WIN_F_VISIBLE | WM_WIN_F_DESKTOP | WM_WIN_F_FOCUSED);
        let bar = mk(2, WM_LAYER_SYSTEM, WM_WIN_F_VISIBLE | WM_WIN_F_DESKTOP);
        let app_a = mk(3, WM_LAYER_APP, WM_WIN_F_VISIBLE);
        let app_b = mk(4, WM_LAYER_APP, WM_WIN_F_VISIBLE | WM_WIN_F_FOCUSED);
        assert_eq!(wm_foreground_app(&[]), None, "空表 = 桌面态");
        assert_eq!(wm_foreground_app(&[desk, bar]), None, "只有桌面壳窗 = 桌面态（哪怕它持焦）");
        assert_eq!(wm_foreground_app(&[desk, bar, app_b, app_a]), Some(4), "持焦的应用窗优先");
        assert_eq!(wm_foreground_app(&[desk, bar, app_a]), Some(3), "无持焦取表序首枚应用窗");
        let hidden = mk(5, WM_LAYER_APP, 0);
        assert_eq!(wm_foreground_app(&[desk, hidden]), None, "应用窗全隐藏 = 桌面态");
        assert_eq!(wm_foreground_app(&[desk, hidden, app_a]), Some(3), "隐藏窗不参选");
        // SV-7：有效几何非空——零面积的可见应用窗（被系统窗全覆盖）屏上没有像
        // 素，不算前台；与显示服务 fg_app_count 同口径。只查 w、h 之一为零即排除。
        let zero_foc = WmEntry { w: 0, ..mk(6, WM_LAYER_APP, WM_WIN_F_VISIBLE | WM_WIN_F_FOCUSED) };
        let zero_h = WmEntry { h: 0, ..mk(7, WM_LAYER_APP, WM_WIN_F_VISIBLE) };
        assert_eq!(wm_foreground_app(&[desk, bar, zero_foc]), None, "零面积应用窗持焦也不算前台");
        assert_eq!(wm_foreground_app(&[desk, bar, zero_foc, zero_h]), None, "零面积两形都不算");
        assert_eq!(wm_foreground_app(&[desk, bar, zero_foc, app_a]), Some(3), "零面积窗不参选，取有面积的那枚");
    }

    /// 只许控制通道受理的 wm 域 op 恰两枚（第二轮契约审查）：带角色挂接与
    /// 会话寻址；其余 wm 域 op（含旧 0x69 挂接、0x6A 摘挂）与未定形码都不是。
    #[test]
    fn wm_op_control_only_truth_table() {
        assert!(wm_op_control_only(OP_WM_ATTACH_ROLE));
        assert!(wm_op_control_only(OP_WM_SESSION));
        for op in [
            OP_WM_GETINFO,
            OP_WM_CREATE,
            OP_WM_DESTROY,
            OP_WM_SET,
            OP_WM_TABLE_GET,
            OP_WM_TABLE_WAIT,
            OP_WM_FOCUS,
            OP_WM_BACK,
            OP_WM_SUBSCRIBE,
            OP_WM_ATTACH,
            OP_WM_DETACH,
            OP_WM_SNAPSHOT,
            OP_WM_INSETS,
            OP_WM_BAR_STYLE,
            OP_WM_SCROLL_TOP,
            OP_WM_STYLE,
            0x72,
            0x00,
            0xFF,
        ] {
            assert!(!wm_op_control_only(op), "op {op:#x} 不该是控制面专属");
        }
    }

    #[test]
    fn evt_vis_roundtrip_and_dispatch() {
        let mut f = [0u8; 8];
        let n = encode_wm_evt_vis(&mut f, 0x42, WM_VIS_SHOW);
        assert_eq!(n, WM_EVT_VIS_LEN);
        assert_eq!(parse_wm_evt(&f[..n]), Some(WmEvt::Vis(0x42, WM_VIS_SHOW)));
        assert_eq!(parse_wm_evt_vis(&f[..n]), Some((0x42, WM_VIS_SHOW)));
        f[3] = 2;
        assert_eq!(parse_wm_evt_vis(&f[..n]), None, "vis 野值拒");
        assert_eq!(parse_wm_evt_vis(&f[..n - 1]), None, "截断拒");
        // 新帧型不与既有三帧型互认（带外 0x90..=0x9F 内互斥）。
        assert_eq!(parse_wm_evt_back(&f[..n]), None);
        assert_eq!(parse_wm_evt_vis(&[WM_EVT_BACK, 0, 0, 1]), None);
    }

    #[test]
    fn wm_edge_to_edge_and_ink_flags_roundtrip() {
        let mut buf = [0u8; WM_REP_MAX];
        let creq = WmCreateReq {
            layer: WM_LAYER_APP,
            flags: WM_CREATE_F_EDGE_TO_EDGE | WM_CREATE_F_STATUS_DARK_INK | WM_CREATE_F_NAV_DARK_INK,
            parent: 0,
            group: 0,
            x: 0,
            y: 0,
            w: 1080,
            h: 1920,
        };
        let n = encode_wm_create_req(&mut buf, &creq).expect("e2e create encode");
        assert_eq!(parse_wm_create_req(&buf[..n]), Some(creq));
        let sys_req = WmCreateReq {
            layer: WM_LAYER_SYSTEM,
            flags: 0,
            parent: 0,
            group: WM_SYS_ROLE_STATUS,
            x: 0,
            y: 0,
            w: 1080,
            h: 117,
        };
        let sn = encode_wm_create_req(&mut buf, &sys_req).expect("sys role create encode");
        assert_eq!(parse_wm_create_req(&buf[..sn]), Some(sys_req));

        let base = WmEntry {
            id: 7,
            parent: 0,
            group: 0,
            x: 0,
            y: 0,
            w: 1080,
            h: 1920,
            layer: WM_LAYER_APP,
            z: 0,
            flags: WM_WIN_F_VISIBLE
                | WM_WIN_F_FOCUSED
                | WM_WIN_F_EDGE_TO_EDGE
                | WM_WIN_F_STATUS_DARK_INK
                | WM_WIN_F_NAV_DARK_INK,
        };
        assert!(wm_win_edge_to_edge(&base));
        assert_eq!(wm_win_ink(&base), WM_BAR_F_STATUS_DARK_INK | WM_BAR_F_NAV_DARK_INK);
        assert_eq!(wm_win_sys_role(&base), WM_SYS_ROLE_NONE);
        let sys_ent = WmEntry { layer: WM_LAYER_SYSTEM, group: WM_SYS_ROLE_NAV, flags: WM_WIN_F_VISIBLE | WM_WIN_F_DESKTOP, ..base };
        assert!(!wm_win_edge_to_edge(&sys_ent));
        assert_eq!(wm_win_sys_role(&sys_ent), WM_SYS_ROLE_NAV);
        let mut snap = WmSnapshot { layout: WmLayout::Fullscreen, version: 3, disp_w: 1080, disp_h: 1920, entries: [base; WM_WINDOWS_MAX], count: 2 };
        snap.entries[1] = sys_ent;
        let kn = encode_wm_snapshot_rep(&mut buf, &snap).expect("e2e snap encode");
        let got = parse_wm_snapshot_rep(&buf[..kn]).unwrap().unwrap();
        assert_eq!(got.entries[0], base);
        assert_eq!(got.entries[1], sys_ent);
    }

    #[test]
    fn wm_insets_codec_roundtrip_and_rejects() {
        let mut req = [0u8; 8];
        let n = encode_wm_insets_req(&mut req);
        assert_eq!(n, 4);
        assert_eq!(req[0], OP_WM_INSETS);
        assert_eq!(parse_wm_insets_req(&req[..n]), Some(()));
        assert_eq!(parse_wm_insets_req(&req[..3]), None, "short insets req reject");
        assert_eq!(parse_wm_insets_req(&[OP_WM_INSETS, 0, 0, 0, 0]), None, "long insets req reject");
        assert_eq!(parse_wm_insets_req(&[OP_WM_TABLE_GET, 0, 0, 0]), None, "wrong op reject");
        assert_eq!(parse_wm_evt(&req[..n]), None, "op outside evt band");

        let ins = WmInsets {
            status_top: 117,
            nav_bottom: 135,
            cutout_left: 0,
            cutout_right: 0,
            ime_bottom: 0,
            src: INSETS_SRC_STATUS | INSETS_SRC_NAV,
    hinge: HINGE_NONE,
        };
        let mut rep = [0u8; WM_INSETS_REP_MAX_LEN];
        let rn = encode_wm_insets_rep(&mut rep, &ins).expect("insets rep encode");
        assert_eq!(rn, WM_INSETS_REP_LEN);
        assert_eq!(parse_wm_insets_rep(&rep[..rn]), Some(Ok(ins)));
        // 带铰链时必须写满 21B；短缓冲拒绝，不能返回“长度 21 但只写 13”的假包。
        let hinged = WmInsets {
            hinge: Hinge { x: 530, y: 0, w: 20, h: 0, angle_deg: 90 },
            ..ins
        };
        assert_eq!(encode_wm_insets_rep(&mut rep, &hinged), Some(WM_INSETS_REP_MAX_LEN));
        assert_eq!(parse_wm_insets_rep(&rep[..WM_INSETS_REP_MAX_LEN]), Some(Ok(hinged)));
        let mut short = [0u8; WM_INSETS_REP_LEN];
        assert_eq!(encode_wm_insets_rep(&mut short, &hinged), None, "hinge 21B 不得截成 13B");
        // Reserved byte at offset 12 is ignored on decode (re-encode the 13B form
        // after the 21B hinge case so the length/flag pair remains coherent).
        let _ = encode_wm_insets_rep(&mut rep, &ins).unwrap();
        rep[12] = 0xAA;
        assert_eq!(parse_wm_insets_rep(&rep[..rn]), Some(Ok(ins)));
        // Zero insets round-trip.
        let zn = encode_wm_insets_rep(&mut rep, &WM_INSETS_ZERO).unwrap();
        assert_eq!(parse_wm_insets_rep(&rep[..zn]), Some(Ok(WM_INSETS_ZERO)));
        // Error 1B status rep.
        assert_eq!(parse_wm_insets_rep(&[ST_BAD]), Some(Err(ST_BAD)));
        assert_eq!(parse_wm_insets_rep(&[ST_BAD, 0]), None, "2B error reject");
        assert_eq!(parse_wm_insets_rep(&[ST_OK, 0, 0]), None, "short OK reject");
        assert_eq!(parse_wm_insets_rep(&[0xFF]), None, "unknown status reject");
        // Unknown src bit rejected symmetrically.
        let bad = WmInsets { src: 0x10, ..ins };
        assert_eq!(encode_wm_insets_rep(&mut rep, &bad), None);
        let _ = encode_wm_insets_rep(&mut rep, &ins).unwrap();
        rep[11] = 0x10;
        assert_eq!(parse_wm_insets_rep(&rep[..WM_INSETS_REP_LEN]), None);
    }

    #[test]
    fn wm_bar_style_codec_roundtrip_and_rejects() {
        let mut buf = [0u8; 16];
        for flags in [0u8, WM_BAR_F_STATUS_DARK_INK, WM_BAR_F_NAV_DARK_INK, WM_BAR_F_STATUS_DARK_INK | WM_BAR_F_NAV_DARK_INK] {
            let n = encode_wm_bar_style_req(&mut buf, 0x1234, flags).expect("bar style encode");
            assert_eq!(n, WM_BAR_STYLE_REQ_LEN);
            assert_eq!(parse_wm_bar_style_req(&buf[..n]), Some((0x1234, flags)));
        }
        assert_eq!(encode_wm_bar_style_req(&mut buf, 1, 0x04), None, "unknown bar bit encode reject");
        let n = encode_wm_bar_style_req(&mut buf, 1, 0).unwrap();
        buf[4] = 0x04;
        assert_eq!(parse_wm_bar_style_req(&buf[..n]), None, "unknown bar bit parse reject");
        buf[4] = 0;
        assert_eq!(parse_wm_bar_style_req(&buf[..n - 1]), None, "short bar style reject");
        assert_eq!(parse_wm_bar_style_req(&[OP_WM_INSETS, 0, 1, 0, 0, 0, 0, 0]), None);
    }

    #[test]
    fn wm_style_codec_roundtrip_and_rejects() {
        let mut req = [0u8; 16];
        let n = encode_wm_style_req(&mut req, None).unwrap();
        assert_eq!((n, &req[..2]), (4, &[OP_WM_STYLE, WM_STYLE_GET][..]));
        assert_eq!(parse_wm_style_req(&req[..n]), Some(None));
        assert_eq!(parse_wm_style_req(&req[..3]), None);
        assert_eq!(parse_wm_style_req(&req[..13]), None, "a query is exactly 4 bytes");
        let style = WmStyle { dark: true, density_num: 18, density_den: 5, font_permille: 1300, radius_permille: 0 };
        let n = encode_wm_style_req(&mut req, Some(&style)).unwrap();
        assert_eq!(n, WM_STYLE_SET_REQ_LEN);
        assert_eq!(&req[..2], &[OP_WM_STYLE, WM_STYLE_SET][..]);
        assert_eq!(parse_wm_style_req(&req[..n]), Some(Some(style)));
        assert_eq!(parse_wm_style_req(&req[..n - 1]), None, "a set is exactly 13 bytes");
        // Rejects: unknown action, unknown flag bit, zero density, a scale out of range.
        let mut bad = req;
        bad[1] = 2;
        assert_eq!(parse_wm_style_req(&bad[..n]), None, "unknown action");
        bad = req;
        bad[4] = 0x02;
        assert_eq!(parse_wm_style_req(&bad[..n]), None, "unknown flag bit");
        for what in [
            WmStyle { density_num: 0, ..style },
            WmStyle { density_den: 0, ..style },
            WmStyle { font_permille: WM_STYLE_FONT_PERMILLE_MIN - 1, ..style },
            WmStyle { font_permille: WM_STYLE_FONT_PERMILLE_MAX + 1, ..style },
            WmStyle { radius_permille: WM_STYLE_RADIUS_PERMILLE_MAX + 1, ..style },
        ] {
            assert!(!what.valid());
            assert_eq!(encode_wm_style_req(&mut [0u8; 16], Some(&what)), None);
            assert_eq!(encode_wm_evt_style(&mut [0u8; 16], &what), None);
        }
        for edge in [
            WmStyle { font_permille: WM_STYLE_FONT_PERMILLE_MIN, radius_permille: 0, ..style },
            WmStyle { dark: false, font_permille: WM_STYLE_FONT_PERMILLE_MAX, radius_permille: WM_STYLE_RADIUS_PERMILLE_MAX, ..style },
        ] {
            assert!(edge.valid());
        }
        // Reply: three states.
        let mut rep = [0u8; 16];
        let n = encode_wm_style_rep(&mut rep, &style).unwrap();
        assert_eq!(n, WM_STYLE_REP_LEN);
        assert_eq!(parse_wm_style_rep(&rep[..n]), Some(Ok(style)));
        assert_eq!(parse_wm_style_rep(&rep[..n - 1]), None, "a short success form is malformed");
        assert_eq!(parse_wm_style_rep(&[ST_BAD]), Some(Err(ST_BAD)));
        assert_eq!(parse_wm_style_rep(&[ST_BAD, 0]), None);
        // Event: roundtrip, discriminated by the unified parser, disjoint from the other kinds.
        let mut ev = [0u8; 16];
        let en = encode_wm_evt_style(&mut ev, &style).unwrap();
        assert_eq!(en, WM_EVT_STYLE_LEN);
        assert_eq!(parse_wm_evt(&ev[..en]), Some(WmEvt::Style(style)));
        assert_eq!(parse_wm_evt_style(&ev[..en]), Some(style));
        assert_eq!(parse_wm_evt_style(&ev[..en - 1]), None);
        assert_eq!(parse_wm_evt_table(&ev[..en]), None, "disjoint from table evt");
        assert_eq!(parse_wm_evt_scroll_top(&ev[..en]), None, "disjoint from scroll_top evt");
        // Defaults at a density; the style carries the effective density.
        let d = WmStyle::at_density(Density::THREE);
        assert_eq!((d.dark, d.density(), d.font_permille, d.radius_permille), (false, Density::THREE, 1000, 1000));
        assert_eq!(style.density(), Density::new(18, 5));
    }

    // ── G5 3b-2 刀 b：形态 → 系统栏几何 ────────────────────────────────────────────
    #[test]
    fn display_spec_shell_drives_status_and_nav_height() {
        let d = display_spec(1080, 1920).density; // 3/1
        let base = display_spec_at(1080, 1920, d);
        assert_eq!(base.shell, 0, "缺省未声明");
        assert_eq!(base.status_h(), base.density.vp(STATUS_VP_PORTRAIT), "未声明 = Phone 律（零漂移）");
        assert!(base.nav_h() > 0);
        // Phone(2)：同未声明
        let ph = display_spec_at_shell(1080, 1920, d, 2);
        assert_eq!((ph.status_h(), ph.nav_h()), (base.status_h(), base.nav_h()));
        assert!(!ph.is_desktop() && !ph.is_watch());
        // Tablet(3)：同 Phone（平板仍用手势导航）
        let tb = display_spec_at_shell(1600, 2560, d, 3);
        assert_eq!((tb.status_h(), tb.nav_h()), (display_spec_at(1600, 2560, d).status_h(), display_spec_at(1600, 2560, d).nav_h()));
        // Desktop(4)：status 0 / nav 0
        let dk = display_spec_at_shell(1920, 1080, d, 4);
        assert!(dk.is_desktop());
        assert_eq!((dk.status_h(), dk.nav_h()), (0, 0), "桌面：系统栏归 WM 任务栏");
        // Watch(1)：status 18vp / nav 0
        let w = display_spec_at_shell(454, 454, d, 1);
        assert!(w.is_watch());
        assert_eq!(w.status_h(), w.density.vp(STATUS_VP_WATCH), "手表状态栏 18vp");
        assert_eq!(w.nav_h(), 0, "手表无导航栏");
        // 未知(9)：按 Phone（零漂移）
        let uk = display_spec_at_shell(1080, 1920, d, 9);
        assert_eq!((uk.status_h(), uk.nav_h()), (base.status_h(), base.nav_h()));
        assert_eq!(STATUS_VP_WATCH, 18);
    }

    #[test]
    fn display_spec_at_takes_the_style_density() {
        let s = display_spec_at(1080, 1920, Density::new(18, 5));
        assert_eq!((s.w, s.h, s.density, s.landscape, s.phone), (1080, 1920, Density::new(18, 5), false, true));
        assert_eq!((s.status_h(), s.nav_h()), (140, 162), "39vp and 45vp at density 18/5");
        assert_eq!(display_spec_at(1080, 1920, display_spec(1080, 1920).density), display_spec(1080, 1920));
        assert_eq!(display_spec_at(800, 600, Density::new(6, 2)).density, Density::THREE, "normalized like Density::new");
        assert_eq!(display_spec_at(1920, 1080, Density::THREE), display_spec(1920, 1080));
    }

    /// 返回键「已在应用内消费」的回程帧：与应答帧互不相认，经统一判别面各归各的。
    #[test]
    fn wm_back_handled_frame_is_disjoint_from_the_ack() {
        let mut f = [0u8; 4];
        let n = encode_wm_back_handled(&mut f);
        assert_eq!(n, WM_BACK_HANDLED_LEN);
        assert_eq!(parse_wm_back_handled(&f[..n]), Some(()));
        assert_eq!(parse_wm_evt(&f[..n]), Some(WmEvt::BackHandled));
        let mut a = [0u8; 4];
        let m = encode_wm_back_ack(&mut a);
        assert_eq!(parse_wm_evt(&a[..m]), Some(WmEvt::BackAck));
        // 两帧互不相认；多一个字节、错一个号码都不是它。
        assert_eq!(parse_wm_back_handled(&a[..m]), None);
        assert_eq!(parse_wm_back_ack(&f[..n]), None);
        assert_eq!(parse_wm_back_handled(&f[..n + 1]), None);
        assert_eq!(parse_wm_back_handled(&[WM_EVT_BACK_ACK, 0]), None);
        assert_ne!(WM_EVT_BACK_HANDLED, WM_EVT_STYLE);
    }

    #[test]
    fn wm_scroll_top_and_evt_roundtrip_and_rejects() {
        let mut req = [0u8; 8];
        let n = encode_wm_scroll_top_req(&mut req);
        assert_eq!(n, 4);
        assert_eq!(parse_wm_scroll_top_req(&req[..n]), Some(()));
        assert_eq!(parse_wm_scroll_top_req(&req[..3]), None);
        assert_eq!(parse_wm_scroll_top_req(&[OP_WM_BACK, 0, 0, 0]), None);

        let mut ev = [0u8; 8];
        let en = encode_wm_evt_scroll_top(&mut ev, 0x0055);
        assert_eq!(en, WM_EVT_SCROLL_TOP_LEN);
        assert_eq!(parse_wm_evt(&ev[..en]), Some(WmEvt::ScrollTop(0x0055)));
        assert_eq!(parse_wm_evt_scroll_top(&ev[..en]), Some(0x0055));
        assert_eq!(parse_wm_evt_scroll_top(&ev[..en - 1]), None);
        assert_eq!(parse_wm_evt_back(&ev[..en]), None, "disjoint from back evt");
        assert_eq!(parse_wm_evt_vis(&ev[..en]), None, "disjoint from vis evt");
    }
}

#[cfg(test)]
#[cfg(test)]
mod hinge_req_tests {
    use super::*;

    #[test]
    fn wm_hinge_req_roundtrip_and_len_law() {
        let h = Hinge { x: 530, y: 0, w: 20, h: 1920, angle_deg: 90 };
        let mut buf = [0u8; 9];
        let n = encode_wm_hinge_req(&mut buf, &h).unwrap();
        assert_eq!(n, 9);
        assert_eq!(&buf[..9], &[OP_WM_HINGE, 0x12, 0x02, 0, 0, 0x14, 0, 0x5A, 0], "opcode + LE：x=530 y=0 w=20 angle=90");
        let back = parse_wm_hinge_req(&buf[..n]).unwrap();
        assert_eq!((back.x, back.y, back.w, back.angle_deg), (530, 0, 20, 90));
        assert_eq!(back.h, 0, "h 不上线，消费者按屏算");
        // 长度律：恰 8B。
        assert!(parse_wm_hinge_req(&buf[..8]).is_none(), "少一字节");
        assert!(parse_wm_hinge_req(&[0u8; 10]).is_none(), "错 opcode");
        let mut small = [0u8; 8];
        assert!(encode_wm_hinge_req(&mut small, &h).is_none());
    }
}

mod tier_tests {
    use super::*;

    /// 竖屏与翻转成横屏的 1080P 是同一块三倍密度面板：都是真机档；横屏系统栏换成横屏的几何。
    #[test]
    fn phone_portrait_and_landscape_share_density() {
        let p = display_spec(1080, 1920);
        let q = display_spec(1088, 1920);
        assert!((p.phone, p.landscape, p.density) == (true, false, Density::THREE), "OH phone portrait");
        assert!((q.phone, q.landscape, q.density) == (true, false, Density::THREE), "云桌面 1088 宽");
        assert_eq!((p.status_h(), p.nav_h(), p.nav_key_px(), p.nav_gap_px()), (39 * 3, 45 * 3, 96, 176));
        let l = display_spec(1920, 1080);
        assert!((l.phone, l.landscape, l.density) == (true, true, Density::THREE), "flipped to 16:9 landscape it is still phone class");
        assert_eq!((l.status_h(), l.nav_h(), l.nav_key_px(), l.nav_gap_px()), (24 * 3, 40 * 3, 96, 176));
        assert_eq!(l.nav_key_px() * 3 + l.nav_gap_px() * 2, p.nav_key_px() * 3 + p.nav_gap_px() * 2, "the three-key bar is as wide in both orientations");
        // 1440P scales to exact 4x density automatically.
        let hi = display_spec(1440, 2560);
        assert_eq!((hi.phone, hi.landscape, hi.density), (true, false, Density::FOUR));
        assert_eq!((hi.dp_w(), hi.dp_h()), (360, 640));
        assert_eq!((hi.status_h(), hi.nav_h(), hi.nav_key_px()), (39 * 4, 45 * 4, 32 * 4));
    }

    #[test]
    fn rational_density_arithmetic_and_buckets() {
        assert_eq!(Density::new(6, 2), Density::THREE);
        assert_eq!(Density::new(0, 3), Density::ONE);
        assert_eq!(Density::new(3, 0), Density::ONE);
        assert_eq!(Density::new(1, 4), Density::MIN);
        assert_eq!(Density::new(20, 1), Density::MAX);
        // Short-side mapping: 600 -> 5/3, 720 -> 2, 1080/1088 -> 3, 1440 -> 4.
        assert_eq!(Density::from_short_side(360), Density::ONE);
        assert_eq!(Density::from_short_side(540), Density::THREE_HALVES);
        assert_eq!(Density::from_short_side(600), Density::FIVE_THIRDS);
        assert_eq!(Density::from_short_side(720), Density::TWO);
        assert_eq!(Density::from_short_side(1080), Density::THREE);
        assert_eq!(Density::from_short_side(1088), Density::THREE);
        assert_eq!(Density::from_short_side(1440), Density::FOUR);
        // DPI buckets (1/8 quantization).
        assert_eq!(Density::from_dpi(160), Density::ONE);
        assert_eq!(Density::from_dpi(240), Density::THREE_HALVES);
        assert_eq!(Density::from_dpi(320), Density::TWO);
        assert_eq!(Density::from_dpi(420), Density::new(21, 8));
        assert_eq!(Density::from_dpi(480), Density::THREE);
        assert_eq!(Density::from_dpi(640), Density::FOUR);
        // vp / vp_i32 / px_to_dp.
        assert_eq!(Density::FIVE_THIRDS.vp(24), 40);
        assert_eq!(Density::FIVE_THIRDS.vp(40), 67);
        assert_eq!(Density::FIVE_THIRDS.vp_i32(-24), -40);
        assert_eq!(Density::FIVE_THIRDS.px_to_dp(800), 480);
        assert_eq!(Density::FIVE_THIRDS.px_to_dp(600), 360);
        assert_eq!(Density::THREE.vp(u32::MAX), u32::MAX);
        // Fractional vp and the 3x-pixel base: same rounding as vp, exact at 3/1.
        for d in [Density::ONE, Density::FIVE_THIRDS, Density::TWO, Density::THREE, Density::FOUR] {
            for v in [0u32, 1, 5, 14, 39, 117, 168, 1000] {
                assert_eq!(d.vp_ratio(v, 1), d.vp(v), "{d}: vp_ratio(v, 1) is vp(v)");
            }
        }
        assert_eq!(Density::THREE.vp_ratio(1, 2), 2);
        assert_eq!(Density::ONE.vp_ratio(1, 2), 1);
        assert_eq!(Density::ONE.vp_ratio(1, 4), 0);
        assert_eq!(Density::FIVE_THIRDS.vp_ratio(0, 0), 0);
        assert_eq!(Density::THREE.px3(34), 34);
        assert_eq!(Density::THREE.px3(42), 42);
        assert_eq!(Density::ONE.px3(34), 11);
        assert_eq!(Density::ONE.px3(42), 14);
        assert_eq!(Density::TWO.px3(34), 23);
        assert_eq!(Density::FIVE_THIRDS.px3(34), 19);
        assert_eq!(Density::FIVE_THIRDS.px3(42), 23);
        assert_eq!(Density::FOUR.px3(34), 45);
        assert_eq!(Density::THREE.px3(u32::MAX), u32::MAX);
        // User display scale permille.
        assert_eq!(Density::THREE.scale_permille(1000), Density::THREE);
        assert_eq!(Density::THREE.scale_permille(1200), Density::new(18, 5));
        assert_eq!(Density::THREE.scale_permille(800), Density::new(12, 5));
        // A styled density over the panel's base density: the user's display scale, both ways.
        for base in [Density::ONE, Density::FIVE_THIRDS, Density::TWO, Density::THREE, Density::FOUR] {
            assert_eq!(base.ratio_over(base), Density::ONE, "{base}: no display scale is exactly 1x");
            assert_eq!(base.permille_over(base), 1000);
            for permille in [800u32, 850, 950, 1000, 1050, 1200, 1400] {
                let styled = base.scale_permille(permille);
                assert_eq!(styled.permille_over(base), permille, "{base} at {permille}: the scale reads back");
                let ratio = styled.ratio_over(base);
                assert_eq!(u32::from(ratio.num) * 1000, permille * u32::from(ratio.den), "{base} at {permille}: the ratio is the scale");
            }
        }
        assert_eq!(Density::THREE.scale_permille(1400).ratio_over(Density::THREE), Density::new(7, 5));
        // A hand-made zero density on either side is not a division by zero: a zero base counts as 1x.
        let zero = Density { num: 0, den: 0 };
        assert_eq!(Density::THREE.ratio_over(zero), Density::THREE);
        assert_eq!(Density::THREE.permille_over(zero), 3000);
        assert_eq!(zero.permille_over(zero), 1000);
        assert_eq!(zero.ratio_over(Density::THREE), Density::ONE, "a zero numerator falls back like Density::new");
        // Ordering.
        assert!(Density::ONE < Density::THREE_HALVES);
        assert!(Density::THREE_HALVES < Density::FIVE_THIRDS);
        assert!(Density::FIVE_THIRDS < Density::TWO);
        assert!(Density::TWO < Density::THREE);
        // Unified display_spec_for gives 800x600 a real 480x360dp rational spec.
        let s = display_spec_for(800, 600, None, 1000);
        assert_eq!((s.density, s.dp_w(), s.dp_h(), s.landscape, s.phone), (Density::FIVE_THIRDS, 480, 360, true, true));
        assert_eq!((s.status_h(), s.nav_h(), s.nav_key_px()), (40, 67, 53));
    }

    /// 调试档已取消：800×600 与 1280×800、720×1280 一样走统一有理数密度公式。
    #[test]
    fn small_and_tablet_displays_use_unified_rational_model() {
        let s = display_spec(800, 600);
        assert!(s.phone && s.landscape);
        assert_eq!(s.density, Density::FIVE_THIRDS);
        assert_eq!((s.dp_w(), s.dp_h()), (480, 360));
        assert_eq!((s.status_h(), s.nav_h(), s.nav_key_px(), s.nav_gap_px()), (40, 67, 53, 98));
        assert!(!big_tier(800, 600), "5/3 density stays below 2x big_tier threshold");

        let tab = display_spec(1280, 800);
        assert!(tab.phone && tab.landscape);
        assert_eq!(tab.density, Density::new(9, 4));
        assert_eq!((tab.status_h(), tab.nav_h(), tab.nav_key_px()), (54, 90, 72));
        assert!(big_tier(1280, 800));

        let hd = display_spec(720, 1280);
        assert!(hd.phone && !hd.landscape);
        assert_eq!(hd.density, Density::TWO);
        assert_eq!((hd.status_h(), hd.nav_h(), hd.nav_key_px()), (78, 90, 64));
        assert!(big_tier(720, 1280));
    }

    /// 尺寸类按逻辑宽高判：手机竖屏「宽紧凑、高中等」，翻转成横屏「宽中等、高紧凑」；800×600（480×360dp）「紧凑、紧凑」。
    #[test]
    fn size_classes_follow_the_logical_size() {
        assert_eq!((display_spec(1080, 1920).width_class(), display_spec(1080, 1920).height_class()), (SizeClass::Compact, SizeClass::Medium));
        assert_eq!((display_spec(1920, 1080).width_class(), display_spec(1920, 1080).height_class()), (SizeClass::Medium, SizeClass::Compact));
        assert_eq!((display_spec(800, 600).width_class(), display_spec(800, 600).height_class()), (SizeClass::Compact, SizeClass::Compact));
        assert_eq!(size_class_for_dp(599), SizeClass::Compact);
        assert_eq!(size_class_for_dp(600), SizeClass::Medium);
        assert_eq!(size_class_for_dp(839), SizeClass::Medium);
        assert_eq!(size_class_for_dp(840), SizeClass::Expanded);
        assert_eq!((display_spec(1080, 1920).dp_w(), display_spec(1080, 1920).dp_h()), (360, 640));
        assert_eq!((display_spec(1920, 1080).dp_w(), display_spec(1920, 1080).dp_h()), (640, 360));
    }

    /// 旧名字 `big_tier` 与四个取数函数都从同一份规格出。
    #[test]
    fn named_functions_agree_with_the_spec() {
        for (w, h) in [(1080u32, 1920u32), (1920, 1080), (800, 600), (1280, 720), (1440, 2560)] {
            let d = display_spec(w, h);
            assert_eq!(big_tier(w, h), d.density >= Density::TWO);
            assert_eq!(density(w, h), d.density);
            assert_eq!(status_bar_h(w, h), d.status_h());
            assert_eq!(nav_bar_h(w, h), d.nav_h());
        }
        assert!(big_tier(1088, 1668), "a portrait app viewport (the content band) is >= 2x too");
    }

    #[test]
    fn wm_snap_roundtrip_and_rejects() {
        use super::*;
        let mut req = [0u8; WM_SNAP_REQ_LEN];
        assert_eq!(encode_wm_snap_req(&mut req, 0), None);
        assert_eq!(encode_wm_snap_req(&mut req, 42), Some(WM_SNAP_REQ_LEN));
        assert_eq!(parse_wm_snap_req(&req), Some(42));
        req[3] = 1;
        assert_eq!(parse_wm_snap_req(&req), None);
        assert_eq!(parse_wm_snap_req(&req[..3]), None);
        let sample = WmSnapRep {
            wid: 7, x: 0, y: 117, w: 1080, h: 1668, disp_w: 1080, disp_h: 1920,
            has_frame: true, visible: false,
        };
        let mut rep = [0u8; WM_SNAP_REP_LEN];
        assert_eq!(encode_wm_snap_rep(&mut rep, &sample), WM_SNAP_REP_LEN);
        assert_eq!(parse_wm_snap_rep(&rep), Some(Ok(sample)));
        assert_eq!(parse_wm_snap_rep(&[ST_NOENT]), Some(Err(ST_NOENT)));
        rep[15] = 0x80;
        assert_eq!(parse_wm_snap_rep(&rep), None);
        rep[15] = 0;
        rep[17] = 1;
        assert_eq!(parse_wm_snap_rep(&rep), None);
        assert_eq!(parse_wm_snap_rep(&rep[..17]), None);
        // parse_submit_surface_id matches encode_present_req.
        let mut sbuf = [0u8; 64];
        let sreq = PresentReq::Submit {
            surface_id: 9, buffer_id: 1, flags: 0, rate_hint: 60,
            target_present_ns: 0, rects: [Rect { x: 0, y: 0, w: 1, h: 1 }; DAMAGE_MAX], rect_count: 1,
        };
        let sn = encode_present_req(&mut sbuf, &sreq).unwrap();
        assert_eq!(parse_submit_surface_id(&sbuf[..sn]), Some(9));
        assert_eq!(parse_submit_surface_id(&sbuf[..8]), None);
    }
}
