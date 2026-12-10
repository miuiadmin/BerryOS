//! 设计条款点名的几个场景（i18n-a11y 总体设计第二节条款 2 的验证面），类别对样本码点显式赋：
//! 右到左段落里的英文、数字与网址，左到右段落里的右到左词，首强字符定段落级，没有强字符取调用方给的方向，
//! 逻辑边与镜像往返。官方全量对拍在 `conformance.rs`。

use berry_bidi::logical::{inline_to_x, mirror_x, x_to_inline, Direction, InlineEdge, PhysicalEdge};
use berry_bidi::{fill_from_str, reorder, resolve, scratch_words, visual_runs, BidiClass, Bracket, CharProps, ParaDir, VisualRun};

/// 样本码点的类别：拉丁字母左到右，数字是欧洲数字，空格与制表符是空白，希伯来字母右到左，阿拉伯字母是 `AL`，
/// 阿拉伯—印度数字是 `AN`，圆括号与方括号是配对括号，句点、逗号、斜杠、冒号是共同分隔符，组合重音是非间距记号，
/// 隔离控制符、嵌入控制符与零宽空格各按规范；别的都算其他中性。
fn sample(c: char) -> CharProps {
    let bracket = match c {
        '(' => Bracket::Open(')' as u32),
        ')' => Bracket::Close('(' as u32),
        '[' => Bracket::Open(']' as u32),
        ']' => Bracket::Close('[' as u32),
        _ => Bracket::None,
    };
    let class = match c {
        'a'..='z' | 'A'..='Z' => BidiClass::L,
        '0'..='9' => BidiClass::EN,
        ' ' | '\t' => BidiClass::WS,
        '\u{5D0}'..='\u{5EA}' => BidiClass::R,
        '\u{627}'..='\u{64A}' => BidiClass::AL,
        '\u{660}'..='\u{669}' => BidiClass::AN,
        '.' | ',' | '/' | ':' => BidiClass::CS,
        '\u{0300}' => BidiClass::NSM,
        '\u{200B}' => BidiClass::BN,
        '\u{200E}' => BidiClass::L,
        '\u{200F}' => BidiClass::R,
        '\u{202A}' => BidiClass::LRE,
        '\u{202B}' => BidiClass::RLE,
        '\u{202C}' => BidiClass::PDF,
        '\u{202D}' => BidiClass::LRO,
        '\u{202E}' => BidiClass::RLO,
        '\u{2066}' => BidiClass::LRI,
        '\u{2067}' => BidiClass::RLI,
        '\u{2068}' => BidiClass::FSI,
        '\u{2069}' => BidiClass::PDI,
        _ => BidiClass::ON,
    };
    CharProps { cp: c, class, bracket }
}

/// 解析加排字：返回（段落级、每字符的级、视觉运行）。
fn lay(text: &str, para: ParaDir) -> (u8, Vec<u8>, Vec<VisualRun>) {
    let mut props = [CharProps::new(' ', BidiClass::L); 64];
    let n = fill_from_str(text, &mut sample, &mut props).expect("样本不超过 64 个字符");
    let mut levels = [0u8; 64];
    let mut scratch = [0u32; scratch_words(64)];
    let para_level = resolve(&props[..n], para, &mut levels[..n], &mut scratch).unwrap();
    let mut order = [0u32; 64];
    let mut runs = [VisualRun { start: 0, len: 0, level: 0 }; 64];
    let count = visual_runs(&levels[..n], &props[..n], para_level, 0..n, &mut runs, &mut order).unwrap();
    (para_level, levels[..n].to_vec(), runs[..count].to_vec())
}

fn order_of(text: &str, para: ParaDir) -> (u8, Vec<u8>, Vec<usize>) {
    let mut props = [CharProps::new(' ', BidiClass::L); 64];
    let n = fill_from_str(text, &mut sample, &mut props).unwrap();
    let mut levels = [0u8; 64];
    let mut scratch = [0u32; scratch_words(64)];
    let para_level = resolve(&props[..n], para, &mut levels[..n], &mut scratch).unwrap();
    let mut order = [0u32; 64];
    reorder(&levels[..n], &props[..n], para_level, 0..n, &mut order).unwrap();
    (para_level, levels[..n].to_vec(), order[..n].iter().map(|&i| i as usize).collect())
}

/// 按视觉次序把字符串重排出来，空格记成 `_`，看得懂。
fn visual(text: &str, order: &[usize]) -> String {
    let chars: Vec<char> = text.chars().collect();
    order.iter().map(|&i| if chars[i] == ' ' { '_' } else { chars[i] }).collect()
}

#[test]
fn rtl_paragraph_keeps_latin_word_and_number_left_to_right() {
    let text = "\u{5D0} abc 123 \u{5D0}";
    let (para, levels, runs) = lay(text, ParaDir::Auto);
    assert_eq!(para, 1);
    // 拉丁字母在奇数级上抬到级 2；数字往前找到的首强字符是拉丁字母（W7），跟着当左到右，中间的空格也是。
    assert_eq!(levels, [1, 1, 2, 2, 2, 2, 2, 2, 2, 1, 1]);
    assert_eq!(
        runs,
        [
            VisualRun { start: 9, len: 2, level: 1 },
            VisualRun { start: 2, len: 7, level: 2 },
            VisualRun { start: 0, len: 2, level: 1 },
        ]
    );
    let (_, _, order) = order_of(text, ParaDir::Auto);
    // 两个希伯来字母换位；「abc 123」是一整段左到右，原样不动。
    assert_eq!(visual(text, &order), "\u{5D0}_abc_123_\u{5D0}");
}

#[test]
fn url_in_rtl_paragraph_is_one_left_to_right_run() {
    let text = "\u{5D0} http://a.b/c \u{5D0}";
    let (para, levels, runs) = lay(text, ParaDir::Auto);
    assert_eq!(para, 1);
    assert_eq!(levels, [1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1]);
    assert_eq!(
        runs,
        [
            VisualRun { start: 14, len: 2, level: 1 },
            VisualRun { start: 2, len: 12, level: 2 },
            VisualRun { start: 0, len: 2, level: 1 },
        ]
    );
    let (_, _, order) = order_of(text, ParaDir::Auto);
    assert_eq!(visual(text, &order), "\u{5D0}_http://a.b/c_\u{5D0}");
}

#[test]
fn arabic_letters_and_indic_digits_in_rtl_paragraph() {
    // 阿拉伯字母是 AL，紧跟其后的欧洲数字按 W2 变成阿拉伯数字；冒号夹在两个数字之间按 W4 跟着变。
    let text = "\u{627}\u{628} 12:30 \u{627}";
    let (para, levels, order) = order_of(text, ParaDir::Auto);
    assert_eq!(para, 1);
    assert_eq!(levels, [1, 1, 1, 2, 2, 2, 2, 2, 1, 1]);
    assert_eq!(visual(text, &order), "\u{627}_12:30_\u{628}\u{627}");
}

#[test]
fn ltr_paragraph_with_rtl_word() {
    let text = "he said \u{5E9}\u{5DC}\u{5D5}\u{5DD}, ok";
    let (para, levels, runs) = lay(text, ParaDir::Auto);
    assert_eq!(para, 0);
    assert_eq!(levels, [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 0, 0, 0, 0]);
    assert_eq!(
        runs,
        [
            VisualRun { start: 0, len: 8, level: 0 },
            VisualRun { start: 8, len: 4, level: 1 },
            VisualRun { start: 12, len: 4, level: 0 },
        ]
    );
    let (_, _, order) = order_of(text, ParaDir::Auto);
    // 希伯来词四个字母在视觉上倒过来，逗号跟着段落方向留在词的右边。
    assert_eq!(visual(text, &order), "he_said_\u{5DD}\u{5D5}\u{5DC}\u{5E9},_ok");
}

#[test]
fn brackets_embracing_a_number_in_rtl_paragraph() {
    // N0：右到左段落里拉丁词后面的括号，括号里也是拉丁字母——前面的强字符（a）与嵌入方向相反，
    // 语境成立，括号跟着拉丁词走，整句「a (b) c」是一段左到左的视觉运行。
    let text = "\u{5D0} a (b) c \u{5D0}";
    let (para, levels, runs) = lay(text, ParaDir::Auto);
    assert_eq!(para, 1);
    assert_eq!(levels, [1, 1, 2, 2, 2, 2, 2, 2, 2, 1, 1]);
    assert_eq!(
        runs,
        [
            VisualRun { start: 9, len: 2, level: 1 },
            VisualRun { start: 2, len: 7, level: 2 },
            VisualRun { start: 0, len: 2, level: 1 },
        ]
    );
    let (_, _, order) = order_of(text, ParaDir::Auto);
    assert_eq!(visual(text, &order), "\u{5D0}_a_(b)_c_\u{5D0}");
}

#[test]
fn first_strong_character_decides_the_paragraph_level() {
    assert_eq!(lay("\u{5D0}", ParaDir::Auto).0, 1);
    assert_eq!(lay("123 \u{5D0}", ParaDir::Auto).0, 1, "数字不是强字符，往后找");
    assert_eq!(lay("abc \u{5D0}", ParaDir::Auto).0, 0);
    assert_eq!(lay("\u{5D0} abc", ParaDir::Auto).0, 1);
    assert_eq!(lay("!!! ()", ParaDir::Auto).0, 0, "没有强字符取左到右");
}

#[test]
fn isolate_content_does_not_decide_the_paragraph_level() {
    // P2 跳过隔离里的内容：首强字符是隔离外面的拉丁字母。
    let text = "x \u{2067}\u{5D0}\u{2069} y";
    let (para, levels, order) = order_of(text, ParaDir::Auto);
    assert_eq!(para, 0);
    assert_eq!(levels, [0, 0, 0, 1, 0, 0, 0]);
    assert_eq!(visual(text, &order), "x_\u{2067}\u{5D0}\u{2069}_y");
}

#[test]
fn no_strong_characters_take_the_callers_direction() {
    // 欧洲数字在右到左段落里抬到级 2，自己仍是左到右；括号是中性的，取嵌入方向。
    let (para, levels, order) = order_of("12 ()", ParaDir::Rtl);
    assert_eq!(para, 1);
    assert_eq!(levels, [2, 2, 1, 1, 1]);
    // 视觉上从左到右：右括号、左括号、空格、1、2——空格与括号跟着整句倒过来，两个数字先自己倒一次再跟着倒，仍是 1、2。
    assert_eq!(order, [4, 3, 2, 0, 1]);
    let (para, levels, _) = lay("12 ()", ParaDir::Ltr);
    assert_eq!(para, 0);
    assert_eq!(levels, [0, 0, 0, 0, 0]);
    // 调用方给了方向就不看首强字符。
    assert_eq!(lay("\u{5D0}", ParaDir::Ltr).0, 0);
    assert_eq!(lay("abc", ParaDir::Rtl).0, 1);
}

#[test]
fn trailing_whitespace_stays_at_the_visual_end() {
    // 左到右段落里一段没闭合的右到左嵌入（U+202B）收尾，行尾空白的级是 1；L1 把它们归到段落级，留在行的最右边。
    // 不归的话它们跟着那段一起反转，跑到希伯来字母的左边。
    let text = "abc \u{202B}\u{5D0}\u{5D1}  ";
    let (para, levels, order) = order_of(text, ParaDir::Auto);
    assert_eq!(para, 0);
    assert_eq!(levels, [0, 0, 0, 0, berry_bidi::REMOVED, 1, 1, 1, 1]);
    assert_eq!(order, [0, 1, 2, 3, 4, 6, 5, 7, 8]);
}

#[test]
fn explicit_embedding_depth_is_capped_without_panicking() {
    let mut props = [CharProps::new('\u{202B}', BidiClass::RLE); 410];
    for p in props.iter_mut().take(200) {
        *p = CharProps::new('\u{202B}', BidiClass::RLE);
    }
    props[200] = CharProps::new('a', BidiClass::L);
    let mut levels = [0u8; 410];
    let mut scratch = [0u32; scratch_words(410)];
    let para = resolve(&props, ParaDir::Ltr, &mut levels, &mut scratch).unwrap();
    assert_eq!(para, 0);
    // 显式级最深到 max_depth（125）；奇数级上的左到左字符再抬一级，正是 UAX #9 说的最深终级 max_depth 加一。
    assert_eq!(levels[200], 126);
    assert!(levels[..200].iter().all(|&l| l == berry_bidi::REMOVED));
}

#[test]
fn buffers_and_empty_input() {
    let props = [CharProps::new('a', BidiClass::L), CharProps::new('b', BidiClass::L)];
    assert_eq!(resolve(&props, ParaDir::Auto, &mut [0u8; 1], &mut [0u32; 64]), Err(berry_bidi::Error::BufferLen));
    assert_eq!(resolve(&props, ParaDir::Auto, &mut [0u8; 2], &mut [0u32; 19]), Err(berry_bidi::Error::ScratchLen));
    let mut scratch = [0u32; scratch_words(2)];
    assert_eq!(resolve(&props, ParaDir::Auto, &mut [0u8; 2], &mut scratch), Ok(0));
    assert_eq!(resolve(&[], ParaDir::Auto, &mut [], &mut []), Ok(0));
    assert_eq!(resolve(&[], ParaDir::Rtl, &mut [], &mut []), Ok(1));
    let mut too_short = [CharProps::new(' ', BidiClass::L); 1];
    assert_eq!(fill_from_str("ab", &mut sample, &mut too_short), Err(berry_bidi::Error::BufferLen));
}

#[test]
fn logical_edges_and_mirroring_go_back_and_forth() {
    // 容器宽 200：宽 20 的返回箭头行首偏移 8。右到左时行首在右，贴着右边留 8。
    assert_eq!(inline_to_x(8, 20, 200, Direction::Ltr), 8);
    assert_eq!(inline_to_x(8, 20, 200, Direction::Rtl), 172);
    assert_eq!(mirror_x(8, 20, 200), 172);
    assert_eq!(mirror_x(172, 20, 200), 8);
    assert_eq!(x_to_inline(172, 20, 200, Direction::Rtl), 8);
    assert_eq!(InlineEdge::Start.physical(Direction::Rtl), PhysicalEdge::Right);
    assert_eq!(InlineEdge::End.physical(Direction::Rtl), PhysicalEdge::Left);
    assert_eq!(Direction::of_level(1), Direction::Rtl);
}
