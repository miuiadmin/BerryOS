//! 构建器（`build` 特性）：把各语言的消息表写成 `.blp`。读面与它共用同一套模板分词器与
//! 布局常量——读写单源：构建器把文本形模板分词后写成模板记录，读面把模板记录读回记号。
//! 键与占位符名各按字节序升序入目录；语言页按输入次序排；某语言缺的消息在它的页里留空位。

use alloc::vec::Vec;
#[cfg(test)]
use alloc::format;

use crate::{
    is_key, is_tag, Error, Messages, TextTokens, Token, HEADER_LEN, LANG_ENTRY, MAGIC, NAME_ENTRY, PAGE,
    PAGE_HEADER_LEN, PAGE_MAGIC, RECORD_SLOT, RECORD_TEXT, TEMPLATE_ENTRY,
};

/// 把各语言的消息表写成一份 `.blp`，整包写进 `out`（先清空）。第 0 种语言是默认语言。
///
/// 拒：没有语言，或语言多于 65535 种；一条消息都没有；语言标签不合法或重复；一种语言里键重复
/// 或键不合法；模板写法不对；消息键或占位符名超过 65535 个；一条模板超过 65535 字节；整包放不进 u32。
/// 读面不收的包，这里不出：构建器放行的，读面一定解析得回。
pub fn build<'a>(sources: &[Messages<'a>], out: &mut Vec<u8>) -> Result<(), Error> {
    let plan = Plan::make(sources)?;
    out.clear();
    out.resize(plan.total, 0);
    plan.write(sources, out);
    Ok(())
}

struct PagePlan {
    entries: Vec<(usize, usize)>,
    blobs: Vec<u8>,
    used: usize,
    len: usize,
}

struct Plan<'a> {
    keys: Vec<&'a [u8]>,
    names: Vec<&'a [u8]>,
    key_spans: Vec<(usize, usize)>,
    name_spans: Vec<(usize, usize)>,
    pool: Vec<u8>,
    first: usize,
    pages: Vec<PagePlan>,
    total: usize,
}

fn round_up(n: usize) -> Result<usize, Error> {
    n.checked_add(PAGE - 1).map(|n| n / PAGE * PAGE).ok_or(Error::BadTable)
}

/// 文本形模板 → 模板记录。一段字面文本就是一段记录，长度是 u16——更长的文本没有可以落的地方。
fn compile(text: &[u8], names: &[&[u8]]) -> Result<Vec<u8>, Error> {
    let mut blob = Vec::new();
    let mut tokens = TextTokens::new(text);
    while let Some(token) = tokens.next_token()? {
        match token {
            Token::Text(bytes) => {
                let len = u16::try_from(bytes.len()).map_err(|_| Error::BadTable)?;
                blob.push(RECORD_TEXT);
                blob.extend_from_slice(&len.to_le_bytes());
                blob.extend_from_slice(bytes);
            }
            Token::Slot { name, ty } => {
                let index = names.binary_search(&name).map_err(|_| Error::BadTemplate)?;
                blob.push(RECORD_SLOT);
                blob.extend_from_slice(&(index as u16).to_le_bytes());
                blob.push(ty.code());
            }
        }
    }
    if blob.len() > u16::MAX as usize {
        return Err(Error::BadTable);
    }
    Ok(blob)
}

impl<'a> Plan<'a> {
    fn make(sources: &[Messages<'a>]) -> Result<Plan<'a>, Error> {
        // 语言数在头里是一个 u16：多了写进去就被截断，读面读到的会是另一种包。
        if sources.is_empty() || sources.len() > u16::MAX as usize {
            return Err(Error::BadTable);
        }
        for (i, source) in sources.iter().enumerate() {
            if !is_tag(source.language) || source.messages.len() > u16::MAX as usize {
                return Err(Error::BadTable);
            }
            if sources[..i].iter().any(|other| other.language == source.language) {
                return Err(Error::BadTable);
            }
            for (j, (key, _)) in source.messages.iter().enumerate() {
                // 键合法、这一语言里不重复。模板写得对不对，由下面数占位符名时的分词把门。
                if !is_key(key) || source.messages[..j].iter().any(|(other, _)| other == key) {
                    return Err(Error::BadTable);
                }
            }
        }
        let mut keys: Vec<&'a [u8]> = sources.iter().flat_map(|source| source.messages.iter().map(|(key, _)| *key)).collect();
        keys.sort_unstable();
        keys.dedup();
        // 读面不收键数为 0 的包：一条消息都没有的输入在源头拒，两头对同一种输入给同一个答案。
        if keys.is_empty() {
            return Err(Error::BadTable);
        }
        let mut names: Vec<&'a [u8]> = Vec::new();
        for source in sources {
            for (_, text) in source.messages {
                // 走完整个模板再数占位符名：字面文本记号夹在中间，不能一见不是占位符就停。
                let mut tokens = TextTokens::new(text);
                while let Some(token) = tokens.next_token()? {
                    if let Token::Slot { name, .. } = token {
                        if !names.contains(&name) {
                            names.push(name);
                        }
                    }
                }
            }
        }
        names.sort_unstable();
        if keys.len() > u16::MAX as usize || names.len() > u16::MAX as usize {
            return Err(Error::BadTable);
        }
        let mut pool = Vec::new();
        let mut key_spans = Vec::with_capacity(keys.len());
        for key in &keys {
            key_spans.push((pool.len(), key.len()));
            pool.extend_from_slice(key);
        }
        let mut name_spans = Vec::with_capacity(names.len());
        for name in &names {
            name_spans.push((pool.len(), name.len()));
            pool.extend_from_slice(name);
        }
        let first = round_up(HEADER_LEN + sources.len() * LANG_ENTRY + (keys.len() + names.len()) * NAME_ENTRY + pool.len())?;
        let dir_end = PAGE_HEADER_LEN + keys.len() * TEMPLATE_ENTRY;
        let mut pages = Vec::with_capacity(sources.len());
        let mut total = first;
        for source in sources {
            let mut entries = Vec::with_capacity(keys.len());
            let mut blobs = Vec::new();
            for key in &keys {
                match source.messages.iter().find(|(other, _)| other == key) {
                    None => entries.push((0, 0)),
                    Some((_, text)) => {
                        let blob = compile(text, &names)?;
                        entries.push((dir_end + blobs.len(), blob.len()));
                        blobs.extend_from_slice(&blob);
                    }
                }
            }
            let used = dir_end + blobs.len();
            let len = round_up(used)?.max(PAGE);
            total = total.checked_add(len).ok_or(Error::BadTable)?;
            pages.push(PagePlan { entries, blobs, used, len });
        }
        if total > u32::MAX as usize {
            return Err(Error::BadTable);
        }
        Ok(Plan { keys, names, key_spans, name_spans, pool, first, pages, total })
    }

    fn write(&self, sources: &[Messages<'_>], out: &mut [u8]) {
        let put16 = |out: &mut [u8], at: usize, v: u16| out[at..at + 2].copy_from_slice(&v.to_le_bytes());
        let put32 = |out: &mut [u8], at: usize, v: u32| out[at..at + 4].copy_from_slice(&v.to_le_bytes());
        let (langs, keys, names) = (sources.len(), self.keys.len(), self.names.len());

        out[..MAGIC.len()].copy_from_slice(MAGIC);
        put16(out, 4, 1);
        put16(out, 6, 0);
        put32(out, 8, PAGE as u32);
        put32(out, 12, self.total as u32);
        put32(out, 16, self.first as u32);
        put16(out, 20, langs as u16);
        put16(out, 22, keys as u16);
        put16(out, 24, names as u16);
        put16(out, 26, 0);
        put32(out, 28, self.pool.len() as u32);

        let mut page_off = self.first;
        for (i, page) in self.pages.iter().enumerate() {
            let at = HEADER_LEN + i * LANG_ENTRY;
            let tag = sources[i].language;
            out[at..at + tag.len()].copy_from_slice(tag);
            put32(out, at + 8, page_off as u32);
            put32(out, at + 12, page.len as u32);
            page_off += page.len;
        }
        let key_dir = HEADER_LEN + langs * LANG_ENTRY;
        for (k, &(off, len)) in self.key_spans.iter().enumerate() {
            let at = key_dir + k * NAME_ENTRY;
            put32(out, at, off as u32);
            put16(out, at + 4, len as u16);
        }
        let name_dir = key_dir + keys * NAME_ENTRY;
        for (k, &(off, len)) in self.name_spans.iter().enumerate() {
            let at = name_dir + k * NAME_ENTRY;
            put32(out, at, off as u32);
            put16(out, at + 4, len as u16);
        }
        let pool = name_dir + names * NAME_ENTRY;
        out[pool..pool + self.pool.len()].copy_from_slice(&self.pool);

        let mut base = self.first;
        let dir_end = PAGE_HEADER_LEN + keys * TEMPLATE_ENTRY;
        for (i, page) in self.pages.iter().enumerate() {
            let slice = &mut out[base..base + page.len];
            slice[..PAGE_MAGIC.len()].copy_from_slice(PAGE_MAGIC);
            put16(slice, 4, i as u16);
            put16(slice, 6, keys as u16);
            put32(slice, 8, page.used as u32);
            put32(slice, 12, 0);
            for (k, &(off, len)) in page.entries.iter().enumerate() {
                let at = PAGE_HEADER_LEN + k * TEMPLATE_ENTRY;
                put32(slice, at, off as u32);
                put16(slice, at + 4, len as u16);
            }
            slice[dir_end..dir_end + page.blobs.len()].copy_from_slice(&page.blobs);
            base += page.len;
        }
    }
}

/// 构建一份包（测试与工具用的小便利口）。
pub fn build_pack(sources: &[Messages<'_>]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    build(sources, &mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Argument, Pack};

    const EN: &[u8] = b"Hi {who:s}";
    const EN_B: &[u8] = b"{n:n} items";
    const ZH: &[u8] = "你 {who:s}".as_bytes();

    #[test]
    fn the_builder_writes_exactly_the_hand_written_layout() {
        // 输入故意把 b 放在 a 前面：目录与页内条目都按键的字节序排。
        let sources = [
            Messages { language: b"en", messages: &[(b"b", EN_B), (b"a", EN)] },
            Messages { language: b"zh", messages: &[(b"a", ZH)] },
        ];
        assert_eq!(build_pack(&sources).unwrap(), crate::tests::hand_pack(), "构建器的输出与手搭的样板包逐字节相同");
    }

    #[test]
    fn build_then_parse_reads_every_field_back() {
        let long = "长".repeat(20_000); // 60000 字节：接近一条模板的上限（65535）
        let empty: &[(&[u8], &[u8])] = &[];
        let sources = [
            Messages { language: b"en", messages: &[
                (b"app.name", b"Berry"),
                (b"items", b"{count:n} items in {folder:s}"),
                (b"same.twice", b"{n:n} of {n:n}"),
                (b"braces", b"a } b"),
                (b"empty", b""),
                (b"long", long.as_bytes()),
            ] },
            Messages { language: b"zh-Hans", messages: &[
                (b"items", "{folder:s} 里有 {count:n} 项".as_bytes()),
                (b"only.here", "只有这里有的消息".as_bytes()),
            ] },
            // 一种语言一条消息也没有：整页都是空位。
            Messages { language: b"fr", messages: empty },
        ];
        let bytes = build_pack(&sources).unwrap();
        assert_eq!(bytes.len() % PAGE, 0, "整包长度是页的倍数");
        let pack = Pack::parse(&bytes).unwrap();
        assert_eq!((0..pack.language_count()).map(|i| pack.language(i).unwrap()).collect::<Vec<_>>(), vec![&b"en"[..], &b"zh-Hans"[..], &b"fr"[..]]);
        let keys: Vec<&[u8]> = (0..pack.key_count()).map(|i| pack.key(i).unwrap()).collect();
        assert_eq!(keys, vec![&b"app.name"[..], &b"braces"[..], &b"empty"[..], &b"items"[..], &b"long"[..], &b"only.here"[..], &b"same.twice"[..]]);
        for source in &sources {
            let page = pack.page(source.language).unwrap();
            assert_eq!(page.message_count(), source.messages.len(), "{} 的消息数", String::from_utf8_lossy(source.language));
            for key in &keys {
                let expected = source.messages.iter().find(|(other, _)| other == key).map(|(_, text)| text);
                let template = page.template(key);
                match (expected, template) {
                    (None, None) => {}
                    (Some(text), Some(template)) => {
                        let from_text: Vec<Token> = TextTokens::new(text).map(Result::unwrap).collect();
                        let from_pack: Vec<Token> = template.tokens().collect();
                        assert_eq!(from_pack, from_text, "{} 的 {}", String::from_utf8_lossy(source.language), String::from_utf8_lossy(key));
                    }
                    _ => panic!("{} 的 {}：有与没有对不上", String::from_utf8_lossy(source.language), String::from_utf8_lossy(key)),
                }
            }
        }
        // 套参读回原文；长模板跨了两段记录也是一整段。
        let mut out = vec![0u8; long.len() + 64];
        let args = [Argument::num(b"count", 12), Argument::text(b"folder", b"Photos")];
        let n = pack.render(b"en", b"items", &args, &mut out).unwrap();
        assert_eq!(&out[..n], b"12 items in Photos");
        let n = pack.render(b"zh-Hans", b"items", &args, &mut out).unwrap();
        assert_eq!(&out[..n], "Photos 里有 12 项".as_bytes());
        let n = pack.render(b"fr", b"app.name", &args, &mut out).unwrap();
        assert_eq!(&out[..n], b"Berry", "fr 整页是空位：回落默认页");
        let n = pack.render(b"en", b"long", &[], &mut out).unwrap();
        assert_eq!(&out[..n], long.as_bytes());
        assert_eq!(pack.page(b"en").unwrap().template(b"same.twice").unwrap().slot_count(), 2);
        assert_eq!(pack.page(b"en").unwrap().template(b"braces").unwrap().tokens().collect::<Vec<_>>(), vec![Token::Text(b"a } b")]);
        assert_eq!(pack.page(b"en").unwrap().template(b"empty").unwrap().tokens().count(), 0, "空模板在包里、与缺消息不同");
        // 同一个占位符出现两次：两处都填上。
        let mut out = [0u8; 8];
        assert_eq!(pack.render(b"en", b"same.twice", &[Argument::num(b"n", 3)], &mut out).unwrap(), 6);
        assert_eq!(&out[..6], b"3 of 3");
    }

    #[test]
    fn the_builder_refuses_what_it_cannot_lay_out() {
        let refused = |sources: &[Messages<'_>]| build_pack(sources).err();
        let x: &[(&[u8], &[u8])] = &[(b"k", b"x")];
        let none: &[(&[u8], &[u8])] = &[];
        let en = Messages { language: b"en", messages: x };
        let zh = Messages { language: b"zh", messages: x };
        assert_eq!(refused(&[]), Some(Error::BadTable), "没有语言");
        // 读面对键数为 0 的包回 BadTable：构建器原先照常出包，交出去的东西读面不收。
        assert_eq!(refused(&[Messages { language: b"en", messages: none }]), Some(Error::BadTable), "一条消息都没有");
        assert_eq!(
            refused(&[Messages { language: b"en", messages: none }, Messages { language: b"zh", messages: none }]),
            Some(Error::BadTable),
            "几种语言都没有消息"
        );
        // 语言数在头里是一个 u16：第 65536 种起写进去就被截断，读面要么拒、要么读出另一种包。
        // 标签两两不同、每种语言带一条消息——拒它的只剩语言数这一条（不带消息的话先被上一闸接走，
        // 这一例就测不到这一闸）；真让它往下走是平方级的标签查重，所以这一闸排在查重之前。
        const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+-";
        let tags: Vec<Vec<u8>> = (0..=u16::MAX as usize)
            .map(|i| [(i >> 12) & 63, (i >> 6) & 63, i & 63].map(|c| ALPHABET[c]).to_vec())
            .collect();
        let too_many: Vec<Messages<'_>> = tags.iter().map(|tag| Messages { language: tag, messages: x }).collect();
        assert_eq!(refused(&too_many), Some(Error::BadTable), "语言多于 65535 种");
        assert_eq!(refused(&[Messages { language: b"", messages: x }]), Some(Error::BadTable), "空标签");
        assert_eq!(refused(&[Messages { language: b"zh-Hant-TW", messages: x }]), Some(Error::BadTable), "标签超过 8 字节");
        assert_eq!(refused(&[Messages { language: b"e n", messages: x }]), Some(Error::BadTable), "标签里有空格");
        assert_eq!(refused(&[en, Messages { language: b"en", messages: none }]), Some(Error::BadTable), "标签重复");
        let twice: &[(&[u8], &[u8])] = &[(b"k", b"x"), (b"k", b"y")];
        assert_eq!(refused(&[Messages { language: b"en", messages: twice }]), Some(Error::BadTable), "一种语言里键重复");
        assert_eq!(refused(&[Messages { language: b"en", messages: &[(b"", b"x")] }]), Some(Error::BadTable), "空键");
        assert_eq!(refused(&[Messages { language: b"en", messages: &[(b"a b", b"x")] }]), Some(Error::BadTable), "键里有空格");
        assert_eq!(refused(&[Messages { language: b"en", messages: &[(b"a{b", b"x")] }]), Some(Error::BadTable), "键里有花括号");
        // 连字符与点是键里合法的。
        assert_eq!(refused(&[Messages { language: b"en", messages: &[(b"a-b.c", b"x")] }]), None);
        for bad in ["Hi {name", "Hi {name}", "Hi {name:x}", "Hi {name:ss}", "Hi {:s}", "Hi {na me:s}", "Hi {}", "Hi {name:s"] {
            let messages = [(b"k".as_slice(), bad.as_bytes())];
            let source = Messages { language: b"en", messages: &messages };
            assert_eq!(refused(&[source]), Some(Error::BadTemplate), "{bad:?}");
        }
        // 两种语言里同一个键不冲突。
        let fr = Messages { language: b"fr", messages: x };
        assert_eq!(refused(&[en, zh, fr]), None);
    }

    #[test]
    fn everything_the_builder_accepts_the_reader_parses() {
        // 写面放行的，读面必须读得回：一批边角输入逐个「构建 → 解析」，解析不翻脸，语言数与各页消息数读回相等。
        let long_key = [b'k'; 255];
        let big_text = "x".repeat(65_500); // 加上记录头 3 字节，离一条模板的上限（65535）还差 32
        let none: &[(&[u8], &[u8])] = &[];
        let cases: [&[Messages<'_>]; 6] = [
            &[Messages { language: b"en", messages: &[(b"k", b"v")] }],
            &[Messages { language: b"12345678", messages: &[(b"a", b"")] }],
            &[Messages { language: b"en", messages: &[(long_key.as_slice(), big_text.as_bytes())] }],
            &[Messages { language: b"en", messages: &[(b"only.slots", b"{a:n}{b:s}{a:s}")] }],
            &[Messages { language: b"en", messages: &[(b"a", b"x")] }, Messages { language: b"zh", messages: &[(b"b", b"y")] }],
            &[Messages { language: b"en", messages: &[(b"a", b"x")] }, Messages { language: b"fr", messages: none }],
        ];
        for sources in cases {
            let bytes = build_pack(sources).unwrap();
            let pack = Pack::parse(&bytes).unwrap();
            assert_eq!(pack.language_count(), sources.len());
            for source in sources {
                let page = pack.page(source.language).unwrap();
                assert_eq!(page.message_count(), source.messages.len(), "{} 的消息数", String::from_utf8_lossy(source.language));
            }
        }
    }

    #[test]
    fn a_language_with_more_than_a_page_of_templates_spans_pages() {
        let en: Vec<(&[u8], &[u8])> = (0..600u32).map(|i| (leak_key(i), b"a message of about forty bytes, enough to overflow one page eventually".as_slice())).collect();
        let zh: Vec<(&[u8], &[u8])> = (0..600u32).map(|i| (leak_key(i), b"x".as_slice())).collect();
        let sources = [Messages { language: b"en", messages: &en }, Messages { language: b"zh", messages: &zh }];
        let bytes = build_pack(&sources).unwrap();
        let pack = Pack::parse(&bytes).unwrap();
        // 页数按头注的布局算：目录是头 32、语言表 2 × 16、键目录 600 × 8、池 600 × 9（键「key.00000」9 字节）——三页；
        // en 每条消息 6 字节目录加一段 (3 + 70) 字节的记录，zh 每条 6 加 4。
        let text = b"a message of about forty bytes, enough to overflow one page eventually";
        assert_eq!(text.len(), 70);
        let pages = |used: usize| (used + PAGE - 1) / PAGE;
        let expected = pages(32 + 2 * 16 + 600 * 8 + 600 * 9) + pages(16 + 600 * 6 + 600 * (3 + 70)) + pages(16 + 600 * 6 + 600 * 4);
        assert_eq!(bytes.len(), PAGE * expected, "整包是 {} 页", expected);
        assert_eq!(expected, 17, "目录三页、en 十二页、zh 两页");
        assert_eq!(pack.page(b"en").unwrap().message_count(), 600);
        let mut out = [0u8; 96];
        let n = pack.render(b"zh", leak_key(599), &[], &mut out).unwrap();
        assert_eq!(&out[..n], b"x");
    }

    // 键要有 'static 生命期：把序号写进一个常量长度的字节串里。
    fn leak_key(i: u32) -> &'static [u8] {
        Box::leak(format!("key.{i:05}").into_bytes().into_boxed_slice())
    }
}
