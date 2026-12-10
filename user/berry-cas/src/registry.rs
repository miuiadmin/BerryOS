//! 引用登记簿 v1：以块哈希为键的物理条目与引用计数，各用户的安装位，以及块池、版本视图与
//! 安装位的路径拼装。口径见 crate 头注「登记簿」一节。

use crate::merkle::HASH_LEN;
use core::str;

/// 一个名字（应用号或版本号）最长几个字节。
pub const NAME_MAX: usize = 63;

/// 一条路径最长几个字节：最长的名字放在最长的模板里也放得下。
pub const PATH_MAX: usize = 192;

/// 块池：物理块按内容哈希存在这里。
pub const CAS_ROOT: &str = "/data/pkg/cas";

/// 版本视图：每个应用每个版本一个目录。
pub const VIEW_ROOT: &str = "/app/pkg";

/// 各用户的安装位挂在下面。
pub const USER_ROOT: &str = "/data/user";

/// 登记簿与路径拼装的错。前四种是登记簿的，整笔操作报错时什么都没动。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// 登记簿满了，装不下要新开的条目。
    Full,
    /// 有一个键的引用计数已经到顶。
    CountFull,
    /// 递减一个登记簿里没有的键。
    Unknown([u8; HASH_LEN]),
    /// 递减一个引用已经是零的键：计数永不为负。
    Exhausted([u8; HASH_LEN]),
    /// 名字不合规：空的、太长、含别的字符，或者是 `.` 与 `..`。
    BadName,
    /// 输出缓冲放不下这条路径。
    NoRoom,
}

/// 名字合规：一到 [`NAME_MAX`] 个字节，只含字母、数字、点、下划线与连字符，不是 `.` 也不是 `..`。
/// 版本视图的模板里有 `@`，名字里不许有它，路径才拆得回去。
pub fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= NAME_MAX
        && name != "."
        && name != ".."
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// 一个物理条目：一块在块池里的身份，与它被多少次安装引用着。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    /// 块哈希，也就是块池里的键与叶哈希。
    pub hash: [u8; HASH_LEN],
    /// 引用计数。零表示没人用了、列进可回收清单，条目留着——再装同一块时复活，不会开出第二个物理条目。
    pub refs: u32,
}

/// 一个安装位：用户 `uid` 装了应用 `app`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserRef {
    /// 用户号。
    pub uid: u32,
    len: u8,
    name: [u8; NAME_MAX],
}

impl UserRef {
    /// 应用号。
    pub fn app(&self) -> &str {
        str::from_utf8(&self.name[..self.len as usize]).unwrap_or("")
    }
}

const NO_USER: UserRef = UserRef { uid: 0, len: 0, name: [0; NAME_MAX] };
const NO_BLOCK: Block = Block { hash: [0; HASH_LEN], refs: 0 };

/// 引用登记簿：最多 `N` 个物理条目、`U` 个安装位，定长、不分配。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Registry<const N: usize, const U: usize> {
    blocks: [Block; N],
    len: usize,
    users: [UserRef; U],
    users_len: usize,
}

/// 一组键里每个键只取头一次出现。
fn distinct<'a>(hashes: &'a [[u8; HASH_LEN]]) -> impl Iterator<Item = &'a [u8; HASH_LEN]> + 'a {
    hashes.iter().enumerate().filter(|(i, h)| !hashes[..*i].contains(*h)).map(|(_, h)| h)
}

impl<const N: usize, const U: usize> Registry<N, U> {
    /// 空的登记簿。
    pub fn new() -> Self {
        Self {
            blocks: [NO_BLOCK; N],
            len: 0,
            users: [NO_USER; U],
            users_len: 0,
        }
    }

    /// 物理条目的个数，含引用已是零、等着回收的。
    pub fn len(&self) -> usize {
        self.len
    }

    /// 一个物理条目也没有。
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 还有引用着的物理条目个数。
    pub fn in_use(&self) -> usize {
        self.blocks[..self.len].iter().filter(|b| b.refs > 0).count()
    }

    /// 一个键的引用计数；登记簿里没有这个键是 `None`。
    pub fn refs(&self, hash: &[u8; HASH_LEN]) -> Option<u32> {
        self.find(hash).map(|i| self.blocks[i].refs)
    }

    /// 第 `i` 个物理条目（次序是槽位序，回收会打乱它）。
    pub fn block(&self, i: usize) -> Option<Block> {
        self.blocks.get(i).filter(|_| i < self.len).copied()
    }

    /// 安装一组块：每个不同的键引用加一，登记簿里没有的键新开一个物理条目。返回新开了几个。
    /// 同一个键在这组里出现几次都只算一次。满员或有键的计数到顶时整笔拒，什么都没动。
    pub fn install(&mut self, hashes: &[[u8; HASH_LEN]]) -> Result<usize, Error> {
        let mut fresh = 0;
        for h in distinct(hashes) {
            match self.find(h) {
                Some(i) if self.blocks[i].refs == u32::MAX => return Err(Error::CountFull),
                Some(_) => {}
                None => fresh += 1,
            }
        }
        if self.len + fresh > N {
            return Err(Error::Full);
        }
        for h in distinct(hashes) {
            match self.find(h) {
                Some(i) => self.blocks[i].refs += 1,
                None => {
                    self.blocks[self.len] = Block { hash: *h, refs: 1 };
                    self.len += 1;
                }
            }
        }
        Ok(fresh)
    }

    /// 卸载一组块：每个不同的键引用减一。返回有几个键这一笔里归了零——它们进了可回收清单。
    /// 组里有登记簿不认识的键，或有引用已经是零的键，整笔拒，什么都没动：计数永不为负。
    pub fn uninstall(&mut self, hashes: &[[u8; HASH_LEN]]) -> Result<usize, Error> {
        for h in distinct(hashes) {
            match self.find(h) {
                None => return Err(Error::Unknown(*h)),
                Some(i) if self.blocks[i].refs == 0 => return Err(Error::Exhausted(*h)),
                Some(_) => {}
            }
        }
        let mut freed = 0;
        for h in distinct(hashes) {
            if let Some(i) = self.find(h) {
                self.blocks[i].refs -= 1;
                if self.blocks[i].refs == 0 {
                    freed += 1;
                }
            }
        }
        Ok(freed)
    }

    /// 可回收清单：引用已是零的物理条目。
    pub fn reclaimable(&self) -> impl Iterator<Item = Block> + '_ {
        self.blocks[..self.len].iter().filter(|b| b.refs == 0).copied()
    }

    /// 块池回收了一块之后调：把引用是零的那个条目摘掉。还有引用的键、没有的键都摘不掉。
    pub fn remove(&mut self, hash: &[u8; HASH_LEN]) -> bool {
        match self.find(hash) {
            Some(i) if self.blocks[i].refs == 0 => {
                self.len -= 1;
                self.blocks[i] = self.blocks[self.len];
                self.blocks[self.len] = NO_BLOCK;
                true
            }
            _ => false,
        }
    }

    /// 给用户 `uid` 登记应用 `app` 的安装位。头一次登记返回 `true`，已经登记过返回 `false`。
    /// 安装位是另一张表，不动物理条目。
    pub fn link_user(&mut self, uid: u32, app: &str) -> Result<bool, Error> {
        if !name_ok(app) {
            return Err(Error::BadName);
        }
        if self.user_slot(uid, app).is_some() {
            return Ok(false);
        }
        if self.users_len == U {
            return Err(Error::Full);
        }
        let slot = &mut self.users[self.users_len];
        *slot = UserRef { uid, len: app.len() as u8, name: [0; NAME_MAX] };
        slot.name[..app.len()].copy_from_slice(app.as_bytes());
        self.users_len += 1;
        Ok(true)
    }

    /// 撤掉用户 `uid` 对应用 `app` 的安装位。撤掉了返回 `true`，本来就没有返回 `false`。
    pub fn unlink_user(&mut self, uid: u32, app: &str) -> Result<bool, Error> {
        if !name_ok(app) {
            return Err(Error::BadName);
        }
        let Some(i) = self.user_slot(uid, app) else { return Ok(false) };
        self.users_len -= 1;
        self.users[i] = self.users[self.users_len];
        self.users[self.users_len] = NO_USER;
        Ok(true)
    }

    /// 用户 `uid` 有没有应用 `app` 的安装位。
    pub fn has_user(&self, uid: u32, app: &str) -> bool {
        self.user_slot(uid, app).is_some()
    }

    /// 登记着的安装位个数。
    pub fn users(&self) -> usize {
        self.users_len
    }

    fn find(&self, hash: &[u8; HASH_LEN]) -> Option<usize> {
        self.blocks[..self.len].iter().position(|b| b.hash == *hash)
    }

    fn user_slot(&self, uid: u32, app: &str) -> Option<usize> {
        self.users[..self.users_len].iter().position(|u| u.uid == uid && u.app() == app)
    }
}

/// 往一块定长缓冲里接字节的笔：接不下就报，已接的不算数。
struct Pen {
    buf: [u8; PATH_MAX],
    len: usize,
}

impl Pen {
    fn new() -> Self {
        Self { buf: [0; PATH_MAX], len: 0 }
    }

    fn put(&mut self, s: &[u8]) -> bool {
        if self.len + s.len() > PATH_MAX {
            return false;
        }
        self.buf[self.len..self.len + s.len()].copy_from_slice(s);
        self.len += s.len();
        true
    }

    fn hex32(&mut self, hash: &[u8; HASH_LEN]) -> bool {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for &b in hash {
            if !self.put(&[HEX[(b >> 4) as usize], HEX[(b & 0xf) as usize]]) {
                return false;
            }
        }
        true
    }

    fn dec32(&mut self, n: u32) -> bool {
        let mut digits = [b'0'; 10];
        let mut k = 10;
        let mut v = n;
        loop {
            k -= 1;
            digits[k] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        self.put(&digits[k..])
    }

    /// 写进调用方的缓冲：放不下报错，调用方的缓冲一个字节都不动。
    fn finish(self, out: &mut [u8]) -> Result<usize, Error> {
        if out.len() < self.len {
            return Err(Error::NoRoom);
        }
        out[..self.len].copy_from_slice(&self.buf[..self.len]);
        Ok(self.len)
    }
}

/// 块在块池里的路径：`/data/pkg/cas/<64 位小写十六进制>`。
pub fn cas_path(hash: &[u8; HASH_LEN], out: &mut [u8]) -> Result<usize, Error> {
    let mut p = Pen::new();
    if !p.put(CAS_ROOT.as_bytes()) || !p.put(b"/") || !p.hex32(hash) {
        return Err(Error::NoRoom);
    }
    p.finish(out)
}

/// 版本视图的路径：`/app/pkg/<应用号>@<版本号>/`。应用号与版本号都先过 [`name_ok`]。
pub fn version_view(app: &str, ver: &str, out: &mut [u8]) -> Result<usize, Error> {
    if !name_ok(app) || !name_ok(ver) {
        return Err(Error::BadName);
    }
    let mut p = Pen::new();
    if !p.put(VIEW_ROOT.as_bytes())
        || !p.put(b"/")
        || !p.put(app.as_bytes())
        || !p.put(b"@")
        || !p.put(ver.as_bytes())
        || !p.put(b"/")
    {
        return Err(Error::NoRoom);
    }
    p.finish(out)
}

/// 用户安装位的路径：`/data/user/<uid>/app/<应用号>`。
pub fn user_app(uid: u32, app: &str, out: &mut [u8]) -> Result<usize, Error> {
    if !name_ok(app) {
        return Err(Error::BadName);
    }
    let mut p = Pen::new();
    if !p.put(USER_ROOT.as_bytes()) || !p.put(b"/") || !p.dec32(uid) || !p.put(b"/app/") || !p.put(app.as_bytes()) {
        return Err(Error::NoRoom);
    }
    p.finish(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_crypto::sha512::digest256;
    use std::collections::BTreeMap;
    use std::string::String;
    use std::vec;
    use std::vec::Vec;

    fn key(i: u64) -> [u8; 32] {
        let mut b = [0u8; 32];
        b[..8].copy_from_slice(&i.to_be_bytes());
        digest256(&b)
    }

    /// 可回收清单按哈希排序后的样子：登记簿不保证槽位次序。
    fn reclaimable(r: &Registry<16, 8>) -> Vec<[u8; 32]> {
        let mut v: Vec<[u8; 32]> = r.reclaimable().map(|b| b.hash).collect();
        v.sort();
        v
    }

    /// 走一遍路径拼装，把写出来的那段当文本拿出来。
    fn path(f: impl FnOnce(&mut [u8]) -> Result<usize, Error>) -> Result<String, Error> {
        let mut out = [0u8; PATH_MAX];
        f(&mut out).map(|n| String::from_utf8(out[..n].to_vec()).expect("路径都是可见字符"))
    }

    struct Rng(u64);

    impl Rng {
        /// xorshift64*：低位花纹少，取键时不像普通 xorshift 那样转小圈。
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }

        fn below(&mut self, n: u64) -> u64 {
            (self.next() >> 32) % n
        }
    }

    #[test]
    fn two_apps_sharing_a_block_keep_one_physical_entry() {
        let (a0, a1, a2) = (key(1), key(2), key(3));
        let mut r = Registry::<16, 8>::new();
        assert!(r.is_empty());
        assert_eq!(r.install(&[a0, a1, a2]), Ok(3), "头一个应用的三块都是新的");
        assert_eq!((r.len(), r.in_use()), (3, 3));
        // 第二个应用头一块与第一个应用共享：只新开一块
        assert_eq!(r.install(&[a0, key(4)]), Ok(1), "共享的那块不再新开物理条目");
        assert_eq!((r.len(), r.in_use()), (4, 4));
        assert_eq!(r.refs(&a0), Some(2));
        assert_eq!((r.refs(&key(99)), r.block(4), r.block(3).map(|b| b.hash)), (None, None, Some(key(4))));
        // 卸载第一个应用：共享块的引用只减到一，不进可回收清单
        assert_eq!(r.uninstall(&[a0, a1, a2]), Ok(2), "归零的是 a1 与 a2");
        assert_eq!(r.refs(&a0), Some(1), "另一个应用还引用着它");
        let mut want = vec![a1, a2];
        want.sort();
        assert_eq!(reclaimable(&r), want);
        assert_eq!((r.len(), r.in_use()), (4, 2));
        // 第二个应用也卸了：共享块这才归零
        assert_eq!(r.uninstall(&[key(4), a0]), Ok(2));
        assert_eq!(r.refs(&a0), Some(0));
        let mut want = vec![a0, a1, a2, key(4)];
        want.sort();
        assert_eq!(reclaimable(&r), want);
        assert_eq!(r.in_use(), 0);
        // 块池回收：只摘得掉引用是零的；摘完登记簿空了
        assert!(r.remove(&a1) && r.remove(&a2) && r.remove(&a0) && r.remove(&key(4)));
        assert_eq!((r.len(), r.is_empty()), (0, true));
        assert_eq!(r.reclaimable().count(), 0);
    }

    #[test]
    fn a_hash_listed_twice_in_one_install_counts_once() {
        let (a0, a1) = (key(1), key(2));
        let mut r = Registry::<4, 1>::new();
        assert_eq!(r.install(&[a0, a0, a1, a0, a1]), Ok(2));
        assert_eq!((r.refs(&a0), r.refs(&a1)), (Some(1), Some(1)));
        // 卸载时同样只算一次
        assert_eq!(r.uninstall(&[a0, a0]), Ok(1));
        assert_eq!(r.refs(&a0), Some(0));
        assert_eq!(r.refs(&a1), Some(1), "同一笔里没列的键不动");
        assert_eq!(r.install(&[]), Ok(0));
        assert_eq!(r.uninstall(&[]), Ok(0));
    }

    #[test]
    fn user_links_do_not_touch_physical_entries() {
        let (a, b) = (key(1), key(2));
        let mut r = Registry::<8, 3>::new();
        r.install(&[a, b]).unwrap();
        let before = r.blocks;
        assert_eq!(r.link_user(7, "notes"), Ok(true));
        assert_eq!(r.link_user(8, "notes"), Ok(true), "另一个用户装同一个应用：只多一个安装位");
        assert_eq!(r.link_user(7, "notes"), Ok(false), "同一个用户的同一个应用重复登记，不算新的");
        assert_eq!(r.link_user(7, "calc"), Ok(true));
        assert_eq!((r.users(), r.len(), r.in_use(), r.refs(&a), r.refs(&b)), (3, 2, 2, Some(1), Some(1)));
        assert_eq!(r.blocks, before, "安装位不动物理条目");
        assert!((r.has_user(7, "notes"), r.has_user(8, "calc"), r.has_user(9, "notes")) == (true, false, false));
        assert_eq!(r.link_user(9, "extra"), Err(Error::Full), "安装位也满员");
        assert_eq!(r.unlink_user(7, "notes"), Ok(true));
        assert_eq!(r.unlink_user(7, "notes"), Ok(false), "撤过了再撤：本来就没有");
        assert_eq!(r.unlink_user(7, "nope"), Ok(false));
        assert_eq!(r.users(), 2);
        // 末位与被撤的位交换之后，表里剩下的还是那几个
        assert_eq!(r.unlink_user(8, "notes"), Ok(true));
        assert_eq!((r.users(), r.has_user(8, "notes"), r.has_user(7, "calc")), (1, false, true));
        assert_eq!(r.link_user(9, "extra"), Ok(true), "撤掉之后腾出了位置");
        assert_eq!(r.blocks, before);
    }

    #[test]
    fn negative_counts_are_refused_and_nothing_changes() {
        let (a0, a1) = (key(1), key(2));
        let mut r = Registry::<8, 2>::new();
        // 递减不认识的键
        assert_eq!(r.uninstall(&[a0]), Err(Error::Unknown(a0)));
        r.install(&[a0, a1]).unwrap();
        let before = r.blocks;
        // 一笔里有一个不认识的键：整笔拒，别的键也不动
        assert_eq!(r.uninstall(&[a0, key(9)]), Err(Error::Unknown(key(9))));
        assert_eq!(r.blocks, before);
        assert_eq!((r.refs(&a0), r.refs(&a1)), (Some(1), Some(1)));
        // 减到零之后不能再减：计数永不为负
        assert_eq!(r.uninstall(&[a0]), Ok(1));
        assert_eq!(r.uninstall(&[a0]), Err(Error::Exhausted(a0)));
        assert_eq!(r.refs(&a0), Some(0), "归零的条目留着，列在可回收清单里");
        assert_eq!(r.uninstall(&[a0, a1]), Err(Error::Exhausted(a0)));
        assert_eq!(r.refs(&a1), Some(1));
        // 引用是零的条目摘不掉之前先看：还有引用的摘不掉
        assert!(!r.remove(&a1));
        assert_eq!(r.refs(&a1), Some(1));
        // 再装同一块：条目复活，不新开物理条目
        assert_eq!(r.install(&[a0]), Ok(0));
        assert_eq!((r.refs(&a0), r.len(), r.in_use()), (Some(1), 2, 2));
        assert_eq!(r.reclaimable().count(), 0);
        // 摘掉之后就成了不认识的键
        assert_eq!(r.uninstall(&[a0]), Ok(1));
        assert!(r.remove(&a0));
        assert_eq!(r.uninstall(&[a0]), Err(Error::Unknown(a0)));
        assert_eq!(r.refs(&a0), None);
    }

    #[test]
    fn a_full_registry_refuses_the_whole_batch_and_recovers_after_reclaim() {
        let (a0, a1, a2) = (key(1), key(2), key(3));
        let mut r = Registry::<3, 1>::new();
        assert_eq!(r.install(&[a0, a1, a2]), Ok(3));
        assert_eq!(r.install(&[a0, a2]), Ok(0), "不加新条目的安装不受满员影响");
        let before = r.blocks;
        assert_eq!(r.install(&[key(5), key(6)]), Err(Error::Full));
        assert_eq!(r.blocks, before, "整笔拒：一个都没记");
        assert_eq!(r.install(&[key(5)]), Err(Error::Full));
        // 归零的条目还占着位置；摘掉一个才腾得出
        assert_eq!(r.uninstall(&[a1]), Ok(1));
        assert_eq!(r.install(&[key(5)]), Err(Error::Full));
        assert!(r.remove(&a1));
        assert_eq!(r.install(&[key(5)]), Ok(1));
        assert_eq!(r.refs(&key(5)), Some(1));
        // 计数到顶的键也拒
        let mut r = Registry::<4, 1>::new();
        r.install(&[a0, a1]).unwrap();
        r.blocks[r.find(&a0).unwrap()].refs = u32::MAX;
        let before = r.blocks;
        assert_eq!(r.install(&[a1, a0]), Err(Error::CountFull));
        assert_eq!(r.blocks, before, "整笔拒：同笔的 a1 也没有加");
        assert_eq!(r.uninstall(&[a0]), Ok(0));
        assert_eq!(r.refs(&a0), Some(u32::MAX - 1));
    }

    #[test]
    fn paths_are_built_in_one_place() {
        let mut hash = [0u8; 32];
        hash[0] = 0xde;
        hash[1] = 0xad;
        hash[31] = 0x0f;
        assert_eq!(
            path(|o| cas_path(&hash, o)),
            Ok(format!("/data/pkg/cas/dead{}0f", "0".repeat(58)))
        );
        assert_eq!(path(|o| cas_path(&[0; 32], o)), Ok(format!("/data/pkg/cas/{}", "0".repeat(64))));
        assert_eq!(path(|o| cas_path(&[0xff; 32], o)), Ok(format!("/data/pkg/cas/{}", "f".repeat(64))));
        assert_eq!(path(|o| version_view("notes", "1.2", o)), Ok("/app/pkg/notes@1.2/".to_string()));
        assert_eq!(path(|o| version_view("a.b-c_d", "v10-x.2", o)), Ok("/app/pkg/a.b-c_d@v10-x.2/".to_string()));
        assert_eq!(path(|o| user_app(7, "notes", o)), Ok("/data/user/7/app/notes".to_string()));
        assert_eq!(path(|o| user_app(0, "n", o)), Ok("/data/user/0/app/n".to_string()));
        assert_eq!(path(|o| user_app(u32::MAX, "n", o)), Ok(format!("/data/user/{}/app/n", u32::MAX)));
        // 最长的名字、最大的用户号也放得下
        let long = "a".repeat(NAME_MAX);
        assert_eq!(path(|o| version_view(&long, &long, o)), Ok(format!("/app/pkg/{long}@{long}/")));
        assert_eq!(path(|o| user_app(u32::MAX, &long, o)), Ok(format!("/data/user/{}/app/{long}", u32::MAX)));
        // 放不下：报错，调用方的缓冲一个字节都不动
        let mut out = [0xffu8; 20];
        assert_eq!(cas_path(&hash, &mut out), Err(Error::NoRoom));
        assert_eq!(out, [0xff; 20]);
        let mut out = [0xffu8; 18];
        assert_eq!(version_view("notes", "1.2", &mut out), Err(Error::NoRoom), "差一个字节也不行");
        assert_eq!(out, [0xff; 18]);
        let mut out = [0u8; 19];
        assert_eq!(version_view("notes", "1.2", &mut out), Ok(19));
        assert_eq!(out[18], b'/');
        assert_eq!(out[0], b'/');
    }

    #[test]
    fn bad_names_are_refused_by_paths_and_links() {
        for bad in ["", ".", "..", "a/b", "a@b", "notes@", "a b", "中文", "a\\b"] {
            assert!(!name_ok(bad), "{bad:?}");
        }
        let too_long = "a".repeat(NAME_MAX + 1);
        assert!(!name_ok(&too_long));
        for bad in ["", ".", "..", "a/b", "a@b", "a b", "中文", &too_long[..]] {
            assert_eq!(path(|o| version_view(bad, "1", o)), Err(Error::BadName), "{bad:?} 当应用号");
            assert_eq!(path(|o| version_view("ok", bad, o)), Err(Error::BadName), "{bad:?} 当版本号");
            assert_eq!(path(|o| user_app(1, bad, o)), Err(Error::BadName), "{bad:?} 当应用号");
            let mut r = Registry::<2, 2>::new();
            assert_eq!(r.link_user(1, bad), Err(Error::BadName));
            assert_eq!(r.unlink_user(1, bad), Err(Error::BadName));
            assert!(!r.has_user(1, bad));
        }
        for good in ["a", "0", "a.b", "a_b", "a-b", "A1", ".a", &"a".repeat(NAME_MAX)[..]] {
            assert!(name_ok(good), "{good:?}");
        }
    }

    #[test]
    fn the_registry_matches_a_map_model_under_random_operations() {
        for seed in 1..=40u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
            let mut r = Registry::<12, 4>::new();
            // 模型是一张普通的计数表：键到引用数；归零的键留在表里，摘掉才走
            let mut model: BTreeMap<[u8; 32], u32> = BTreeMap::new();
            let keys: Vec<[u8; 32]> = (0..8).map(key).collect();
            for step in 0..500 {
                let n = rng.below(6) as usize;
                let list: Vec<[u8; 32]> = (0..n).map(|_| keys[rng.below(8) as usize]).collect();
                // 模型自己去重，不借被测的 distinct
                let mut uniq: Vec<[u8; 32]> = Vec::new();
                for h in &list {
                    if !uniq.contains(h) {
                        uniq.push(*h);
                    }
                }
                let roll = rng.below(100);
                if roll < 55 {
                    let fresh = uniq.iter().filter(|h| !model.contains_key(*h)).count();
                    let want = if model.len() + fresh > 12 { Err(Error::Full) } else { Ok(fresh) };
                    assert_eq!(r.install(&list), want, "种子 {seed} 第 {step} 步：安装");
                    if want.is_ok() {
                        for h in uniq {
                            *model.entry(h).or_insert(0) += 1;
                        }
                    }
                } else if roll < 90 {
                    let bad = uniq.iter().find_map(|h| match model.get(h) {
                        None => Some(Error::Unknown(*h)),
                        Some(0) => Some(Error::Exhausted(*h)),
                        Some(_) => None,
                    });
                    let want = match bad {
                        Some(e) => Err(e),
                        None => Ok(uniq.iter().filter(|h| model[*h] == 1).count()),
                    };
                    assert_eq!(r.uninstall(&list), want, "种子 {seed} 第 {step} 步：卸载");
                    if want.is_ok() {
                        for h in uniq {
                            let left = model[&h] - 1;
                            model.insert(h, left);
                        }
                    }
                } else {
                    let dead: Vec<[u8; 32]> = model.iter().filter(|(_, v)| **v == 0).map(|(k, _)| *k).collect();
                    let target = if dead.is_empty() { keys[rng.below(8) as usize] } else { dead[rng.below(dead.len() as u64) as usize] };
                    let gone = model.get(&target) == Some(&0);
                    assert_eq!(r.remove(&target), gone, "种子 {seed} 第 {step} 步：摘 {target:?}");
                    if gone {
                        model.remove(&target);
                    }
                }
                // 每一步之后，整张表与模型逐键相同
                assert_eq!(r.len(), model.len(), "种子 {seed} 第 {step} 步：条目数");
                assert_eq!(r.in_use(), model.values().filter(|v| **v > 0).count(), "种子 {seed} 第 {step} 步：在用数");
                for k in &keys {
                    assert_eq!(r.refs(k), model.get(k).copied(), "种子 {seed} 第 {step} 步：{k:?} 的引用");
                }
                let mut got: Vec<([u8; 32], u32)> = (0..r.len()).filter_map(|i| r.block(i)).map(|b| (b.hash, b.refs)).collect();
                got.sort();
                let mut want: Vec<([u8; 32], u32)> = model.iter().map(|(k, v)| (*k, *v)).collect();
                want.sort();
                assert_eq!(got, want, "种子 {seed} 第 {step} 步：整张表");
                let mut got: Vec<[u8; 32]> = r.reclaimable().map(|b| b.hash).collect();
                got.sort();
                let mut want: Vec<[u8; 32]> = model.iter().filter(|(_, v)| **v == 0).map(|(k, _)| *k).collect();
                want.sort();
                assert_eq!(got, want, "种子 {seed} 第 {step} 步：可回收清单");
            }
        }
    }

    #[test]
    fn odd_inputs_never_panic() {
        let (a0, a1) = (key(1), key(2));
        // 零容量的登记簿：什么都装不进，但不出事
        let mut z = Registry::<0, 0>::new();
        assert_eq!((z.len(), z.is_empty(), z.in_use(), z.users()), (0, true, 0, 0));
        assert_eq!(z.install(&[]), Ok(0));
        assert_eq!(z.install(&[a0]), Err(Error::Full));
        assert_eq!(z.uninstall(&[]), Ok(0));
        assert_eq!(z.uninstall(&[a0]), Err(Error::Unknown(a0)));
        assert_eq!((z.refs(&a0), z.block(0), z.remove(&a0)), (None, None, false));
        assert_eq!(z.reclaimable().count(), 0);
        assert_eq!(z.link_user(0, "a"), Err(Error::Full));
        assert_eq!(z.link_user(0, ""), Err(Error::BadName));
        assert_eq!(z.unlink_user(0, "a"), Ok(false));
        // 很长的一组重复键
        let many = vec![a0; 200];
        let mut r = Registry::<2, 1>::new();
        assert_eq!(r.install(&many), Ok(1));
        assert_eq!(r.refs(&a0), Some(1));
        assert_eq!(r.uninstall(&many), Ok(1));
        // 各种边角：空名、全零与全 0xff 的键、最大的用户号
        let mut r = Registry::<4, 2>::new();
        for h in [[0u8; 32], [0xff; 32], a0, a1] {
            assert_eq!(r.install(&[h, h]), Ok(1));
        }
        assert_eq!(r.len(), 4);
        assert_eq!(r.link_user(u32::MAX, "app"), Ok(true));
        assert!(r.has_user(u32::MAX, "app"));
        assert_eq!(r.unlink_user(u32::MAX, "app"), Ok(true));
        let mut out = [0u8; 8];
        assert_eq!(cas_path(&[0; 32], &mut out), Err(Error::NoRoom));
        assert_eq!(version_view("", "", &mut out), Err(Error::BadName));
    }
}
