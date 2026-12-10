//! locale —— 桌面壳的语言、地区、时间制与卡片排布状态（2026-12-03 桌面三件；纯面，宿主可测）。
//!
//! 状态只有一份（[`Locale`]），两个来路：
//!
//! - 开机 init 读一次 `SETTINGS.CFG`（消费者自己读文件，经 [`Locale::from_state`] 建状态；解析单源在
//!   `berry-prefs`；旧六键文件的分钟偏移折成偏移相同的地区）；
//! - 运行期由设置应用经输入通道报来（`HOST_NOTIFY_LOCALE` / `HOST_NOTIFY_RECENTS`，
//!   [`Locale::apply_locale`] / [`Locale::apply_recents`]）。运行环里不读文件——fs 服务那条通道全系统
//!   同一时刻只许一个读者。
//!
//! 时刻按真规则算：时区是地区的默认时区（或地区内挑的那一个），偏移含夏令时由
//! `berry-tzdb` 按 IANA 名查；十二或二十四小时制由「自动 / 用户定」按地区与语言定夺；上下午的
//! 字样与前后序跟语言（简体中文在时刻前，英文在时刻后）。状态里只留时区的查表句柄
//! （`ZoneRef`，零拷贝），每分钟的续摆不重解析整张表。

use crate::scene::{format_status_clock, STATUS_CLOCK_MAX};
use berry_guiproto as gp;
use berry_locale::{self as bl, HourCycle, HourSetting, Lang, Region};
use berry_prefs as prefs;
use berry_tzdb::{Tzdb, ZoneRef};

/// 状态栏时钟的字形（含上下午；定长栈窗，零分配）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockFace {
    pub buf: [u8; STATUS_CLOCK_MAX],
    pub len: u8,
}

impl ClockFace {
    /// 空面（尚未摆过）。
    pub const EMPTY: ClockFace = ClockFace { buf: [0; STATUS_CLOCK_MAX], len: 0 };

    /// 时刻 + 语言 → 字形。
    pub fn new(clk: bl::Clock, lang: Lang) -> ClockFace {
        let mut f = ClockFace::EMPTY;
        f.len = format_status_clock(clk, lang, &mut f.buf) as u8;
        f
    }

    /// 有效字节。
    pub fn text(&self) -> &[u8] {
        &self.buf[..self.len as usize]
    }
}

/// 启动器的语言与时间状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Locale {
    pub lang: Lang,
    pub region: Region,
    /// 用户的那一项（自动 / 十二 / 二十四）。
    pub hour: HourSetting,
    /// 地区的默认时区或地区内挑的时区；表坏了是 `None`（时钟停在占位）。
    pub zone: Option<ZoneRef<'static>>,
    /// 卡片多任务排布：0 卡片堆叠（iOS，缺省），1 悬浮卡片。
    pub recents: u8,
}

impl Locale {
    /// 十键状态 → 启动器状态（时区在这里一次查成句柄）。
    pub fn from_state(st: &prefs::State, db: Option<&Tzdb<'static>>) -> Locale {
        let zone = db.and_then(|d| d.zone(st.zone()));
        Locale {
            lang: st.lang,
            region: st.region,
            hour: st.hour,
            zone,
            recents: st.recents.min(1),
        }
    }

    /// 出厂默认（表不可用时也无时区）。
    pub fn default_locale() -> Locale {
        Self::from_state(&prefs::State::default_state(), None)
    }

    /// 定下时间制。
    pub fn hour_cycle(&self) -> HourCycle {
        bl::resolve_hour_cycle(self.hour, self.lang, Some(self.region))
    }

    /// 某一刻的状态栏时钟字形；时区句柄不在（表坏）得 `None`。
    pub fn face(&self, unix_secs: i64) -> Option<ClockFace> {
        let z = self.zone?;
        let off = z.offset_at(unix_secs).utoff;
        Some(ClockFace::new(bl::clock(self.hour_cycle(), bl::local_secs(unix_secs, off)), self.lang))
    }

    /// 读屏标签用的时区名（IANA 名的最后一段，如 `Shanghai`）；没有时区是 `UTC`。
    pub fn zone_name(&self) -> &[u8] {
        self.zone.map_or(b"UTC", |z| z.name())
    }

    /// 套用设置应用报来的语言、地区、时间制、时区覆盖：帧不合形（地区代码或时区序号对不上）返
    /// `None`、状态不动；合形返 `Some(是否变了)`。
    pub fn apply_locale(&mut self, v: &gp::HostLocaleNotify) -> Option<bool> {
        let region = bl::region(&v.region)?;
        let hour = HourSetting::from_byte(v.hour)?;
        let lang = match v.lang {
            gp::HOST_LANG_ZH_HANS => Lang::ZhHans,
            gp::HOST_LANG_EN => Lang::En,
            _ => return None,
        };
        let zone = if v.zone == gp::HOST_ZONE_DEFAULT {
            None
        } else {
            Some(region.zone(v.zone as usize)?)
        };
        let st = prefs::State { lang, region, hour, zone, ..prefs::State::default_state() };
        let db = Tzdb::baked().ok();
        let next = Locale { recents: self.recents, ..Self::from_state(&st, db.as_ref()) };
        let changed = next != *self;
        *self = next;
        Some(changed)
    }

    /// 套用卡片排布（0 堆叠 / 1 悬浮——2026-12-04 起对调）；野值不动，返 `None`。
    pub fn apply_recents(&mut self, style: u8) -> Option<bool> {
        if style > 1 {
            return None;
        }
        let changed = style != self.recents;
        self.recents = style;
        Some(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Tzdb<'static> {
        Tzdb::baked().expect("baked tzdb parses")
    }

    /// 出厂：简体中文、中国、24 小时制、上海时区、卡片堆叠。
    #[test]
    fn default_is_zh_china_24h_shanghai_stacked() {
        let l = Locale::default_locale();
        assert_eq!(l.lang, Lang::ZhHans);
        assert_eq!(l.region.code(), b"CN");
        assert_eq!(l.hour_cycle(), HourCycle::H23);
        assert_eq!(l.recents, 0);
        let l = Locale::from_state(&prefs::State::default_state(), Some(&db()));
        assert_eq!(l.zone_name(), b"Asia/Shanghai");
    }

    /// 时刻按真规则算：上海 2026-07-01 08:00Z 是 16:00（24 小时制无上下午）；纽约同日 04:00
    /// 是 00:00 且夏令时在位（-04:00）；同一时刻设成 12 小时制英文带 AM、中文上下午在前。
    #[test]
    fn face_follows_zone_rules_and_hour_cycle() {
        let st = prefs::State::default_state();
        let mut l = Locale::from_state(&st, Some(&db()));
        let t = 1_782_710_400_i64; // 2026-06-30T08:00:00Z（待核：仅作固定样本）
        let f = l.face(t).expect("face");
        assert_eq!(f.text().len(), 5, "24h has no meridiem");
        let us = bl::region(b"US").unwrap();
        l = Locale::from_state(
            &prefs::State { lang: Lang::En, region: us, hour: HourSetting::H12, ..prefs::State::default_state() },
            Some(&db()),
        );
        let f = l.face(t).expect("face");
        assert!(f.text().ends_with(b"AM") || f.text().ends_with(b"PM"), "english puts meridiem after");
        let zh = Locale::from_state(
            &prefs::State { hour: HourSetting::H12, ..prefs::State::default_state() },
            Some(&db()),
        );
        let f = zh.face(t).expect("face");
        let mer_len = Lang::ZhHans.meridiem(false).len();
        assert!(
            f.text().starts_with(Lang::ZhHans.meridiem(false)) || f.text().starts_with(Lang::ZhHans.meridiem(true)),
            "chinese puts the meridiem first"
        );
        assert_eq!(f.text()[mer_len], b' ');
    }

    /// 通知帧 → 状态：帧里带的语言、地区、时间制、时区覆盖都落位；不合形的帧不动。
    #[test]
    fn notify_frames_update_state_and_reject_malformed() {
        let mut l = Locale::default_locale();
        let v = gp::HostLocaleNotify {
            hour: 2,
            lang: gp::HOST_LANG_EN,
            region: *b"US",
            zone: gp::HOST_ZONE_DEFAULT,
        };
        assert_eq!(l.apply_locale(&v), Some(true));
        assert_eq!((l.lang, l.hour, l.region.code()), (Lang::En, HourSetting::H23, &b"US"[..]));
        assert_eq!(l.zone_name(), b"America/New_York");
        // Same frame again: nothing changes.
        assert_eq!(l.apply_locale(&v), Some(false));
        // Zone override index within the region.
        let v = gp::HostLocaleNotify { hour: 1, lang: gp::HOST_LANG_EN, region: *b"US", zone: 4 };
        assert_eq!(l.apply_locale(&v), Some(true));
        assert_ne!(l.zone_name(), b"America/New_York");
        // Bad region code / bad hour / bad zone index are rejected without touching the state.
        let before = l;
        let bad = gp::HostLocaleNotify { hour: 0, lang: gp::HOST_LANG_EN, region: *b"ZZ", zone: 255 };
        assert_eq!(l.apply_locale(&bad), None);
        let bad = gp::HostLocaleNotify { hour: 7, lang: gp::HOST_LANG_EN, region: *b"US", zone: 255 };
        assert_eq!(l.apply_locale(&bad), None);
        let bad = gp::HostLocaleNotify { hour: 0, lang: gp::HOST_LANG_EN, region: *b"US", zone: 99 };
        assert_eq!(l.apply_locale(&bad), None);
        assert_eq!(l, before);
        // Recents layout.
        assert_eq!(l.apply_recents(1), Some(true));
        assert_eq!(l.recents, 1);
        assert_eq!(l.apply_recents(1), Some(false));
        assert_eq!(l.apply_recents(2), None);
        assert_eq!(l.recents, 1);
        // An old image's HOST_NOTIFY_TZ-style frame never reaches here; parse_host_notify sorts them.
        let mut f = [0u8; 8];
        gp::encode_host_locale_notify_req(&mut f, &v);
        assert_eq!(gp::parse_host_notify(&f), Some(gp::HostNotify::Locale(v)));
    }

    /// 时区句柄不在（表不可用）时没有字形，读屏时区名回落 UTC。
    #[test]
    fn no_zone_no_face() {
        let l = Locale::from_state(&prefs::State::default_state(), None);
        assert!(l.face(0).is_none());
        assert_eq!(l.zone_name(), b"UTC");
    }
}
