//! 规范等价（UAX #15）：NFC 与 NFD。只做规范分解与规范合成；兼容分解（NFKC、NFKD）不在首版范围。
//!
//! 零分配：结果写进调用方递来的缓冲，按字符一项。n 个字符的规范分解至多 n 乘 [`NFD_MAX_EXPANSION`] 项，
//! 规范合成不会变长，所以两种规范化用同一个上界备缓冲就够（[`buffer_len`]）。结果之后的那一段当排序的
//! 工作区：够放下最长的一串记号时那串走与串长成正比的计数排序，不够就退回插入排序，结果不受影响。
//! 验收 = 官方 `NormalizationTest.txt` 的头注第 1 条的 NFC 段与 NFD 段，加第 2 条的前半。

use core::fmt;

use crate::props::{canonical_decomposition, ccc, compose_pair as table_compose};
use crate::tables::NFD_MAX_EXPANSION;

// 谚文音节按公式分解与合成（UAX #15 的 Hangul 一节），不进表。
const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

/// 调用方递来的缓冲不够长。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooShort;

impl fmt::Display for TooShort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("规范化用的缓冲不够长")
    }
}

impl core::error::Error for TooShort {}

/// 给 n 个字符备的缓冲项数：NFC 与 NFD 都够。
pub const fn buffer_len(chars: usize) -> usize {
    chars * NFD_MAX_EXPANSION
}

/// 一个码点一路拆到底的规范分解，写进 `out` 的开头；返回项数（不超过 [`NFD_MAX_EXPANSION`]）。
fn expand(cp: u32, out: &mut [char]) -> usize {
    let s_index = cp.wrapping_sub(S_BASE);
    if s_index < S_COUNT {
        out[0] = char::from_u32(L_BASE + s_index / N_COUNT).unwrap();
        out[1] = char::from_u32(V_BASE + (s_index % N_COUNT) / T_COUNT).unwrap();
        let t = s_index % T_COUNT;
        if t != 0 {
            out[2] = char::from_u32(T_BASE + t).unwrap();
            return 3;
        }
        return 2;
    }
    let mut n = 0;
    for part in canonical_decomposition(char::from_u32(cp).unwrap_or('\u{FFFD}')) {
        n += expand(part as u32, &mut out[n..]);
    }
    if n == 0 {
        out[0] = char::from_u32(cp).unwrap_or('\u{FFFD}');
        n = 1;
    }
    n
}

/// 一串非起始符短到这个数以内就用插入排序，再长的走与串长成正比的计数排序：交替着两种序号的记号串会让
/// 插入排序退化成平方级，几十万个记号就是几十秒。
const SMALL_RUN: usize = 32;

/// 规范排序（UAX #15 的 Canonical Ordering Algorithm）：相邻两个非起始符，前一个的组合序号大于后一个就换位。
/// 逐串做，一串是起始符之间的连续非起始符（文本开头也可能是半串）；串内不跨过起始符。`scratch` 是工作区，
/// 长串放得下才用得上；放不下（调用方的缓冲短于上界）长串也退回插入排序。
fn canonical_order(buf: &mut [char], scratch: &mut [char]) {
    let mut start = 0usize;
    for i in 0..=buf.len() {
        if i == buf.len() || ccc(buf[i]) == 0 {
            let run = &mut buf[start..i];
            if run.len() > SMALL_RUN && scratch.len() >= run.len() {
                counting_sort(run, scratch);
            } else {
                insertion_sort(run);
            }
            start = i + 1;
        }
    }
}

/// 插入排序，稳定；串里的每个字符都是非起始符。
fn insertion_sort(run: &mut [char]) {
    for i in 1..run.len() {
        let class = ccc(run[i]);
        let mut j = i;
        while j > 0 && ccc(run[j - 1]) > class {
            run.swap(j, j - 1);
            j -= 1;
        }
    }
}

/// 计数排序，稳定：先数每个组合序号的个数、算出各自的起始下标，再扫一遍按去处写进 `scratch`（同序号的先来先排），
/// 最后整串拷回来。时间与串长成正比，另加 256 项的表；`scratch` 至少备得下整串。
fn counting_sort(run: &mut [char], scratch: &mut [char]) {
    let mut next = [0u32; 256];
    for &c in run.iter() {
        next[ccc(c) as usize] += 1;
    }
    let mut sum = 0u32;
    for slot in next.iter_mut() {
        let count = *slot;
        *slot = sum;
        sum += count;
    }
    for &c in run.iter() {
        let slot = &mut next[ccc(c) as usize];
        scratch[*slot as usize] = c;
        *slot += 1;
    }
    run.copy_from_slice(&scratch[..run.len()]);
}

/// 起始符 `a` 与后面的 `b` 能不能合成一个字符：谚文按公式，其余查合成对表（全组合排除的不在表里）。
fn compose_pair(a: char, b: char) -> Option<char> {
    let (a, b) = (a as u32, b as u32);
    let l_index = a.wrapping_sub(L_BASE);
    if l_index < L_COUNT {
        let v_index = b.wrapping_sub(V_BASE);
        if v_index < V_COUNT {
            return char::from_u32(S_BASE + (l_index * V_COUNT + v_index) * T_COUNT);
        }
    }
    let s_index = a.wrapping_sub(S_BASE);
    if s_index < S_COUNT && s_index % T_COUNT == 0 {
        let t_index = b.wrapping_sub(T_BASE);
        if t_index > 0 && t_index < T_COUNT {
            return char::from_u32(a + t_index);
        }
    }
    table_compose(char::from_u32(a).unwrap(), char::from_u32(b).unwrap())
}

/// 规范合成（UAX #15 引的 Canonical Composition Algorithm）：起始符只与没被阻断的非起始符合成——它与起始符
/// 之间没有组合序号不小于它的字符；开头就是非起始符时，后面谁都合不到它上。谚文的声母加韵母两个都是起始符，
/// 紧挨着就按公式合成。就地做，返回合成后的长度。
fn compose_in_place(buf: &mut [char]) -> usize {
    let Some(&first) = buf.first() else { return 0 };
    let (mut starter, mut write) = (0usize, 1usize);
    let mut last_class = if ccc(first) == 0 { 0 } else { 256 };
    for read in 1..buf.len() {
        let ch = buf[read];
        let class = u16::from(ccc(ch));
        // 没被阻断：中间没有别的非起始符（上一个留下的是起始符本身），或本字符的组合序号比前面的大。
        if last_class == 0 || last_class < class {
            if let Some(composite) = compose_pair(buf[starter], ch) {
                buf[starter] = composite;
                continue;
            }
        }
        if class == 0 {
            starter = write;
        }
        last_class = class;
        buf[write] = ch;
        write += 1;
    }
    write
}

/// NFD：`text` 的规范分解写进 `out`（每项一个字符），返回项数；`out` 至少 [`buffer_len`]（字符数）项。结果之后的
/// 那一段当工作区用（规范排序借它放长的一串记号），内容不保留；缓冲短于上界时结果照样对，只是长的记号串排得慢。
pub fn nfd(text: &str, out: &mut [char]) -> Result<usize, TooShort> {
    let mut n = 0usize;
    for c in text.chars() {
        let mut piece = ['\0'; NFD_MAX_EXPANSION];
        let k = expand(c as u32, &mut piece);
        if n + k > out.len() {
            return Err(TooShort);
        }
        out[n..n + k].copy_from_slice(&piece[..k]);
        n += k;
    }
    let (result, scratch) = out.split_at_mut(n);
    canonical_order(result, scratch);
    Ok(n)
}

/// NFC：先规范分解，再就地合成，返回项数；缓冲的要求同 [`nfd`]。
pub fn nfc(text: &str, out: &mut [char]) -> Result<usize, TooShort> {
    let n = nfd(text, out)?;
    Ok(compose_in_place(&mut out[..n]))
}

/// `text` 是不是已经是 NFD。`scratch` 当工作区，要求同 [`nfd`]；内容不保留。
pub fn is_nfd(text: &str, scratch: &mut [char]) -> Result<bool, TooShort> {
    let n = nfd(text, scratch)?;
    Ok(scratch[..n].iter().copied().eq(text.chars()))
}

/// `text` 是不是已经是 NFC。`scratch` 当工作区，要求同 [`nfd`]；内容不保留。
pub fn is_nfc(text: &str, scratch: &mut [char]) -> Result<bool, TooShort> {
    let n = nfc(text, scratch)?;
    Ok(scratch[..n].iter().copied().eq(text.chars()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nfd_of(text: &str) -> Vec<char> {
        let mut out = vec!['\0'; buffer_len(text.chars().count())];
        let n = nfd(text, &mut out).unwrap();
        out[..n].to_vec()
    }

    fn nfc_of(text: &str) -> Vec<char> {
        let mut out = vec!['\0'; buffer_len(text.chars().count())];
        let n = nfc(text, &mut out).unwrap();
        out[..n].to_vec()
    }

    fn cps(text: &str) -> Vec<char> {
        text.chars().collect()
    }

    #[test]
    fn decompose_and_compose() {
        assert_eq!(nfd_of("e\u{301}"), cps("e\u{301}"));
        assert_eq!(nfc_of("e\u{301}"), cps("\u{E9}"));
        assert_eq!(nfd_of("\u{E9}"), cps("e\u{301}"));
        assert_eq!(nfc_of("\u{E9}"), cps("\u{E9}"));
        assert_eq!(nfd_of("abc"), cps("abc"));
        assert_eq!(nfc_of(""), vec![]);
        assert_eq!(nfd_of(""), vec![]);
    }

    #[test]
    fn canonical_ordering() {
        // 组合序号大的排到后面：U+0315 是 232、U+0300 是 230。
        assert_eq!(nfd_of("a\u{315}\u{300}"), cps("a\u{300}\u{315}"));
        // 序号相同的不换位。
        assert_eq!(nfd_of("a\u{301}\u{308}"), cps("a\u{301}\u{308}"));
        assert_eq!(nfd_of("a\u{308}\u{301}"), cps("a\u{308}\u{301}"));
        // 排序不跨过起始符。
        assert_eq!(nfd_of("a\u{315}b\u{300}"), cps("a\u{315}b\u{300}"));
    }

    #[test]
    fn long_runs_of_marks_sort_in_linear_time() {
        // 交替着两种序号的记号串：序号小的（U+0323，220）全部排到序号大的（U+0301，230）前面，各自保持原来的次序。
        let pairs = 1_000;
        let text: String = std::iter::once('a').chain((0..pairs).flat_map(|_| ['\u{301}', '\u{323}'])).collect();
        let want: Vec<char> = std::iter::once('a').chain((0..pairs).map(|_| '\u{323}')).chain((0..pairs).map(|_| '\u{301}')).collect();
        assert_eq!(nfd_of(&text), want);
        // 缓冲刚好够放下结果、没有工作区：退回插入排序，结果一样。
        let mut tight: Vec<char> = vec!['\0'; text.chars().count()];
        let n = nfd(&text, &mut tight).unwrap();
        assert_eq!(&tight[..n], &want[..]);
        // 计数排序与插入排序对同一串给出的结果逐项相同：长串走计数排序，短串与没有工作区的长串走插入排序。
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        // 串里只有非起始符（起始符把串隔开）：序号 1、216、220、230、232、240 各有代表。
        let classes = [0x334u32, 0x0F39, 0x316, 0x323, 0x345, 0x300, 0x301, 0x308, 0x315];
        assert!(classes.iter().all(|&cp| ccc(char::from_u32(cp).unwrap()) != 0), "样本都得是非起始符");
        let mut scratch = vec!['\0'; 1024];
        for _ in 0..1_500 {
            let len = (next() % 260) as usize;
            let run: Vec<char> = (0..len).map(|_| char::from_u32(classes[(next() as usize) % classes.len()]).unwrap()).collect();
            let mut by_insertion = run.clone();
            insertion_sort(&mut by_insertion);
            let mut by_counting = run.clone();
            let room = ((next() % 400) as usize).min(scratch.len());
            let whole = &mut scratch[..room];
            if whole.len() >= len {
                counting_sort(&mut by_counting, whole);
                assert_eq!(by_counting, by_insertion, "串长 {len}");
                // 再排一遍还是它自己。
                let sorted = by_counting.clone();
                counting_sort(&mut by_counting, whole);
                assert_eq!(by_counting, sorted);
            }
            // 整体入口：夹在两个起始符之间，工作区给足与给空都要等于插入排序的结果。
            let mut buf: Vec<char> = vec!['a'];
            buf.extend_from_slice(&run);
            buf.push('b');
            let mut with_scratch = buf.clone();
            canonical_order(&mut with_scratch, &mut scratch);
            let mut without = buf.clone();
            canonical_order(&mut without, &mut []);
            let expect = {
                let mut v = vec!['a'];
                v.extend_from_slice(&by_insertion);
                v.push('b');
                v
            };
            assert_eq!(with_scratch, expect, "串长 {len}，工作区给足");
            assert_eq!(without, expect, "串长 {len}，没有工作区");
        }
    }

    #[test]
    fn composition_is_sequential() {
        // 起始符一次次与紧跟的记号合成：A 加圆圈是 Å，Å 加强音是 Ǻ（U+01FA）。
        assert_eq!(nfd_of("\u{1FA}"), cps("A\u{30A}\u{301}"));
        assert_eq!(nfc_of("A\u{30A}\u{301}"), cps("\u{1FA}"));
        assert_eq!(nfd_of("\u{1EA5}"), cps("a\u{302}\u{301}"));
        // 两个记号序号相同就不换位：先加强音符（U+0301）后扬音符（U+0302），á 再加扬音符合不出 ấ，扬音符留着。
        assert_eq!(nfc_of("a\u{301}\u{302}"), cps("\u{E1}\u{302}"));
    }

    #[test]
    fn composition_is_blocked() {
        // 前一个记号没合上去、组合序号又不小于后一个，后一个就被阻断：a 加强音本是 á，这里合不成。
        // 两个记号序号相同（都是 230），规范排序不换位。
        assert_eq!(ccc('\u{342}'), 230);
        assert_eq!(ccc('\u{301}'), 230);
        assert_eq!(nfc_of("a\u{342}\u{301}"), cps("a\u{342}\u{301}"));
        assert_eq!(nfc_of("a\u{301}"), cps("\u{E1}"));
        // 序号更小的记号排不到后面，挡不住：a 加下点合成 ạ，加强音接着试合（没有这个预组合字符，留着）。
        assert_eq!(ccc('\u{323}'), 220);
        assert_eq!(nfc_of("a\u{323}\u{301}"), cps("\u{1EA1}\u{301}"));
        // 开头就是非起始符时，后面谁都合不到它上。
        assert_eq!(nfc_of("\u{30A}\u{301}"), cps("\u{30A}\u{301}"));
    }

    #[test]
    fn exclusions_and_singletons() {
        // 全组合排除：分解之后不合成回去。
        assert_eq!(nfd_of("\u{2126}"), cps("\u{3A9}"));
        assert_eq!(nfc_of("\u{2126}"), cps("\u{3A9}"));
        assert_eq!(nfc_of("\u{3A9}"), cps("\u{3A9}"));
        assert_eq!(nfd_of("\u{212B}"), cps("A\u{30A}"));
        assert_eq!(nfc_of("\u{212B}"), cps("\u{C5}"));
        assert_eq!(nfc_of("\u{C5}"), cps("\u{C5}"));
        assert_eq!(nfd_of("\u{958}"), cps("\u{915}\u{93C}"));
        assert_eq!(nfc_of("\u{915}\u{93C}"), cps("\u{915}\u{93C}"));
        // 非起始符分解（两个记号）不参与合成：U+0344 拆成两个记号，各自合不到前面的起始符上。
        assert_eq!(nfd_of("\u{344}"), cps("\u{308}\u{301}"));
        assert_eq!(nfc_of("\u{344}"), cps("\u{308}\u{301}"));
        assert_eq!(nfc_of("\u{385}"), cps("\u{385}"));
    }

    #[test]
    fn hangul_by_formula() {
        assert_eq!(nfd_of("\u{AC00}"), cps("\u{1100}\u{1161}"));
        assert_eq!(nfd_of("\u{AC01}"), cps("\u{1100}\u{1161}\u{11A8}"));
        assert_eq!(nfc_of("\u{1100}\u{1161}"), cps("\u{AC00}"));
        assert_eq!(nfc_of("\u{1100}\u{1161}\u{11A8}"), cps("\u{AC01}"));
        assert_eq!(nfc_of("\u{1100}\u{1161}\u{11A7}"), cps("\u{AC00}\u{11A7}"), "U+11A7 不是尾辅音，合不成音节");
        assert_eq!(nfc_of("\u{1100}\u{1100}"), cps("\u{1100}\u{1100}"));
    }

    #[test]
    fn is_normalized_and_buffer() {
        let mut scratch = [0 as char; 64];
        assert!(is_nfc("abc", &mut scratch).unwrap());
        assert!(is_nfd("abc", &mut scratch).unwrap());
        assert!(!is_nfc("e\u{301}", &mut scratch).unwrap());
        assert!(is_nfd("e\u{301}", &mut scratch).unwrap());
        assert!(is_nfc("\u{E9}", &mut scratch).unwrap());
        assert!(!is_nfd("\u{E9}", &mut scratch).unwrap());
        assert_eq!(nfd("é", &mut scratch[..1]), Err(TooShort), "一个字符摊成两项，一项的缓冲不够");
        assert_eq!(buffer_len(7), 7 * NFD_MAX_EXPANSION);
    }
}
