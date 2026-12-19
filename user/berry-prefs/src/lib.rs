//! berry-prefs —— 设置应用持久文件 `SETTINGS.CFG` 的纯数据面：十三键状态、canonical 字节、
//! 受控解析，与旧两形的读法。
//!
//! ## 文件长什么样
//!
//! canonical 形（键序冻结，值域见 [`State`]）：
//!
//! ```text
//! {"wifi":1,"bt":0,"bright":800,"sync":0,"dark":0,"lang":"zh-Hans","region":"CN","hour":0,"zone":"","recents":0,"dscale":100,"fscale":100,"radius":100}
//! ```
//!
//! 前五键是老面孔（Wi-Fi、蓝牙、亮度、自动同步、深色模式）。后四键是语言与地区那一条：
//!
//! - `lang`：界面语言标签，`zh-Hans` 或 `en`（单源 [`berry_locale::Lang::from_tag`]）。
//! - `region`：ISO 3166-1 两字代码，必须是地区目录里有的（单源 [`berry_locale::region`]）。
//! - `hour`：时间制那一项——0 自动、1 十二小时制、2 二十四小时制（[`HourSetting::to_byte`]）。
//! - `zone`：地区内的时区覆盖——空串即取地区的默认时区；非空必须是**这个地区名下**的时区
//!   （IANA 规范名）。只有一个时区的地区不写这一键的值。
//! - `recents`：卡片多任务的排布——0 卡片堆叠（iOS，缺省）、1 悬浮卡片（2026-12-03 加，2026-12-04 两个值对调；十键的旧文件读得出来，
//!   缺这一键按 0；2026-12-03 一日窗口内手动存为 `"recents":1` 的数据盘升级后会翻成悬浮卡片，可在设置里切回）。
//!
//! 最后三键是界面样式（2026-12-04 显示适配与设计令牌底座第 4 步加；都是可选尾键，旧文件缺键按缺省读）：
//!
//! - `dscale`：显示比例，百分数，[`DSCALE_MIN`]..=[`DSCALE_MAX`]（缺省 100）——乘进显示密度，版面整体放大缩小。
//! - `fscale`：字号比例，百分数，[`FSCALE_MIN`]..=[`FSCALE_MAX`]（缺省 100）。
//! - `radius`：主题圆角系数，百分数，[`RADIUS_MIN`]..=[`RADIUS_MAX`]（缺省 100，0 是全直角）。
//!
//! 深色模式与这三个值一起构成**全局界面样式**（`berry_guiproto::WmStyle`）：窗口管理器持有唯一一份
//! （`OP_WM_STYLE`），全体图形进程从那里取。设置档与样式的互转只有这一份——[`State::wm_style`] 给出设置档
//! 对应的样式（启动器起机时推进窗口管理器、设置应用的滑杆推进都经它），[`State::align_wm_style`] 按窗口
//! 管理器下发的样式改写这四个键。这里只管数据，不发任何请求。
//!
//! 时区不再是一个手拨的分钟偏移：选了地区，时区就是地区的默认时区（多时区地区可以在名下
//! 挑）。偏移本身——含夏令时——由时区规则表 `berry-tzdb` 按 IANA 名查。
//!
//! ## 旧两形
//!
//! 设置应用 2026-11-29 之前写五键（到 `dark` 为止），之后到 2026-12-03 之前写六键（多一个
//! `tz` 分钟偏移）。两形都读得到就不算腐败：[`parse_legacy`] 给出出厂默认的语言与地区，
//! 外带那个旧的分钟偏移（五键形没有，是 `None`）；调用方拿偏移经 [`region_for_offset`]
//! 找一个当下偏移相同的地区（时钟不跳），再按新形重写。
//!
//! ## 形态
//!
//! 家族形态照 berry-aiproto：客机那一侧 `no_std`（放开 alloc——canonical 要拼字节），
//! `forbid(unsafe_code)`，零 IO。读写文件归设置应用的 `settings_io`；启动器 init 读一次也
//! 经这里的解析面。解析 fail-closed：只认 canonical 键序值域的全字节形态，异形即 `None`
//! （不是通用 JSON 解析器）。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use berry_locale::{region, HourCycle, HourSetting, Lang, Region};
use berry_guiproto::{Density, WmStyle};
use berry_tzdb::Tzdb;

/// 亮度值域上限（Slider 的 max 同源；permille）。
pub const BRIGHT_MAX: u32 = 1000;

/// 单簇帽（FAT12 一簇 2048 字节）。
pub const BYTES_MAX: usize = 2048;

/// 显示比例值域（百分数；设置页的滑杆步进 5）：80..=140，100 = 不缩放。
pub const DSCALE_MIN: u8 = 80;
pub const DSCALE_MAX: u8 = 140;
pub const DSCALE_STEP: u8 = 5;
/// 字号比例值域（百分数）：80..=200——与界面库的比例范围同值（`berry-appshell` 里有测试对账）。
pub const FSCALE_MIN: u8 = 80;
pub const FSCALE_MAX: u8 = 200;
/// 圆角系数值域（百分数）：0 = 全直角，150 = 大圆角。
pub const RADIUS_MIN: u8 = 0;
pub const RADIUS_MAX: u8 = 150;

/// 三键的缺省值（100% = 不缩放）。
pub const SCALE_DEFAULT: u8 = 100;

/// 十三键状态。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct State {
    pub wifi: bool,
    pub bt: bool,
    /// 0..=[`BRIGHT_MAX`]（permille）。
    pub bright: u32,
    pub sync: bool,
    pub dark: bool,
    /// 界面语言。
    pub lang: Lang,
    /// 地区：决定默认时区与首选小时制。
    pub region: Region,
    /// 时间制那一项。
    pub hour: HourSetting,
    /// 地区内的时区覆盖；`None` 或空串即地区的默认时区。
    pub zone: Option<&'static [u8]>,
    /// 卡片多任务排布：0 = 卡片堆叠（iOS，默认），1 = 悬浮卡片（2026-12-04 起两个值对调）。
    pub recents: u8,
    /// 显示比例（百分数，[`DSCALE_MIN`]..=[`DSCALE_MAX`]）。
    pub dscale: u8,
    /// 字号比例（百分数，[`FSCALE_MIN`]..=[`FSCALE_MAX`]）。
    pub fscale: u8,
    /// 圆角系数（百分数，[`RADIUS_MIN`]..=[`RADIUS_MAX`]）。
    pub radius: u8,
}

impl State {
    /// 出厂默认：Wi-Fi 开、蓝牙关、亮度 800、自动同步关、浅色；简体中文、中国、自动时间制、
    /// 不覆盖时区。
    pub fn default_state() -> State {
        State {
            wifi: true,
            bt: false,
            bright: 800,
            sync: false,
            dark: false,
            lang: Lang::ZhHans,
            region: region(b"CN").expect("ISO 3166-1 has CN"),
            hour: HourSetting::Auto,
            zone: None,
            recents: 0,
            dscale: SCALE_DEFAULT,
            fscale: SCALE_DEFAULT,
            radius: SCALE_DEFAULT,
        }
    }

    /// 时区的 IANA 名：覆盖了就是覆盖的那个，否则是地区的默认时区。
    pub fn zone(&self) -> &'static [u8] {
        self.zone.filter(|name| !name.is_empty()).unwrap_or_else(|| self.region.default_zone())
    }

    /// 设置档对应的界面样式：密度 = 面板基准密度 `base` 乘显示比例，两个比例是百分数乘十（千分比）。
    /// 越界的值夹回值域——样式恒合法（[`WmStyle::valid`]）。
    pub fn wm_style(&self, base: Density) -> WmStyle {
        let density = base.scale_permille(u32::from(self.dscale.clamp(DSCALE_MIN, DSCALE_MAX)) * 10);
        WmStyle {
            dark: self.dark,
            density_num: density.num,
            density_den: density.den,
            font_permille: (u32::from(self.fscale.clamp(FSCALE_MIN, FSCALE_MAX)) * 10) as u16,
            radius_permille: (u32::from(self.radius.clamp(RADIUS_MIN, RADIUS_MAX)) * 10) as u16,
        }
    }

    /// 按窗口管理器下发的样式改写四个键（深色模式、显示比例、字号比例、圆角系数）：显示比例从密度
    /// 相对面板基准密度 `base` 折回千分比，再归到 5% 一步；两个比例取整到百分数。返回有没有改动。
    pub fn align_wm_style(&mut self, style: &WmStyle, base: Density) -> bool {
        let permille = style.density().permille_over(base);
        // 先夹再窄化：离谱的密度折出来的千分比很大，窄化成 u8 会回卷进值域里。
        let dscale = (((u64::from(permille) + 25) / 50) * 5).clamp(u64::from(DSCALE_MIN), u64::from(DSCALE_MAX)) as u8;
        let fscale = u8::try_from((i32::from(style.font_permille) + 5) / 10).unwrap_or(FSCALE_MAX).clamp(FSCALE_MIN, FSCALE_MAX);
        let radius = u8::try_from((i32::from(style.radius_permille) + 5) / 10).unwrap_or(RADIUS_MAX).clamp(RADIUS_MIN, RADIUS_MAX);
        let changed = self.dark != style.dark || self.dscale != dscale || self.fscale != fscale || self.radius != radius;
        self.dark = style.dark;
        self.dscale = dscale;
        self.fscale = fscale;
        self.radius = radius;
        changed
    }

    /// 定下时间制（按地区与语言）。
    pub fn hour_cycle(&self) -> HourCycle {
        berry_locale::resolve_hour_cycle(self.hour, self.lang, Some(self.region))
    }
}

/// 状态 → canonical 字节（键序冻结；十三键 ~140 字节）。
pub fn canonical(st: &State) -> Vec<u8> {
    format!(
        "{{\"wifi\":{},\"bt\":{},\"bright\":{},\"sync\":{},\"dark\":{},\"lang\":\"{}\",\"region\":\"{}\",\"hour\":{},\"zone\":\"{}\",\"recents\":{},\"dscale\":{},\"fscale\":{},\"radius\":{}}}",
        st.wifi as u8,
        st.bt as u8,
        st.bright.min(BRIGHT_MAX),
        st.sync as u8,
        st.dark as u8,
        String::from_utf8_lossy(st.lang.tag()),
        String::from_utf8_lossy(st.region.code()),
        st.hour.to_byte(),
        String::from_utf8_lossy(st.zone.unwrap_or(&[])),
        st.recents.min(1),
        st.dscale.clamp(DSCALE_MIN, DSCALE_MAX),
        st.fscale.clamp(FSCALE_MIN, FSCALE_MAX),
        st.radius.min(RADIUS_MAX),
    )
    .into_bytes()
}

// ---- 受控解析（fail-closed；只认 canonical 键序值域——异形 None）----

fn lit(b: &[u8], i: &mut usize, s: &[u8]) -> bool {
    if b.len() >= *i + s.len() && &b[*i..*i + s.len()] == s {
        *i += s.len();
        true
    } else {
        false
    }
}

fn bool_v(b: &[u8], i: &mut usize) -> Option<bool> {
    match b.get(*i) {
        Some(b'0') => {
            *i += 1;
            Some(false)
        }
        Some(b'1') => {
            *i += 1;
            Some(true)
        }
        _ => None,
    }
}

fn num_v(b: &[u8], i: &mut usize, max: u32) -> Option<u32> {
    let start = *i;
    let mut v: u32 = 0;
    let mut n = 0;
    while let Some(c @ b'0'..=b'9') = b.get(*i) {
        v = v.checked_mul(10)?.checked_add((c - b'0') as u32)?;
        if v > max {
            return None;
        }
        *i += 1;
        n += 1;
    }
    if n == 0 || (n > 1 && b[start] == b'0') {
        return None;
    }
    Some(v)
}

/// 前五键（新旧三形共用）：从头解析到 `dark` 的值之后停下，游标留给调用方。
fn parse_head(b: &[u8], i: &mut usize) -> Option<(bool, bool, u32, bool, bool)> {
    if !lit(b, i, b"{\"wifi\":") {
        return None;
    }
    let wifi = bool_v(b, i)?;
    if !lit(b, i, b",\"bt\":") {
        return None;
    }
    let bt = bool_v(b, i)?;
    if !lit(b, i, b",\"bright\":") {
        return None;
    }
    let bright = num_v(b, i, BRIGHT_MAX)?;
    if !lit(b, i, b",\"sync\":") {
        return None;
    }
    let sync = bool_v(b, i)?;
    if !lit(b, i, b",\"dark\":") {
        return None;
    }
    let dark = bool_v(b, i)?;
    Some((wifi, bt, bright, sync, dark))
}

/// 一个不带转义的字符串值：从开引号之后读到闭引号；遇到反斜杠即拒（canonical 不写转义）。
fn str_v<'a>(b: &'a [u8], i: &mut usize) -> Option<&'a [u8]> {
    if b.get(*i) != Some(&b'"') {
        return None;
    }
    *i += 1;
    let start = *i;
    while let Some(&c) = b.get(*i) {
        if c == b'"' {
            let s = &b[start..*i];
            *i += 1;
            return Some(s);
        }
        if c == b'\\' || c < 0x20 {
            return None;
        }
        *i += 1;
    }
    None
}

/// 四个语言与地区键（游标停在 `dark` 的值之后）。
fn parse_locale(b: &[u8], i: &mut usize) -> Option<(Lang, Region, HourSetting, Option<&'static [u8]>)> {
    if !lit(b, i, b",\"lang\":") {
        return None;
    }
    let lang = Lang::from_tag(str_v(b, i)?)?;
    if !lit(b, i, b",\"region\":") {
        return None;
    }
    let code = str_v(b, i)?;
    if code.len() != 2 {
        return None;
    }
    let reg = region(code)?;
    if !lit(b, i, b",\"hour\":") {
        return None;
    }
    // 单字节：0、1、2 之外的数字（含两位数）都不合形。
    let hour_at = *i;
    let hour = num_v(b, i, 2).and_then(|v| HourSetting::from_byte(v as u8))?;
    if *i != hour_at + 1 {
        return None;
    }
    if !lit(b, i, b",\"zone\":") {
        return None;
    }
    let zone_name = str_v(b, i)?;
    let zone = if zone_name.is_empty() {
        None
    } else {
        // 覆盖必须是这个地区名下的时区——Canonical 名逐字节相等；等于地区默认时区视同不覆盖。
        let z = reg.zones().find(|z| *z == zone_name)?;
        (z != reg.default_zone()).then_some(z)
    };
    Some((lang, reg, hour, zone))
}

/// 可选尾键的百分数（游标停在键名之后）：读一个 `min`..=`max` 的数；没有这一键取 `default`。
/// 越域、前导零 → None（整份文件拒）。
fn opt_pct(b: &[u8], i: &mut usize, key: &[u8], min: u8, max: u8, default: u8) -> Option<u8> {
    if !lit(b, i, key) {
        return Some(default);
    }
    let at = *i;
    let v = num_v(b, i, u32::from(max))? as u8;
    if *i == at || v < min {
        return None;
    }
    Some(v)
}

/// canonical 字节 → 状态（fail-closed：全字节恰尽十三键之形〔`recents` 缺席按 0，样式三键缺席按
/// 100〕，异字节、前缀、尾随、越域 → None）。
pub fn parse(b: &[u8]) -> Option<State> {
    let mut i = 0usize;
    let (wifi, bt, bright, sync, dark) = parse_head(b, &mut i)?;
    let (lang, region, hour, zone) = parse_locale(b, &mut i)?;
    let recents = if lit(b, &mut i, b",\"recents\":") {
        let at = i;
        let v = num_v(b, &mut i, 1)? as u8;
        if i != at + 1 {
            return None;
        }
        v
    } else {
        0
    };
    let dscale = opt_pct(b, &mut i, b",\"dscale\":", DSCALE_MIN, DSCALE_MAX, SCALE_DEFAULT)?;
    let fscale = opt_pct(b, &mut i, b",\"fscale\":", FSCALE_MIN, FSCALE_MAX, SCALE_DEFAULT)?;
    let radius = opt_pct(b, &mut i, b",\"radius\":", RADIUS_MIN, RADIUS_MAX, SCALE_DEFAULT)?;
    if !lit(b, &mut i, b"}") || i != b.len() {
        return None;
    }
    Some(State { wifi, bt, bright, sync, dark, lang, region, hour, zone, recents, dscale, fscale, radius })
}

/// 旧两形 → （出厂默认的语言与地区，旧的分钟偏移）。五键形（到 `dark` 为止）与六键形（多一个
/// `tz` 分钟偏移，东正西负，-720..=840）读得出就不算腐败。形不合 → None。
pub fn parse_legacy(b: &[u8]) -> Option<(State, Option<i32>)> {
    let mut i = 0usize;
    let (wifi, bt, bright, sync, dark) = parse_head(b, &mut i)?;
    let mut tz = None;
    if lit(b, &mut i, b",\"tz\":") {
        let neg = matches!(b.get(i), Some(b'-'));
        if neg {
            i += 1;
        }
        let v = num_v(b, &mut i, if neg { 12 * 60 } else { 14 * 60 })? as i32;
        if neg && v == 0 {
            return None;
        }
        tz = Some(if neg { -v } else { v });
    }
    if !lit(b, &mut i, b"}") || i != b.len() {
        return None;
    }
    let d = State::default_state();
    Some((State { wifi, bt, bright, sync, dark, ..d }, tz))
}

/// 旧的分钟偏移 → 一个当下偏移相同的地区（给 [`parse_legacy`] 的调用方把时钟接住）。
///
/// 先在一小串「这个偏移上人最多的地区」里找（东八区给中国、东九区给日本、西五区给美国、
/// 零偏移给英国……），找不到再按代码的字母序扫全部地区，头一个默认时区当下偏移相同的算数；
/// `unix` 是问的时刻（夏令时随日期变）。没有任何地区对得上（比如步进到了 +14:00 之外的非
/// 整点组合）得 `None`，调用方留出厂默认。
pub fn region_for_offset(tz_min: i32, unix: i64) -> Option<Region> {
    const PREFERRED: [&[u8]; 16] = [
        b"CN", b"JP", b"US", b"GB", b"DE", b"FR", b"RU", b"AU", b"KR", b"IN", b"SG", b"HK", b"TW", b"CA", b"BR", b"EG",
    ];
    let db = Tzdb::baked().ok()?;
    let matches = |r: &Region| db.zone(r.default_zone()).map_or(false, |z| i64::from(z.offset_at(unix).utoff) == i64::from(tz_min) * 60);
    PREFERRED.iter().filter_map(|c| region(c)).find(matches).or_else(|| berry_locale::regions().find(matches))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_tail(tail: &str) -> Vec<u8> {
        format!("{{\"wifi\":1,\"bt\":0,\"bright\":800,\"sync\":0,\"dark\":0{tail}}}").into_bytes()
    }

    /// 把 `from` 在 `b` 里的第一次出现换成 `to`（造坏文件用）。
    fn swap(b: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
        let at = b.windows(from.len().max(1)).position(|w| w == from).expect("from is in b");
        let mut out = b[..at].to_vec();
        out.extend_from_slice(to);
        out.extend_from_slice(&b[at + from.len()..]);
        out
    }

    /// canonical 形：出厂默认恰是那一句；长度远在单簇帽之内。
    #[test]
    fn canonical_form() {
        let st = State::default_state();
        assert_eq!(
            canonical(&st),
            b"{\"wifi\":1,\"bt\":0,\"bright\":800,\"sync\":0,\"dark\":0,\"lang\":\"zh-Hans\",\"region\":\"CN\",\"hour\":0,\"zone\":\"\",\"recents\":0,\"dscale\":100,\"fscale\":100,\"radius\":100}".to_vec()
        );
        assert!(canonical(&st).len() <= BYTES_MAX);
    }

    /// 设置档与界面样式互转：四种基准密度、显示比例五档下密度折得回去；往返不改键；下发的样式改了键就跟着改，
    /// 没改就报没改；越界的键夹回值域，样式恒合法。
    #[test]
    fn wm_style_roundtrip_through_every_base_density() {
        for base in [Density::ONE, Density::FIVE_THIRDS, Density::TWO, Density::THREE, Density::FOUR] {
            for dscale in [DSCALE_MIN, 95, SCALE_DEFAULT, 115, DSCALE_MAX] {
                let st = State { dscale, fscale: 130, radius: 0, dark: true, ..State::default_state() };
                let style = st.wm_style(base);
                assert!(style.valid(), "{base:?} {dscale}: the style is always valid");
                assert_eq!(style.density().permille_over(base), u32::from(dscale) * 10, "{base:?} {dscale}: the scale survives");
                assert_eq!((style.dark, style.font_permille, style.radius_permille), (true, 1300, 0));
                let mut back = st;
                assert!(!back.align_wm_style(&style, base), "{base:?} {dscale}: a roundtrip changes nothing");
                assert_eq!(back, st);
            }
        }
        // A delivered style rewrites the four keys it differs in, once.
        let mut st = State::default_state();
        let style = State { dark: true, dscale: 125, fscale: 200, radius: 150, ..State::default_state() }.wm_style(Density::THREE);
        assert!(st.align_wm_style(&style, Density::THREE));
        assert_eq!(st, State { dark: true, dscale: 125, fscale: 200, radius: 150, ..State::default_state() });
        assert!(!st.align_wm_style(&style, Density::THREE), "aligned already: nothing changes");
        // The slider's 5% steps read back at the compact density too (5/3 x 1.05 = 7/4).
        let style = State { dscale: 105, ..State::default_state() }.wm_style(Density::FIVE_THIRDS);
        assert_eq!(style.density(), Density::new(7, 4));
        st.align_wm_style(&style, Density::FIVE_THIRDS);
        assert_eq!(st.dscale, 105);
        // Out-of-range keys are clamped, so the style stays valid on the wire.
        let style = State { dscale: 255, fscale: 0, radius: 255, ..State::default_state() }.wm_style(Density::THREE);
        assert_eq!((style.density().permille_over(Density::THREE), style.font_permille, style.radius_permille), (1400, 800, 1500));
        assert!(style.valid());
    }

    /// 样式三键：缺键按 100（十二键与十一键的旧文件都读得出来）；值域两端往返；越域、前导零、键序乱都拒；
    /// 落盘时越界的值夹回值域。
    #[test]
    fn style_keys_parse_and_roundtrip() {
        let good = canonical(&State::default_state());
        let old = swap(&good, b",\"dscale\":100,\"fscale\":100,\"radius\":100}", b"}");
        assert_eq!(parse(&old), Some(State::default_state()), "the twelve-key form before the style keys");
        let older = swap(&old, b",\"recents\":0", b"");
        assert_eq!(parse(&older), Some(State::default_state()), "the eleven-key form without recents");
        for (dscale, fscale, radius) in [(80u8, 80u8, 0u8), (140, 200, 150), (125, 130, 75)] {
            let st = State { dscale, fscale, radius, ..State::default_state() };
            assert_eq!(parse(&canonical(&st)), Some(st));
        }
        let bad_tails: [&[u8]; 6] = [
            b",\"dscale\":79",
            b",\"dscale\":141",
            b",\"dscale\":0100",
            b",\"fscale\":79",
            b",\"fscale\":201",
            b",\"radius\":151",
        ];
        for bad in bad_tails {
            let text = swap(&old, b"}", &[bad, b"}"].concat());
            assert_eq!(parse(&text), None, "{}", String::from_utf8_lossy(bad));
        }
        let reordered = swap(&old, b"}", b",\"fscale\":110,\"dscale\":120,\"radius\":100}");
        assert_eq!(parse(&reordered), None, "keys out of order");
        let partial = swap(&old, b"}", b",\"radius\":50}");
        assert_eq!(parse(&partial), Some(State { radius: 50, ..State::default_state() }), "each key is optional on its own");
        let clamped = State { dscale: 10, fscale: 255, radius: 200, ..State::default_state() };
        assert_eq!(parse(&canonical(&clamped)), Some(State { dscale: DSCALE_MIN, fscale: FSCALE_MAX, radius: RADIUS_MAX, ..State::default_state() }));
        assert_eq!(parse_legacy(&old), None, "the legacy reader does not take the new form");
    }

    #[test]
    fn parse_roundtrip() {
        assert_eq!(parse(&canonical(&State::default_state())), Some(State::default_state()));
        let st = State { wifi: true, bt: true, bright: 1000, sync: true, dark: true, ..State::default_state() };
        assert_eq!(parse(&canonical(&st)), Some(st));
        let st = State { wifi: false, bright: 0, sync: false, dark: false, ..State::default_state() };
        assert_eq!(parse(&canonical(&st)), Some(st));
    }

    #[test]
    fn empty_zone_override_matches_the_persisted_region_default() {
        for code in [b"CN", b"US"] {
            let region = region(code).unwrap();
            let state = State { region, zone: Some(b""), ..State::default_state() };
            let restored = parse(&canonical(&state)).unwrap();
            assert_eq!(restored.zone, None);
            assert_eq!(state.zone(), region.default_zone());
            assert_eq!(state.zone(), restored.zone());
        }
    }

    /// 语言与地区四键：两种语言、时间制三项、时区覆盖都往返；值域由 berry-locale 执法。
    #[test]
    fn locale_keys_parse_and_roundtrip() {
        for lang in Lang::ALL {
            let st = State { lang, ..State::default_state() };
            assert_eq!(parse(&canonical(&st)), Some(st));
        }
        for hour in [HourSetting::Auto, HourSetting::H12, HourSetting::H23] {
            let st = State { hour, ..State::default_state() };
            assert_eq!(parse(&canonical(&st)), Some(st));
        }
        let us = region(b"US").unwrap();
        let st = State {
            lang: Lang::En,
            region: us,
            hour: HourSetting::H12,
            zone: Some(b"America/Los_Angeles"),
            ..State::default_state()
        };
        assert_eq!(parse(&canonical(&st)), Some(st));
        assert_eq!(st.zone(), b"America/Los_Angeles");
        let st = State { region: us, ..State::default_state() };
        assert_eq!(st.zone(), b"America/New_York", "no override: the default zone of the region");
        assert_eq!(st.hour_cycle(), HourCycle::H12, "auto follows the region: the US prefers 12-hour");
        assert_eq!(State::default_state().hour_cycle(), HourCycle::H23, "China prefers 24-hour");
    }

    #[test]
    fn parse_fail_closed() {
        assert_eq!(parse(b""), None);
        assert_eq!(parse(b"{\"wifi\":1"), None); // 前缀截断
        let good = canonical(&State::default_state());
        let mut with_nl = good.clone();
        with_nl.push(b'\n');
        assert_eq!(parse(&with_nl), None); // 尾随
        assert_eq!(parse(&cfg_tail(",\"lang\":\"zh-Hans\",\"region\":\"CN\",\"hour\":0")), None); // 缺 zone 键
        assert_eq!(parse(&cfg_tail(",\"region\":\"CN\",\"lang\":\"zh-Hans\",\"hour\":0,\"zone\":\"\"")), None); // 键序
        assert_eq!(parse(&cfg_tail(",\"lang\":\"ZH-HANS\",\"region\":\"CN\",\"hour\":0,\"zone\":\"\"")), None); // 大小写
        assert_eq!(parse(&cfg_tail(",\"lang\":\"fr\",\"region\":\"CN\",\"hour\":0,\"zone\":\"\"")), None); // 没有的语言
        assert_eq!(parse(&cfg_tail(",\"lang\":\"zh-Hans\",\"region\":\"cn\",\"hour\":0,\"zone\":\"\"")), None); // 小写代码
        assert_eq!(parse(&cfg_tail(",\"lang\":\"zh-Hans\",\"region\":\"ZZ\",\"hour\":0,\"zone\":\"\"")), None); // 没有的地区
        assert_eq!(parse(&cfg_tail(",\"lang\":\"zh-Hans\",\"region\":\"CN\",\"hour\":3,\"zone\":\"\"")), None); // 时间制越域
        assert_eq!(parse(&cfg_tail(",\"lang\":\"zh-Hans\",\"region\":\"CN\",\"hour\":00,\"zone\":\"\"")), None); // 两位
        assert_eq!(parse(&cfg_tail(",\"lang\":\"zh-Hans\",\"region\":\"CN\",\"hour\":0,\"zone\":\"Asia/Tokyo\"")), None); // 不在该地区名下
        assert_eq!(parse(&cfg_tail(",\"lang\":\"zh-Hans\",\"region\":\"US\",\"hour\":0,\"zone\":\"US/Eastern\"")), None); // 别名不是规范名
        assert_eq!(parse(&cfg_tail(",\"lang\":\"zh-Hans\",\"region\":\"CN\",\"hour\":0,\"zone\":\"Asia/Urumqi\"")), Some(State { zone: Some(b"Asia/Urumqi"), ..State::default_state() }));
        assert_eq!(parse(&cfg_tail(",\"lang\":\"zh-Hans\",\"region\":\"CN\",\"hour\":0,\"zone\":\"Asia/Shanghai\"")), Some(State::default_state()), "写着等于默认的覆盖也收");
        assert_eq!(parse(&cfg_tail(",\"lang\":\"zh-Hans\\u4e2d\",\"region\":\"CN\",\"hour\":0,\"zone\":\"\"")), None); // 转义不合形
        assert_eq!(parse(&[0u8; 2048]), None); // 满簇垃圾
        let mut both = good.clone();
        both.extend_from_slice(&good);
        assert_eq!(parse(&both), None); // 双写叠加不得误判
        // 前五键的老拒面照旧。
        let full = cfg_tail(",\"lang\":\"zh-Hans\",\"region\":\"CN\",\"hour\":0,\"zone\":\"\"");
        assert_eq!(parse(&full[..full.len() - 1]), None, "缺右花括号");
        assert_eq!(parse(&cfg_tail(",\"lang\":\"zh-Hans\",\"region\":\"CN\",\"hour\":0,\"zone\":\"\",\"recents\":1")), Some(State { recents: 1, ..State::default_state() }));
        assert_eq!(parse(&cfg_tail(",\"lang\":\"zh-Hans\",\"region\":\"CN\",\"hour\":0,\"zone\":\"\",\"recents\":2")), None);
        assert_eq!(parse(&swap(&full, b"\"wifi\":1", b"\"wifi\":2")), None, "bool out of range");
        assert_eq!(parse(&swap(&full, b"\"bright\":800", b"\"bright\":1001")), None, "bright out of range");
        assert_eq!(parse(&swap(&full, b"\"bright\":800", b"\"bright\":0800")), None, "leading zero");
    }

    /// 旧两形：五键与六键（带分钟偏移）都读得出，语言与地区给出厂默认，偏移另行带回；新旧形
    /// 互不串认。
    #[test]
    fn legacy_forms_parse_with_defaults() {
        let five = &b"{\"wifi\":1,\"bt\":0,\"bright\":800,\"sync\":0,\"dark\":0}"[..];
        assert_eq!(parse(five), None, "十键解析不认五键形");
        assert_eq!(parse_legacy(five), Some((State::default_state(), None)));
        let six = &b"{\"wifi\":0,\"bt\":1,\"bright\":500,\"sync\":1,\"dark\":1,\"tz\":480}"[..];
        let (st, tz) = parse_legacy(six).unwrap();
        assert_eq!(tz, Some(480));
        assert_eq!((st.wifi, st.bt, st.bright, st.sync, st.dark), (false, true, 500, true, true));
        assert_eq!((st.lang, st.region.code(), st.hour, st.zone), (Lang::ZhHans, &b"CN"[..], HourSetting::Auto, None));
        for bad in ["\"tz\":841", "\"tz\":-721", "\"tz\":-0", "\"tz\":0480", "\"tz\":-", "\"tz\":+480", "\"tz\":99999999999"] {
            let text = format!("{{\"wifi\":1,\"bt\":0,\"bright\":800,\"sync\":0,\"dark\":0,{bad}}}");
            assert_eq!(parse_legacy(text.as_bytes()), None, "{bad}");
        }
        assert_eq!(parse_legacy(&cfg_tail(",\"tz\":480,\"lang\":\"zh-Hans\",\"region\":\"CN\",\"hour\":0,\"zone\":\"\"}")), None, "新旧键混写不认");
        assert_eq!(parse_legacy(&canonical(&State::default_state())), None, "旧读法不认新形");
    }

    /// 旧的分钟偏移 → 地区：常见的几个偏移落在人最多的那个地区上，时钟不跳；对不上的偏移得 None。
    #[test]
    fn region_for_offset_prefers_the_obvious_region() {
        let noon = 1_768_435_200; // 2026-01-15T00:00:00Z
        let r = |tz: i32| region_for_offset(tz, noon).map(|r| r.code().to_vec());
        assert_eq!(r(8 * 60), Some(b"CN".to_vec()));
        assert_eq!(r(9 * 60), Some(b"JP".to_vec()));
        assert_eq!(r(-5 * 60), Some(b"US".to_vec()), "the default zone of the US is New York, UTC-5 in January");
        assert_eq!(r(0), Some(b"GB".to_vec()), "London is UTC+0 in January");
        assert_eq!(r(3 * 60), Some(b"RU".to_vec()));
        assert_eq!(r(5 * 60 + 30), Some(b"IN".to_vec()));
        // 夏季问西五区：纽约夏令时是 -4，-5 落在别名表之外、按代码序扫到的第一个 -5 地区。
        let july = 1_784_092_800; // 2026-07-15T00:00:00Z
        assert_ne!(region_for_offset(-5 * 60, july).map(|r| r.code().to_vec()), Some(b"US".to_vec()));
        assert!(region_for_offset(-4 * 60, july).map(|r| r.code().to_vec()).is_some());
        // 不存在的偏移组合（+14:01）与越域值：None。
        assert_eq!(region_for_offset(14 * 60 + 1, noon), None);
        // 没有任何地区的默认时区是 +14:00（基里巴斯的默认时区是首都所在的塔拉瓦，+12）。
        assert_eq!(region_for_offset(14 * 60, noon), None);
    }

    #[test]
    fn bright_bounds() {
        let st = State { bright: 0, ..State::default_state() };
        assert_eq!(parse(&canonical(&st)), Some(st));
        let st = State { bright: BRIGHT_MAX, ..State::default_state() };
        assert_eq!(parse(&canonical(&st)), Some(st));
    }

    /// 落盘时亮度也夹回值域——写面交得出的件，读面必须读得回（其余数值键本来就夹）。
    #[test]
    fn canonical_clamps_bright_so_parse_reads_it_back() {
        for bright in [BRIGHT_MAX + 1, 999_999, u32::MAX] {
            let bytes = canonical(&State { bright, ..State::default_state() });
            assert_eq!(parse(&bytes), Some(State { bright: BRIGHT_MAX, ..State::default_state() }), "bright {bright}");
        }
        let top = State { bright: BRIGHT_MAX, ..State::default_state() };
        assert_eq!(parse(&canonical(&top)), Some(top), "值域上沿照写");
    }

    /// 域外的分钟偏移（旧形的合法域是 -720..=840）：回 None，不溢出。
    #[test]
    fn region_for_offset_out_of_domain_is_none() {
        for tz in [i32::MAX, i32::MAX / 60 + 1, i32::MIN, -1_000_000] {
            assert_eq!(region_for_offset(tz, 1_784_092_800).map(|r| r.code().to_vec()), None, "偏移 {tz}");
        }
        assert!(region_for_offset(8 * 60, 1_784_092_800).is_some(), "域内照常查得到");
    }

    /// 下发的样式密度离谱：显示比例夹到值域的一沿。窄化成 u8 之前先夹——四千倍的那个
    /// 会回卷成 128，落回值域里成了一个「合法」的错值。
    #[test]
    fn align_wm_style_clamps_extreme_densities() {
        let style = |num: u16, den: u16| WmStyle {
            dark: false,
            density_num: num,
            density_den: den,
            font_permille: 1000,
            radius_permille: 1000,
        };
        for (num, den) in [(4000u16, 1u16), (65535, 1), (1, 4000), (1, 65535)] {
            let mut st = State::default_state();
            assert!(st.align_wm_style(&style(num, den), Density::ONE), "密度 {num}/{den}");
            let want = if num > den { DSCALE_MAX } else { DSCALE_MIN };
            assert_eq!(st.dscale, want, "密度 {num}/{den}");
        }
    }
}
