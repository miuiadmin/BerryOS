//! 入库快照的读法：USTAR 形的 tar，只用标准 512 字节头——不解释 pax 与 GNU 的扩展头，遇到
//! 就跳过（快照由 `tools/snap-tzdb.py` 用 Python 标准库的 USTAR 形写出，路径都在 100 字节内，
//! 没有扩展头）。校验和与属主一类字段不读。

use core::ops::Range;

use super::{BakeError, BakeResult};

const BLOCK: usize = 512;

/// 一份 tar 的只读视图。
pub struct Tar<'a> {
    data: &'a [u8],
}

impl<'a> Tar<'a> {
    /// 长度不是 512 的整倍数即拒。
    pub fn new(data: &'a [u8]) -> BakeResult<Tar<'a>> {
        if data.len() % BLOCK != 0 {
            return Err(BakeError::Tar);
        }
        Ok(Tar { data })
    }

    /// 逐个普通文件成员：(成员名, 内容)。别的类型（目录、扩展头）跳过。
    pub fn entries(&self) -> Entries<'a> {
        Entries { data: self.data, pos: 0, done: false }
    }
}

/// 成员迭代器。走到尾没见到收尾的零块、头部或长度坏了，都会在那一项上报错并结束。
pub struct Entries<'a> {
    data: &'a [u8],
    pos: usize,
    done: bool,
}

/// 头部一段到第一个 NUL 的字节。
fn field<'a>(block: &'a [u8], range: Range<usize>) -> &'a [u8] {
    let f = &block[range];
    let end = f.iter().position(|&b| b == 0).unwrap_or(f.len());
    &f[..end]
}

/// 八进制的长度字段。
fn octal(block: &[u8]) -> BakeResult<usize> {
    let s = field(block, 124..136);
    if s.is_empty() {
        return Err(BakeError::Tar);
    }
    s.iter().try_fold(0usize, |acc, &b| {
        if !(b'0'..=b'7').contains(&b) || acc > (usize::MAX - 7) / 8 {
            Err(BakeError::Tar)
        } else {
            Ok(acc * 8 + (b - b'0') as usize)
        }
    })
}

impl<'a> Iterator for Entries<'a> {
    type Item = BakeResult<(Vec<u8>, &'a [u8])>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.done {
                return None;
            }
            let fail = |s: &mut Self, e: BakeError| {
                s.done = true;
                Some(Err(e))
            };
            let Some(block) = self.data.get(self.pos..self.pos + BLOCK) else {
                return fail(self, BakeError::Tar);
            };
            if block.iter().all(|&b| b == 0) {
                self.done = true;
                return None;
            }
            let size = match octal(block) {
                Ok(s) => s,
                Err(e) => return fail(self, e),
            };
            let Some(end) = self.pos.checked_add(BLOCK).and_then(|s| s.checked_add(size)).filter(|&e| e <= self.data.len())
            else {
                return fail(self, BakeError::Tar);
            };
            let start = self.pos + BLOCK;
            self.pos += BLOCK + size.div_ceil(BLOCK) * BLOCK;
            if block[156] != b'0' && block[156] != 0 {
                continue;
            }
            let mut name = Vec::new();
            let prefix = field(block, 345..500);
            if !prefix.is_empty() {
                name.extend_from_slice(prefix);
                name.push(b'/');
            }
            name.extend_from_slice(field(block, 0..100));
            if name.is_empty() {
                return fail(self, BakeError::Tar);
            }
            return Some(Ok((name, &self.data[start..end])));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 手拼一份两个成员的 tar：内容不占整块时读出来仍是准确的一段；收尾的零块结束迭代。
    #[test]
    fn reads_members_and_stops_at_zero_blocks() {
        let mut tar = Vec::new();
        let mut push = |name: &str, data: &[u8]| {
            let mut h = [0u8; BLOCK];
            h[..name.len()].copy_from_slice(name.as_bytes());
            h[156] = b'0';
            let oct = format!("{:011o}\0", data.len());
            h[124..124 + oct.len()].copy_from_slice(oct.as_bytes());
            tar.extend_from_slice(&h);
            tar.extend_from_slice(data);
            while tar.len() % BLOCK != 0 {
                tar.push(0);
            }
        };
        push("a/one", b"hello");
        push("two", b"");
        tar.extend_from_slice(&[0u8; BLOCK * 2]);
        let got: Vec<(Vec<u8>, &[u8])> = Tar::new(&tar).unwrap().entries().map(|e| e.unwrap()).collect();
        assert_eq!(
            got,
            vec![(b"a/one".to_vec(), &b"hello"[..]), (b"two".to_vec(), &b""[..])]
        );
        // 长度不是整块、成员越界（把长度改大）都拒。
        assert_eq!(Tar::new(&tar[..BLOCK + 1]).err(), Some(BakeError::Tar));
        let mut bad = tar.clone();
        bad[124..136].copy_from_slice(b"00000077777\0");
        assert_eq!(Tar::new(&bad).unwrap().entries().next(), Some(Err(BakeError::Tar)));
        // 没有收尾块（连一个零块都没有）：读完成员后在下一项上报错，再往后是空。
        let mut truncated = tar.clone();
        truncated.truncate(BLOCK * 3);
        let mut it = Tar::new(&truncated).unwrap().entries();
        assert!(it.next().unwrap().is_ok());
        assert!(it.next().unwrap().is_ok());
        assert_eq!(it.next(), Some(Err(BakeError::Tar)));
        assert_eq!(it.next(), None);
    }
}
