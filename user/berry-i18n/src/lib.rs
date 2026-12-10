//! berry-i18n —— 零拷贝多语言包（`.blp`）的读面、构建器与占位符一致性检查核
//! （i18n-a11y 总体设计契约二 条款 1 首刀：`.agents/plans/i18n-a11y/design.md`
//! 「编译期强类型键与零堆分配格式化」）。按当前系统语言取对应语言页，缺页回落
//! 默认语言页；解析与套参零堆分配——整包镜像经 `&[u8]` 借入，解析期做完一切
//! 界检，套参结果写进调用方缓冲。占位符类型不符、缺键、缺参、缓冲不足都返回
//! 错误码，不 panic（「根绝运行期漏翻崩溃」的运行期半边）。
//!
//! 家族纪律（berry-aiproto 同款）：零 unsafe、零依赖、零分配、零 IO；
//! `cfg_attr(not(test), no_std)`。构建器在 [`build`] 特性后面（宿主端用，要
//! alloc；客机那一侧不开）。桌面广播 `LocaleChanged` 与响应式视图重绑归界面面，
//! 编译链接线 `berry-xtask` 归后续刀；CLDR 复数规则与数字、货币、历法格式化不在
//! 本刀。host 测试经 justfile test-host 显式行跑。
//!
//! ## 页布局（草案 v1、非冻结面；多字节整数全 LE）
//!
//! 整包 = 文件头 32 字节 + 语言表 + 键目录 + 占位符名目录 + 字符串池 + 零填充到
//! 页边界 + 各语言页。整包长度、每个语言页的偏移与长度都是 4096（[`PAGE`]）的倍数。
//!
//! - 文件头（32 字节）：`{0 magic "BLP1"[4], 4 version u16（=1）, 6 flags u16（=0）,
//!   8 page_size u32（=4096）, 12 total_size u32, 16 first_page u32, 20 lang_count u16,
//!   22 key_count u16, 24 name_count u16, 26 reserved u16（=0）, 28 pool_len u32}`。
//! - 语言表：每项 16 字节 `{tag[8]（ASCII，NUL 补齐）, page_off u32, page_len u32}`。
//!   第 0 项是默认语言。
//! - 键目录与占位符名目录：每项 8 字节 `{name_off u32（相对字符串池起点）, name_len u16,
//!   reserved u16（=0）}`。两份目录各自按名字节序升序、无重复——按键二分查找。
//! - 语言页：`{0 magic "BLPG"[4], 4 lang_index u16, 6 key_count u16, 8 used u32,
//!   12 reserved u32（=0）}`，随后每个键一项目录 `{off u32（相对页起点）, len u16}`
//!   （`off == 0` 表示这一语言缺这条消息；在包里的空模板是偏移不为零、长度为零），
//!   再往后是模板记录。`used` 之后到页尾的字节不解释。
//! - 模板记录：`{1, len u16, 字节[len]}` 是一段字面文本；`{2, name_index u16, ty u8}`
//!   是一个占位符（`ty`：1 是数，2 是文）。记录连读到模板末尾。
//! - 文本形模板（构建器的输入、检查核的对象）：`{name:type}`，`type` 是 `n`（数）
//!   或 `s`（文）；名字是 ASCII 的字母、数字、下划线，至多 255 字节。`{` 总是起一个
//!   占位符，不设转义。
//!
//! ## 怎么用
//!
//! [`Pack::parse`] 一次验完整包，之后 [`Pack::render`] 按语言标签与消息键套参。
//! 系统语言的页缺这条消息时回落默认语言页，默认页也缺才是 [`Error::MissingKey`]。
//! 参数按占位符的名字对上：同名参数取第一个，多出来的参数不用。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

#[cfg(feature = "build")]
extern crate alloc;

use core::fmt;

pub mod check;
#[cfg(feature = "build")]
pub mod build;

pub use check::{check, Problem, ProblemKind};

/// 页大小，也是整包长度与每个语言页偏移、长度的对齐单位。
pub const PAGE: usize = 4096;
const MAGIC: &[u8; 4] = b"BLP1";
const PAGE_MAGIC: &[u8; 4] = b"BLPG";
const HEADER_LEN: usize = 32;
const LANG_ENTRY: usize = 16;
const NAME_ENTRY: usize = 8;
const PAGE_HEADER_LEN: usize = 16;
const TEMPLATE_ENTRY: usize = 6;
const TAG_LEN: usize = 8;
const MAX_NAME_LEN: usize = 255;
const RECORD_TEXT: u8 = 1;
const RECORD_SLOT: u8 = 2;

/// 解析与套参的错误码。没有 panic 的路。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// 文件头或语言页的魔数不对。
    BadMagic,
    /// 版本不是 1。
    BadVersion,
    /// 字节比头部说的短。
    Truncated,
    /// 页偏移、页长或整包长度不是 4096 的倍数。
    NotPageAligned,
    /// 表越界、重叠、乱序、重复，或保留位非零。
    BadTable,
    /// 模板记录截断，或文本形模板的占位符写法不对。
    BadTemplate,
    /// 这条消息这一语言缺、默认语言页也缺。
    MissingKey,
    /// 参数的值与占位符的类型对不上。
    TypeMismatch,
    /// 模板里的占位符没有对应的参数。
    MissingArgument,
    /// 输出缓冲装不下。
    BufferTooSmall,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::BadMagic => "魔数不对",
            Error::BadVersion => "版本不是 1",
            Error::Truncated => "包比头部说的短",
            Error::NotPageAligned => "没有对齐到 4096 字节的页",
            Error::BadTable => "目录或语言页不自洽",
            Error::BadTemplate => "模板写法不对",
            Error::MissingKey => "消息缺失",
            Error::TypeMismatch => "参数类型与占位符不符",
            Error::MissingArgument => "模板里的占位符缺参数",
            Error::BufferTooSmall => "输出缓冲不足",
        })
    }
}

impl core::error::Error for Error {}

/// 占位符的类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    /// 数：十进制写出的 i64。
    Num = 1,
    /// 文：一段字节。
    Text = 2,
}

impl Ty {
    fn from_code(code: u8) -> Option<Ty> {
        match code {
            1 => Some(Ty::Num),
            2 => Some(Ty::Text),
            _ => None,
        }
    }
    /// 记录里的类型码：1 是数，2 是文。只有构建器写它。
    #[cfg(feature = "build")]
    const fn code(self) -> u8 {
        self as u8
    }
}

/// 模板里的一个记号：一段字面文本，或一个占位符。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token<'a> {
    /// 字面文本。
    Text(&'a [u8]),
    /// 占位符。
    Slot {
        /// 占位符的名字。
        name: &'a [u8],
        /// 占位符的类型。
        ty: Ty,
    },
}

/// 参数的值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value<'a> {
    /// 数。
    Num(i64),
    /// 文。
    Text(&'a [u8]),
}

/// 一个按名字递进去的参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Argument<'a> {
    /// 对应的占位符名字。
    pub name: &'a [u8],
    /// 值。
    pub value: Value<'a>,
}

impl<'a> Argument<'a> {
    /// 数参数。
    pub const fn num(name: &'a [u8], n: i64) -> Argument<'a> {
        Argument { name, value: Value::Num(n) }
    }
    /// 文参数。
    pub const fn text(name: &'a [u8], bytes: &'a [u8]) -> Argument<'a> {
        Argument { name, value: Value::Text(bytes) }
    }
}

/// 一种语言的消息表：语言标签，加（键，文本形模板）对的列表。第 0 种语言是默认语言。
/// 构建器的输入，也是检查核的对象。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Messages<'a> {
    /// 语言标签：ASCII，1 到 8 字节。
    pub language: &'a [u8],
    /// 消息列表。
    pub messages: &'a [(&'a [u8], &'a [u8])],
}

/// 名字（消息键、占位符名）合不合法：ASCII 的字母、数字、下划线，1 到 255 字节。
pub fn is_name(name: &[u8]) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME_LEN && name.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'_')
}

/// 消息键合不合法：ASCII 的字母、数字、下划线、连字符、点，1 到 255 字节。
pub fn is_key(key: &[u8]) -> bool {
    !key.is_empty() && key.len() <= MAX_NAME_LEN && key.iter().all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// 语言标签合不合法：ASCII 可见字节，1 到 8 字节。
pub fn is_tag(tag: &[u8]) -> bool {
    !tag.is_empty() && tag.len() <= TAG_LEN && tag.iter().all(|&b| (0x21..=0x7e).contains(&b))
}

/// 文本形模板的分词器：`{name:type}`。
pub struct TextTokens<'a> {
    rest: &'a [u8],
}

impl<'a> TextTokens<'a> {
    /// 从头分词。
    pub const fn new(text: &'a [u8]) -> TextTokens<'a> {
        TextTokens { rest: text }
    }

    /// 下一个记号；分到头返 `Ok(None)`，写法不对返 [`Error::BadTemplate`]。
    /// 字面文本记号不为空。
    pub fn next_token(&mut self) -> Result<Option<Token<'a>>, Error> {
        if self.rest.is_empty() {
            return Ok(None);
        }
        match self.rest.iter().position(|&b| b == b'{') {
            None => {
                let text = self.rest;
                self.rest = &[];
                Ok(Some(Token::Text(text)))
            }
            Some(0) => {
                let close = self.rest[1..].iter().position(|&b| b == b'}').ok_or(Error::BadTemplate)? + 1;
                let body = &self.rest[1..close];
                let colon = body.iter().position(|&b| b == b':').ok_or(Error::BadTemplate)?;
                let (name, ty) = (&body[..colon], &body[colon + 1..]);
                if !is_name(name) || ty.len() != 1 {
                    return Err(Error::BadTemplate);
                }
                let ty = match ty[0] {
                    b'n' => Ty::Num,
                    b's' => Ty::Text,
                    _ => return Err(Error::BadTemplate),
                };
                self.rest = &self.rest[close + 1..];
                Ok(Some(Token::Slot { name, ty }))
            }
            Some(at) => {
                let text = &self.rest[..at];
                self.rest = &self.rest[at..];
                Ok(Some(Token::Text(text)))
            }
        }
    }
}

/// 读不出数就是包被截断了。
fn req<T>(value: Option<T>) -> Result<T, Error> {
    value.ok_or(Error::Truncated)
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let s = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let s = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

impl<'a> Iterator for TextTokens<'a> {
    type Item = Result<Token<'a>, Error>;

    fn next(&mut self) -> Option<Result<Token<'a>, Error>> {
        self.next_token().transpose()
    }
}

/// 目录与池在包里的位置。解析期定下，之后只读。
#[derive(Debug, Clone, Copy)]
struct Meta {
    langs: u16,
    keys: u16,
    names: u16,
    key_dir: usize,
    name_dir: usize,
    pool: usize,
}

impl Meta {
    /// 目录里第 `index` 项在字符串池里的（偏移，长度）。下标越界返 `None`。
    fn name_span(&self, bytes: &[u8], dir: usize, count: u16, index: usize) -> Option<(usize, usize)> {
        if index >= count as usize {
            return None;
        }
        let at = dir + index * NAME_ENTRY;
        let off = u32_at(bytes, at)? as usize;
        let len = u16_at(bytes, at + 4)? as usize;
        Some((off, len))
    }

    /// 目录里第 `index` 项的名字。下标越界或伸进池外返 `None`。
    fn name_at<'b>(&self, bytes: &'b [u8], dir: usize, count: u16, index: usize) -> Option<&'b [u8]> {
        let (off, len) = self.name_span(bytes, dir, count, index)?;
        bytes.get(self.pool + off..self.pool + off + len)
    }

    /// 在升序无重复的目录里二分查找。找不到返 `None`。
    fn find(&self, bytes: &[u8], dir: usize, count: u16, name: &[u8]) -> Option<u16> {
        let (mut lo, mut hi) = (0usize, count as usize);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.name_at(bytes, dir, count, mid)?.cmp(name) {
                core::cmp::Ordering::Less => lo = mid + 1,
                core::cmp::Ordering::Greater => hi = mid,
                core::cmp::Ordering::Equal => return Some(mid as u16),
            }
        }
        None
    }
}

/// 一份解析好的多语言包：整包镜像的一个只读视图。
#[derive(Debug, Clone, Copy)]
pub struct Pack<'a> {
    bytes: &'a [u8],
    meta: Meta,
}

impl<'a> Pack<'a> {
    /// 解析并验完整包：头部、三张表、每个语言页的目录与每一条模板记录。之后的一切
    /// 查询与套参都不再因为包本身出错。
    pub fn parse(bytes: &'a [u8]) -> Result<Pack<'a>, Error> {
        if bytes.len() < HEADER_LEN {
            return Err(Error::Truncated);
        }
        if bytes[..4] != *MAGIC {
            return Err(Error::BadMagic);
        }
        if req(u16_at(bytes, 4))? != 1 {
            return Err(Error::BadVersion);
        }
        if req(u16_at(bytes, 6))? != 0 || req(u16_at(bytes, 26))? != 0 {
            return Err(Error::BadTable);
        }
        if req(u32_at(bytes, 8))? != PAGE as u32 {
            return Err(Error::BadTable);
        }
        let total = req(u32_at(bytes, 12))? as usize;
        if bytes.len() < total {
            return Err(Error::Truncated);
        }
        if bytes.len() > total {
            return Err(Error::BadTable);
        }
        if total % PAGE != 0 {
            return Err(Error::NotPageAligned);
        }
        let first = req(u32_at(bytes, 16))? as usize;
        let langs = req(u16_at(bytes, 20))?;
        let keys = req(u16_at(bytes, 22))?;
        let names = req(u16_at(bytes, 24))?;
        let pool_len = req(u32_at(bytes, 28))? as usize;
        if keys == 0 || langs == 0 || first >= total {
            return Err(Error::BadTable);
        }
        if first % PAGE != 0 {
            return Err(Error::NotPageAligned);
        }
        let key_dir = HEADER_LEN + langs as usize * LANG_ENTRY;
        let name_dir = key_dir + keys as usize * NAME_ENTRY;
        let pool = name_dir + names as usize * NAME_ENTRY;
        if pool.checked_add(pool_len).map_or(true, |end| end > first) {
            return Err(Error::BadTable);
        }
        let meta = Meta { langs, keys, names, key_dir, name_dir, pool };
        let pack = Pack { bytes, meta };

        for i in 0..langs as usize {
            let entry = HEADER_LEN + i * LANG_ENTRY;
            let raw = &bytes[entry..entry + TAG_LEN];
            let tag_end = raw.iter().position(|&b| b == 0).unwrap_or(TAG_LEN);
            let tag = &raw[..tag_end];
            if !is_tag(tag) || raw[tag_end..].iter().any(|&b| b != 0) {
                return Err(Error::BadTable);
            }
            let (off, len) = (pack.lang_page(i).0, pack.lang_page(i).1);
            if off % PAGE != 0 || len % PAGE != 0 || len == 0 {
                return Err(Error::NotPageAligned);
            }
            if off < first || off.checked_add(len).map_or(true, |end| end > total) {
                return Err(Error::BadTable);
            }
            for j in 0..i {
                let (other_off, other_len) = pack.lang_page(j);
                if (off < other_off + other_len && other_off < off + len) || pack.language(j) == Some(tag) {
                    return Err(Error::BadTable);
                }
            }
        }
        // 两份目录：名字合法（键可以带连字符和点，占位符名不可以）、在池里、字节序严格升序无重复；
        // 字符串池的长度恰是最后一个名字的末尾。
        let mut pool_used = 0usize;
        for (dir, count, valid) in [(key_dir, keys, is_key as fn(&[u8]) -> bool), (name_dir, names, is_name as fn(&[u8]) -> bool)] {
            for k in 0..count as usize {
                let name = meta.name_at(bytes, dir, count, k).ok_or(Error::BadTable)?;
                if !valid(name) {
                    return Err(Error::BadTable);
                }
                if k > 0 && meta.name_at(bytes, dir, count, k - 1).map_or(true, |prev| prev >= name) {
                    return Err(Error::BadTable);
                }
                let (off, len) = meta.name_span(bytes, dir, count, k).ok_or(Error::BadTable)?;
                pool_used = pool_used.max(off + len);
            }
        }
        if pool_len != pool_used {
            return Err(Error::BadTable);
        }
        for i in 0..langs as usize {
            pack.validate_page(i)?;
        }
        Ok(pack)
    }

    /// 第 `index` 个语言页在包里的（偏移，长度）。
    fn lang_page(&self, index: usize) -> (usize, usize) {
        let at = HEADER_LEN + index * LANG_ENTRY + TAG_LEN;
        (u32_at(self.bytes, at).unwrap_or(u32::MAX) as usize, u32_at(self.bytes, at + 4).unwrap_or(0) as usize)
    }

    fn validate_page(&self, index: usize) -> Result<(), Error> {
        let (off, len) = self.lang_page(index);
        let page = self.bytes.get(off..off + len).ok_or(Error::BadTable)?;
        if page[..PAGE_MAGIC.len()] != *PAGE_MAGIC {
            return Err(Error::BadMagic);
        }
        if req(u16_at(page, 4))? != index as u16 || req(u16_at(page, 6))? != self.meta.keys || req(u32_at(page, 12))? != 0 {
            return Err(Error::BadTable);
        }
        let used = req(u32_at(page, 8))? as usize;
        let dir_end = PAGE_HEADER_LEN + self.meta.keys as usize * TEMPLATE_ENTRY;
        if used > len || used < dir_end {
            return Err(Error::BadTable);
        }
        for k in 0..self.meta.keys as usize {
            let at = PAGE_HEADER_LEN + k * TEMPLATE_ENTRY;
            let t_off = req(u32_at(page, at))? as usize;
            let t_len = req(u16_at(page, at + 4))? as usize;
            // 偏移为零是「这一语言缺这条消息」；在包里的空模板偏移不为零、长度为零。
            if t_off == 0 {
                if t_len != 0 {
                    return Err(Error::BadTable);
                }
                continue;
            }
            let end = t_off.checked_add(t_len).ok_or(Error::BadTable)?;
            if t_off < dir_end || end > used {
                return Err(Error::BadTable);
            }
            validate_template(&page[t_off..end], self.meta.names)?;
        }
        Ok(())
    }

    fn page_at(&self, index: usize) -> Page<'a> {
        Page { bytes: self.bytes, meta: self.meta, index, base: self.lang_page(index).0 }
    }

    /// 语言数。
    pub const fn language_count(&self) -> usize {
        self.meta.langs as usize
    }

    /// 第 `index` 种语言的标签；下标越界返 `None`。
    pub fn language(&self, index: usize) -> Option<&'a [u8]> {
        if index >= self.language_count() {
            return None;
        }
        let raw = &self.bytes[HEADER_LEN + index * LANG_ENTRY..][..TAG_LEN];
        let tag_end = raw.iter().position(|&b| b == 0).unwrap_or(TAG_LEN);
        Some(&raw[..tag_end])
    }

    /// 默认语言（第 0 种）的标签。
    pub fn default_language(&self) -> &'a [u8] {
        self.language(0).unwrap_or(&[])
    }

    /// 消息键数。
    pub const fn key_count(&self) -> usize {
        self.meta.keys as usize
    }

    /// 第 `index` 个消息键，按字节序升序；下标越界返 `None`。
    pub fn key(&self, index: usize) -> Option<&'a [u8]> {
        self.meta.name_at(self.bytes, self.meta.key_dir, self.meta.keys, index)
    }

    /// 标签恰是这个的语言页；没有返 `None`。
    pub fn page(&self, language: &[u8]) -> Option<Page<'a>> {
        (0..self.language_count()).find(|&i| self.language(i) == Some(language)).map(|i| self.page_at(i))
    }

    /// 按语言标签取页；这一语言的页没有就回落默认语言页。
    pub fn page_for(&self, language: &[u8]) -> Page<'a> {
        self.page(language).unwrap_or_else(|| self.page_at(0))
    }

    /// 按语言标签与消息键套参，结果写进 `out` 的前段，返回写下的字节数。
    /// 这一语言缺这条消息就回落默认语言页；默认页也缺返 [`Error::MissingKey`]。
    pub fn render(&self, language: &[u8], key: &[u8], args: &[Argument<'_>], out: &mut [u8]) -> Result<usize, Error> {
        self.page_for(language).render(key, args, out)
    }
}

/// 模板记录连读到末尾：每一条记录都要完整、在模板里面，占位符的名字下标要在目录里。
fn validate_template(blob: &[u8], names: u16) -> Result<(), Error> {
    let mut pos = 0usize;
    while pos < blob.len() {
        let end = match blob[pos] {
            RECORD_TEXT => pos + 3 + u16_at(blob, pos + 1).ok_or(Error::BadTemplate)? as usize,
            RECORD_SLOT => {
                let index = u16_at(blob, pos + 1).ok_or(Error::BadTemplate)?;
                Ty::from_code(*blob.get(pos + 3).ok_or(Error::BadTemplate)?).ok_or(Error::BadTemplate)?;
                if index >= names {
                    return Err(Error::BadTemplate);
                }
                pos + 4
            }
            _ => return Err(Error::BadTemplate),
        };
        if end > blob.len() {
            return Err(Error::BadTemplate);
        }
        pos = end;
    }
    Ok(())
}

/// 一种语言的那一页。
#[derive(Debug, Clone, Copy)]
pub struct Page<'a> {
    bytes: &'a [u8],
    meta: Meta,
    index: usize,
    base: usize,
}

impl<'a> Page<'a> {
    /// 这一页的语言标签。
    pub fn language(&self) -> &'a [u8] {
        let raw = &self.bytes[HEADER_LEN + self.index * LANG_ENTRY..][..TAG_LEN];
        let tag_end = raw.iter().position(|&b| b == 0).unwrap_or(TAG_LEN);
        &raw[..tag_end]
    }

    fn entry(&self, key_index: u16) -> Option<(usize, usize)> {
        let at = self.base + PAGE_HEADER_LEN + key_index as usize * TEMPLATE_ENTRY;
        Some((u32_at(self.bytes, at)? as usize, u16_at(self.bytes, at + 4)? as usize))
    }

    /// 这一语言有几条消息。
    pub fn message_count(&self) -> usize {
        (0..self.meta.keys).filter(|&k| self.entry(k).map_or(false, |(off, _)| off != 0)).count()
    }

    /// 这一语言有没有这条消息（不看默认页）。
    pub fn has(&self, key: &[u8]) -> bool {
        self.meta.find(self.bytes, self.meta.key_dir, self.meta.keys, key).map_or(false, |k| self.entry(k).map_or(false, |(off, _)| off != 0))
    }

    /// 这一语言里这条消息的模板；这一页没有返 `None`（不回落）。
    pub fn template(&self, key: &[u8]) -> Option<Template<'a>> {
        let key_index = self.meta.find(self.bytes, self.meta.key_dir, self.meta.keys, key)?;
        let (off, len) = self.entry(key_index)?;
        if off == 0 {
            return None;
        }
        let blob = self.bytes.get(self.base + off..self.base + off + len)?;
        Some(Template { bytes: self.bytes, meta: self.meta, blob })
    }

    fn render_entry(&self, key_index: u16, args: &[Argument<'_>], out: &mut [u8]) -> Result<usize, Error> {
        let (off, len) = self.entry(key_index).ok_or(Error::BadTable)?;
        if off == 0 {
            return Err(Error::MissingKey);
        }
        let blob = self.bytes.get(self.base + off..self.base + off + len).ok_or(Error::BadTemplate)?;
        Template { bytes: self.bytes, meta: self.meta, blob }.render(args, out)
    }

    /// 套参，结果写进 `out` 的前段，返回写下的字节数。
    /// 这一页缺这条消息就回落默认语言页；默认页也缺返 [`Error::MissingKey`]。
    pub fn render(&self, key: &[u8], args: &[Argument<'_>], out: &mut [u8]) -> Result<usize, Error> {
        let key_index = self.meta.find(self.bytes, self.meta.key_dir, self.meta.keys, key).ok_or(Error::MissingKey)?;
        let (off, _) = self.entry(key_index).ok_or(Error::BadTable)?;
        if off == 0 {
            if self.index != 0 {
                return self.page_at(0).render_entry(key_index, args, out);
            }
            return Err(Error::MissingKey);
        }
        self.render_entry(key_index, args, out)
    }

    fn page_at(&self, index: usize) -> Page<'a> {
        let at = HEADER_LEN + index * LANG_ENTRY + TAG_LEN;
        Page { bytes: self.bytes, meta: self.meta, index, base: u32_at(self.bytes, at).unwrap_or(0) as usize }
    }
}

/// 一个占位符：名字与类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot<'a> {
    /// 占位符的名字。
    pub name: &'a [u8],
    /// 占位符的类型。
    pub ty: Ty,
}

/// 包里的一条模板：模板记录的一个只读视图。
#[derive(Debug, Clone, Copy)]
pub struct Template<'a> {
    bytes: &'a [u8],
    meta: Meta,
    blob: &'a [u8],
}

impl<'a> Template<'a> {
    /// 记号迭代：字面文本与占位符，按出现次序。
    pub fn tokens(&self) -> Tokens<'a> {
        Tokens { template: *self, pos: 0 }
    }

    /// 占位符数（同一个名字出现几次算几个）。
    pub fn slot_count(&self) -> usize {
        self.tokens().filter(|token| matches!(token, Token::Slot { .. })).count()
    }

    /// 占位符，按出现次序。
    pub fn slots(&self) -> impl Iterator<Item = Slot<'a>> + 'a {
        self.tokens().filter_map(|token| match token {
            Token::Slot { name, ty } => Some(Slot { name, ty }),
            Token::Text(_) => None,
        })
    }

    /// 套参，结果写进 `out` 的前段，返回写下的字节数。先量后写：缓冲不够返
    /// [`Error::BufferTooSmall`]，缓冲一字不动。
    pub fn render(&self, args: &[Argument<'_>], out: &mut [u8]) -> Result<usize, Error> {
        let mut needed = 0usize;
        for token in self.tokens() {
            match token {
                Token::Text(text) => needed += text.len(),
                Token::Slot { name, ty } => needed += argument(args, name, ty)?.width(),
            }
        }
        if out.len() < needed {
            return Err(Error::BufferTooSmall);
        }
        let mut written = 0usize;
        for token in self.tokens() {
            match token {
                Token::Text(text) => {
                    out.get_mut(written..written + text.len()).ok_or(Error::BufferTooSmall)?.copy_from_slice(text);
                    written += text.len();
                }
                Token::Slot { name, ty } => match argument(args, name, ty)? {
                    Value::Text(text) => {
                        out.get_mut(written..written + text.len()).ok_or(Error::BufferTooSmall)?.copy_from_slice(text);
                        written += text.len();
                    }
                    Value::Num(n) => written += write_decimal(out.get_mut(written..).ok_or(Error::BufferTooSmall)?, n),
                },
            }
        }
        Ok(written)
    }
}

/// [`Template::tokens`] 的迭代器。
#[derive(Debug, Clone, Copy)]
pub struct Tokens<'a> {
    template: Template<'a>,
    pos: usize,
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        // 解析期验过每一条记录：这里只走不再判。
        let (blob, pos) = (self.template.blob, self.pos);
        match *blob.get(pos)? {
            RECORD_TEXT => {
                let len = u16_at(blob, pos + 1)? as usize;
                let start = pos + 3;
                let text = blob.get(start..start + len)?;
                self.pos = start + len;
                Some(Token::Text(text))
            }
            _ => {
                let index = u16_at(blob, pos + 1)?;
                let ty = Ty::from_code(*blob.get(pos + 3)?)?;
                let meta = self.template.meta;
                let name = self.template.meta.name_at(self.template.bytes, meta.name_dir, meta.names, index as usize)?;
                self.pos = pos + 4;
                Some(Token::Slot { name, ty })
            }
        }
    }
}

fn argument<'a>(args: &[Argument<'a>], name: &[u8], ty: Ty) -> Result<Value<'a>, Error> {
    let found = args.iter().find(|arg| arg.name == name).ok_or(Error::MissingArgument)?;
    match (found.value, ty) {
        (value @ Value::Num(_), Ty::Num) | (value @ Value::Text(_), Ty::Text) => Ok(value),
        _ => Err(Error::TypeMismatch),
    }
}

impl Value<'_> {
    /// 写出来占几个字节。
    fn width(&self) -> usize {
        match self {
            Value::Text(text) => text.len(),
            Value::Num(n) => {
                let (mut digits, mut rest) = (1, n.unsigned_abs());
                while rest >= 10 {
                    rest /= 10;
                    digits += 1;
                }
                digits + usize::from(*n < 0)
            }
        }
    }
}

/// 把 `n` 写成十进制。调用方保证 `out` 装得下。
fn write_decimal(out: &mut [u8], n: i64) -> usize {
    let mut digits = [0u8; 20];
    let (mut count, mut rest) = (0usize, n.unsigned_abs());
    loop {
        digits[count] = b'0' + (rest % 10) as u8;
        count += 1;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    let mut written = 0usize;
    if n < 0 {
        out[written] = b'-';
        written += 1;
    }
    for digit in digits[..count].iter().rev() {
        out[written] = *digit;
        written += 1;
    }
    written
}

#[cfg(test)]
mod tests;
