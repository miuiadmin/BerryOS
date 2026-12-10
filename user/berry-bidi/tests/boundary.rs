//! 对抗边界：显式嵌套深度 125 的两侧与溢出计数、括号栈的 63 位、深嵌套的重排、暂存区与出参的两头、
//! 按字符不按字节、重排吃到解析器不会产出的级。期望值按 UAX #9 的条文手算，不从被测实现里读。

use berry_bidi::{
    fill_from_str, line_levels, reorder, resolve, scratch_words, visual_runs, BidiClass, Bracket, CharProps, Error, ParaDir, REMOVED,
    VisualRun,
};
use BidiClass::{EN, L, LRE, LRI, LRO, ON, PDF, PDI, R, RLE, RLO, RLI, WS};

const LTR: ParaDir = ParaDir::Ltr;
const RTL: ParaDir = ParaDir::Rtl;

/// 只有类别、没有括号的序列；码点逐个不同。
fn seq(classes: &[BidiClass]) -> Vec<CharProps> {
    classes.iter().enumerate().map(|(i, &c)| CharProps::new(char::from_u32(0x100 + i as u32).unwrap(), c)).collect()
}

/// 解析，返回每个字符的级。
fn levels_of(props: &[CharProps], para: ParaDir) -> Vec<u8> {
    let mut levels = vec![0u8; props.len()];
    let mut scratch = vec![0u32; scratch_words(props.len())];
    resolve(props, para, &mut levels, &mut scratch).unwrap();
    levels
}

/// `opens` 个发起符、一个内容字符、`closes` 个收尾符、一个收尾后的字符。
fn nest(open: BidiClass, opens: usize, inner: BidiClass, close: BidiClass, closes: usize, tail: BidiClass) -> Vec<BidiClass> {
    let mut classes = vec![open; opens];
    classes.push(inner);
    classes.extend(std::iter::repeat(close).take(closes));
    classes.push(tail);
    classes
}

#[test]
fn explicit_depth_reaches_exactly_125_and_one_more_only_overflows() {
    // X2 到 X5：新级是比当前级大的最小奇数（RLE、RLO）或最小偶数（LRE、LRO），不超过 125 才入栈，溢出的那个不改级。
    // 左到左段落从级 0 起：奇数链 1、3、…、125 共 63 级有效，第 64 个溢出；偶数链 2、4、…、124 共 62 级有效。
    // 右到左段落从级 1 起：奇数链 3、…、125、偶数链 2、…、124，各 62 级有效。
    // 奇数链里的 L 再抬一级是 126（I2，UAX #9 说的最深终级），偶数链里的 R 抬一级是 125（I1）。
    let cases: [(ParaDir, BidiClass, usize, u8, u8); 8] = [
        (LTR, RLE, 63, 125, 126),
        (LTR, RLE, 64, 125, 126),
        (LTR, LRE, 62, 124, 125),
        (LTR, LRE, 63, 124, 125),
        (RTL, RLE, 62, 125, 126),
        (RTL, RLE, 63, 125, 126),
        (RTL, LRE, 62, 124, 125),
        (RTL, LRE, 63, 124, 125),
    ];
    for (para, open, opens, deepest, inner_level) in cases {
        let inner = if deepest % 2 == 1 { L } else { R };
        let classes = nest(open, opens, inner, PDF, opens, L);
        let levels = levels_of(&seq(&classes), para);
        assert_eq!(levels[opens], inner_level, "{open:?} × {opens}：最深有效级 {deepest} 上的 {inner:?}");
        assert!(levels[..opens].iter().all(|&l| l == REMOVED), "{open:?} × {opens}：发起符都被撤掉");
        let (a, b) = (opens + 1, opens + 1 + opens);
        assert!(levels[a..b].iter().all(|&l| l == REMOVED), "{open:?} × {opens}：收尾符都被撤掉");
        // 全部弹出后收尾的 L 回到段落级：左到左段落是 0；右到左段落是 1，奇数级上的 L 再抬一级是 2（I2）。
        let tail = if para == RTL { 2 } else { 0 };
        assert_eq!(*levels.last().unwrap(), tail, "{open:?} × {opens}：全部弹出后回到段落级");
    }
    // 覆盖走同两条链，内容被改写成覆盖方向：左到左覆盖里的 R 当 L、留在偶数级；右到左覆盖里的 L 当 R、留在奇数级。
    let levels = levels_of(&seq(&nest(LRO, 62, R, PDF, 62, L)), LTR);
    assert_eq!(levels[62], 124);
    let levels = levels_of(&seq(&nest(RLO, 63, L, PDF, 63, L)), LTR);
    assert_eq!(levels[63], 125);
}

#[test]
fn overflow_embeddings_are_counted_and_eaten_by_their_own_pdfs() {
    // 64 个 RLE：前 63 个入栈，第 64 个只把溢出计数加一（X2）。PDF 先清溢出计数、再弹栈（X7）。
    let classes = nest(RLE, 64, L, PDF, 63, L);
    let levels = levels_of(&seq(&classes), LTR);
    assert_eq!(levels[64], 126, "溢出的那个不改级：内容仍在 125，L 抬到 126");
    assert_eq!(levels[128], 2, "63 个 PDF：头一个清溢出计数，其余 62 个弹掉 62 层，还开着最外面一层（级 1，L 抬到 2）");
    let levels = levels_of(&seq(&nest(RLE, 64, L, PDF, 64, L)), LTR);
    assert_eq!(levels[129], 0, "64 个 PDF 把溢出计数与 63 层都对上");
    // 落在溢出隔离里的嵌入既不入栈也不计溢出（X2 的前提是溢出隔离计数为 0），它的 PDF 也不动栈（X7）。
    let mut classes = vec![LRI; 63];
    classes.extend([RLE, L, PDF]);
    classes.extend(std::iter::repeat(PDI).take(63));
    classes.push(L);
    let levels = levels_of(&seq(&classes), LTR);
    assert_eq!(&levels[63..66], &[REMOVED, 124, REMOVED]);
    assert_eq!(*levels.last().unwrap(), 0, "隔离全收齐后回到段落级");
}

#[test]
fn overflow_isolates_are_counted_and_eaten_by_their_own_pdis() {
    // X5a：发起符取它外面那一层的级，前 62 个依次是 0、2、…、122；第 63 个溢出（X6a 的溢出隔离计数加一），仍是 124。
    let classes = nest(LRI, 63, L, PDI, 62, L);
    let levels = levels_of(&seq(&classes), LTR);
    let want: Vec<u8> = (0..62).map(|k| 2 * k as u8).chain([124]).collect();
    assert_eq!(levels[..63], want, "发起符的级");
    assert_eq!(levels[63], 124, "隔离里的内容在最深有效级");
    // X6a：PDI 取弹回后外面那一层的级——头一个只清溢出计数（124），其后每个弹一层：122、…、2。
    let want: Vec<u8> = std::iter::once(124).chain((0..61).map(|k| 122 - 2 * k as u8)).collect();
    assert_eq!(levels[64..126], want, "PDI 的级");
    assert_eq!(levels[126], 2, "62 个 PDI 之后还开着最外面一层隔离");
    let levels = levels_of(&seq(&nest(LRI, 63, L, PDI, 63, L)), LTR);
    assert_eq!(levels[127], 0, "63 个 PDI 把溢出计数与 62 层都对上");
    // 偶数链最高只到 124，碰不到 125；右到左段落里的 RLI 走奇数链 3、5、…、125：62 个就把内容送到 125。
    let levels = levels_of(&seq(&nest(RLI, 62, R, PDI, 62, R)), RTL);
    assert_eq!(levels[61], 123, "第 62 个发起符在它外面那一层");
    assert_eq!(levels[62], 125, "内容在 125：恰好是上限，入栈");
    let levels = levels_of(&seq(&nest(RLI, 63, R, PDI, 62, R)), RTL);
    assert_eq!(levels[61], 123);
    assert_eq!(levels[62], 125, "第 63 个发起符溢出：它自己留在 125");
    assert_eq!(levels[63], 125, "溢出的那层不改级：内容仍在 125");
}

#[test]
fn bracket_pairs_hold_up_to_63_open_brackets_and_give_up_at_64() {
    // BD16 的栈深是 63。左到左段落：R、k 层左括号、R、k 层右括号。
    // 配成对时（k ≤ 63）括号里是反向的强字符，左括号前面最近的强字符是 R（N0b），每一对都定成 R——全行级 1。
    // 第 64 个左括号让这条序列的括号对全作废：括号当普通中性字符走 N1、N2——左括号那一串两侧都是 R，取 R（级 1）；
    // 右括号那一串一侧是 R、另一侧是行尾（eos 取段落级 L），两侧不同，取嵌入方向 L（级 0）。
    let build = |k: usize| {
        let mut props = vec![CharProps::new('x', R)];
        props.extend(std::iter::repeat(CharProps::new('(', ON)).map(|p| CharProps { bracket: Bracket::Open(')' as u32), ..p }).take(k));
        props.push(CharProps::new('y', R));
        props.extend(std::iter::repeat(CharProps::new(')', ON)).map(|p| CharProps { bracket: Bracket::Close('(' as u32), ..p }).take(k));
        props
    };
    for k in [1usize, 2, 62, 63] {
        assert_eq!(levels_of(&build(k), LTR), vec![1u8; 2 * k + 2], "{k} 层括号：每一对都定成 R");
    }
    let mut want = vec![1u8; 66];
    want.extend(std::iter::repeat(0).take(64));
    assert_eq!(levels_of(&build(64), LTR), want, "64 层：括号对全作废");
}

#[test]
fn deep_nesting_reorders_the_removed_runs_at_both_ends() {
    // 63 层 RLE 包一个 R（级 125）：段落开头前面没有字符，被撤掉的 RLE 取段落级 0；行尾的 PDF 跟着前面的 R 取 125。
    let mut classes = vec![RLE; 63];
    classes.extend([R, PDF]);
    classes.extend(std::iter::repeat(PDF).take(62));
    let n = classes.len();
    let props = seq(&classes);
    let levels = levels_of(&props, LTR);
    assert_eq!(levels[63], 125);
    let mut order = vec![0u32; n];
    reorder(&levels, &props, 0, 0..n, &mut order).unwrap();
    // L2：级不低于 125 的那一段（R 与行尾的 PDF）整段反转；前面的 RLE 级是 0，不动。
    let want: Vec<u32> = (0..63).chain((63..127).rev()).map(|i| i as u32).collect();
    assert_eq!(order, want);
    let mut runs = vec![VisualRun { start: 0, len: 0, level: 0 }; n];
    let count = visual_runs(&levels, &props, 0, 0..n, &mut runs, &mut order).unwrap();
    assert_eq!(
        &runs[..count],
        &[VisualRun { start: 0, len: 63, level: 0 }, VisualRun { start: 63, len: 64, level: 125 }]
    );
    let mut final_levels = vec![0u8; n];
    line_levels(&levels, &props, 0, 0..n, &mut final_levels).unwrap();
    assert_eq!(final_levels, levels, "没有空白与分隔符：L1 不动级");
    // 偶数链（62 层 LRE 包一个 L）：级都是偶数，L2 不反转，视觉次序就是逻辑次序。
    let mut classes = vec![LRE; 62];
    classes.push(L);
    classes.extend(std::iter::repeat(PDF).take(62));
    let n = classes.len();
    let props = seq(&classes);
    let levels = levels_of(&props, LTR);
    assert_eq!(levels[62], 124);
    reorder(&levels, &props, 0, 0..n, &mut order[..n]).unwrap();
    assert_eq!(order[..n], (0..n as u32).collect::<Vec<_>>());
    let count = visual_runs(&levels, &props, 0, 0..n, &mut runs[..n], &mut order).unwrap();
    assert_eq!(
        &runs[..count],
        &[VisualRun { start: 0, len: 62, level: 0 }, VisualRun { start: 62, len: 63, level: 124 }]
    );
}

#[test]
fn scratch_at_its_minimum_matches_a_huge_one_and_longer_buffers_keep_their_tails() {
    // 隔离、括号、嵌入、段末分隔符都用到的一段：暂存区刚好是 scratch_words(n) 时的级，与给十倍暂存区时逐字相同。
    let classes = [L, WS, ON, R, ON, WS, RLI, EN, WS, PDI, WS, EN, LRE, R, PDF, L, BidiClass::B];
    let mut props = seq(&classes);
    props[2].bracket = Bracket::Open(')' as u32);
    props[4].bracket = Bracket::Close('(' as u32);
    let n = props.len();
    let mut tight = vec![0u8; n];
    let mut scratch = vec![0u32; scratch_words(n)];
    assert_eq!(resolve(&props, ParaDir::Auto, &mut tight, &mut scratch), Ok(0));
    let mut roomy = vec![0u8; n];
    let mut big = vec![0u32; 10 * scratch_words(n)];
    assert_eq!(resolve(&props, ParaDir::Auto, &mut roomy, &mut big), Ok(0));
    assert_eq!(tight, roomy);
    // 级数组比字符多：多出来的尾巴不动。空段落也不动级数组。
    let mut long_levels = vec![0xEEu8; n + 3];
    let mut scratch = vec![0u32; scratch_words(n)];
    assert_eq!(resolve(&props, ParaDir::Auto, &mut long_levels, &mut scratch), Ok(0));
    assert_eq!(long_levels[..n], tight);
    assert_eq!(&long_levels[n..], &[0xEE; 3]);
    assert_eq!(resolve(&[], ParaDir::Auto, &mut long_levels, &mut []), Ok(0));
    assert_eq!(&long_levels[n..], &[0xEE; 3]);
    // 暂存区差一个字就返错，且不动级数组。
    let mut untouched = vec![0xEEu8; n];
    let mut short = vec![0u32; scratch_words(n) - 1];
    assert_eq!(resolve(&props, ParaDir::Auto, &mut untouched, &mut short), Err(Error::ScratchLen));
    assert_eq!(untouched, vec![0xEE; n]);
    // 段中还有分隔符：先拒，不动级数组。
    let mut mid = props.clone();
    mid[3].class = BidiClass::B;
    assert_eq!(resolve(&mid, ParaDir::Auto, &mut untouched, &mut scratch), Err(Error::ParagraphSeparator));
    assert_eq!(untouched, vec![0xEE; n]);
}

#[test]
fn fill_counts_characters_not_bytes_and_carries_the_real_code_point() {
    // 2 + 3 + 4 + 2 = 11 个字节、4 个字符：数组要的是 4 格。
    let text = "é汉\u{1D11E}\u{0301}";
    // 来源报的码点故意全是错的：落进数组的是文本里的真码点（括号配对认的就是它），类别照来源。
    let mut stale = |c: char| CharProps::new('?', if c.is_ascii() { L } else { R });
    let mut props = [CharProps::new('x', ON); 6];
    assert_eq!(fill_from_str(text, &mut stale, &mut props), Ok(4));
    for (slot, c) in props.iter().zip(text.chars()) {
        assert_eq!(slot.cp, c);
        assert_eq!(slot.class, R);
    }
    assert_eq!(&props[4..], &[CharProps::new('x', ON); 2], "多出来的尾巴不动");
    // 差一格就返错；空文本是 0。
    let mut three = [CharProps::new('x', ON); 3];
    assert_eq!(fill_from_str(text, &mut stale, &mut three), Err(Error::BufferLen));
    assert_eq!(fill_from_str("", &mut stale, &mut []), Ok(0));
}

#[test]
fn reorder_survives_levels_the_resolver_never_produces() {
    // 级数组里混进 126、127、200、254 这些解析器不会给的级，段落级也给没道理的值，行随机切：只许给出置换，不许 panic。
    let classes = [L, R, WS, L, ON, R, L, EN];
    let props = seq(&classes);
    let pool = [0u8, 1, 2, 62, 125, 126, 127, 200, 254, REMOVED];
    let paras = [0u8, 1, 2, 125, 126, 255];
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut levels = vec![0u8; classes.len()];
    let mut order = vec![0u32; classes.len()];
    let mut runs = vec![VisualRun { start: 0, len: 0, level: 0 }; classes.len()];
    let mut out = vec![0u8; classes.len()];
    for _ in 0..20_000 {
        for slot in &mut levels {
            *slot = pool[(next() % pool.len() as u64) as usize];
        }
        let para_level = paras[(next() % paras.len() as u64) as usize];
        let (a, b) = ((next() % 10) as usize, (next() % 10) as usize);
        let line = a..b;
        let n = b.saturating_sub(a);
        let ok = b <= classes.len() && a <= b;
        assert_eq!(reorder(&levels, &props, para_level, line.clone(), &mut order).is_ok(), ok);
        if ok {
            // `order` 此时是纯下标（下一步 visual_runs 会把它当暂存用）。
            let mut sorted = order[..n].to_vec();
            sorted.sort_unstable();
            assert_eq!(sorted, (a..b).map(|i| i as u32).collect::<Vec<_>>(), "{line:?} 段落级 {para_level} 级 {levels:?}");
            assert_eq!(line_levels(&levels, &props, para_level, line.clone(), &mut out), Ok(()));
            let count = visual_runs(&levels, &props, para_level, line.clone(), &mut runs, &mut order).unwrap();
            assert_eq!(runs[..count].iter().map(|r| r.len).sum::<u32>() as usize, n);
            for pair in runs[..count].windows(2) {
                assert!(pair[0].start + pair[0].len <= pair[1].start || pair[1].start + pair[1].len <= pair[0].start);
            }
        } else {
            assert_eq!(line_levels(&levels, &props, para_level, line.clone(), &mut out), Err(Error::BufferLen));
            assert_eq!(visual_runs(&levels, &props, para_level, line, &mut runs, &mut order), Err(Error::BufferLen));
        }
    }
}
