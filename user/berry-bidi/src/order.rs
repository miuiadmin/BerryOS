//! 重排：UAX #9 的 L1、L2，外加给排字用的视觉运行。

use core::ops::Range;

use crate::class::{BidiClass as C, CharProps};
use crate::resolve::{Error, MAX_PARAGRAPH, REMOVED};

/// 视觉次序上的一个运行：一段在逻辑上连续、同级的字符。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisualRun {
    /// 这段在逻辑上的头一个字符在段落里的下标；右到左的段在视觉上从最靠右的那个字符起头。
    pub start: u32,
    /// 字符数。
    pub len: u32,
    /// 这段的嵌入级：奇数右到左，偶数左到右。
    pub level: u8,
}

impl VisualRun {
    /// 是不是右到左。
    pub const fn is_rtl(self) -> bool {
        self.level & 1 == 1
    }
}

/// L1 加 L2。`packed` 的前 `line.len()` 项出来是「下标左移 8 位加级」：每项低 8 位是 L1 之后的级，往上是字符在段落里的下标。
fn reorder_packed(levels: &[u8], props: &[CharProps], para_level: u8, line: &Range<usize>, packed: &mut [u32]) -> Result<(), Error> {
    let (start, end) = (line.start, line.end);
    line_len(props.len(), levels.len(), line, packed.len())?;
    let packed = &mut packed[..end - start];
    for (k, pos) in (start..end).enumerate() {
        packed[k] = (pos as u32) << 9;
    }
    // 归零的记号暂放在第 8 位。
    l1_resets(props, line, |pos| packed[pos - start] |= 1 << 8);
    // 被撤掉的字符的级按 UAX #9 §5.2（给留着这些字符的实现定的口径）：跟着逻辑上前一个字符；与会被 L1 归零的空白、
    // 隔离格式字符同在一串里的取段落级（一串 = 紧挨着的空白、隔离格式字符与被撤掉的字符，归零是因为在行尾或在分隔符
    // 之前）；前面一个字符都没有（段落开头）取段落级。
    // - 前一个字符在同一条行里：取它归零之后的级（`carry`）。
    // - 在前面几行：它是那一行的行尾，空白、隔离格式字符与分隔符在那里都已归零——取段落级；其余取它的级。
    // - 行首往回找只跨过紧挨着行首的那一串被撤掉的字符；行首前面堆着几百万个 BN、又切成很多行时，这里是平方级的——
    //   病态输入才会碰到，没有为它另备暂存区。
    // - 只认归零的记号，不拿「级等于段落级」当归零：两个同向强字符之间的空白不被归零，级也可以等于段落级。
    let mut carry = (0..start)
        .rev()
        .find(|&i| levels[i] != REMOVED)
        .map(|i| if props[i].class.is_ws_or_isolate() || is_separator(props[i].class) { para_level } else { levels[i] });
    // 当前这一串里头一个被撤掉的字符在 `packed` 里的下标（它们紧挨着）。
    let mut run_start = None;
    for (k, pos) in (start..end).enumerate() {
        if levels[pos] == REMOVED {
            run_start.get_or_insert(k);
            continue;
        }
        let reset = packed[k] & (1 << 8) != 0;
        let level = if reset { para_level } else { levels[pos] };
        if let Some(a) = run_start {
            let in_reset_run = props[pos].class.is_ws_or_isolate() && reset;
            let run_level = if in_reset_run { para_level } else { carry.unwrap_or(para_level) };
            for q in a..k {
                packed[q] = ((q + start) as u32) << 8 | u32::from(run_level);
            }
            run_start = None;
        }
        carry = Some(level);
        packed[k] = ((pos as u32) << 8) | u32::from(level);
    }
    // 行尾还挂着一串被撤掉的字符（这一串里只有被撤掉的字符）：前一个字符归了零的话 `carry` 已是段落级；否则跟着它。
    if let Some(a) = run_start {
        let run_level = carry.unwrap_or(para_level);
        for q in a..end - start {
            packed[q] = ((q + start) as u32) << 8 | u32::from(run_level);
        }
    }
    // L2：从最高级降到最低的奇数级，每级把「不低于这一级」的连续段各反转一次，中间没出现的级也走一遍。
    let (mut hi, mut lo) = (0u8, 255u8);
    for v in packed.iter() {
        let level = *v as u8;
        hi = hi.max(level);
        if level & 1 == 1 {
            lo = lo.min(level);
        }
    }
    for level in (lo..=hi).rev() {
        reverse_at_least(packed, level);
    }
    Ok(())
}

/// 是不是段分隔符或段落分隔符。
fn is_separator(class: C) -> bool {
    matches!(class, C::B | C::S)
}

/// L1 归到段落级的范围，每个归零的位置报给 `mark`：行里的段分隔符与段落分隔符、它们前面那一串空白与隔离
/// 格式字符、行尾那一串空白与隔离格式字符。被 X9 撤掉的字符不算，也不打断那一串。
fn l1_resets(props: &[CharProps], line: &Range<usize>, mut mark: impl FnMut(usize)) {
    let run_before = |pos: usize, mark: &mut dyn FnMut(usize)| {
        for q in (line.start..pos).rev() {
            let class = props[q].class;
            if class.is_ws_or_isolate() {
                mark(q);
            } else if !class.is_x9_removed() {
                break;
            }
        }
    };
    for pos in line.clone() {
        if is_separator(props[pos].class) {
            mark(pos);
            run_before(pos, &mut mark);
        }
    }
    run_before(line.end, &mut mark);
}

/// L1 之后这一行每个字符的级，写进 `out` 的前 `line.len()` 项：行尾与分隔符之前的空白和隔离格式字符、段分隔符与
/// 段落分隔符取段落级，其余照 [`resolve`] 给的级；被 X9 撤掉的字符仍是 [`REMOVED`]。
/// `levels` 可以比 `props` 长，`out` 至少 `line.len()` 项。官方测试比的就是这一步之后的级。
pub fn line_levels(levels: &[u8], props: &[CharProps], para_level: u8, line: Range<usize>, out: &mut [u8]) -> Result<(), Error> {
    let n = line_len(props.len(), levels.len(), &line, out.len())?;
    let out = &mut out[..n];
    out.copy_from_slice(&levels[line.start..line.end]);
    l1_resets(props, &line, |pos| out[pos - line.start] = para_level);
    Ok(())
}

/// 三个入口共用的实参检查，先于一切减法：行的范围落在属性数组之内、不倒置，`out` 备得下这一行，段落不超上限。
/// 返回这一行的字符数。
fn line_len(props_len: usize, levels_len: usize, line: &Range<usize>, out_len: usize) -> Result<usize, Error> {
    let (start, end) = (line.start, line.end);
    if end > props_len || start > end || levels_len < props_len {
        return Err(Error::BufferLen);
    }
    let n = end - start;
    if out_len < n {
        return Err(Error::BufferLen);
    }
    if end > MAX_PARAGRAPH {
        return Err(Error::TooLong);
    }
    Ok(n)
}

/// 反转所有「级不低于 `level`」的连续段。
fn reverse_at_least(packed: &mut [u32], level: u8) {
    let mut k = 0usize;
    while k < packed.len() {
        if (packed[k] as u8) < level {
            k += 1;
            continue;
        }
        let a = k;
        while k < packed.len() && (packed[k] as u8) >= level {
            k += 1;
        }
        packed[a..k].reverse();
    }
}

/// L1 加 L2：把一行排成视觉次序。`props` 每个字符一项，`levels` 至少每个字符一项（[`resolve`] 的出参，可以比
/// `props` 长）；`order` 至少 `line.len()` 项，前 `line.len()` 项出来是视觉次序上每个槽位放的字符在段落里的下标，
/// 槽位 0 最靠左。被 X9 撤掉的字符（嵌入发起符、`PDF`、`BN`）也排在里头，级按 UAX #9 §5.2 给留着它们的实现
/// 定的口径：跟着逻辑上前面的字符；与会被 L1 归零的空白、隔离格式字符同在一串里的、以及段落开头前面没有字符的，
/// 取段落级（规范不要求这些字符的去向，别的实现可以不同）。
pub fn reorder(levels: &[u8], props: &[CharProps], para_level: u8, line: Range<usize>, order: &mut [u32]) -> Result<(), Error> {
    reorder_packed(levels, props, para_level, &line, order)?;
    let n = line.end - line.start;
    for v in &mut order[..n] {
        *v >>= 8;
    }
    Ok(())
}

/// 视觉运行：排成视觉次序后，把逻辑上连续、同级的字符并成段，给排字用——每段内部按级的方向排字形。
/// `runs` 至少备 `line.len()` 项，`order` 至少备 `line.len()` 项（当暂存用）；出来的段按视觉次序从左到右。返回段数。
pub fn visual_runs(
    levels: &[u8],
    props: &[CharProps],
    para_level: u8,
    line: Range<usize>,
    runs: &mut [VisualRun],
    order: &mut [u32],
) -> Result<usize, Error> {
    let n = line_len(props.len(), levels.len(), &line, runs.len())?;
    line_len(props.len(), levels.len(), &line, order.len())?;
    reorder_packed(levels, props, para_level, &line, order)?;
    let packed = &order[..n];
    let mut count = 0usize;
    let mut k = 0usize;
    while k < n {
        let level = packed[k] as u8;
        // 偶数级在视觉次序里下标递增，奇数级递减。
        let step: i64 = if level & 1 == 0 { 1 } else { -1 };
        let first = (packed[k] >> 8) as i64;
        let mut last = first;
        while k + 1 < n {
            let next = (packed[k + 1] >> 8) as i64;
            if (packed[k + 1] as u8) != level || next != last + step {
                break;
            }
            k += 1;
            last = next;
        }
        k += 1;
        let (start, len) = if step == 1 { (first, last - first + 1) } else { (last, first - last + 1) };
        runs[count] = VisualRun { start: start as u32, len: len as u32, level };
        count += 1;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolve::check_paragraph_len;

    fn of_classes(classes: &[C]) -> Vec<CharProps> {
        classes.iter().enumerate().map(|(i, &c)| CharProps::new(char::from_u32(0x40 + i as u32).unwrap(), c)).collect()
    }

    #[test]
    fn uax9_example_car_means_car() {
        // UAX #9 的例子：car means CAR.，级 00000000001110，显示 car means RAC.
        let props = of_classes(&[C::L, C::L, C::L, C::WS, C::L, C::L, C::L, C::L, C::L, C::WS, C::R, C::R, C::R, C::ON]);
        let levels = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 0];
        let mut order = [0u32; 14];
        reorder(&levels, &props, 0, 0..14, &mut order).unwrap();
        assert_eq!(order, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 12, 11, 10, 13]);
        let mut runs = [VisualRun { start: 0, len: 0, level: 0 }; 14];
        let n = visual_runs(&levels, &props, 0, 0..14, &mut runs, &mut order).unwrap();
        assert_eq!(
            &runs[..n],
            [
                VisualRun { start: 0, len: 10, level: 0 },
                VisualRun { start: 10, len: 3, level: 1 },
                VisualRun { start: 13, len: 1, level: 0 },
            ]
        );
    }

    #[test]
    fn l1_resets_trailing_whitespace() {
        // 右到左段落：拉丁词后面的行尾空白按 N1 本该跟拉丁词同级（2），L1 把它们归到段落级 1，于是留在行的视觉末尾。
        // 不归零的话级 2 的三个字符会一起反转，空白跑到拉丁词的视觉左边，出来是 [2, 3, 4, 1, 0]。
        let props = of_classes(&[C::R, C::WS, C::L, C::WS, C::WS]);
        let levels = [1, 1, 2, 2, 2];
        let mut order = [0u32; 5];
        reorder(&levels, &props, 1, 0..5, &mut order).unwrap();
        assert_eq!(order, [4, 3, 2, 1, 0]);
    }

    #[test]
    fn l1_leaves_whitespace_between_words_alone() {
        // 行中间的空白不归零：级 2 的空白夹在两个级 1 的字符之间，反转后落在左邻的左边。
        let props = of_classes(&[C::R, C::WS, C::R]);
        let levels = [1, 2, 1];
        let mut order = [0u32; 3];
        reorder(&levels, &props, 1, 0..3, &mut order).unwrap();
        assert_eq!(order, [2, 1, 0]);
    }

    #[test]
    fn l1_resets_every_separator_and_the_run_before_it() {
        // BidiCharacterTest 的一例：阿拉伯数字、制表符、左括号、阿拉伯数字、右括号——制表符在行中间也归到段落级。
        let props = of_classes(&[C::AN, C::S, C::ON, C::AN, C::ON]);
        let levels = [2, 1, 1, 2, 1];
        let mut final_levels = [0u8; 5];
        line_levels(&levels, &props, 0, 0..5, &mut final_levels).unwrap();
        assert_eq!(final_levels, [2, 0, 1, 2, 1]);
        let mut order = [0u32; 5];
        reorder(&levels, &props, 0, 0..5, &mut order).unwrap();
        assert_eq!(order, [0, 1, 4, 3, 2]);
        // 分隔符前面那一串空白跟着归；再往前隔着别的字符的空白不归。
        let props = of_classes(&[C::L, C::WS, C::L, C::WS, C::WS, C::S, C::L]);
        let levels = [0, 2, 0, 2, 2, 2, 0];
        let mut final_levels = [0u8; 7];
        line_levels(&levels, &props, 0, 0..7, &mut final_levels).unwrap();
        assert_eq!(final_levels, [0, 2, 0, 0, 0, 0, 0]);
    }

    // 被撤掉的字符的级按 UAX #9 §5.2：跟着逻辑上前一个字符；与会被 L1 归零的空白、隔离格式字符同在一串里的、
    // 以及段落开头前面没有字符的，取段落级。次序是把这一行按 L2 重排后的「槽位 → 逻辑下标」。
    #[test]
    fn removed_characters_follow_their_predecessor() {
        // 中间的 PDF 跟着逻辑上前面那个字符（级 1），留在两个右到左字符之间。
        let props = of_classes(&[C::L, C::R, C::PDF, C::R, C::L]);
        let levels = [0, 1, REMOVED, 1, 0];
        let mut order = [0u32; 5];
        reorder(&levels, &props, 0, 0..5, &mut order).unwrap();
        assert_eq!(order, [0, 3, 2, 1, 4]);
        // 开头的 PDF 前面没有字符：取段落级（0），不跟着后面的 R 进级 1 的那一段；跟着 R 的话重排后次序是 [1, 0, 2]。
        let leading = of_classes(&[C::PDF, C::R, C::L]);
        let levels = [REMOVED, 1, 0];
        reorder(&levels, &leading, 0, 0..3, &mut order).unwrap();
        assert_eq!(order[..3], [0, 1, 2]);
        // 段落开头的 BN 后面还跟着一个 BN：两个都取段落级。
        let leading = of_classes(&[C::BN, C::BN, C::R, C::L]);
        let levels = [REMOVED, REMOVED, 1, 0];
        reorder(&levels, &leading, 0, 0..4, &mut order).unwrap();
        assert_eq!(order[..4], [0, 1, 2, 3]);
    }

    // 与会被 L1 归零的空白、隔离格式字符同在一串里的被撤掉字符取段落级；串里的空白不被归零时，它照旧跟着前一个字符。
    #[test]
    fn removed_characters_join_the_whitespace_run_that_l1_resets() {
        let mut order = [0u32; 4];
        // R、BN、行尾的空白：空白在行尾被归零，同串的 BN 也取段落级——级 1 的只剩 R 一个。
        // 只跟着前一个字符的话 BN 取 R 的级 1，两个一起反转，次序是 [1, 0, 2]。
        let props = of_classes(&[C::R, C::BN, C::WS]);
        let levels = [1, REMOVED, 0];
        reorder(&levels, &props, 0, 0..3, &mut order).unwrap();
        assert_eq!(order[..3], [0, 1, 2], "行尾归零的空白带着同串的 BN 取段落级");
        // 同一个形状、空白后面还有字：空白不在行尾、不被归零（它的级恰好也等于段落级），BN 跟着前面的 R，两个一起反转。
        // 判归零只认记号：拿「级等于段落级」当归零的话，这里会把 BN 错归成段落级。
        let props = of_classes(&[C::R, C::BN, C::WS, C::L]);
        let levels = [1, REMOVED, 0, 0];
        reorder(&levels, &props, 0, 0..4, &mut order).unwrap();
        assert_eq!(order[..4], [1, 0, 2, 3], "不被归零的空白不带动同串的 BN");
        // 归零的空白在前、被撤掉的字符在后（整串都在行尾）：后面的也取段落级。
        let props = of_classes(&[C::R, C::WS, C::BN, C::WS]);
        let levels = [1, 0, REMOVED, 0];
        reorder(&levels, &props, 0, 0..4, &mut order).unwrap();
        assert_eq!(order[..4], [0, 1, 2, 3], "WS、BN、WS 都在行尾：整串取段落级，级 1 的只有 R");
        // 分隔符自己被归零，但它前面只有被撤掉字符的一串不算「空白串」：BN 跟着前面的 R。
        let props = of_classes(&[C::R, C::BN, C::S, C::L]);
        let levels = [1, REMOVED, 0, 0];
        reorder(&levels, &props, 0, 0..4, &mut order).unwrap();
        assert_eq!(order[..4], [1, 0, 2, 3], "分隔符前面只有 BN：跟着前一个字符");
        // 行尾只挂着一串被撤掉的字符（没有空白）：跟着前一个字符。
        let props = of_classes(&[C::R, C::BN, C::BN]);
        let levels = [1, REMOVED, REMOVED];
        reorder(&levels, &props, 0, 0..3, &mut order).unwrap();
        assert_eq!(order[..3], [2, 1, 0], "行尾的 BN 串跟着前面的 R");
    }

    // 换行之后的行首：前面的字符在上一行，它是那一行的行尾——空白、隔离格式字符与分隔符在那里都已归零，取段落级。
    #[test]
    fn removed_characters_at_a_line_start_see_the_previous_line_after_l1() {
        let mut order = [0u32; 4];
        // 上一行以空白收尾（右到左段落里它的级是 2，行尾被归零成 1）；这一行开头的 BN 跟着归零后的它，取段落级 1。
        let props = of_classes(&[C::L, C::WS, C::BN, C::L]);
        let levels = [2, 2, REMOVED, 2];
        reorder(&levels, &props, 1, 2..4, &mut order).unwrap();
        assert_eq!(order[..2], [3, 2], "行首的 BN 取段落级 1，与级 2 的 L 一起反转；跟着归零前的级 2 的话是 [2, 3]");
        // 上一行以普通字符收尾：行首的 BN 跟着它，取它的级。
        let props = of_classes(&[C::L, C::R, C::BN, C::L]);
        let levels = [0, 1, REMOVED, 0];
        reorder(&levels, &props, 0, 2..4, &mut order).unwrap();
        assert_eq!(order[..2], [2, 3], "上一行以 R 收尾：BN 取 R 的级 1");
        let props = of_classes(&[C::L, C::S, C::BN, C::L]);
        let levels = [0, 2, REMOVED, 0];
        reorder(&levels, &props, 0, 2..4, &mut order).unwrap();
        assert_eq!(order[..2], [2, 3], "上一行以分隔符收尾：BN 取段落级");
    }

    #[test]
    fn buffers_too_short() {
        let props = of_classes(&[C::L, C::L]);
        let levels = [0, 0];
        let mut order = [0u32; 1];
        assert_eq!(reorder(&levels, &props, 0, 0..2, &mut order), Err(Error::BufferLen));
        let mut order = [0u32; 2];
        assert_eq!(reorder(&levels, &props, 0, 0..3, &mut order), Err(Error::BufferLen));
        assert_eq!(reorder(&[0], &props, 0, 0..1, &mut order), Err(Error::BufferLen));
        // 级数组可以比属性数组长（定长缓冲），只有前半截被读。
        reorder(&[0u8; 5], &props, 0, 0..2, &mut order).unwrap();
        assert_eq!(order, [0, 1]);
    }

    #[test]
    fn inverted_ranges_and_oversized_paragraphs_are_refused_not_panics() {
        // 倒置的范围：三个入口都该返错，而不是先相减再校验（调试构建里相减会溢出）。
        let props = of_classes(&[C::L, C::L, C::L]);
        let levels = [0u8; 3];
        let mut out = [0u32; 3];
        let mut runs = [VisualRun { start: 0, len: 0, level: 0 }; 3];
        assert_eq!(reorder(&levels, &props, 0, 3..1, &mut out), Err(Error::BufferLen));
        assert_eq!(visual_runs(&levels, &props, 0, 3..1, &mut runs, &mut out), Err(Error::BufferLen));
        assert_eq!(line_levels(&levels, &props, 0, 3..1, &mut [0u8; 3]), Err(Error::BufferLen));
        // 段落的字符数到了上限：只拿长度来问，不真备八百万项。
        assert_eq!(line_len(MAX_PARAGRAPH, MAX_PARAGRAPH, &(0..MAX_PARAGRAPH), MAX_PARAGRAPH), Ok(MAX_PARAGRAPH));
        assert_eq!(line_len(MAX_PARAGRAPH + 1, MAX_PARAGRAPH + 1, &(0..MAX_PARAGRAPH + 1), MAX_PARAGRAPH + 1), Err(Error::TooLong));
        assert_eq!(line_len(MAX_PARAGRAPH + 1, MAX_PARAGRAPH + 1, &(0..MAX_PARAGRAPH + 1), 0), Err(Error::BufferLen), "缓冲不够先报");
        assert_eq!(check_paragraph_len(MAX_PARAGRAPH), Ok(()));
        assert_eq!(check_paragraph_len(MAX_PARAGRAPH + 1), Err(Error::TooLong));
    }

    /// 随手乱递的实参：范围越界、倒置、空，缓冲在最小值上下浮动——只许返错或给出对的结果，不许 panic。
    #[test]
    fn hostile_arguments_never_panic() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let props: Vec<CharProps> = (0..24u32)
            .map(|i| CharProps::new(char::from_u32(0x100 + i).unwrap(), [C::L, C::R, C::AN, C::WS, C::ON, C::PDF][i as usize % 6]))
            .collect();
        let levels: Vec<u8> = (0..24).map(|i| if i % 6 == 5 { REMOVED } else { (i % 6) as u8 }).collect();
        let mut order = vec![0u32; 40];
        let mut runs: Vec<VisualRun> = vec![VisualRun { start: 0, len: 0, level: 0 }; 40];
        let mut out = vec![0u8; 40];
        for _ in 0..20_000 {
            let (a, b) = ((next() % 30) as usize, (next() % 30) as usize);
            let line = a..b;
            let (level_cap, order_cap) = ((next() % 30) as usize, (next() % 40) as usize);
            let levels = &levels[..level_cap.min(levels.len())];
            let order = &mut order[..order_cap];
            let reorder_ok = reorder(levels, &props, 0, line.clone(), order).is_ok();
            // 视觉次序是这一行下标的一个置换（`order` 此时是纯下标；下一步 visual_runs 会把它当暂存用）。
            let mut sorted = order[..(b.saturating_sub(a)).min(order.len())].to_vec();
            sorted.sort_unstable();
            let permuted = sorted == (a..b).map(|i| i as u32).collect::<Vec<_>>();
            let runs_ok = visual_runs(levels, &props, 0, line.clone(), &mut runs, order).is_ok();
            let line_ok = line_levels(levels, &props, 0, line.clone(), &mut out).is_ok();
            // 成败只取决于同一组长度：入口之间要一致。
            let in_range = b <= props.len() && a <= b && levels.len() >= props.len();
            let expected = in_range && order_cap >= b.saturating_sub(a);
            assert_eq!(reorder_ok, expected, "{line:?} 级 {} 出 {}", levels.len(), order_cap);
            assert_eq!(runs_ok, expected);
            assert_eq!(line_ok, in_range && out.len() >= b.saturating_sub(a));
            if reorder_ok {
                assert!(permuted, "{line:?}：视觉次序不是这一行下标的置换");
                // 视觉运行铺满整行、互不交叠。
                let count = visual_runs(levels, &props, 0, line.clone(), &mut runs, order).unwrap();
                let covered: u32 = runs[..count].iter().map(|r| r.len).sum();
                assert_eq!(covered as usize, b.saturating_sub(a));
                for pair in runs[..count].windows(2) {
                    assert!(pair[0].start + pair[0].len <= pair[1].start || pair[1].start + pair[1].len <= pair[0].start);
                }
            }
        }
    }
}
