//! berry-locale 在入库那张表上的钉板：地区目录全量自洽、几个样板的读数、文案、时刻写法与
//! 时间制的定夺。交叉面一条：地区名下的每个时区在时区规则表 `berry-tzdb` 里都查得到。

use berry_locale::{
    app_name, clock, region, region_index, regions, resolve_hour_cycle, text, zone_display, HourCycle, HourSetting, Lang,
    Meridiem, RegionIndex, MESSAGE_COUNT, REGION_COUNT,
};
use berry_tzdb::Tzdb;

fn zh(s: &str) -> &[u8] {
    s.as_bytes()
}

/// 目录全量：恰 249 个地区、代码严格升序且都是两个大写字母、名字不空且装得进界面库的内联文本、
/// 默认时区在自己的时区里、每个时区在时区规则表里查得到。
#[test]
fn region_directory_is_complete_and_consistent() {
    let all: Vec<_> = regions().collect();
    assert_eq!(all.len(), REGION_COUNT);
    assert_eq!(REGION_COUNT, 249);
    let tz = Tzdb::baked().unwrap();
    let mut multi = 0usize;
    let mut zones = 0usize;
    for (i, r) in all.iter().enumerate() {
        let code = r.code();
        assert_eq!(code.len(), 2);
        assert!(code.iter().all(|b| b.is_ascii_uppercase()), "{code:?}");
        if i > 0 {
            assert!(all[i - 1].code() < code, "codes strictly ascending at {code:?}");
        }
        assert_eq!(region(code), Some(*r), "lookup by code finds {code:?}");
        for lang in Lang::ALL {
            let name = r.name(lang);
            assert!(!name.is_empty() && name.len() < 64, "{code:?} name too long or empty");
            assert!(core::str::from_utf8(name).is_ok(), "{code:?} name is UTF-8");
        }
        assert!(r.zone_count() >= 1, "{code:?} has at least one zone");
        if r.zone_count() > 1 {
            multi += 1;
        }
        let default = r.default_zone();
        assert!(r.zones().any(|z| z == default), "{code:?}: default zone is one of its zones");
        let mut prev: Option<&[u8]> = None;
        for z in r.zones() {
            zones += 1;
            assert!(tz.zone(z).is_some(), "{code:?}: zone {} is in the tzdb table", String::from_utf8_lossy(z));
            assert!(prev != Some(z), "{code:?}: zone listed twice");
            prev = Some(z);
        }
        assert!(r.zone(r.zone_count()).is_none(), "{code:?}: zone() past the end is None");
    }
    assert_eq!(multi, 31, "31 regions have more than one zone");
    assert_eq!(zones, 420, "420 zone entries across all regions");
    assert_eq!(region(b""), None);
    assert_eq!(region(b"C"), None);
    assert_eq!(region(b"CHN"), None);
    assert_eq!(region(b"cn"), None, "codes are case-sensitive");
    assert_eq!(region(b"ZZ"), None, "no such region");
    assert_eq!(region(b"XK"), None, "Kosovo is not an ISO 3166-1 code");
}

/// 单时区的地区：默认时区就是那一个，选择页不出时区行。
#[test]
fn single_zone_regions() {
    for (code, name_zh, name_en, zone) in [
        (&b"JP"[..], "日本", "Japan", &b"Asia/Tokyo"[..]),
        (&b"GB"[..], "英国", "United Kingdom", &b"Europe/London"[..]),
        (&b"FR"[..], "法国", "France", &b"Europe/Paris"[..]),
        (&b"KR"[..], "韩国", "South Korea", &b"Asia/Seoul"[..]),
        (&b"SG"[..], "新加坡", "Singapore", &b"Asia/Singapore"[..]),
        (&b"IN"[..], "印度", "India", &b"Asia/Kolkata"[..]),
        (&b"CI"[..], "科特迪瓦", "Côte d’Ivoire", &b"Africa/Abidjan"[..]),
        (&b"BV"[..], "布韦岛", "Bouvet Island", &b"UTC"[..]),
    ] {
        let r = region(code).unwrap();
        assert_eq!(r.zone_count(), 1, "{code:?}");
        assert_eq!(r.default_zone(), zone, "{code:?}");
        assert_eq!(r.name(Lang::ZhHans), zh(name_zh), "{code:?}");
        assert_eq!(r.name(Lang::En), zh(name_en), "{code:?}");
    }
}

/// 多时区的地区：默认时区取首都所在的那个；时区照 zone.tab 的次序，都是规范名。
#[test]
fn multi_zone_regions_default_to_the_capital_zone() {
    for (code, default, count) in [
        (&b"US"[..], &b"America/New_York"[..], 29usize),
        (&b"CA"[..], &b"America/Toronto"[..], 23),
        (&b"AU"[..], &b"Australia/Sydney"[..], 12),
        (&b"RU"[..], &b"Europe/Moscow"[..], 26),
        (&b"BR"[..], &b"America/Sao_Paulo"[..], 16),
        (&b"MX"[..], &b"America/Mexico_City"[..], 12),
        (&b"ID"[..], &b"Asia/Jakarta"[..], 4),
        (&b"CN"[..], &b"Asia/Shanghai"[..], 2),
        (&b"KZ"[..], &b"Asia/Almaty"[..], 7),
        (&b"GL"[..], &b"America/Nuuk"[..], 4),
        (&b"NZ"[..], &b"Pacific/Auckland"[..], 2),
        (&b"PT"[..], &b"Europe/Lisbon"[..], 3),
        (&b"ES"[..], &b"Europe/Madrid"[..], 3),
        (&b"AQ"[..], &b"Antarctica/McMurdo"[..], 10),
    ] {
        let r = region(code).unwrap();
        assert_eq!(r.zone_count(), count, "{code:?}");
        assert_eq!(r.default_zone(), default, "{code:?}");
        assert!(r.zones().all(|z| !z.contains(&b' ')), "{code:?}: canonical zone names");
    }
    // 中国名下两个时区：上海与乌鲁木齐。
    let cn = region(b"CN").unwrap();
    assert_eq!(cn.zones().collect::<Vec<_>>(), vec![&b"Asia/Shanghai"[..], &b"Asia/Urumqi"[..]]);
    // 没有时区记录的两处给 UTC。
    assert_eq!(region(b"HM").unwrap().default_zone(), b"UTC");
}

/// 首选小时制：美洲、澳洲、印度、东南亚一带是十二小时制；中国、欧洲、日本、巴西是二十四小时制
/// （读数与导出的 names.tsv 逐个核过）。
#[test]
fn preferred_hour_cycle_per_region() {
    let twelve = |code: &[u8]| region(code).unwrap().prefers_12_hour();
    for code in [
        &b"US"[..], b"CA", b"AU", b"IN", b"NZ", b"MX", b"KR", b"SG", b"HK", b"TW", b"EG", b"SA", b"PH", b"BD", b"AR",
        b"CL", b"KP",
    ] {
        assert!(twelve(code), "{code:?} prefers 12-hour");
    }
    for code in [&b"CN"[..], b"GB", b"DE", b"FR", b"JP", b"RU", b"VN", b"TH", b"TR", b"IL", b"BR"] {
        assert!(!twelve(code), "{code:?} prefers 24-hour");
    }
    let (mut h12, mut h23) = (0usize, 0usize);
    for r in regions() {
        if r.prefers_12_hour() {
            h12 += 1
        } else {
            h23 += 1
        }
    }
    assert_eq!((h12, h23), (104, 145), "per the exported names.tsv");
}

/// 界面文案：键取得到、两种语言各一条；没有的键得 `None`。
#[test]
fn messages_in_both_languages() {
    for (key, zh_text, en_text) in [
        (berry_locale::msg::MERIDIEM_AM, "上午", "AM"),
        (berry_locale::msg::MERIDIEM_PM, "下午", "PM"),
        (berry_locale::msg::SETTINGS_LANGUAGE, "语言", "Language"),
        (berry_locale::msg::SETTINGS_REGION, "地区", "Region"),
        (berry_locale::msg::SETTINGS_TIME_FORMAT, "时间格式", "Time format"),
        (berry_locale::msg::SETTINGS_TIME_FORMAT_AUTO, "自动", "Auto"),
        (berry_locale::msg::SETTINGS_TIME_FORMAT_12, "12 小时制", "12-hour"),
        (berry_locale::msg::SETTINGS_TIME_FORMAT_24, "24 小时制", "24-hour"),
        (berry_locale::msg::SETTINGS_TIME_ZONE, "时区", "Time zone"),
        (berry_locale::msg::SETTINGS_WIFI, "Wi-Fi", "Wi-Fi"),
        (berry_locale::msg::SETTINGS_BLUETOOTH, "蓝牙", "Bluetooth"),
        (berry_locale::msg::SETTINGS_BRIGHTNESS, "亮度", "Brightness"),
        (berry_locale::msg::SETTINGS_AUTO_SYNC, "自动同步", "Auto-sync"),
        (berry_locale::msg::SETTINGS_DARK_THEME, "深色模式", "Dark theme"),
    ] {
        assert_eq!(text(Lang::ZhHans, key), Some(zh(zh_text)), "{key:?}");
        assert_eq!(text(Lang::En, key), Some(zh(en_text)), "{key:?}");
    }
    // 显示页的四条（2026-12-05）：汉字写成字节转义，源码里不添新的汉字字面量（开机日志字形门）。
    for (key, zh_text, en_text) in [
        (berry_locale::msg::SETTINGS_DISPLAY, &b"\xe6\x98\xbe\xe7\xa4\xba"[..], &b"Display"[..]),
        (berry_locale::msg::SETTINGS_DISPLAY_SCALE, &b"\xe6\x98\xbe\xe7\xa4\xba\xe5\xa4\xa7\xe5\xb0\x8f"[..], &b"Display size"[..]),
        (berry_locale::msg::SETTINGS_FONT_SCALE, &b"\xe5\xad\x97\xe4\xbd\x93\xe5\xa4\xa7\xe5\xb0\x8f"[..], &b"Font size"[..]),
        (berry_locale::msg::SETTINGS_CORNER_RADIUS, &b"\xe5\x9c\x86\xe8\xa7\x92"[..], &b"Corner radius"[..]),
    ] {
        assert_eq!(text(Lang::ZhHans, key), Some(zh_text), "{key:?}");
        assert_eq!(text(Lang::En, key), Some(en_text), "{key:?}");
    }
    assert_eq!(text(Lang::ZhHans, b"no.such.key"), None);
    assert_eq!(text(Lang::En, b""), None);
    assert_eq!(text(Lang::En, b"settings.languag"), None);
    assert_eq!(MESSAGE_COUNT, 33);
    // 每一条取出来都是合法 UTF-8，不空，装得进界面库的内联文本。
    for key in ALL_KEYS {
        for lang in Lang::ALL {
            let s = text(lang, key).unwrap_or_else(|| panic!("{key:?} is in the table"));
            assert!(core::str::from_utf8(s).is_ok() && !s.is_empty() && s.len() < 64, "{key:?}");
        }
    }
}

/// 入库的全部文案键（按键的字节序）。
const ALL_KEYS: [&[u8]; 33] = [
    b"app.browser",
    b"app.camera",
    b"app.contacts",
    b"app.files",
    b"app.mms",
    b"app.photos",
    b"app.settings",
    b"app.terminal",
    b"lang.self.en",
    b"lang.self.zh",
    b"meridiem.am",
    b"meridiem.pm",
    b"settings.auto_sync",
    b"settings.bluetooth",
    b"settings.brightness",
    b"settings.corner_radius",
    b"settings.dark_theme",
    b"settings.display",
    b"settings.display_scale",
    b"settings.font_scale",
    b"settings.lang_time",
    b"settings.language",
    b"settings.recents",
    b"settings.recents.floating",
    b"settings.recents.stacked",
    b"settings.region",
    b"settings.time_format",
    b"settings.time_format.12",
    b"settings.time_format.24",
    b"settings.time_format.auto",
    b"settings.time_zone",
    b"settings.title",
    b"settings.wifi",
];

/// 应用的名字按应用号查得到；没有这条文案的应用号得 `None`。
#[test]
fn app_names_follow_the_language() {
    assert_eq!(app_name(Lang::ZhHans, b"BROWSER"), Some(zh("浏览器")));
    assert_eq!(app_name(Lang::En, b"BROWSER"), Some(zh("Browser")));
    assert_eq!(app_name(Lang::ZhHans, b"TERMINAL"), Some(zh("终端")));
    assert_eq!(app_name(Lang::ZhHans, b"berry-term"), None, "the key follows the manifest app id");
    assert_eq!(app_name(Lang::En, b"SETTINGS"), Some(zh("Settings")));
    assert_eq!(app_name(Lang::ZhHans, b"APPDEMO"), None);
    assert_eq!(app_name(Lang::ZhHans, b""), None);
    assert_eq!(app_name(Lang::ZhHans, b"A B"), None);
    assert_eq!(app_name(Lang::ZhHans, &[0u8; 40]), None);
}

/// 语言：标签往返、自称、上下午的字样与位置、时间制的缺省。
#[test]
fn language_facts() {
    assert_eq!(Lang::ALL, [Lang::ZhHans, Lang::En]);
    for lang in Lang::ALL {
        assert_eq!(Lang::from_tag(lang.tag()), Some(lang));
    }
    assert_eq!(Lang::from_tag(b"zh"), None);
    assert_eq!(Lang::from_tag(b"zh-Hans-CN"), None);
    assert_eq!(Lang::from_tag(b"EN"), None);
    assert_eq!(Lang::from_tag(b"fr"), None);
    assert_eq!(Lang::ZhHans.tag(), b"zh-Hans");
    assert_eq!(Lang::En.tag(), b"en");
    assert_eq!(Lang::ZhHans.self_name(), zh("简体中文"));
    assert_eq!(Lang::En.self_name(), zh("English"));
    assert_eq!(Lang::ZhHans.meridiem(false), zh("上午"));
    assert_eq!(Lang::ZhHans.meridiem(true), zh("下午"));
    assert_eq!(Lang::En.meridiem(false), zh("AM"));
    assert_eq!(Lang::En.meridiem(true), zh("PM"));
    assert!(Lang::ZhHans.meridiem_before_time());
    assert!(!Lang::En.meridiem_before_time());
    assert!(!Lang::ZhHans.default_hour12());
    assert!(Lang::En.default_hour12());
}

/// 时刻文案：二十四小时制两位补零；十二小时制 0 点与 12 点都写 12，正午十二点起是下午。
#[test]
fn clock_text() {
    let h23 = |h: u32, m: u32| clock(HourCycle::H23, h * 3600 + m * 60);
    assert_eq!((h23(0, 5).text, h23(0, 5).meridiem), (*b"00:05", None));
    assert_eq!(&h23(9, 0).text, b"09:00");
    assert_eq!(&h23(13, 40).text, b"13:40");
    assert_eq!(&h23(23, 59).text, b"23:59");
    let h12 = |h: u32, m: u32| clock(HourCycle::H12, h * 3600 + m * 60);
    assert_eq!((h12(0, 30).text, h12(0, 30).meridiem), (*b"12:30", Some(Meridiem { is_pm: false })));
    assert_eq!(&h12(11, 59).text, b"11:59");
    assert_eq!(h12(11, 59).meridiem, Some(Meridiem { is_pm: false }));
    assert_eq!(h12(12, 0).meridiem, Some(Meridiem { is_pm: true }), "noon is pm");
    assert_eq!(&h12(12, 0).text, b"12:00");
    assert_eq!(&h12(13, 5).text, b"01:05");
    assert_eq!(&h12(23, 59).text, b"11:59");
    assert_eq!(h12(23, 59).meridiem, Some(Meridiem { is_pm: true }));
    // 越界的秒数夹在当天最后一分钟之内。
    assert_eq!(&clock(HourCycle::H23, 90_000).text, b"23:59");
    assert_eq!(&clock(HourCycle::H23, u32::MAX).text, b"23:59");
}

/// 时间制的定夺：设了按设的；自动时地区优先，地区不明按语言。
#[test]
fn hour_cycle_resolution() {
    let us = region(b"US").unwrap();
    let cn = region(b"CN").unwrap();
    assert_eq!(resolve_hour_cycle(HourSetting::Auto, Lang::ZhHans, Some(us)), HourCycle::H12);
    assert_eq!(resolve_hour_cycle(HourSetting::Auto, Lang::En, Some(cn)), HourCycle::H23);
    assert_eq!(resolve_hour_cycle(HourSetting::Auto, Lang::En, None), HourCycle::H12);
    assert_eq!(resolve_hour_cycle(HourSetting::Auto, Lang::ZhHans, None), HourCycle::H23);
    for lang in Lang::ALL {
        for r in [None, Some(us), Some(cn)] {
            assert_eq!(resolve_hour_cycle(HourSetting::H12, lang, r), HourCycle::H12);
            assert_eq!(resolve_hour_cycle(HourSetting::H23, lang, r), HourCycle::H23);
        }
    }
    for (b, want) in [(0u8, Some(HourSetting::Auto)), (1, Some(HourSetting::H12)), (2, Some(HourSetting::H23)), (3, None), (255, None)] {
        assert_eq!(HourSetting::from_byte(b), want, "byte {b}");
    }
    assert_eq!(HourSetting::from_byte(0).map(HourSetting::to_byte), Some(0));
    assert_eq!(HourSetting::from_byte(1).map(HourSetting::to_byte), Some(1));
    assert_eq!(HourSetting::from_byte(2).map(HourSetting::to_byte), Some(2));
}

/// 地区显示序与字母索引：两种语言各是一条不重不漏的排列，字母段首尾相接盖满全序；中文按拼音
/// （日本在 R、美国在 M、中国在 Z），英文按英文名（Japan 在 J、China 在 C）。
#[test]
fn region_index_covers_every_region_once() {
    for lang in Lang::ALL {
        let ix = region_index(lang);
        assert_eq!(ix.len(), REGION_COUNT);
        let all: Vec<&[u8]> = ix.slice(0, ix.len()).map(|r| r.code()).collect();
        let mut sorted_codes = all.clone();
        sorted_codes.sort_unstable();
        let codes: Vec<&[u8]> = regions().map(|r| r.code()).collect();
        assert_eq!(sorted_codes, codes, "{lang:?}: every region exactly once");
        // 字母段首尾相接。
        let mut at = 0usize;
        for i in 0..ix.letter_count() {
            let (letter, start, count) = ix.letter(i).expect("letter index in range");
            assert_eq!(start, at, "{lang:?}: letter {} starts where the previous one ended", letter as char);
            assert!(count > 0);
            at += count;
            assert_eq!(ix.letter_of(letter), Some((start, count)));
        }
        assert_eq!(at, REGION_COUNT);
        assert!(ix.letter(ix.letter_count()).is_none(), "{lang:?}: past the last letter");
        assert_eq!(ix.letter_of(b'a'), None, "lower case is not a letter index");
        assert_eq!(ix.letter_of(b'1'), None);
        assert!(ix.slice(REGION_COUNT, 5).next().is_none(), "past the end is empty");
        assert_eq!(ix.slice(REGION_COUNT - 2, 5).count(), 2, "a slice past the end is clipped");
    }
    let zh = region_index(Lang::ZhHans);
    let under = |ix: &RegionIndex, c: u8| ix.slice(ix.letter_of(c).unwrap().0, ix.letter_of(c).unwrap().1).map(|r| r.code().to_vec()).collect::<Vec<_>>();
    assert!(under(&zh, b'R').contains(&b"JP".to_vec()), "ri ben sorts under R in pinyin");
    assert!(under(&zh, b'M').contains(&b"US".to_vec()), "mei guo sorts under M");
    assert!(under(&zh, b'Z').contains(&b"CN".to_vec()), "zhong guo sorts under Z");
    assert!(under(&zh, b'Y').contains(&b"GB".to_vec()), "ying guo sorts under Y");
    let en = region_index(Lang::En);
    assert!(under(&en, b'J').contains(&b"JP".to_vec()));
    assert!(under(&en, b'C').contains(&b"CN".to_vec()));
    assert!(under(&en, b'U').contains(&b"US".to_vec()));
    assert!(under(&en, b'U').contains(&b"GB".to_vec()), "United Kingdom sorts under U");
    assert!(zh.letter_count() < 26, "pinyin initials do not cover every letter");
}

/// 时区的显示名：取最后一段，下划线换空格；装不下得 None。
#[test]
fn zone_display_names() {
    let mut out = [0u8; 32];
    let mut show = |z: &[u8]| zone_display(z, &mut out).map(|n| out[..n].to_vec());
    assert_eq!(show(b"America/New_York"), Some(b"New York".to_vec()));
    assert_eq!(show(b"America/Argentina/Buenos_Aires"), Some(b"Buenos Aires".to_vec()));
    assert_eq!(show(b"Asia/Shanghai"), Some(b"Shanghai".to_vec()));
    assert_eq!(show(b"UTC"), Some(b"UTC".to_vec()));
    assert_eq!(show(b"Etc/GMT+5"), Some(b"GMT+5".to_vec()));
    assert_eq!(show(b""), None);
    assert_eq!(show(&[b'a'; 33]), None);
    let mut small = [0u8; 7];
    assert_eq!(zone_display(b"America/New_York", &mut small), None, "does not fit");
    assert_eq!(zone_display(b"Asia/Tokyo", &mut small), Some(5));
    assert_eq!(&small[..5], b"Tokyo");
}
