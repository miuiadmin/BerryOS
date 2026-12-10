//! berry-locale —— 语言与地区（桌面三件的「语言、地区、时间制」那一条的数据面）。
//!
//! ## 做什么
//!
//! - 地区目录：ISO 3166-1 的全部两字代码，每个地区带着它在简体中文与英文下的名称、名下的时区
//!   （规则相同的别名不列，照 IANA `zone.tab` 的次序）、默认时区与是否首选十二小时制。
//!   多时区国家的默认时区取首都所在的那个。见 [`region`]、[`regions`]、[`Region`]。
//! - 界面语言：首版两种，[`Lang`]。每种语言给出自称、上下午的字样与位置、时间制的缺省值。
//! - 界面文案：[`text`] 按键取两种语言各一列的一条（设置应用的行标签与取值、上下午、应用名），
//!   键在 [`msg`]。
//! - 时刻：[`HourSetting`] 是用户的那一项（自动、十二小时制、二十四小时制），[`resolve_hour_cycle`]
//!   按地区与语言把它定成 [`HourCycle`]，[`clock`] 把一天里的秒数写成 `HH:MM` 并给出该配的
//!   上下午。
//!
//! 时区名下的偏移不在这里查——那是时区规则表 `berry-tzdb` 的事：拿 [`Region::default_zone`]
//! 给它的名字去问。两个 crate 互不依赖，消费方（启动器、设置应用）各取一张。
//!
//! ## 怎么用
//!
//! ```
//! use berry_locale::{clock, region, resolve_hour_cycle, HourCycle, HourSetting, Lang};
//!
//! let china = region(b"CN").unwrap();
//! assert_eq!(china.name(Lang::ZhHans), "中国大陆".as_bytes());
//! assert_eq!(china.default_zone(), b"Asia/Shanghai");
//! assert_eq!(china.zones().count(), 2, "Shanghai and Urumqi; the default is Shanghai");
//! let japan = region(b"JP").unwrap();
//! assert_eq!(japan.zone_count(), 1, "one zone: no time zone picker for this region");
//! let us = region(b"US").unwrap();
//! assert!(us.zone_count() > 1, "several zones: the picker shows them, New York is the default");
//! assert_eq!(us.default_zone(), b"America/New_York");
//!
//! // 自动：取地区的首选小时制——美国是十二小时制，中国是二十四小时制；设了就按设的来。
//! assert_eq!(resolve_hour_cycle(HourSetting::Auto, Lang::ZhHans, Some(us)), HourCycle::H12);
//! assert_eq!(resolve_hour_cycle(HourSetting::Auto, Lang::En, Some(china)), HourCycle::H23);
//! assert_eq!(resolve_hour_cycle(HourSetting::H12, Lang::ZhHans, Some(china)), HourCycle::H12);
//!
//! // 十二小时制：下午一点零五分写作 01:05，另配上下午——简体中文写在时刻前，英文写在时刻后。
//! let c = clock(HourCycle::H12, 13 * 3600 + 5 * 60);
//! assert_eq!(&c.text, b"01:05");
//! assert_eq!(c.meridiem.map(|m| m.is_pm), Some(true));
//! assert_eq!(Lang::ZhHans.meridiem(true), "下午".as_bytes());
//! assert!(Lang::ZhHans.meridiem_before_time() && !Lang::En.meridiem_before_time());
//! // 二十四小时制：13:05，没有上下午。
//! let c = clock(HourCycle::H23, 13 * 3600 + 5 * 60);
//! assert_eq!((c.text, c.meridiem), (*b"13:05", None));
//! ```
//!
//! ## 数据从哪来
//!
//! 表在 `tables.rs`，由 `tools/genlocale.py` 烘出、随源入册，带漂移守卫（`--check`）与自检
//! （`--selftest`），都挂 `just test-host`。数据源四样，都入库：
//!
//! 1. 时区数据快照 `user/berry-tzdb/tzdata-2026f.tar`：`iso3166.tab` 的代码、`zone.tab` 的
//!    国家到时区对照。
//! 2. `names.tsv`：地区名与首选小时制，由 `tools/dump-locale-names.swift` 从系统 locale 数据导出
//!    （Apple 的 CLDR 副本；系统版本记在它的头注里）。
//! 3. 生成器里手写的多时区国家的默认时区（按首都所在的时区）。
//! 4. `messages.tsv`：界面文案。
//!
//! 界面文案的汉字只在生成物里以字节转义出现——源码字串字面量里新出现的汉字会红开机日志的
//! 字形门，而界面文案走矢量字库，不进那张表。
//!
//! ## 形态
//!
//! 「解析器即产品」家族（berry-aiproto 同款）：客机那一侧 `no_std`，`forbid(unsafe_code)`；
//! 零依赖、零分配、零 IO。host 测试经 justfile `test-host` 显式行跑；另 `cargo check --target
//! aarch64-unknown-none` 钉客机那一侧编得过。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod tables;

use tables::{INDEX_EN, INDEX_ZH, MESSAGES, ORDER_EN, ORDER_ZH, REGIONS, STRS, ZONE_IDX};

/// 界面语言：首版两种。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    /// 简体中文（标签 `zh-Hans`）。
    ZhHans,
    /// 英文（标签 `en`）。
    En,
}

/// 生成物里地区目录的一项；读法经 [`Region`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionEntry {
    pub(crate) code: [u8; 2],
    /// bit 0：首选十二小时制。
    pub(crate) flags: u8,
    pub(crate) zones: u16,
    pub(crate) zones_len: u8,
    pub(crate) default_zone: u8,
    pub(crate) zh: u16,
    pub(crate) en: u16,
}

/// 生成物里界面文案的一项；读法经 [`text`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageEntry {
    pub(crate) key: u16,
    pub(crate) zh: u16,
    pub(crate) en: u16,
}

const FLAG_HOUR12: u8 = 1;

/// 字符串段里从 `off` 起到第一个 NUL 的那一段；偏移越界（生成物坏了）得空串，不 panic。
fn cstr(off: u16) -> &'static [u8] {
    let rest = STRS.get(off as usize..).unwrap_or(&[]);
    let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    &rest[..end]
}

/// 一个地区。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region(&'static RegionEntry);

/// 地区的数目（ISO 3166-1 alpha-2 的全部代码）。
pub const REGION_COUNT: usize = tables::REGION_COUNT;

/// 界面文案的条数。
pub const MESSAGE_COUNT: usize = tables::MESSAGE_COUNT;

/// 按两字代码取地区（区分大小写：`CN` 有，`cn` 没有）。
pub fn region(code: &[u8]) -> Option<Region> {
    if code.len() != 2 {
        return None;
    }
    REGIONS.binary_search_by(|e| e.code.as_slice().cmp(code)).ok().map(|i| Region(&REGIONS[i]))
}

/// 全部地区，按代码的字节序。
pub fn regions() -> impl Iterator<Item = Region> {
    REGIONS.iter().map(Region)
}

/// 一种语言下的地区显示序与它的字母索引——地区选择页用：先按字母分页，再列一个字母下的地区。
/// 英文按英文名排、字母取首字母；简体中文按中文名的拼音排、字母取拼音的首字母。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionIndex {
    order: &'static [u8],
    heads: &'static [u16; 27],
}

/// 取一种语言的地区显示序。
pub fn region_index(lang: Lang) -> RegionIndex {
    match lang {
        Lang::ZhHans => RegionIndex { order: &ORDER_ZH, heads: &INDEX_ZH },
        Lang::En => RegionIndex { order: &ORDER_EN, heads: &INDEX_EN },
    }
}

impl RegionIndex {
    /// 字母 `letter`（0 = A … 26 = Z）在显示序里的 (起点, 条数)；条数 0 即这个字母下没有地区。
    fn span(&self, letter: usize) -> (usize, usize) {
        let start = self.heads[letter] as usize;
        let end = if letter == 26 { self.order.len() } else { self.heads[letter + 1] as usize };
        (start, end.saturating_sub(start))
    }

    /// 显示序里的地区总数。
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// 这一语言下有地区的字母个数。
    pub fn letter_count(&self) -> usize {
        (0..27).filter(|&l| self.span(l).1 > 0).count()
    }

    /// 第 `i` 个有地区的字母（按字母序）：(字母, 在显示序里的起点, 条数)；越界得 `None`。
    pub fn letter(&self, i: usize) -> Option<(u8, usize, usize)> {
        (0..27).map(|l| (b'A' + l as u8, self.span(l))).filter(|&(_, (_, n))| n > 0).nth(i).map(|(c, (s, n))| (c, s, n))
    }

    /// 按字母找：等价于「字母是 `c` 的那一项」（`c` 是 A 到 Z 的大写）；这个字母下没有地区或
    /// `c` 不是字母得 `None`。
    pub fn letter_of(&self, c: u8) -> Option<(usize, usize)> {
        if !c.is_ascii_uppercase() {
            return None;
        }
        let span = self.span((c - b'A') as usize);
        (span.1 > 0).then_some(span)
    }

    /// 显示序里 `[start, start + count)` 的地区；越界的部分不取（`start` 过头得空，`count` 过头截到末尾）。
    pub fn slice(&self, start: usize, count: usize) -> impl Iterator<Item = Region> {
        let s = start.min(self.order.len());
        let e = s.saturating_add(count).min(self.order.len());
        self.order[s..e].iter().map(|&i| Region(&REGIONS[i as usize]))
    }
}

/// 时区的显示名：IANA 名的最后一段，下划线换空格——`America/New_York` → `New York`、`Asia/Shanghai`
/// → `Shanghai`、`UTC` → `UTC`。写进 `out`，返回字节数；装不下得 `None`。
pub fn zone_display(zone: &[u8], out: &mut [u8]) -> Option<usize> {
    let last = zone.rsplit(|&b| b == b'/').next().unwrap_or(zone);
    if last.is_empty() || last.len() > out.len() {
        return None;
    }
    let n = last.len();
    out[..n].iter_mut().zip(last).for_each(|(o, &b)| *o = if b == b'_' { b' ' } else { b });
    Some(n)
}

impl Region {
    /// ISO 3166-1 alpha-2 代码（两个大写字母）。
    pub fn code(&self) -> &'static [u8] {
        &self.0.code
    }

    /// 这种语言下的地区名（UTF-8）。
    pub fn name(&self, lang: Lang) -> &'static [u8] {
        cstr(match lang {
            Lang::ZhHans => self.0.zh,
            Lang::En => self.0.en,
        })
    }

    /// 名下有几个时区。
    pub fn zone_count(&self) -> usize {
        self.0.zones_len as usize
    }

    /// 名下的第 `i` 个时区（IANA 名）；越界得 `None`。
    pub fn zone(&self, i: usize) -> Option<&'static [u8]> {
        // 时区下标是全表共用的池：先按本地区的条数拦住，否则越界会读到下一个地区的第一个。
        if i >= self.zone_count() {
            return None;
        }
        let idx = ZONE_IDX[self.0.zones as usize + i];
        Some(cstr(idx))
    }

    /// 名下的全部时区，照 IANA `zone.tab` 的次序。
    pub fn zones(&self) -> impl Iterator<Item = &'static [u8]> {
        let this = *self;
        (0..this.zone_count()).map(move |i| this.zone(i).unwrap_or(&[]))
    }

    /// 默认时区：只有一个时区的就是它；多时区国家取首都所在的那个。
    pub fn default_zone(&self) -> &'static [u8] {
        self.zone(self.0.default_zone as usize).unwrap_or(&[])
    }

    /// 这个地区是否首选十二小时制。
    pub fn prefers_12_hour(&self) -> bool {
        self.0.flags & FLAG_HOUR12 != 0
    }
}

/// 界面文案的键。
pub mod msg {
    /// 上下午：上午 / AM。
    pub const MERIDIEM_AM: &[u8] = b"meridiem.am";
    /// 上下午：下午 / PM。
    pub const MERIDIEM_PM: &[u8] = b"meridiem.pm";
    /// 语言的自称（英文）：English。
    pub const LANG_SELF_EN: &[u8] = b"lang.self.en";
    /// 语言的自称（简体中文）：简体中文。
    pub const LANG_SELF_ZH: &[u8] = b"lang.self.zh";
    /// 应用的标题：设置。
    pub const SETTINGS_TITLE: &[u8] = b"settings.title";
    /// 设置主页上进入「语言与时间」那一页的行标签。
    pub const SETTINGS_LANG_TIME: &[u8] = b"settings.lang_time";
    /// 设置：语言。
    pub const SETTINGS_LANGUAGE: &[u8] = b"settings.language";
    /// 设置：多任务卡片排布。
    pub const SETTINGS_RECENTS: &[u8] = b"settings.recents";
    /// 设置：多任务排布——悬浮卡片。
    pub const SETTINGS_RECENTS_FLOATING: &[u8] = b"settings.recents.floating";
    /// 设置：多任务排布——卡片堆叠。
    pub const SETTINGS_RECENTS_STACKED: &[u8] = b"settings.recents.stacked";
    /// 设置：地区。
    pub const SETTINGS_REGION: &[u8] = b"settings.region";
    /// 设置：时间格式。
    pub const SETTINGS_TIME_FORMAT: &[u8] = b"settings.time_format";
    /// 设置：时间格式的取值——自动。
    pub const SETTINGS_TIME_FORMAT_AUTO: &[u8] = b"settings.time_format.auto";
    /// 设置：时间格式的取值——12 小时制。
    pub const SETTINGS_TIME_FORMAT_12: &[u8] = b"settings.time_format.12";
    /// 设置：时间格式的取值——24 小时制。
    pub const SETTINGS_TIME_FORMAT_24: &[u8] = b"settings.time_format.24";
    /// 设置：时区。
    pub const SETTINGS_TIME_ZONE: &[u8] = b"settings.time_zone";
    /// 设置：Wi-Fi。
    pub const SETTINGS_WIFI: &[u8] = b"settings.wifi";
    /// 设置：蓝牙。
    pub const SETTINGS_BLUETOOTH: &[u8] = b"settings.bluetooth";
    /// 设置：亮度。
    pub const SETTINGS_BRIGHTNESS: &[u8] = b"settings.brightness";
    /// 设置：自动同步。
    pub const SETTINGS_AUTO_SYNC: &[u8] = b"settings.auto_sync";
    /// 设置：深色模式。
    pub const SETTINGS_DARK_THEME: &[u8] = b"settings.dark_theme";
    /// 设置主页上进入「显示」那一页的行标签。
    pub const SETTINGS_DISPLAY: &[u8] = b"settings.display";
    /// 设置：显示大小（显示比例）。
    pub const SETTINGS_DISPLAY_SCALE: &[u8] = b"settings.display_scale";
    /// 设置：字体大小（字号比例）。
    pub const SETTINGS_FONT_SCALE: &[u8] = b"settings.font_scale";
    /// 设置：圆角（主题圆角系数）。
    pub const SETTINGS_CORNER_RADIUS: &[u8] = b"settings.corner_radius";
}

/// 界面文案：按键取这种语言下的那一条；没有这个键得 `None`。
pub fn text(lang: Lang, key: &[u8]) -> Option<&'static [u8]> {
    let e = &MESSAGES[MESSAGES.binary_search_by(|e| cstr(e.key).cmp(key)).ok()?];
    Some(cstr(match lang {
        Lang::ZhHans => e.zh,
        Lang::En => e.en,
    }))
}

/// 应用在桌面与切换器里的名字：按应用号查 `app.<小写应用号>` 这条文案（`BROWSER` →
/// `app.browser`）；没有这条文案得 `None`，调用方回落到应用登记的名字。
pub fn app_name(lang: Lang, app_id: &[u8]) -> Option<&'static [u8]> {
    const MAX: usize = 40;
    let n = app_id.len();
    if n == 0 || n > MAX - 4 || !app_id.iter().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    let mut key = [0u8; MAX];
    key[..4].copy_from_slice(b"app.");
    for (i, &b) in app_id.iter().enumerate() {
        key[4 + i] = b.to_ascii_lowercase();
    }
    text(lang, &key[..4 + n])
}

/// 时间制。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HourCycle {
    /// 十二小时制：`12:30`，配上下午。
    H12,
    /// 二十四小时制：`00:30`、`13:05`。
    H23,
}

/// 用户在设置里选的那一项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HourSetting {
    /// 自动：按地区（地区不明就按语言）。
    Auto,
    /// 十二小时制。
    H12,
    /// 二十四小时制。
    H23,
}

impl HourSetting {
    /// 设置文件里的那个字节：0 自动、1 十二小时制、2 二十四小时制。
    pub fn from_byte(b: u8) -> Option<HourSetting> {
        match b {
            0 => Some(HourSetting::Auto),
            1 => Some(HourSetting::H12),
            2 => Some(HourSetting::H23),
            _ => None,
        }
    }

    /// 写回设置文件的那个字节。
    pub fn to_byte(self) -> u8 {
        match self {
            HourSetting::Auto => 0,
            HourSetting::H12 => 1,
            HourSetting::H23 => 2,
        }
    }
}

/// 定下时间制：设了就按设的；自动时取地区的首选小时制，没有地区就取语言的缺省（简体中文
/// 二十四小时制，英文十二小时制）。
pub fn resolve_hour_cycle(setting: HourSetting, lang: Lang, region: Option<Region>) -> HourCycle {
    match setting {
        HourSetting::H12 => HourCycle::H12,
        HourSetting::H23 => HourCycle::H23,
        HourSetting::Auto => {
            if region.map_or(lang.default_hour12(), |r| r.prefers_12_hour()) {
                HourCycle::H12
            } else {
                HourCycle::H23
            }
        }
    }
}

/// 一个 UTC 时刻加上时区偏移之后落在一天里的第几秒（0..86400）；偏移东正西负，时刻为负也成立。
/// 相加饱和——调用方递来 i64 的两端也不溢出。
pub fn local_secs(unix: i64, utoff: i32) -> u32 {
    unix.saturating_add(utoff as i64).rem_euclid(86_400) as u32
}

/// 该配的上下午。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meridiem {
    /// 是否下午（正午十二点起算下午）。
    pub is_pm: bool,
}

/// 写好的时刻。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    /// `HH:MM`，两位补零。
    pub text: [u8; 5],
    /// 十二小时制下该配的上下午；二十四小时制下是 `None`。
    pub meridiem: Option<Meridiem>,
}

/// 把一天里的秒数写成时刻。
pub fn clock(cycle: HourCycle, secs_of_day: u32) -> Clock {
    let s = secs_of_day.min(86_399);
    let (h, m) = (s / 3600, (s / 60) % 60);
    let text = [b'0' + (h / 10) as u8, b'0' + (h % 10) as u8, b':', b'0' + (m / 10) as u8, b'0' + (m % 10) as u8];
    match cycle {
        HourCycle::H23 => Clock { text, meridiem: None },
        HourCycle::H12 => {
            // 十二小时制里 0 点与 12 点都写作 12（h12 的写法，与各家手机状态栏一致）。
            let h12 = if h % 12 == 0 { 12 } else { h % 12 };
            let text = [b'0' + (h12 / 10) as u8, b'0' + (h12 % 10) as u8, b':', text[3], text[4]];
            Clock { text, meridiem: Some(Meridiem { is_pm: h >= 12 }) }
        }
    }
}

impl Lang {
    /// 首版的全部语言。
    pub const ALL: [Lang; 2] = [Lang::ZhHans, Lang::En];

    /// 设置文件里的语言标签（`zh-Hans`、`en`）→ 语言；别的标签得 `None`。
    pub fn from_tag(tag: &[u8]) -> Option<Lang> {
        match tag {
            b"zh-Hans" => Some(Lang::ZhHans),
            b"en" => Some(Lang::En),
            _ => None,
        }
    }

    /// 写回设置文件的语言标签。
    pub fn tag(&self) -> &'static [u8] {
        match self {
            Lang::ZhHans => b"zh-Hans",
            Lang::En => b"en",
        }
    }

    /// 用这种语言写自己的名字（语言选择列表里各用各的写法）。
    pub fn self_name(&self) -> &'static [u8] {
        match self {
            Lang::ZhHans => text(*self, msg::LANG_SELF_ZH),
            Lang::En => text(*self, msg::LANG_SELF_EN),
        }
        .unwrap_or(&[])
    }

    /// 上下午的字样：上午 / 下午，AM / PM。
    pub fn meridiem(&self, is_pm: bool) -> &'static [u8] {
        text(*self, if is_pm { msg::MERIDIEM_PM } else { msg::MERIDIEM_AM }).unwrap_or(&[])
    }

    /// 上下午写在时刻之前（简体中文）还是之后（英文）。
    pub fn meridiem_before_time(&self) -> bool {
        matches!(self, Lang::ZhHans)
    }

    /// 时间制的缺省值：地区不明时用。简体中文二十四小时制，英文十二小时制。
    pub fn default_hour12(&self) -> bool {
        matches!(self, Lang::En)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 生成物自洽：代码严格升序、时区下标指得到字符串、文案的键严格升序。
    #[test]
    fn generated_tables_are_well_formed() {
        assert!(REGIONS.windows(2).all(|w| w[0].code < w[1].code));
        for r in REGIONS.iter() {
            assert!(r.zones_len >= 1);
            assert!((r.default_zone as usize) < r.zones_len as usize);
            assert!(!cstr(r.zh).is_empty() && !cstr(r.en).is_empty());
        }
        assert!(MESSAGES.windows(2).all(|w| cstr(w[0].key) < cstr(w[1].key)));
        assert_eq!(REGION_COUNT, REGIONS.len());
    }

    /// 一天里的秒数：偏移东正西负、负时刻、夏令时偏移的非整点都落在 0..86400。
    #[test]
    fn local_secs_wraps() {
        assert_eq!(local_secs(0, 0), 0);
        assert_eq!(local_secs(0, 8 * 3600), 8 * 3600);
        assert_eq!(local_secs(86_400 - 1, 3600), 3599);
        assert_eq!(local_secs(86_400, 8 * 3600), 8 * 3600);
        assert_eq!(local_secs(-1, 0), 86_399);
        assert_eq!(local_secs(-1, -5 * 3600), 86_399 - 5 * 3600);
        assert_eq!(local_secs(1_000_000, 5 * 3600 + 45 * 60), 1_000_000_i64.rem_euclid(86_400) as u32 + 20_700);
        // i64 的上界加偏移不溢出，结果仍落在一天之内。
        assert!(local_secs(i64::MAX, 14 * 3600) < 86_400);
        assert!(local_secs(i64::MIN, -12 * 3600) < 86_400);
    }
}
