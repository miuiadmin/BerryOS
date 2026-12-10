//! 桌面主字库资产的守卫：`user/berry-gfx/fonts/BerrySansSC-Regular.otf` 是随镜像分发的主字库
//! （`tools/genvectorfont.py` 的产物；字表、特性与破折号那一条的取舍见 gfx 总体设计第四节第 4 条）。
//! 换字库必须是有意识的——这里钉住文件的长度与指纹，再用本库把它读一遍：字表的每一块都查得到、
//! 轮廓都读得出来，破折号是并进来的简体形；入库前那一份字库的全部码点（去掉破折号）另有一个轮廓指纹，
//! 换字源版本时它不该跟着变。保留字体名条款的落实也在这里核：字体名换成了
//! Berry Sans SC，版权与保留字体名的声明原样留着。三份回落字库的守卫在 `font_fallback.rs`。

use berry_text::font::{Font, Path, PathVerb, Sfnt};

const FONT: &[u8] = include_bytes!("../../berry-gfx/fonts/BerrySansSC-Regular.otf");
const LICENSE: &str = include_str!("../../berry-gfx/fonts/OFL-SourceHanSans.txt");

/// 入册那一份的长度与 FNV-1a 64 指纹（`tools/genvectorfont.py` 的钉子里有 sha256）。
const LEN: usize = 1_668_756;
const FNV1A64: u64 = 0x658b_74f5_ce4a_65f5;
/// 字形总数与汉字个数：汉字是 GB2312 的 6763 个加《通用规范汉字表》一级字表里多出的 89 个。
const GLYPHS: u16 = 8139;
const HANZI: usize = 6852;
/// 底之外加进来的各块：块 → 在册的码点数（字源里有多少收多少）。
const BLOCKS: [(&str, u32, u32, usize); 11] = [
    ("Latin-1 补充", 0x00A0, 0x00FF, 96),
    ("拉丁扩展 A", 0x0100, 0x017F, 30),
    ("通用标点", 0x2000, 0x206F, 34),
    ("货币符号", 0x20A0, 0x20CF, 3),
    ("字母式符号", 0x2100, 0x214F, 16),
    ("罗马数字", 0x2160, 0x217F, 24),
    ("箭头", 0x2190, 0x21FF, 25),
    ("数学算子", 0x2200, 0x22FF, 75),
    ("带圈数字与几何形状", 0x2460, 0x25FF, 360),
    ("杂项符号", 0x2600, 0x26FF, 50),
    ("勾叉", 0x2700, 0x27BF, 38),
];
/// 十二个零散码点里字源有的十个：〇、拉丁连字五个、片假名的长音符与重复记号四个。
const SCATTERED: [u32; 10] = [0x3007, 0xFB00, 0xFB01, 0xFB02, 0xFB03, 0xFB04, 0x30FC, 0x30FD, 0x30FE, 0x30FF];
/// 入库前那一份主字库里 ASCII 与汉字之外的 685 个码点，压成 91 个区间：GB2312 符号区的全角标点、日文假名与注音、
/// 希腊与西里尔字母、制表符，加常用全角符号。表取自入库前那一份文件的字符映射。
const BASE_OTHER_RANGES: [(u32, u32); 91] = [
    (0x00A4, 0x00A4), (0x00A7, 0x00A8), (0x00B0, 0x00B1), (0x00B7, 0x00B7),
    (0x00D7, 0x00D7), (0x00E0, 0x00E1), (0x00E8, 0x00EA), (0x00EC, 0x00ED),
    (0x00F2, 0x00F3), (0x00F7, 0x00F7), (0x00F9, 0x00FA), (0x00FC, 0x00FC),
    (0x0101, 0x0101), (0x0113, 0x0113), (0x011B, 0x011B), (0x012B, 0x012B),
    (0x014D, 0x014D), (0x016B, 0x016B), (0x01CE, 0x01CE), (0x01D0, 0x01D0),
    (0x01D2, 0x01D2), (0x01D4, 0x01D4), (0x01D6, 0x01D6), (0x01D8, 0x01D8),
    (0x01DA, 0x01DA), (0x01DC, 0x01DC), (0x02C7, 0x02C7), (0x02C9, 0x02C9),
    (0x0391, 0x03A1), (0x03A3, 0x03A9), (0x03B1, 0x03C1), (0x03C3, 0x03C9),
    (0x0401, 0x0401), (0x0410, 0x044F), (0x0451, 0x0451), (0x2015, 0x2016),
    (0x2018, 0x2019), (0x201C, 0x201D), (0x2026, 0x2026), (0x2030, 0x2030),
    (0x2032, 0x2033), (0x203B, 0x203B), (0x2103, 0x2103), (0x2116, 0x2116),
    (0x2160, 0x216B), (0x2190, 0x2193), (0x2208, 0x2208), (0x220B, 0x220B),
    (0x220F, 0x220F), (0x2211, 0x2211), (0x221A, 0x221A), (0x221D, 0x221E),
    (0x2220, 0x2220), (0x2225, 0x2225), (0x2227, 0x222B), (0x222E, 0x222E),
    (0x2234, 0x2237), (0x223D, 0x223D), (0x2245, 0x2245), (0x2248, 0x2248),
    (0x224C, 0x224C), (0x2260, 0x2261), (0x2264, 0x2265), (0x226E, 0x226F),
    (0x2299, 0x2299), (0x22A5, 0x22A5), (0x2312, 0x2312), (0x2460, 0x2469),
    (0x2474, 0x249B), (0x2500, 0x254B), (0x25A0, 0x25A1), (0x25B2, 0x25B3),
    (0x25C6, 0x25C7), (0x25CB, 0x25CB), (0x25CE, 0x25CF), (0x2605, 0x2606),
    (0x2640, 0x2640), (0x2642, 0x2642), (0x3000, 0x3003), (0x3005, 0x3005),
    (0x3008, 0x3011), (0x3013, 0x3017), (0x3041, 0x3093), (0x30A1, 0x30F6),
    (0x30FB, 0x30FB), (0x3105, 0x3129), (0x3220, 0x3229), (0xFF01, 0xFF5E),
    (0xFFE0, 0xFFE1), (0xFFE3, 0xFFE3), (0xFFE5, 0xFFE5),
];
/// 底字表的轮廓指纹与码点数：入库前那一份字库的 ASCII、GB2312 全部汉字（含一级字表多出的）与上面那 685 个码点，
/// 共 7,632 个——只去掉破折号 U+2014，它按设计换了简体形。换字源版本时文件的指纹一定要变，这一个不该变——
/// 变了就是其中有的字动了轮廓或推进量，先把新旧字库逐个码点比过轮廓再改。
const BASE_FNV1A64: u64 = 0x99da_340a_f270_258a;
const BASE_CODEPOINTS: usize = 7_632;

fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

/// name 表里的一条记录：平台、编码、语言、名字号，与解成文字的字符串。
type NameRecord = (u16, u16, u16, u16, String);

/// 读 name 表。Windows 平台的记录是 UTF-16 大端，解成文字；别的平台按 Roman 逐字节对应。
/// 记录是 UTF-16 存的——拿 ASCII 字节在文件里搜永远搜不到名字，要解出来查。
fn name_records(data: &[u8]) -> Vec<NameRecord> {
    let name = Sfnt::parse(data).unwrap().table(b"name").expect("缺 name 表");
    let u16_at = |i: usize| u16::from_be_bytes([name[i], name[i + 1]]);
    let (count, storage) = (u16_at(2) as usize, u16_at(4) as usize);
    (0..count)
        .map(|i| {
            let at = 6 + 12 * i;
            let (platform, encoding, language, id) = (u16_at(at), u16_at(at + 2), u16_at(at + 4), u16_at(at + 6));
            let (len, offset) = (u16_at(at + 8) as usize, u16_at(at + 10) as usize);
            let raw = &name[storage + offset..storage + offset + len];
            let text = if platform == 3 && (1..=10).contains(&encoding) {
                let units: Vec<u16> = (0..len / 2).map(|k| u16::from_be_bytes([raw[2 * k], raw[2 * k + 1]])).collect();
                String::from_utf16(&units).expect("name 记录不是合法的 UTF-16")
            } else {
                raw.iter().map(|&b| b as char).collect()
            };
            (platform, encoding, language, id, text)
        })
        .collect()
}

/// 某一号名字的全部字符串。
fn names_of(records: &[NameRecord], id: u16) -> Vec<String> {
    records.iter().filter(|r| r.3 == id).map(|r| r.4.clone()).collect()
}

fn fnv_feed(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h = (*h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
}

/// 一批码点的轮廓指纹：按码点升序，依次喂码点、推进量、轮廓的每个动词（种类与各坐标），
/// 一个字形收尾再喂一个 0xFF；返（指纹，码点数）。
fn outlines_digest(font: &Font<'_>, cps: impl Iterator<Item = u32>) -> (u64, usize) {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut path = Path::new();
    let mut n = 0usize;
    for cp in cps {
        n += 1;
        let gid = font.glyph(cp).unwrap_or_else(|| panic!("U+{cp:04X} 查不到"));
        fnv_feed(&mut h, &cp.to_le_bytes());
        fnv_feed(&mut h, &font.advance(gid).to_le_bytes());
        font.outline(gid, &mut path).unwrap();
        for verb in &path.verbs {
            let (tag, xs): (u8, Vec<i64>) = match *verb {
                PathVerb::Move(x, y) => (0, vec![x, y]),
                PathVerb::Line(x, y) => (1, vec![x, y]),
                PathVerb::Quad(cx, cy, x, y) => (2, vec![cx, cy, x, y]),
                PathVerb::Cubic(c1x, c1y, c2x, c2y, x, y) => (3, vec![c1x, c1y, c2x, c2y, x, y]),
                PathVerb::Close => (4, vec![]),
            };
            fnv_feed(&mut h, &[tag]);
            for v in xs {
                fnv_feed(&mut h, &v.to_le_bytes());
            }
        }
        fnv_feed(&mut h, &[0xFF]);
    }
    (h, n)
}

/// 不分大小写的 ASCII 子串查找（`needle` 写成小写）。
fn has(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w.iter().zip(needle).all(|(a, b)| a.to_ascii_lowercase() == *b))
}

/// 排版表（`GSUB`、`GPOS`）的特性标签：表头是版本四字节、脚本表偏移、特性表偏移、查找表偏移各两字节；
/// 「条数、若干条（标签四字节、偏移两字节）」。
fn feature_tags(data: &[u8], tag: &[u8; 4]) -> Vec<String> {
    let table = Sfnt::parse(data).unwrap().table(tag).expect("缺排版表");
    let u16_at = |i: usize| u16::from_be_bytes([table[i], table[i + 1]]) as usize;
    let list = u16_at(6);
    let mut tags: Vec<String> = (0..u16_at(list))
        .map(|i| {
            let at = list + 2 + 6 * i;
            String::from_utf8_lossy(&table[at..at + 4]).into_owned()
        })
        .collect();
    tags.sort();
    // 同一个特性可以挂在几个文字系统下、各有一条记录：只比有哪几种。
    tags.dedup();
    tags
}

/// 查一个字符的字形并把轮廓读出来：返（字形号，有没有墨）。
fn read(font: &Font<'_>, path: &mut Path, cp: u32) -> (u16, bool) {
    let gid = font.glyph(cp).unwrap_or_else(|| panic!("U+{cp:04X} 查不到"));
    font.outline(gid, path).unwrap_or_else(|e| panic!("U+{cp:04X} 的轮廓读不出来：{e:?}"));
    (gid, !path.is_empty())
}

fn mapped(font: &Font<'_>, lo: u32, hi: u32) -> usize {
    (lo..=hi).filter(|&cp| font.glyph(cp).is_some()).count()
}

/// 轮廓全部点的包围盒（半个设计单位）：控制点也算在内，直角形的字形就是真包围盒。
fn bounds(path: &Path) -> (i64, i64, i64, i64) {
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    for verb in &path.verbs {
        let points: Vec<(i64, i64)> = match *verb {
            PathVerb::Move(x, y) | PathVerb::Line(x, y) => vec![(x, y)],
            PathVerb::Quad(cx, cy, x, y) => vec![(cx, cy), (x, y)],
            PathVerb::Cubic(c1x, c1y, c2x, c2y, x, y) => vec![(c1x, c1y), (c2x, c2y), (x, y)],
            PathVerb::Close => vec![],
        };
        for (x, y) in points {
            xs.push(x);
            ys.push(y);
        }
    }
    (xs.iter().copied().min().unwrap(), ys.iter().copied().min().unwrap(), xs.iter().copied().max().unwrap(), ys.iter().copied().max().unwrap())
}

// —— 入库的就是对拍过的那一份 ——
#[test]
fn font_asset_is_the_verified_file() {
    assert_eq!(FONT.len(), LEN, "字库文件的长度变了");
    assert_eq!(fnv1a64(FONT), FNV1A64, "字库文件的内容变了");
}

// —— 保留字体名条款：字体名换掉，版权声明留着；许可证随件在册 ——
#[test]
fn font_asset_respects_the_reserved_font_name() {
    let font = Font::parse(FONT).unwrap();
    assert_eq!(font.units_per_em(), 1000);
    assert_eq!(font.num_glyphs(), GLYPHS);
    let records = name_records(FONT);
    assert!(records.iter().all(|r| r.0 == 3), "name 表的记录都是 Windows 平台的");
    // 族名与内名换掉了；版权行与许可两段原样留在 name 表里。
    // 族名与全名有英文与简体中文两条记录，内容相同；内名一条。
    let family = names_of(&records, 1);
    assert_eq!(family.len(), 2);
    assert!(family.iter().all(|s| s == "Berry Sans SC"));
    assert!(records.iter().filter(|r| r.3 == 1).all(|r| r.2 == 0x409 || r.2 == 0x804), "族名的语言该是英文与简体中文");
    let full = names_of(&records, 4);
    assert_eq!(full.len(), 2);
    assert!(full.iter().all(|s| s == "Berry Sans SC Regular"));
    assert_eq!(names_of(&records, 6), ["BerrySansSC-Regular"]);
    let copyright = names_of(&records, 0);
    assert_eq!(copyright.len(), 1);
    assert!(copyright[0].contains("Adobe") && copyright[0].to_lowercase().contains("reserved font name 'source'"), "{}", copyright[0]);
    // 许可两段各恰一条记录：SIL OFL 要求许可随修改版走，13 号（许可全文）或 14 号（许可地址）被剔掉要红。
    // 先数条数再看内容——空集上的 all() 恒真，只写 all() 的话记录没了照样绿。
    let license = names_of(&records, 13);
    assert_eq!(license.len(), 1, "许可一段要恰有一条记录");
    assert!(license[0].contains("SIL Open Font License"), "许可一段");
    let url = names_of(&records, 14);
    assert_eq!(url.len(), 1, "许可地址要恰有一条记录");
    assert!(url[0].contains("scripts.sil.org/OFL"), "许可地址");
    // 保留字体名只许出现在版权行里：别的名字一条都不带。
    for (_, _, _, id, text) in &records {
        let lower = text.to_lowercase();
        assert!(*id == 0 || !(lower.contains("source han") || lower.contains("sourcehansans")), "name {} 还带着保留字体名：{}", id, text);
    }
    // CFF 这一头：字体名（连各字体字典的内名）、族名与全名都不带保留字体名；版权声明（Notice）留着。
    assert!(has(FONT, b"berry sans sc"), "CFF 的族名或全名");
    assert!(has(FONT, b"berrysanssc-regular"), "CFF 的字体名");
    assert!(!has(FONT, b"source han sans") && !has(FONT, b"sourcehansans") && !has(FONT, b"source han"), "原字体名必须换掉");
    assert!(!has(FONT, b"-regular-regular"), "字体字典的内名不该带着两个 Regular");
    assert!(has(FONT, b"with reserved font name 'source'"), "CFF 的版权与保留字体名的声明必须留着");
    let license: String = LICENSE.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(license.contains("SIL OPEN FONT LICENSE") && license.contains("Reserved Font Name 'Source'"), "许可证随件，带着保留字体名的声明");
}

// —— 特性：只留横排的连字与字距，不留按语言取形的 locl ——
#[test]
fn font_asset_keeps_horizontal_features_only() {
    assert_eq!(feature_tags(FONT, b"GSUB"), ["ccmp", "liga"]);
    assert_eq!(feature_tags(FONT, b"GPOS"), ["kern"]);
}

// —— 覆盖面：ASCII 全体、GB2312 全部汉字与一级字表、常用标点都查得到，轮廓读得出来 ——
#[test]
fn font_asset_covers_ascii_and_hanzi() {
    let font = Font::parse(FONT).unwrap();
    let mut path = Path::new();
    for cp in 0x20..=0x7E {
        let (gid, ink) = read(&font, &mut path, cp);
        // 空格没有墨，其余 ASCII 字形都有。
        assert_eq!(ink, cp != 0x20, "U+{cp:04X}（字形 {gid}）");
    }
    let mut hanzi = 0usize;
    for cp in 0x4E00..=0x9FA5 {
        if let Some(gid) = font.glyph(cp) {
            hanzi += 1;
            assert_ne!(gid, 0, "U+{cp:04X} 落到 0 号字形——映射表坏了");
            font.outline(gid, &mut path).unwrap_or_else(|e| panic!("U+{cp:04X} 的轮廓读不出来：{e:?}"));
            assert!(!path.is_empty(), "U+{cp:04X} 没有墨");
        }
    }
    assert_eq!(hanzi, HANZI, "汉字区的映射个数");
    for ch in "中文设置浏览器图库相机联系人文件信息照片终端，。！？：；、「」（）《》…—·￥".chars() {
        let (_, ink) = read(&font, &mut path, ch as u32);
        assert!(ink, "{ch} 没有墨");
    }
    // 现代界面上的字（GB2312 的二级字与一级字表里的字各有对方没有的）。
    for ch in "浏览器渲染鸿蒙芯片光栅引擎滤镜帧胶囊勋章娱乐购买莓".chars() {
        assert!(font.glyph(ch as u32).is_some(), "{ch} 不该缺");
    }
    // 几个不在字表里的字：映射表里没有，由调用方兜底。
    for ch in "喆堃玥".chars() {
        assert!(font.glyph(ch as u32).is_none(), "{ch} 不该在字库里");
    }
}

// —— 底之外加的：Latin-1、拉丁扩展 A、符号区与零散码点；每一块的个数与样本 ——
#[test]
fn font_asset_covers_latin_symbols_and_scattered() {
    let font = Font::parse(FONT).unwrap();
    let mut path = Path::new();
    for (name, lo, hi, want) in BLOCKS {
        assert_eq!(mapped(&font, lo, hi), want, "{name}的码点数");
    }
    // Latin-1 全体 96 个：只有不间断空格没有墨（软连字符有），轮廓都读得出。
    for cp in 0x00A0..=0x00FF {
        let (_, ink) = read(&font, &mut path, cp);
        assert_eq!(ink, cp != 0x00A0, "U+{cp:04X}");
    }
    // 拉丁扩展 A 只有字源里有的 30 个：ā ē ŏ 在，Ą ĝ 不在。
    for cp in [0x0101, 0x0113, 0x014F] {
        assert!(font.glyph(cp).is_some(), "U+{cp:04X} 该在");
    }
    for cp in [0x0104, 0x011D] {
        assert!(font.glyph(cp).is_none(), "U+{cp:04X} 不该在");
    }
    for ch in "éßÃ¥×÷¤€→√①Ⅰ●○◆◇■□▲△✓…“”‘’".chars() {
        let (_, ink) = read(&font, &mut path, ch as u32);
        assert!(ink, "{ch} 没有墨");
    }
    // 已知的缺口：勾叉里的 ✔✗✘ 与罗马数字的 ⅬⅭⅮⅯ——思源黑体与 Noto Sans 里都没有，四份字库都不收，
    // 排出来是缺字符形。
    for cp in [0x2714, 0x2717, 0x2718, 0x216C, 0x216D, 0x216E, 0x216F] {
        assert!(font.glyph(cp).is_none(), "U+{cp:04X} 不该在");
    }
    for cp in SCATTERED {
        let (_, ink) = read(&font, &mut path, cp);
        assert!(ink, "U+{cp:04X} 没有墨");
    }
    // 十二个里字源没有的两个：ﬅ ﬆ。
    for cp in [0xFB05, 0xFB06] {
        assert!(font.glyph(cp).is_none(), "U+{cp:04X} 不该在");
    }
}

// —— 破折号是并进来的简体形：占满一个字位并居中，与 U+2015 同一个字形 ——
#[test]
fn font_dash_is_the_simplified_chinese_form() {
    let font = Font::parse(FONT).unwrap();
    let mut path = Path::new();
    let (dash, _) = read(&font, &mut path, 0x2014);
    let (bar, _) = read(&font, &mut path, 0x2015);
    assert_eq!(dash, bar, "破折号该与横线同一个字形");
    assert_eq!(font.advance(dash), 1000, "破折号该占满一个字位");
    // 墨盒：左右各留 72，下沿 359、上沿 401（设计单位；轮廓按半个单位计）。
    assert_eq!(bounds(&path), (144, 718, 1856, 802));
    // 连打两个不收紧，各占一个字位。并成一整条是 ccmp 的活（连打两个、三个各并成一个 2 与 3 em
    // 宽的字形），排在整形器里；字库这一头只保证字距不插手。
    assert_eq!(font.kern(dash, dash), 0);
    // 拉丁的字距还在：T 接 o 收紧 74。
    let (t, _) = read(&font, &mut path, 'T' as u32);
    let (o, _) = read(&font, &mut path, 'o' as u32);
    assert_eq!(font.kern(t, o), -74);
}

// —— 底字表的轮廓指纹：入库前那一份字库的全部码点，轮廓、推进量一个没动 ——
#[test]
fn font_asset_base_outlines_are_pinned() {
    let font = Font::parse(FONT).unwrap();
    // 汉字区间里字表没收的码点跳过（个数由下面的断言钉住）；其余 685 个码点一个都不许缺，缺了下面查字形就红。
    let core = (0x20..=0x7E).chain(0x4E00..=0x9FA5).filter(|&cp| font.glyph(cp).is_some());
    let base = core.chain(BASE_OTHER_RANGES.iter().flat_map(|&(lo, hi)| lo..=hi));
    let (digest, count) = outlines_digest(&font, base);
    assert_eq!(count, BASE_CODEPOINTS, "底字表的码点数");
    assert_eq!(digest, BASE_FNV1A64, "底字表的轮廓或推进量变了");
}
