//! 解析嵌入级：UAX #9 的 P2、P3、X1 到 X10、W1 到 W7、N0 到 N2、I1、I2。重排在 [`crate::order`]。

use core::fmt;

use crate::class::{BidiClass as C, Bracket, CharProps, PropSource};

/// 显式嵌套的最大深度（UAX #9 的max_depth）。
pub const MAX_DEPTH: u8 = 125;

/// 一个段落的字符数上限。重排时下标要连同嵌入级一起挤在一个 32 位的字里（下标左移 9 位），再长就对不上，
/// 所以解析与重排都先在这里拒：[`Error::TooLong`]。
pub const MAX_PARAGRAPH: usize = 1 << 23;

/// 被 X9 撤掉的字符（嵌入发起符、`PDF`、`BN`）在级数组里的记号；它们没有级。
pub const REMOVED: u8 = u8::MAX;

/// 段落方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParaDir {
    /// 由首强字符定（P2、P3）；没有强字符取左到右。
    Auto,
    /// 左到右。
    Ltr,
    /// 右到左。
    Rtl,
}

/// 调用方递来的缓冲不够长。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// 逐字符数组的长度对不上。
    BufferLen,
    /// 暂存区短了，按 [`scratch_words`] 给。
    ScratchLen,
    /// 段落的字符数超过了 [`MAX_PARAGRAPH`]。
    TooLong,
    /// 输入里除了段末还有段落分隔符（P1 的切段归调用方，见 [`resolve`]）。
    ParagraphSeparator,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::BufferLen => "逐字符数组的长度对不上",
            Error::ScratchLen => "暂存区短了",
            Error::TooLong => "段落的字符数超过了上限",
            Error::ParagraphSeparator => "段落里除了段末还有段落分隔符，先按 P1 切段",
        })
    }
}

impl core::error::Error for Error {}

/// 解析一段文本（按字符数）要备的暂存字数（每字 u32）。
pub const fn scratch_words(len: usize) -> usize {
    6 * len + 8
}

/// N0 认括号配对时等价的两个右括号码点：U+232A 记作 U+3009（BD16；这是 Unicode 里仅有的一对）。
const fn close_key(cp: u32) -> u32 {
    if cp == 0x232A {
        0x3009
    } else {
        cp
    }
}

const NONE: u32 = u32::MAX;
/// `run_meta` 的位：这条级运行是一个隔离运行序列的头。
const HEAD: u32 = 1 << 31;
/// `run_meta` 的位：序列的 sos 是 R。
const SOS_R: u32 = 1 << 30;
/// `run_meta` 的位：序列的 eos 是 R。
const EOS_R: u32 = 1 << 29;

#[inline]
fn pack(orig: C, cur: C) -> u32 {
    ((cur as u32) << 8) | (orig as u32)
}

#[inline]
fn cur_of(info: u32) -> C {
    C::from_index((info >> 8) as u8).unwrap_or(C::L)
}

#[inline]
fn orig_of(info: u32) -> C {
    C::from_index(info as u8).unwrap_or(C::L)
}

#[inline]
fn set_cur(info: &mut u32, cur: C) {
    *info = (*info & 0xFF) | ((cur as u32) << 8);
}

/// 强字符的方向；数字按 R 算（N0、N1 的口径）。
#[inline]
fn strong_dir(t: C) -> Option<C> {
    match t {
        C::L => Some(C::L),
        C::R | C::EN | C::AN => Some(C::R),
        _ => None,
    }
}

/// 比当前级大的最小奇数级（X2、X4、X5a）。
#[inline]
fn least_odd_greater(level: u8) -> u8 {
    (level + 1) | 1
}

/// 比当前级大的最小偶数级（X3、X5、X5b）。
#[inline]
fn least_even_greater(level: u8) -> u8 {
    (level + 2) & !1
}

/// BD9：隔离发起符与它的 PDI 配对。`link` 里发起符处记 PDI 的下标加一、PDI 处记发起符的下标加一，0 是没有。
fn link_isolates(props: &[CharProps], link: &mut [u32], stack: &mut [u32]) {
    let mut sp = 0usize;
    for (i, p) in props.iter().enumerate() {
        match p.class {
            C::LRI | C::RLI | C::FSI => {
                stack[sp] = i as u32;
                sp += 1;
            }
            C::PDI => {
                if sp > 0 {
                    sp -= 1;
                    let j = stack[sp];
                    link[j as usize] = i as u32 + 1;
                    link[i] = j + 1;
                }
            }
            _ => {}
        }
    }
}

/// P2：从 `from` 到 `to` 找首强字符，跳过隔离发起符到它的 PDI 之间的内容；`R` 与 `AL` 都报 `R`。
fn first_strong(props: &[CharProps], link: &[u32], from: usize, to: usize) -> Option<C> {
    let mut i = from;
    while i < to {
        match props[i].class {
            C::L => return Some(C::L),
            C::R | C::AL => return Some(C::R),
            C::LRI | C::RLI | C::FSI => match link[i] {
                0 => return None,
                after_pdi => i = after_pdi as usize,
            },
            _ => i += 1,
        }
    }
    None
}

/// 方向状态栈的一格（X1 的 directional status stack）。
#[derive(Clone, Copy)]
struct Frame {
    level: u8,
    /// 0 中性，1 左到右，2 右到左。
    ovr: u8,
    isolate: bool,
}

const FRAME0: Frame = Frame { level: 0, ovr: 0, isolate: false };

/// X1 到 X9：显式嵌入、覆盖与隔离，给每个字符定显式级；`info` 里记原类别与现类别。
fn explicit(props: &[CharProps], link: &[u32], info: &mut [u32], levels: &mut [u8], para_level: u8) {
    let mut stack = [FRAME0; MAX_DEPTH as usize + 2];
    stack[0].level = para_level;
    let mut sp = 1usize;
    let (mut ov_iso, mut ov_emb, mut valid_iso) = (0u32, 0u32, 0u32);
    for i in 0..props.len() {
        let t = props[i].class;
        let top = sp - 1;
        let mut cur = t;
        match t {
            // X6 不含 B：段落分隔符不进任何嵌入、覆盖或隔离，取段落级（X8）。
            C::B => levels[i] = para_level,
            // X6 不含 BN；X9 撤掉。
            C::BN => levels[i] = REMOVED,
            // X2 到 X5
            C::RLE | C::RLO | C::LRE | C::LRO => {
                let new = if matches!(t, C::RLE | C::RLO) {
                    least_odd_greater(stack[top].level)
                } else {
                    least_even_greater(stack[top].level)
                };
                if new <= MAX_DEPTH && ov_iso == 0 && ov_emb == 0 {
                    stack[sp] = Frame {
                        level: new,
                        ovr: match t {
                            C::RLO => 2,
                            C::LRO => 1,
                            _ => 0,
                        },
                        isolate: false,
                    };
                    sp += 1;
                } else if ov_iso == 0 {
                    ov_emb += 1;
                }
                levels[i] = REMOVED;
            }
            // X7
            C::PDF => {
                if ov_iso > 0 {
                    // 落在溢出隔离的范围内，什么都不做。
                } else if ov_emb > 0 {
                    ov_emb -= 1;
                } else if !stack[top].isolate && sp >= 2 {
                    sp -= 1;
                }
                levels[i] = REMOVED;
            }
            // X5a 到 X5c
            C::LRI | C::RLI | C::FSI => {
                let resolved = if t == C::FSI {
                    let end = match link[i] {
                        0 => props.len(),
                        after_pdi => after_pdi as usize - 1,
                    };
                    if first_strong(props, link, i + 1, end) == Some(C::R) {
                        C::RLI
                    } else {
                        C::LRI
                    }
                } else {
                    t
                };
                cur = resolved;
                levels[i] = stack[top].level;
                if stack[top].ovr != 0 {
                    cur = if stack[top].ovr == 1 { C::L } else { C::R };
                }
                let new = if resolved == C::RLI {
                    least_odd_greater(stack[top].level)
                } else {
                    least_even_greater(stack[top].level)
                };
                if new <= MAX_DEPTH && ov_iso == 0 && ov_emb == 0 {
                    valid_iso += 1;
                    stack[sp] = Frame { level: new, ovr: 0, isolate: true };
                    sp += 1;
                } else {
                    ov_iso += 1;
                }
            }
            // X6a
            C::PDI => {
                if ov_iso > 0 {
                    ov_iso -= 1;
                } else if valid_iso > 0 {
                    ov_emb = 0;
                    while !stack[sp - 1].isolate {
                        sp -= 1;
                    }
                    sp -= 1;
                    valid_iso -= 1;
                }
                levels[i] = stack[sp - 1].level;
                if stack[sp - 1].ovr != 0 {
                    cur = if stack[sp - 1].ovr == 1 { C::L } else { C::R };
                }
            }
            // X6
            _ => {
                levels[i] = stack[top].level;
                if stack[top].ovr != 0 {
                    cur = if stack[top].ovr == 1 { C::L } else { C::R };
                }
            }
        }
        info[i] = pack(t, cur);
    }
}

/// 级运行（BD7）：撤掉的字符不算，相邻同级合成一段。`run_meta` 暂存每条运行的末字符下标；返回运行条数。
fn level_runs(levels: &[u8], run_of: &mut [u32], run_start: &mut [u32], run_meta: &mut [u32]) -> usize {
    let mut count = 0usize;
    let mut last = 0usize;
    for i in 0..levels.len() {
        if levels[i] == REMOVED {
            continue;
        }
        if count == 0 || levels[last] != levels[i] {
            if count > 0 {
                run_meta[count - 1] = last as u32;
            }
            run_start[count] = i as u32;
            count += 1;
        }
        run_of[i] = (count - 1) as u32;
        last = i;
    }
    if count > 0 {
        run_meta[count - 1] = last as u32;
    }
    run_start[count] = levels.len() as u32;
    count
}

/// BD13：把级运行串成隔离运行序列，照规范的构造法——首字符不是配上的 PDI 的每条运行起一个序列；序列末尾那条运行的末字符
/// 是有配对 PDI 的隔离发起符，就接上含那个 PDI 的运行。规范保证每条运行恰属一个序列，只有段中的分隔符破得了它：
/// 分隔符取段落级、与隔离发起符同级，紧跟在发起符后面就并进同一条运行，发起符不再是那条运行的末字符，含配对 PDI 的
/// 那条运行既没人接、又不起序列。[`resolve`] 不收段中的分隔符。
fn chain(props: &[CharProps], link: &[u32], run_of: &[u32], run_start: &[u32], run_meta: &mut [u32], run_next: &mut [u32], count: usize) {
    for r in 0..count {
        let first = run_start[r] as usize;
        let last = run_meta[r] as usize;
        run_next[r] = NONE;
        let starts_sequence = !(props[first].class == C::PDI && link[first] != 0);
        // 低位的末字符下标留着，X10 定 sos、eos 还要用。
        run_meta[r] = (run_meta[r] & !(HEAD | SOS_R | EOS_R)) | if starts_sequence { HEAD } else { 0 };
        if props[last].class.is_isolate_initiator() && link[last] != 0 {
            run_next[r] = run_of[link[last] as usize - 1];
        }
    }
}

/// X10：每条隔离运行序列的 sos 与 eos——取序列边界两侧级里较高的那个的奇偶。
fn boundaries(
    props: &[CharProps],
    levels: &[u8],
    run_of: &[u32],
    run_start: &[u32],
    run_next: &[u32],
    run_meta: &mut [u32],
    para_level: u8,
) {
    let mut before = para_level;
    for i in 0..levels.len() {
        if levels[i] == REMOVED {
            continue;
        }
        let r = run_of[i] as usize;
        if run_meta[r] & HEAD != 0 && run_start[r] == i as u32 && (before.max(levels[i]) & 1) == 1 {
            run_meta[r] |= SOS_R;
        }
        before = levels[i];
    }
    let mut after = para_level;
    for i in (0..levels.len()).rev() {
        if levels[i] == REMOVED {
            continue;
        }
        let r = run_of[i] as usize;
        // 序列的末字符：所在运行的后面没有下一条，而它又是这条运行的末字符。末字符是没有配对 PDI 的隔离发起符时取段落级。
        if run_next[r] == NONE && i as u32 == run_meta[r] & !(HEAD | SOS_R | EOS_R) {
            let other = if props[i].class.is_isolate_initiator() { para_level } else { after };
            if (other.max(levels[i]) & 1) == 1 {
                run_meta[r] |= EOS_R;
            }
        }
        after = levels[i];
    }
}

/// W1 到 W7：弱类型。
fn weak(info: &mut [u32], seq: &[u32], sos: C) {
    let len = seq.len();
    let cur = |info: &u32| cur_of(*info);
    // W1：非间距记号跟前一个字符——前一个是隔离发起符或 PDI 记中性，否则取前一个的类别；序列开头取 sos。
    let mut prev = sos;
    for k in 0..len {
        let i = seq[k] as usize;
        let t = cur(&info[i]);
        if t == C::NSM {
            prev = if matches!(prev, C::LRI | C::RLI | C::PDI) { C::ON } else { prev };
            set_cur(&mut info[i], prev);
        } else {
            prev = t;
        }
    }
    // W2：欧洲数字往前找首强字符（或 sos），是 AL 就改成阿拉伯数字。
    let mut strong = sos;
    for k in 0..len {
        let i = seq[k] as usize;
        let t = cur(&info[i]);
        if t == C::EN && strong == C::AL {
            set_cur(&mut info[i], C::AN);
        } else if t == C::L || t == C::R || t == C::AL {
            strong = t;
        }
    }
    // W3：AL 一律改成 R。
    for k in 0..len {
        let i = seq[k] as usize;
        if cur(&info[i]) == C::AL {
            set_cur(&mut info[i], C::R);
        }
    }
    // W4：两个欧洲数字之间的单个欧洲分隔符改成欧洲数字；两个同类数字之间的单个共同分隔符改成那一类。
    for k in 1..len.saturating_sub(1) {
        let (a, t, b) = (cur(&info[seq[k - 1] as usize]), cur(&info[seq[k] as usize]), cur(&info[seq[k + 1] as usize]));
        let to = match (t, a, b) {
            (C::ES, C::EN, C::EN) => Some(C::EN),
            (C::CS, _, _) if a == b && matches!(a, C::EN | C::AN) => Some(a),
            _ => None,
        };
        if let Some(to) = to {
            set_cur(&mut info[seq[k] as usize], to);
        }
    }
    // W5：与欧洲数字相邻的一串欧洲终结符全改成欧洲数字。
    let mut k = 0usize;
    while k < len {
        if cur(&info[seq[k] as usize]) != C::ET {
            k += 1;
            continue;
        }
        let start = k;
        while k < len && cur(&info[seq[k] as usize]) == C::ET {
            k += 1;
        }
        let next_to_en = (start > 0 && cur(&info[seq[start - 1] as usize]) == C::EN)
            || (k < len && cur(&info[seq[k] as usize]) == C::EN);
        if next_to_en {
            for j in start..k {
                set_cur(&mut info[seq[j] as usize], C::EN);
            }
        }
    }
    // W6：剩下的分隔符与终结符改成中性。
    for k in 0..len {
        let i = seq[k] as usize;
        if matches!(cur(&info[i]), C::ES | C::ET | C::CS) {
            set_cur(&mut info[i], C::ON);
        }
    }
    // W7：欧洲数字往前找首强字符（或 sos），是 L 就改成 L。
    let mut strong = sos;
    for k in 0..len {
        let i = seq[k] as usize;
        let t = cur(&info[i]);
        if t == C::EN && strong == C::L {
            set_cur(&mut info[i], C::L);
        } else if t == C::L || t == C::R {
            strong = t;
        }
    }
}

/// BD16：找出序列里的括号对，按左括号的位置升序；`pairs` 里两个字一对（左、右在序列里的位置）。返回对数。
fn bracket_pairs(props: &[CharProps], info: &[u32], seq: &[u32], pairs: &mut [u32]) -> usize {
    let mut keys = [0u32; 63];
    let mut opens = [0u32; 63];
    let (mut sp, mut np) = (0usize, 0usize);
    'scan: for (k, &idx) in seq.iter().enumerate() {
        let i = idx as usize;
        if cur_of(info[i]) != C::ON {
            continue; // BD14、BD15：认的是现类别，覆盖过的括号不算
        }
        match props[i].bracket {
            Bracket::Open(pair) => {
                if sp == 63 {
                    np = 0; // 栈满：这条序列的括号对全不要
                    break 'scan;
                }
                keys[sp] = close_key(pair);
                opens[sp] = k as u32;
                sp += 1;
            }
            Bracket::Close(_) => {
                // 从栈顶往底下找；找到就配成一对并连它一起弹出；找到底也不配就继续看下一个字符。
                let key = close_key(props[i].cp as u32);
                let mut e = sp;
                while e > 0 {
                    if keys[e - 1] == key {
                        pairs[2 * np] = opens[e - 1];
                        pairs[2 * np + 1] = k as u32;
                        np += 1;
                        sp = e - 1;
                        continue 'scan;
                    }
                    if e == 1 {
                        continue 'scan;
                    }
                    e -= 1;
                }
            }
            Bracket::None => {}
        }
    }
    // 按左括号的位置排（找到的次序是按右括号）；对数很少，插排够用。
    for p in 1..np {
        let (a, b) = (pairs[2 * p], pairs[2 * p + 1]);
        let mut j = p;
        while j > 0 && pairs[2 * (j - 1)] > a {
            pairs[2 * j] = pairs[2 * (j - 1)];
            pairs[2 * j + 1] = pairs[2 * (j - 1) + 1];
            j -= 1;
        }
        pairs[2 * j] = a;
        pairs[2 * j + 1] = b;
    }
    np
}

/// N0 到 N2：中性类型与隔离格式字符。
fn neutrals(props: &[CharProps], info: &mut [u32], seq: &[u32], levels: &[u8], sos: C, eos: C, pairs: &mut [u32]) {
    let len = seq.len();
    let cur = |info: &u32| cur_of(*info);
    // N0：括号对按左括号的逻辑次序逐对处理。
    let np = bracket_pairs(props, info, seq, pairs);
    for p in 0..np {
        let (o, c) = (pairs[2 * p] as usize, pairs[2 * p + 1] as usize);
        let embedding = if levels[seq[o] as usize] & 1 == 0 { C::L } else { C::R };
        let mut inside: Option<C> = None; // 括号里第一个强字符的方向；与嵌入方向同向时就是嵌入方向
        let mut same = false;
        for k in o + 1..c {
            if let Some(d) = strong_dir(cur(&info[seq[k] as usize])) {
                if d == embedding {
                    same = true;
                    break;
                }
                inside = Some(d);
            }
        }
        let set = if same {
            Some(embedding)
        } else if inside.is_some() {
            // 括号里只有反向的强字符：往左括号之前找既定语境。
            let mut context = sos;
            for k in (0..o).rev() {
                if let Some(d) = strong_dir(cur(&info[seq[k] as usize])) {
                    context = d;
                    break;
                }
            }
            Some(if context == embedding { embedding } else { context })
        } else {
            None // 括号里没有强字符：这一对不定
        };
        if let Some(d) = set {
            set_cur(&mut info[seq[o] as usize], d);
            set_cur(&mut info[seq[c] as usize], d);
            // 紧跟在定成 L 或 R 的括号后面、原类别是非间距记号的字符，跟着括号走。
            for k in o + 1..c {
                let i = seq[k] as usize;
                if orig_of(info[i]) != C::NSM {
                    break;
                }
                set_cur(&mut info[i], d);
            }
            for k in c + 1..len {
                let i = seq[k] as usize;
                if orig_of(info[i]) != C::NSM {
                    break;
                }
                set_cur(&mut info[i], d);
            }
        }
    }
    // N1：一串中性字符两侧的强文本同向就取那个方向；数字按 R 算；序列两头用 sos、eos。
    let mut k = 0usize;
    while k < len {
        if !cur(&info[seq[k] as usize]).is_neutral_or_isolate() {
            k += 1;
            continue;
        }
        let start = k;
        while k < len && cur(&info[seq[k] as usize]).is_neutral_or_isolate() {
            k += 1;
        }
        let before = if start > 0 { strong_dir(cur(&info[seq[start - 1] as usize])) } else { Some(sos) };
        let after = if k < len { strong_dir(cur(&info[seq[k] as usize])) } else { Some(eos) };
        if let (Some(b), Some(a)) = (before, after) {
            if b == a {
                for j in start..k {
                    set_cur(&mut info[seq[j] as usize], b);
                }
            }
        }
    }
    // N2：剩下的中性字符取嵌入方向。
    for k in 0..len {
        let i = seq[k] as usize;
        if cur(&info[i]).is_neutral_or_isolate() {
            set_cur(&mut info[i], if levels[i] & 1 == 0 { C::L } else { C::R });
        }
    }
}

/// I1、I2：按定下来的类别抬级。
fn implicit(info: &mut [u32], seq: &[u32], levels: &mut [u8]) {
    for &idx in seq {
        let i = idx as usize;
        let bump = match (levels[i] & 1, cur_of(info[i])) {
            (0, C::R) => 1,
            (0, C::EN | C::AN) => 2,
            (1, C::L | C::EN | C::AN) => 1,
            _ => 0,
        };
        levels[i] += bump;
    }
}

/// 解析一个段落的嵌入级：P2、P3 定段落级，X1 到 X10、W1 到 W7、N0 到 N2、I1、I2 定每个字符的级。
///
/// `props` 每个字符一项；`levels` 至少每个字符一项，前半截出来是该字符的嵌入级，被 X9 撤掉的字符（嵌入发起符、
/// `PDF`、`BN`）是 [`REMOVED`]；`scratch` 至少 [`scratch_words`]（字符数）个字，内容不保留。返回段落级。
/// 段落分隔符归调用方切（P1）：这里把整段输入当一个段落，段末那一个分隔符可以留着（X8：取段落级，不进任何嵌入、
/// 覆盖或隔离）。段中还有分隔符就返 [`Error::ParagraphSeparator`]——规范没有给这种输入定级，不悄悄给一份错的。
pub fn resolve(props: &[CharProps], para: ParaDir, levels: &mut [u8], scratch: &mut [u32]) -> Result<u8, Error> {
    let n = props.len();
    check_paragraph_len(n)?;
    if levels.len() < n {
        return Err(Error::BufferLen);
    }
    if props[..n.saturating_sub(1)].iter().any(|p| p.class == C::B) {
        return Err(Error::ParagraphSeparator);
    }
    if n == 0 {
        // 空段落不要暂存区。
        return Ok(if para == ParaDir::Rtl { 1 } else { 0 });
    }
    if scratch.len() < scratch_words(n) {
        return Err(Error::ScratchLen);
    }
    // 往下只认前 n 项；调用方递来的级数组可以比 n 长。
    let levels = &mut levels[..n];
    let (info, rest) = scratch.split_at_mut(n);
    let (link, rest) = rest.split_at_mut(n);
    let (run_of, rest) = rest.split_at_mut(n);
    let (run_start, rest) = rest.split_at_mut(n + 1);
    let (run_next, run_meta) = rest.split_at_mut(n + 1);

    link.fill(0);
    link_isolates(props, link, run_of);
    let para_level = match para {
        ParaDir::Ltr => 0,
        ParaDir::Rtl => 1,
        ParaDir::Auto => match first_strong(props, link, 0, n) {
            Some(C::R) => 1,
            _ => 0,
        },
    };
    explicit(props, link, info, levels, para_level);

    let count = level_runs(levels, run_of, run_start, run_meta);
    chain(props, link, run_of, run_start, run_meta, run_next, count);
    boundaries(props, levels, run_of, run_start, run_next, run_meta, para_level);

    // 逐条隔离运行序列处理；`run_of` 用完了，借来放物化的序列，`link` 借来放括号对。
    for head in 0..count {
        if run_meta[head] & HEAD == 0 {
            continue;
        }
        let mut len = 0usize;
        let mut r = head;
        loop {
            let mut i = run_start[r] as usize;
            let end = run_start[r + 1] as usize;
            while i < end {
                if levels[i] != REMOVED {
                    run_of[len] = i as u32;
                    len += 1;
                }
                i += 1;
            }
            match run_next[r] {
                NONE => break,
                next => r = next as usize,
            }
        }
        // sos 记在序列的头一条运行上，eos 记在末一条上；物化完 `r` 就是末一条。
        let sos = if run_meta[head] & SOS_R != 0 { C::R } else { C::L };
        let eos = if run_meta[r] & EOS_R != 0 { C::R } else { C::L };
        weak(info, &run_of[..len], sos);
        neutrals(props, info, &run_of[..len], levels, sos, eos, link);
        implicit(info, &run_of[..len], levels);
    }
    Ok(para_level)
}

/// 段落长度在不在上限之内；单独成函数是为了不备八百万项的数组也测得到。
pub(crate) fn check_paragraph_len(n: usize) -> Result<(), Error> {
    if n > MAX_PARAGRAPH {
        Err(Error::TooLong)
    } else {
        Ok(())
    }
}

/// 从 UTF-8 文本填属性：每个字符一项（按字符，不按字节），返回字符数。
pub fn fill_from_str(text: &str, src: &mut impl PropSource, props: &mut [CharProps]) -> Result<usize, Error> {
    let mut n = 0usize;
    for c in text.chars() {
        let slot = props.get_mut(n).ok_or(Error::BufferLen)?;
        *slot = src.props(c);
        slot.cp = c;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(props: &[CharProps], para: ParaDir) -> Vec<u8> {
        let mut levels = vec![0u8; props.len()];
        let mut scratch = vec![0u32; scratch_words(props.len())];
        resolve(props, para, &mut levels, &mut scratch).unwrap();
        levels
    }

    /// 只有类别的序列。
    fn seq(classes: &[C]) -> Vec<CharProps> {
        classes.iter().enumerate().map(|(i, &c)| CharProps::new(char::from_u32(0x100 + i as u32).unwrap(), c)).collect()
    }

    /// 样本字符：拉丁字母左到右，数字是欧洲数字，阿拉伯—印度数字是 `AN`，空格是空白，希伯来字母右到左，
    /// 组合重音是非间距记号，圆括号与一对规范等价的尖括号是配对括号，逗号是共同分隔符，隔离控制符各按规范。
    fn sample(c: char) -> CharProps {
        let bracket = match c {
            '(' => Bracket::Open(u32::from(')')),
            ')' => Bracket::Close(u32::from('(')),
            '\u{3008}' => Bracket::Open(0x232A),
            '\u{232A}' => Bracket::Close(0x3008),
            _ => Bracket::None,
        };
        let class = match c {
            'a'..='z' => C::L,
            '0'..='9' => C::EN,
            ' ' => C::WS,
            ',' => C::CS,
            '\u{660}'..='\u{669}' => C::AN,
            '\u{5D0}'..='\u{5EA}' => C::R,
            '\u{0300}' => C::NSM,
            '\u{2066}' => C::LRI,
            '\u{2067}' => C::RLI,
            '\u{2068}' => C::FSI,
            '\u{2069}' => C::PDI,
            _ => C::ON,
        };
        CharProps { cp: c, class, bracket }
    }

    fn of(text: &str) -> Vec<CharProps> {
        text.chars().map(sample).collect()
    }

    #[test]
    fn weak_types_by_class_sequence() {
        // W2、W3：AL 改成 R；AL 后面的欧洲数字变成阿拉伯数字，在奇数级上抬一级。
        assert_eq!(run(&seq(&[C::AL, C::EN]), ParaDir::Rtl), [1, 2]);
        // W4：两个欧洲数字之间的共同分隔符跟着变；夹在欧洲数字与阿拉伯数字之间的不变，W6 之后是中性。
        // 放在右到左段落里，sos 是 R，W7 不会把欧洲数字改成左到左。
        assert_eq!(run(&seq(&[C::EN, C::CS, C::EN]), ParaDir::Rtl), [2, 2, 2]);
        assert_eq!(run(&seq(&[C::EN, C::CS, C::AN]), ParaDir::Rtl), [2, 1, 2]);
        assert_eq!(run(&seq(&[C::EN, C::ES, C::EN]), ParaDir::Rtl), [2, 2, 2]);
        // W5：与欧洲数字相邻的一串欧洲终结符全变；旁边没有欧洲数字的按 W6 变中性。前面放一个 R，
        // 是为了不让 W7 把欧洲数字当成左到左（序列开头的 sos 在左到左段落里是 L）。
        assert_eq!(run(&seq(&[C::R, C::ET, C::ET, C::EN]), ParaDir::Ltr), [1, 2, 2, 2]);
        assert_eq!(run(&seq(&[C::R, C::EN, C::ET, C::ET]), ParaDir::Ltr), [1, 2, 2, 2]);
        assert_eq!(run(&seq(&[C::R, C::ET, C::ET, C::L]), ParaDir::Ltr), [1, 0, 0, 0]);
        // W6：剩下的分隔符变中性，跟两侧的左到左字符走——右到左段落里抬到级 2。
        assert_eq!(run(&seq(&[C::L, C::CS, C::WS, C::L]), ParaDir::Rtl), [2, 2, 2, 2]);
        // W7：往前找到的首强字符是 L，欧洲数字当左到左；是 R 就还是数字。
        assert_eq!(run(&seq(&[C::L, C::WS, C::EN]), ParaDir::Ltr), [0, 0, 0]);
        assert_eq!(run(&seq(&[C::R, C::WS, C::EN]), ParaDir::Ltr), [1, 1, 2]);
    }

    #[test]
    fn neutral_types_by_class_sequence() {
        // N1：两侧同向取那个方向，数字按 R 算；N2：两侧不同取嵌入方向。
        assert_eq!(run(&seq(&[C::L, C::WS, C::L]), ParaDir::Ltr), [0, 0, 0]);
        assert_eq!(run(&seq(&[C::L, C::WS, C::R]), ParaDir::Ltr), [0, 0, 1]);
        assert_eq!(run(&seq(&[C::R, C::WS, C::R]), ParaDir::Ltr), [1, 1, 1]);
        assert_eq!(run(&seq(&[C::R, C::ON, C::EN]), ParaDir::Ltr), [1, 1, 2]);
        assert_eq!(run(&seq(&[C::EN, C::ON, C::AN]), ParaDir::Rtl), [2, 1, 2]);
    }

    #[test]
    fn explicit_embeddings_and_overrides() {
        assert_eq!(run(&seq(&[C::RLE, C::L, C::PDF]), ParaDir::Ltr), [REMOVED, 2, REMOVED]);
        assert_eq!(run(&seq(&[C::LRE, C::R, C::PDF]), ParaDir::Ltr), [REMOVED, 3, REMOVED]);
        // 覆盖先抬级再改类别：左到右覆盖从级 0 抬到级 2，R 在它底下当 L、留在级 2；右到左覆盖抬到级 1，L 当 R。
        assert_eq!(run(&seq(&[C::LRO, C::R, C::PDF]), ParaDir::Ltr), [REMOVED, 2, REMOVED]);
        assert_eq!(run(&seq(&[C::RLO, C::L, C::PDF]), ParaDir::Ltr), [REMOVED, 1, REMOVED]);
        // 覆盖底下的数字不再是数字（被改成了 L），不抬两级。
        assert_eq!(run(&seq(&[C::LRO, C::EN, C::PDF]), ParaDir::Ltr), [REMOVED, 2, REMOVED]);
        assert_eq!(run(&seq(&[C::RLO, C::EN, C::PDF]), ParaDir::Ltr), [REMOVED, 1, REMOVED]);
        // 落在隔离里的 PDF 不弹出隔离外面那一格；段落末尾一切自动收束。
        assert_eq!(run(&seq(&[C::RLE, C::RLI, C::L, C::PDF, C::PDI, C::R, C::PDF]), ParaDir::Ltr), [REMOVED, 1, 4, REMOVED, 1, 1, REMOVED]);
    }

    #[test]
    fn n0_brackets_take_the_enclosed_strong_text() {
        // 右到左段落里括号包着希伯来字母：与嵌入方向同向，括号跟希伯来字母走，两侧的拉丁词各成一段。
        // 不做 N0 的话括号是中性字符，夹在拉丁词与拉丁词之间会当左到左——级就成了 2。
        let text = "abc (\u{5D0}) def";
        assert_eq!(run(&of(text), ParaDir::Rtl), [2, 2, 2, 1, 1, 1, 1, 1, 2, 2, 2]);
        // 规范等价的尖括号：左的是 U+3008、右的是 U+232A，也认成一对。
        let text = "abc \u{3008}\u{5D0}\u{232A} def";
        assert_eq!(run(&of(text), ParaDir::Rtl), [2, 2, 2, 1, 1, 1, 1, 1, 2, 2, 2]);
    }

    #[test]
    fn n0_context_before_the_bracket() {
        // 左到左段落，括号里是希伯来字母（与嵌入方向相反）；括号前面的强语境是阿拉伯数字（按 R 算），与嵌入方向
        // 相反，语境成立，括号跟着当右到左。语境不把数字当强字符的话，会一直找到 sos（左到左），括号就成了左到左。
        assert_eq!(run(&of("\u{0661} (\u{5D0})"), ParaDir::Ltr), [2, 1, 1, 1, 1]);
        // 括号里没有强字符：这一对不定，按中性规则走（两侧都是左到左）。
        assert_eq!(run(&of("a (,) b"), ParaDir::Ltr), [0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn n0_marks_after_a_bracket_follow_it() {
        // 右到左段落：括号里是拉丁字母、括号前也是拉丁字母，括号定成左到左；紧跟右括号的组合重音原类别是
        // 非间距记号，跟着括号走（抬到级 2）。不跟的话它是中性字符，夹在左到左与右到左之间取嵌入方向，级是 1。
        assert_eq!(run(&of("a (b)\u{0300}\u{5D0}"), ParaDir::Rtl), [2, 2, 2, 2, 2, 2, 1]);
    }

    #[test]
    fn isolates_and_sequence_boundaries() {
        // 隔离里的内容自成一条序列：sos、eos 看序列两侧的级。首强隔离按里面的首强字符定方向。
        // 首强隔离里是拉丁字母，当左到左隔离：内容在级 2；外面那串中性字符（空格、隔离发起符、PDI、空格）
        // 两侧一右一左，取嵌入方向。
        let text = "a \u{5D0} \u{2068}xy\u{2069} b";
        assert_eq!(run(&of(text), ParaDir::Ltr), [0, 0, 1, 0, 0, 2, 2, 0, 0, 0]);
        // 首强隔离里是希伯来字母，当右到左隔离：内容在级 1；隔离发起符与 PDI 在级 0。
        let text = "a \u{2068}\u{5D0}\u{2069} b";
        assert_eq!(run(&of(text), ParaDir::Ltr), [0, 0, 0, 1, 0, 0, 0]);
    }

    // P1 的切段归调用方：段末留一个分隔符行，段中再有的拒。放进来算的话级没有定义——分隔符与隔离发起符同级、
    // 又夹在发起符与它的 PDI 之间时，含 PDI 的那条级运行哪个序列都不进，后面的字符整段跳过 W、N、I。
    #[test]
    fn a_paragraph_separator_anywhere_but_the_end_is_refused() {
        let refused = |classes: &[C]| {
            let mut levels = vec![0u8; classes.len()];
            let mut scratch = vec![0u32; scratch_words(classes.len())];
            resolve(&seq(classes), ParaDir::Auto, &mut levels, &mut scratch) == Err(Error::ParagraphSeparator)
        };
        assert!(refused(&[C::L, C::B, C::L]), "段中一个分隔符");
        assert!(refused(&[C::B, C::L]), "开头的分隔符");
        assert!(refused(&[C::L, C::B, C::B]), "段末两个分隔符是两段");
        assert!(refused(&[C::RLI, C::B, C::L, C::PDI, C::EN, C::EN]), "夹在隔离发起符与它的 PDI 之间的分隔符");
        // 段末那一个留着不拒：取段落级。
        assert_eq!(run(&seq(&[C::R, C::B]), ParaDir::Ltr), [1, 0]);
        assert_eq!(run(&seq(&[C::B]), ParaDir::Rtl), [1]);
        assert_eq!(run(&seq(&[C::L]), ParaDir::Ltr), [0]);
    }
}
