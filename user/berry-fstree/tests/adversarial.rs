//! berry-fstree 对抗边界测试（2026-12-07 P0 急单 URG-20261207-052459-9231bc）。
//!
//! 目录树路径遍历的安全边界：**协议面判非法的路径，在树里任何一面都不可达**
//! （模块头注的契约：「非法输入按段找不到处理，不可达即 NOENT 族」）。内联
//! 单测只走合法路径；这边专打非法形——空路径、前导 / 尾随 / 连续 NUL、极值
//! 偏移与尺寸、零容量缓冲，外加随机路径过全部操作面的不卡列性质。只走公开
//! API，期望值按契约手写。

use berry_fsproto::{
    DirPage, CHUNK, DIR_COUNT_MAX, DIR_PAGE_MAX, DIR_PAGE_MAX_CNT, FILE_COUNT_MAX, LIST_MAX,
    NAME_MAX, PATH_DEPTH_MAX, ST_BAD, ST_EXISTS, ST_FULL, ST_NOEMPTY, ST_NOENT, ST_OK, TYPE_DIR,
    TYPE_FILE,
};
use berry_fstree::{ReadDirRes, ReadRes, StatRes, Tree, RAM_FILE_SIZE_MAX};

/// 确定性伪随机（splitmix64）。
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn win(r: ReadRes) -> Vec<u8> {
    match r {
        ReadRes::Win(s, _) => s.to_vec(),
        other => panic!("非 Win：{other:?}"),
    }
}

fn new_page() -> ([u8; DIR_PAGE_MAX], [u8; DIR_PAGE_MAX_CNT]) {
    ([0u8; DIR_PAGE_MAX], [0u8; DIR_PAGE_MAX_CNT])
}

/// 一页里的 (子名, 是否目录)。
fn names_of(page: &DirPage) -> Vec<(Vec<u8>, bool)> {
    let names = page.names();
    let mut pos = 0usize;
    let mut got = Vec::new();
    for &ty in page.types() {
        let end = names[pos..].iter().position(|&b| b == 0).map_or(names.len(), |o| pos + o);
        got.push((names[pos..end].to_vec(), ty == TYPE_DIR));
        pos = (end + 1).min(names.len());
    }
    got
}

/// 分页走完一个目录（根用 `list_root_page`，其余用 `readdir_page`）。
/// more=true 的页至少进一项——否则客户端在同一起点空转。
fn list_all(t: &Tree, dir: &[u8]) -> Vec<(Vec<u8>, bool)> {
    let mut kids = Vec::new();
    let mut start = 0usize;
    for page_no in 0..64usize {
        let (mut nb, mut tb) = new_page();
        let mut page = DirPage::new(&mut nb, &mut tb);
        let more = if dir.is_empty() {
            let (k, more) = t.list_root_page(&mut page, start);
            assert_eq!(k, page.count(), "写入项数与页里的项数一致");
            more
        } else {
            match t.readdir_page(dir, &mut page, start) {
                ReadDirRes::Page { more } => more,
                other => panic!("列目录 {dir:?} 不是页：{other:?}"),
            }
        };
        kids.extend(names_of(&page));
        if !more {
            return kids;
        }
        assert!(page.count() > 0, "目录 {dir:?} 自第 {start} 项起卡住：报还有项、一项都没进页");
        start += page.count();
        assert!(page_no < 63, "目录 {dir:?} 的分页不收敛");
    }
    unreachable!()
}

/// 整棵树走一遍，回节点数：列出来的名都非空，按它去 STAT 查得到同型的节点。
fn check_tree(t: &Tree) -> usize {
    fn walk(t: &Tree, dir: &[u8], depth: usize) -> usize {
        assert!(depth <= DIR_COUNT_MAX, "目录嵌套深过目录数帽");
        let mut n = 0usize;
        for (name, is_dir) in list_all(t, dir) {
            assert!(!name.is_empty(), "目录 {dir:?} 里有无名节点");
            let mut path = dir.to_vec();
            if !path.is_empty() {
                path.push(0);
            }
            path.extend_from_slice(&name);
            match t.stat(&path) {
                StatRes::Ok(ty, _) => assert_eq!(ty == TYPE_DIR, is_dir, "列出来的类型与 STAT 不符：{path:?}"),
                StatRes::Noent => panic!("列得出却查不到：{path:?}"),
            }
            n += 1;
            if is_dir {
                n += walk(t, &path, depth + 1);
            }
        }
        n
    }
    walk(t, b"", 0)
}

/// 协议面拒的八种路径形：建、删、查每一面都是 NOENT 族，树一字不动。
#[test]
fn illegal_paths_are_unreachable_for_every_operation() {
    let illegal: [&[u8]; 8] = [b"", b"\0", b"\0a", b"a\0", b"\0\0", b"a\0\0", b"a\0\0b", b"\0a\0b"];
    let (mut nb, mut tb) = new_page();
    let mut t = Tree::new();
    for p in illegal {
        assert_eq!(t.put(p, 0, b"x"), ST_NOENT, "put {p:?}");
        assert_eq!(t.trunc(p, 4), ST_NOENT, "trunc {p:?}");
        assert_eq!(t.mkdir(p), ST_NOENT, "mkdir {p:?}");
        assert_eq!(t.unlink(p), ST_NOENT, "unlink {p:?}");
        assert_eq!(t.stat(p), StatRes::Noent, "stat {p:?}");
        assert!(matches!(t.read(p, 0), ReadRes::Miss), "read {p:?}");
        let mut page = DirPage::new(&mut nb, &mut tb);
        assert!(matches!(t.readdir_page(p, &mut page, 0), ReadDirRes::Noent), "readdir {p:?}");
    }
    assert_eq!(t.root_len(), 0, "非法路径建不出根节点");
    assert!(list_all(&t, b"").is_empty());
    // 目录 a 在了以后，空末段 "a\0" 同样不可达——此前它建成 a 里的无名节点，
    // a 的 READDIR 从此卡在这一项上（页装不进空名、却报还有项）。
    assert_eq!(t.mkdir(b"a"), ST_OK);
    for p in [b"a\0".as_slice(), b"a\0\0", b"\0a\0b"] {
        assert_eq!(t.put(p, 0, b"x"), ST_NOENT, "put {p:?}");
        assert_eq!(t.trunc(p, 4), ST_NOENT, "trunc {p:?}");
        assert_eq!(t.mkdir(p), ST_NOENT, "mkdir {p:?}");
        assert_eq!(t.unlink(p), ST_NOENT, "unlink {p:?}");
    }
    assert!(list_all(&t, b"a").is_empty(), "a 里不该有无名节点");
}

/// 前导 NUL 不是根名的别名：此前 "\0a" 在写面与删面被当成根相对路径 "a"
/// （写得进、读不出、删得掉），读面却按两段 ["", "a"] 找不到。
#[test]
fn leading_nul_path_is_not_an_alias_of_a_root_name() {
    let mut t = Tree::new();
    assert_eq!(t.put(b"a", 0, b"old"), ST_OK);
    assert_eq!(t.mkdir(b"d"), ST_OK);
    assert_eq!(t.put(b"\0a", 0, b"NEW!"), ST_NOENT);
    assert_eq!(t.trunc(b"\0a", 9), ST_NOENT);
    assert_eq!(t.unlink(b"\0a"), ST_NOENT);
    assert_eq!(t.mkdir(b"\0d"), ST_NOENT, "不是「已存在」——这条路径不可达");
    assert_eq!(t.mkdir(b"\0e"), ST_NOENT, "别名面建不出 e");
    assert_eq!(win(t.read(b"a", 0)), b"old");
    assert_eq!(t.stat(b"a"), StatRes::Ok(TYPE_FILE, 3));
    assert!(matches!(t.read(b"\0a", 0), ReadRes::Miss));
    assert_eq!(t.stat(b"e"), StatRes::Noent);
    assert_eq!(t.stat(b"d"), StatRes::Ok(TYPE_DIR, 0));
    let names = list_all(&t, b"").into_iter().map(|(n, _)| n).collect::<Vec<_>>();
    assert_eq!(names, vec![b"a".to_vec(), b"d".to_vec()]);
}

/// 极值偏移与尺寸、零容量缓冲：不出事，越帽报 FULL 且不留节点，放不下的字节不碰。
#[test]
fn size_and_buffer_bounds_never_panic() {
    let cap = RAM_FILE_SIZE_MAX as u32;
    let mut t = Tree::new();
    assert_eq!(t.put(b"a", u32::MAX, b"x"), ST_FULL);
    assert_eq!(t.put(b"a", u32::MAX, &[]), ST_FULL);
    assert_eq!(t.trunc(b"a", u32::MAX), ST_FULL);
    assert_eq!(t.root_len(), 0, "越帽的写不留节点");
    // 空写落在帽位：按 PUT 语义零填充扩到帽（v1 既定形）；再多一字节即 FULL。
    assert_eq!(t.put(b"a", cap, b""), ST_OK);
    assert_eq!(t.stat(b"a"), StatRes::Ok(TYPE_FILE, cap));
    assert_eq!(t.put(b"a", cap - 4, b"abcde"), ST_FULL);
    assert_eq!(t.stat(b"a"), StatRes::Ok(TYPE_FILE, cap));
    assert_eq!(win(t.read(b"a", u32::MAX)), Vec::<u8>::new());
    assert_eq!(win(t.read(b"a", cap)), Vec::<u8>::new());
    let (mut nb, mut tb) = new_page();
    let mut page = DirPage::new(&mut nb, &mut tb);
    assert!(matches!(t.readdir_page(b"a", &mut page, usize::MAX), ReadDirRes::NotDir));
    assert_eq!(t.mkdir(b"d"), ST_OK);
    assert!(matches!(t.readdir_page(b"d", &mut page, usize::MAX), ReadDirRes::Page { more: false }));
    assert_eq!((page.count(), t.list_root_page(&mut page, usize::MAX)), (0, (0, false)));
    // v1 LIST 面：缓冲给多小都只写进放得下的整项，其余字节不动。
    let mut full = vec![0xEEu8; 64];
    let n = t.list_root(&mut full);
    assert_eq!(&full[..n], b"a d");
    for len in 0..=3usize {
        let mut buf = vec![0xEEu8; len];
        let n = t.list_root(&mut buf);
        assert!(n <= len && n <= LIST_MAX);
        assert!(buf[n..].iter().all(|&b| b == 0xEE), "len={len}");
    }
    // 零容量页：一项也进不了、如实报 more。
    let (mut znb, mut ztb): ([u8; 0], [u8; 0]) = ([], []);
    let mut empty = DirPage::new(&mut znb, &mut ztb);
    assert_eq!(t.list_root_page(&mut empty, 0), (0, true));
    assert!(matches!(t.readdir_page(b"d", &mut empty, 0), ReadDirRes::Page { more: false }));
}

/// 协议合法的极值都走得到、列得完：满长的 48 字节名（8 层深）、带空格与斜杠的
/// 名字（RAM 层任意名）、目录数帽与文件数帽的边界。
#[test]
fn protocol_legal_extremes_are_reachable_and_listable() {
    let name = |c: u8| [c; NAME_MAX];
    let mut t = Tree::new();
    // 8 层深：7 层目录 + 第 8 层文件，段长都是 NAME_MAX。
    let mut path = Vec::new();
    for d in 0..PATH_DEPTH_MAX - 1 {
        if !path.is_empty() {
            path.push(0);
        }
        path.extend_from_slice(&name(b'a' + d as u8));
        assert_eq!(t.mkdir(&path), ST_OK, "深 {d}");
    }
    path.push(0);
    path.extend_from_slice(&name(b'Z'));
    assert_eq!(t.put(&path, 0, b"leaf"), ST_OK);
    assert_eq!(t.stat(&path), StatRes::Ok(TYPE_FILE, 4));
    // 同层的兄弟目录；它下面再放一个文件是第 9 段——协议帽外，本库不重检，树容得下。
    let mut deeper = path.clone();
    let first_of_last = deeper.len() - NAME_MAX;
    deeper[first_of_last] = b'Y';
    assert_eq!(t.mkdir(&deeper), ST_OK);
    let mut leaf2 = deeper.clone();
    leaf2.push(0);
    leaf2.extend_from_slice(&name(b'0' + 2));
    assert_eq!(t.put(&leaf2, 0, b"x"), ST_OK);
    assert_eq!(check_tree(&t), PATH_DEPTH_MAX + 2); // 7 + 1 个目录、2 个文件
    // 根下带空格与斜杠的名：READDIR 按 NUL 连接，原样进页。
    assert_eq!(t.put(b"a b/c", 0, b"x"), ST_OK);
    assert_eq!(t.put(b".hidden", 0, b"x"), ST_OK);
    let root = list_all(&t, b"");
    assert!(root.contains(&(b"a b/c".to_vec(), false)));
    assert!(root.contains(&(b".hidden".to_vec(), false)));

    // 目录数帽与文件数帽：各建到帽，再多一个报 FULL；数量与帽逐个对上。
    let mut t = Tree::new();
    for i in 0..FILE_COUNT_MAX as u8 {
        assert_eq!(t.put(&[b'f', b'0' + i], 0, b"x"), ST_OK);
    }
    assert_eq!(t.put(b"fx", 0, b"x"), ST_FULL);
    assert_eq!(t.trunc(b"fx", 1), ST_FULL);
    for i in 0..DIR_COUNT_MAX as u8 {
        assert_eq!(t.mkdir(&[b'd', b'0' + i]), ST_OK);
    }
    assert_eq!(t.mkdir(b"dx"), ST_FULL);
    assert_eq!(check_tree(&t), FILE_COUNT_MAX + DIR_COUNT_MAX);
    // 文件帽满时往目录里建文件照旧 FULL（全局计数）；腾一个槽才建得进。
    let inner = [b'd', b'0', 0, b'x'];
    assert_eq!(t.put(&inner, 0, b"x"), ST_FULL);
    assert_eq!(t.unlink(b"f0"), ST_OK);
    assert_eq!(t.put(&inner, 0, b"x"), ST_OK);
    assert_eq!(t.unlink(b"d0"), ST_NOEMPTY, "非空目录删不掉");
    // 类型冲突面不因帽满而变：文件 op 打目录照旧 BAD。
    assert_eq!(t.put(b"d1", 0, b"x"), ST_BAD);
    assert_eq!(t.trunc(b"d1", 1), ST_BAD);
    assert!(matches!(t.read(b"d1", 0), ReadRes::IsDir));
    assert_eq!(check_tree(&t), FILE_COUNT_MAX + DIR_COUNT_MAX);
}

/// 随机路径（三成是协议面拒的非法形）过全部操作面：不 panic；每一轮后整棵树
/// 都走得完、列得出、查得到——无名节点会让所在目录的 READDIR 永远卡住。
#[test]
fn random_operations_keep_every_listing_walkable() {
    let alphabet = [b'a', b'b', b'c', b'1', b'2', b'.', b'-', b' ', b'/'];
    let mut rng = Rng(0xF57EE);
    let mut t = Tree::new();
    for step in 0..8000u32 {
        let mut path = Vec::new();
        for s in 0..rng.below(4) {
            if s > 0 {
                path.push(0);
            }
            let len = match rng.below(8) {
                0 => 0,
                k @ 1..=4 => 1 + rng.below(k) as usize,
                _ => rng.below(20) as usize,
            };
            for _ in 0..len {
                path.push(alphabet[rng.below(alphabet.len() as u64) as usize]);
            }
        }
        let data = vec![0x5au8; rng.below(40) as usize];
        match rng.below(7) {
            0 => {
                t.put(&path, rng.below(20_000) as u32, &data);
            }
            1 => {
                t.trunc(&path, rng.below(20_000) as u32);
            }
            2 => {
                t.mkdir(&path);
            }
            3 => {
                t.unlink(&path);
            }
            4 => {
                t.read(&path, rng.below(70_000) as u32);
            }
            5 => {
                t.stat(&path);
            }
            _ => {
                let (mut nb, mut tb) = new_page();
                let mut page = DirPage::new(&mut nb, &mut tb);
                t.readdir_page(&path, &mut page, rng.below(40) as usize);
            }
        }
        if step % 40 == 39 {
            let mut buf = [0u8; LIST_MAX];
            let n = t.list_root(&mut buf);
            assert!(n <= LIST_MAX);
            check_tree(&t);
        }
    }
    assert!(t.root_len() > 0, "随机操作得真建出东西，否则上面的断言是空话");
}

/// 独立参考模型对账：6 种子 × 300 步（1800 步）随机执行 put / trunc / mkdir / unlink
/// （含超尺寸帽、超文件数帽 9、超目录数帽 17、撞类型、缺父、非法路径、删后槽复用），
/// 每步核对返回状态码、全部文件内容（经 CHUNK 分片 read 链拼回）、全部目录项的精确
/// 插入序与跨页/越尾分页、root_names/root_len 与 v1 list_root 截断渲染。
#[test]
fn random_operations_match_independent_tree_model() {
    use std::collections::BTreeMap;

    #[derive(Clone, PartialEq, Eq, Debug)]
    enum MNode {
        File(Vec<u8>),
        /// 子名列表按精确插入序保存。
        Dir(Vec<Vec<u8>>),
    }

    struct Model {
        /// 路径（空 Vec = 根）→ 节点。
        nodes: BTreeMap<Vec<Vec<u8>>, MNode>,
    }

    impl Model {
        fn new() -> Self {
            let mut nodes = BTreeMap::new();
            nodes.insert(Vec::new(), MNode::Dir(Vec::new()));
            Model { nodes }
        }

        fn file_count(&self) -> usize {
            self.nodes.values().filter(|n| matches!(n, MNode::File(_))).count()
        }

        fn dir_count(&self) -> usize {
            // 全局目录数不含根。
            self.nodes
                .iter()
                .filter(|(p, n)| !p.is_empty() && matches!(n, MNode::Dir(_)))
                .count()
        }

        fn parse(wire: &[u8]) -> Option<Vec<Vec<u8>>> {
            // 对齐模块头注三道硬界（非空、无前导 NUL、末段非空）；连续 NUL（空中间段）
            // 留给父目录查表自然报 ST_NOENT（文件数帽满时帽检先于父解析报 ST_FULL）。
            if wire.is_empty() || wire[0] == 0 || wire.last() == Some(&0) {
                return None;
            }
            Some(wire.split(|&b| b == 0).map(|s| s.to_vec()).collect())
        }

        fn put(&mut self, wire: &[u8], off: u32, data: &[u8]) -> u8 {
            let off = off as usize;
            let end = off + data.len();
            if end > RAM_FILE_SIZE_MAX {
                return ST_FULL;
            }
            let Some(segs) = Self::parse(wire) else {
                return ST_NOENT;
            };
            if let Some(node) = self.nodes.get_mut(&segs) {
                return match node {
                    MNode::File(c) => {
                        if end > c.len() {
                            c.resize(end, 0);
                        }
                        c[off..end].copy_from_slice(data);
                        ST_OK
                    }
                    MNode::Dir(_) => ST_BAD,
                };
            }
            if self.file_count() >= FILE_COUNT_MAX {
                return ST_FULL;
            }
            let parent = segs[..segs.len() - 1].to_vec();
            let last = segs.last().unwrap().clone();
            match self.nodes.get_mut(&parent) {
                Some(MNode::Dir(kids)) => kids.push(last),
                _ => return ST_NOENT,
            }
            let mut c = vec![0u8; end];
            c[off..end].copy_from_slice(data);
            self.nodes.insert(segs, MNode::File(c));
            ST_OK
        }

        fn trunc(&mut self, wire: &[u8], size: u32) -> u8 {
            let size = size as usize;
            if size > RAM_FILE_SIZE_MAX {
                return ST_FULL;
            }
            let Some(segs) = Self::parse(wire) else {
                return ST_NOENT;
            };
            if let Some(node) = self.nodes.get_mut(&segs) {
                return match node {
                    MNode::File(c) => {
                        c.resize(size, 0);
                        ST_OK
                    }
                    MNode::Dir(_) => ST_BAD,
                };
            }
            if self.file_count() >= FILE_COUNT_MAX {
                return ST_FULL;
            }
            let parent = segs[..segs.len() - 1].to_vec();
            let last = segs.last().unwrap().clone();
            match self.nodes.get_mut(&parent) {
                Some(MNode::Dir(kids)) => kids.push(last),
                _ => return ST_NOENT,
            }
            self.nodes.insert(segs, MNode::File(vec![0u8; size]));
            ST_OK
        }

        fn mkdir(&mut self, wire: &[u8]) -> u8 {
            if self.dir_count() >= DIR_COUNT_MAX {
                return ST_FULL;
            }
            let Some(segs) = Self::parse(wire) else {
                return ST_NOENT;
            };
            let parent = segs[..segs.len() - 1].to_vec();
            let last = segs.last().unwrap().clone();
            if !matches!(self.nodes.get(&parent), Some(MNode::Dir(_))) {
                return ST_NOENT;
            }
            if self.nodes.contains_key(&segs) {
                return ST_EXISTS;
            }
            if let Some(MNode::Dir(kids)) = self.nodes.get_mut(&parent) {
                kids.push(last);
            }
            self.nodes.insert(segs, MNode::Dir(Vec::new()));
            ST_OK
        }

        fn unlink(&mut self, wire: &[u8]) -> u8 {
            let Some(segs) = Self::parse(wire) else {
                return ST_NOENT;
            };
            match self.nodes.get(&segs) {
                None => return ST_NOENT,
                Some(MNode::Dir(kids)) if !kids.is_empty() => return ST_NOEMPTY,
                _ => {}
            }
            self.nodes.remove(&segs);
            let parent = segs[..segs.len() - 1].to_vec();
            let last = segs.last().unwrap();
            if let Some(MNode::Dir(kids)) = self.nodes.get_mut(&parent) {
                kids.retain(|k| k != last);
            }
            ST_OK
        }
    }

    fn to_wire(segs: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, s) in segs.iter().enumerate() {
            if i > 0 {
                out.push(0);
            }
            out.extend_from_slice(s);
        }
        out
    }

    fn read_all(t: &Tree, wire: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            match t.read(wire, out.len() as u32) {
                ReadRes::Win(slice, more) => {
                    assert!(slice.len() <= CHUNK);
                    assert!(!more || !slice.is_empty(), "more=true 时片不得为空");
                    out.extend_from_slice(slice);
                    if !more {
                        return out;
                    }
                }
                other => panic!("读文件 {wire:?} 期望 Win，实得 {other:?}"),
            }
        }
    }

    let names: [&[u8]; 12] = [
        b"a", b"b", b"c", b"d", b"etc", b"log", b"f1.txt", b"f2.bin",
        b"longname-0123456789", b"sub1", b"sub2", b"x",
    ];
    let bad_wires: [&[u8]; 6] = [b"", b"\0", b"\0a", b"a\0", b"a\0\0b", b"\0\0"];

    let mut hit_file_cap = 0usize;
    let mut hit_dir_cap = 0usize;
    for seed in 1..=6u64 {
        let mut rng = Rng(seed.wrapping_mul(0x517C_C1B7_2722_0A95) ^ 0xF5_72EE);
        let mut t = Tree::new();
        let mut m = Model::new();

        for step in 0..300usize {
            let wire = if rng.below(15) == 0 {
                bad_wires[rng.below(bad_wires.len() as u64) as usize].to_vec()
            } else {
                // 从模型已有目录或文件衍生路径，兼顾深层嵌套与撞名/缺父。
                let all_keys: Vec<Vec<Vec<u8>>> = m.nodes.keys().cloned().collect();
                if rng.below(3) == 0 && all_keys.len() > 1 {
                    let k = &all_keys[1 + rng.below((all_keys.len() - 1) as u64) as usize];
                    if rng.below(2) == 0 {
                        to_wire(k)
                    } else {
                        let mut p = k.clone();
                        p.push(names[rng.below(names.len() as u64) as usize].to_vec());
                        to_wire(&p)
                    }
                } else {
                    let dirs: Vec<Vec<Vec<u8>>> = m
                        .nodes
                        .iter()
                        .filter(|(p, n)| matches!(n, MNode::Dir(_)) && p.len() < 4)
                        .map(|(p, _)| p.clone())
                        .collect();
                    let mut p = dirs[rng.below(dirs.len() as u64) as usize].clone();
                    p.push(names[rng.below(names.len() as u64) as usize].to_vec());
                    to_wire(&p)
                }
            };

            match rng.below(100) {
                0..=32 => {
                    let off = match rng.below(6) {
                        0 => 0,
                        1 => (RAM_FILE_SIZE_MAX - 10) as u32,
                        2 => RAM_FILE_SIZE_MAX as u32,
                        _ => rng.below(4096) as u32,
                    };
                    let len = rng.below(260) as usize;
                    let data: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
                    let got = t.put(&wire, off, &data);
                    let want = m.put(&wire, off, &data);
                    assert_eq!(got, want, "种子{seed} 步{step} PUT {wire:?} off={off} len={len}");
                    if want == ST_FULL && (off as usize + len) <= RAM_FILE_SIZE_MAX {
                        hit_file_cap += 1;
                    }
                }
                33..=52 => {
                    let size = match rng.below(6) {
                        0 => 0,
                        1 => RAM_FILE_SIZE_MAX as u32,
                        2 => RAM_FILE_SIZE_MAX as u32 + 1,
                        _ => rng.below(4096) as u32,
                    };
                    let got = t.trunc(&wire, size);
                    let want = m.trunc(&wire, size);
                    assert_eq!(got, want, "种子{seed} 步{step} TRUNC {wire:?} size={size}");
                }
                53..=75 => {
                    let got = t.mkdir(&wire);
                    let want = m.mkdir(&wire);
                    assert_eq!(got, want, "种子{seed} 步{step} MKDIR {wire:?}");
                    if want == ST_FULL {
                        hit_dir_cap += 1;
                    }
                }
                _ => {
                    let got = t.unlink(&wire);
                    let want = m.unlink(&wire);
                    assert_eq!(got, want, "种子{seed} 步{step} UNLINK {wire:?}");
                }
            }

            // 每步核对全部节点与根列举面。
            let root_kids = match m.nodes.get(&Vec::new()).unwrap() {
                MNode::Dir(k) => k,
                _ => unreachable!(),
            };
            assert_eq!(t.root_len(), root_kids.len(), "种子{seed} 步{step} root_len");
            let got_rn: Vec<Vec<u8>> = t.root_names().into_iter().map(|s| s.to_vec()).collect();
            assert_eq!(got_rn, *root_kids, "种子{seed} 步{step} root_names 插入序");

            // v1 LIST 截断渲染对账
            let mut want_list = Vec::new();
            for k in root_kids {
                let need = k.len() + usize::from(!want_list.is_empty());
                if want_list.len() + need > LIST_MAX {
                    break;
                }
                if !want_list.is_empty() {
                    want_list.push(b' ');
                }
                want_list.extend_from_slice(k);
            }
            let mut lbuf = [0u8; LIST_MAX + 16];
            let ln = t.list_root(&mut lbuf);
            assert_eq!(&lbuf[..ln], want_list.as_slice(), "种子{seed} 步{step} list_root");

            for (segs, node) in &m.nodes {
                let w = to_wire(segs);
                match node {
                    MNode::File(body) => {
                        assert_eq!(t.stat(&w), StatRes::Ok(TYPE_FILE, body.len() as u32));
                        assert_eq!(read_all(&t, &w), *body, "种子{seed} 步{step} 文件内容 {segs:?}");
                        // 文件尾与越尾均回空片 + more=false。
                        assert!(matches!(t.read(&w, body.len() as u32), ReadRes::Win(b"", false)));
                        assert!(matches!(t.read(&w, u32::MAX), ReadRes::Win(b"", false)));
                        let (mut nb, mut tb) = new_page();
                        let mut pg = DirPage::new(&mut nb, &mut tb);
                        assert!(matches!(t.readdir_page(&w, &mut pg, 0), ReadDirRes::NotDir));
                    }
                    MNode::Dir(kids) => {
                        if !segs.is_empty() {
                            assert_eq!(t.stat(&w), StatRes::Ok(TYPE_DIR, kids.len() as u32));
                            assert!(matches!(t.read(&w, 0), ReadRes::IsDir));
                        }
                        let want_kids: Vec<(Vec<u8>, bool)> = kids
                            .iter()
                            .map(|k| {
                                let mut cp = segs.clone();
                                cp.push(k.clone());
                                (k.clone(), matches!(m.nodes.get(&cp), Some(MNode::Dir(_))))
                            })
                            .collect();
                        let got_kids = list_all(&t, &w);
                        assert_eq!(got_kids, want_kids, "种子{seed} 步{step} 目录 {segs:?} 插入序与分页");
                        // 越尾分页必为空页 + more=false。
                        let (mut nb, mut tb) = new_page();
                        let mut pg = DirPage::new(&mut nb, &mut tb);
                        if segs.is_empty() {
                            assert_eq!(t.list_root_page(&mut pg, kids.len()), (0, false));
                            assert_eq!(t.list_root_page(&mut pg, kids.len() + 5), (0, false));
                        } else {
                            assert!(matches!(
                                t.readdir_page(&w, &mut pg, kids.len()),
                                ReadDirRes::Page { more: false }
                            ));
                            assert_eq!(pg.count(), 0);
                        }
                    }
                }
            }
        }
    }
    assert!(hit_file_cap > 0 && hit_dir_cap > 0, "须真打满过文件帽({hit_file_cap})与目录帽({hit_dir_cap})");
}
