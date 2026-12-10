//! 占位符一致性检查核：「编译期静态检查所有语言分支占位符类型一致」的纯函数面。
//!
//! 输入同一批消息键在各语言的模板，以第 0 种语言（默认语言）为参照，报出四类问题：
//! 某语言缺一条消息（漏翻）、占位符名集合不一致、同名占位符类型不一致，以及模板本身
//! 写坏了。别的语言多出来的消息不算问题。接入构建链 `berry-xtask` 的编译步骤归后续刀。

use crate::{Messages, TextTokens, Token, Ty};

/// 问题的类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProblemKind {
    /// 参照语言有的消息，这一语言没有。
    MissingMessage,
    /// 占位符名集合与参照模板不一致。
    PlaceholderSet,
    /// 同名占位符的类型与参照模板不一致。
    PlaceholderType,
    /// 模板的写法不对，无从对拍。
    BadTemplate,
}

/// 一条问题。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Problem<'a> {
    /// 类别。
    pub kind: ProblemKind,
    /// 出问题的语言在输入里的下标（模板写坏了而问题出在参照模板上时是 0）。
    pub language: usize,
    /// 这条消息的键在参照语言消息表里的下标。
    pub key: usize,
    /// 涉及的占位符名；缺消息与模板写坏了是空。
    pub name: &'a [u8],
}

/// 检查各语言的模板。问题按「键、语言」的次序写进 `out` 的前段，写满为止；返回找到的问题
/// 总数（可能比 `out` 的长度大）。不足两种语言恒过——没有可比的对象。
pub fn check<'a>(sources: &[Messages<'a>], out: &mut [Problem<'a>]) -> usize {
    let Some(reference) = sources.first() else { return 0 };
    if sources.len() < 2 {
        return 0;
    }
    let mut found = 0usize;
    for (key_index, (key, reference_text)) in reference.messages.iter().enumerate() {
        if !well_formed(reference_text) {
            note(out, &mut found, ProblemKind::BadTemplate, 0, key_index, &[]);
            continue;
        }
        for (language, source) in sources.iter().enumerate().skip(1) {
            match source.messages.iter().find(|(other, _)| other == key) {
                None => note(out, &mut found, ProblemKind::MissingMessage, language, key_index, &[]),
                Some((_, other)) => compare(*reference_text, *other, &mut |kind, name| {
                    note(out, &mut found, kind, language, key_index, name)
                }),
            }
        }
    }
    found
}

fn note<'a>(out: &mut [Problem<'a>], found: &mut usize, kind: ProblemKind, language: usize, key: usize, name: &'a [u8]) {
    if *found < out.len() {
        out[*found] = Problem { kind, language, key, name };
    }
    *found += 1;
}

/// 两份都写得对的模板对拍：占位符名集合相同、同名同型。
fn compare<'a>(reference: &'a [u8], other: &'a [u8], report: &mut dyn FnMut(ProblemKind, &'a [u8])) {
    if !well_formed(other) {
        report(ProblemKind::BadTemplate, &[]);
        return;
    }
    let mut index = 0usize;
    let mut tokens = TextTokens::new(reference);
    while let Ok(Some(token)) = tokens.next_token() {
        if let Token::Slot { name, ty } = token {
            if first_occurrence(reference, index, name) {
                match slot_in(other, name) {
                    None => report(ProblemKind::PlaceholderSet, name),
                    Some(ty_other) if ty_other != ty => report(ProblemKind::PlaceholderType, name),
                    Some(_) => {}
                }
            }
        }
        index += 1;
    }
    let mut index = 0usize;
    let mut tokens = TextTokens::new(other);
    while let Ok(Some(token)) = tokens.next_token() {
        if let Token::Slot { name, .. } = token {
            if first_occurrence(other, index, name) && slot_in(reference, name).is_none() {
                report(ProblemKind::PlaceholderSet, name);
            }
        }
        index += 1;
    }
}

/// 第 `index` 个记号是不是这个名字在模板里的第一次出现。
fn first_occurrence(text: &[u8], index: usize, name: &[u8]) -> bool {
    let (mut at, mut tokens) = (0usize, TextTokens::new(text));
    while let Ok(Some(token)) = tokens.next_token() {
        if let Token::Slot { name: earlier, .. } = token {
            if earlier == name {
                return at == index;
            }
        }
        at += 1;
    }
    false
}

/// 模板里这个名字的占位符的类型；没有返 `None`。
fn slot_in(text: &[u8], name: &[u8]) -> Option<Ty> {
    let mut tokens = TextTokens::new(text);
    while let Ok(Some(token)) = tokens.next_token() {
        if let Token::Slot { name: found, ty } = token {
            if found == name {
                return Some(ty);
            }
        }
    }
    None
}

fn well_formed(text: &[u8]) -> bool {
    let mut tokens = TextTokens::new(text);
    loop {
        match tokens.next_token() {
            Ok(None) => return true,
            Ok(Some(_)) => {}
            Err(_) => return false,
        }
    }
}
