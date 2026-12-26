//! berry-fsproto 对抗边界测试（2026-12-08 自主查漏：协议单源的传输安全性质）。
//!
//! 内联单测逐面钉了畸形样本；这边补一层性质网，只走公开 API：
//!
//! 1. **零 panic**：每一帧合法消息的每一种截断（前缀）、拖尾（多一字节）与逐位翻转，
//!    全空到超长的随机缓冲，以及「一帧喂给全部解析口」都不 panic。
//! 2. **解得出就逐字节编回去**：凡解析口交出 `Ok(值)`，用交出的字段重新编码必得
//!    同一字节串（规范形封闭——畸形应答不会被客户端「读成一个合法值」）。
//! 3. **截断与拖尾必拒**：合法帧少一个字节或多一个字节，对应的解析口一律 `None`
//!    （长度必须恰合——协议头注「尾随字节 = 野值拒」）。
//! 4. **装配面不变量**：`DirPage` 在随机名与随机缓冲尺寸下不 panic、不越界，拒了不
//!    动页，装出来的页恒编得出去、解析回来是同一页。
//!
//! 期望值按模块头注的契约手写；合法帧用被测的编码器造（帧形本身由内联单测的手拼
//! 向量钉着，这里验的是「解析 ↔ 编码」的封闭性与长度执法）。
//!
//! 巡检所见（不改，钉住现状）：GET 与 READDIR 应答的 `more` 字节读侧认任何非零为真、
//! 编回去归一成 1——读侧宽容的布尔面，不是安全面（客户端只当布尔用）。

use berry_fsproto::{
    encode_fork_sandbox, encode_get, encode_list, encode_lookup, encode_mkdir, encode_put,
    encode_release_sandbox,
    encode_readdir,
    encode_reply_dir, encode_reply_get, encode_reply_list, encode_reply_stat,
    encode_reply_statfs, encode_reply_status, encode_reply_wr, encode_stat, encode_statfs,
    encode_trunc, encode_unlink, hdr_txid, parse_reply_dir, parse_reply_get, parse_reply_list,
    parse_reply_stat, parse_reply_statfs, parse_reply_wr, parse_request, DirPage, DirReply, Req,
    Statfs, CHUNK, DIR_HDR, DIR_PAGE_MAX, DIR_PAGE_MAX_CNT, HDR, NAME_MAX, OP_LIST, OP_LOOKUP,
    OP_STAT, OP_STATFS, PATH_DEPTH_MAX, PATH_MAX, STATFS_REPLY_LEN, ST_NOENT, ST_OK, TYPE_DIR,
    TYPE_FILE, WR_HDR,
};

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

const T: u32 = 0xA1B2_C3D4;
/// 最长的合法帧：PUT 满路径满片 = 9 + 1 + 128 + 5 + 192 = 335。
const BUF: usize = 336;
/// 全部在册的失败状态码（加一个未登记的 0xFF）。
const STS: [u8; 8] = [ST_NOENT, 2, 3, 4, 5, 6, 7, 0xFF];

/// 编一帧合法消息并取出来（编不出即测试挂具坏了）。
macro_rules! frame {
    ($b:expr, $call:expr) => {{
        let n = $call.unwrap_or_else(|| panic!("合法帧编得出来"));
        $b[..n].to_vec()
    }};
}

/// 合法路径样本：单段、两段、恰 48 字节、恰 8 段、总长 125、总长恰 128。
fn paths() -> Vec<Vec<u8>> {
    let name48 = vec![b'n'; NAME_MAX];
    let mut deep = Vec::new();
    for i in 0..PATH_DEPTH_MAX {
        if i > 0 {
            deep.push(0);
        }
        deep.push(b'a' + i as u8);
    }
    let joined = |segs: &[usize], fill: u8| -> Vec<u8> {
        let mut v = Vec::new();
        for (i, &seg) in segs.iter().enumerate() {
            if i > 0 {
                v.push(0);
            }
            v.extend(std::iter::repeat(fill).take(seg));
        }
        v
    };
    let long = joined(&[48, 48, 16, 10], b'x'); // 48+48+16+10+3 = 125
    let full = joined(&[48, 48, 26, 3], b'y'); // 48+48+26+3+3 = 128
    assert_eq!((long.len(), full.len()), (PATH_MAX - 3, PATH_MAX));
    assert_eq!(deep.iter().filter(|&&b| b == 0).count() + 1, PATH_DEPTH_MAX);
    vec![b"a".to_vec(), b"d\0x".to_vec(), b"HELLO.TXT".to_vec(), name48, deep, long, full]
}

/// 全部合法请求帧（覆盖 10 个 op、空路径读面、路径与片的各处帽）。
fn request_frames() -> Vec<Vec<u8>> {
    let p = paths();
    let mut b = [0xEEu8; BUF];
    vec![
        frame!(b, encode_put(&mut b, T, 0, b"f", 0, b"hello")),
        frame!(b, encode_put(&mut b, T, 77, &p[4], u32::MAX, &vec![0xA5; CHUNK])),
        frame!(b, encode_put(&mut b, T, u32::MAX, &p[6], 1 << 20, b"")),
        frame!(b, encode_trunc(&mut b, T, 0, b"f", 0)),
        frame!(b, encode_trunc(&mut b, T, 9, &p[5], u32::MAX)),
        frame!(b, encode_get(&mut b, T, b"f", 0)),
        frame!(b, encode_get(&mut b, T, &p[6], u32::MAX)),
        frame!(b, encode_list(&mut b, T)),
        frame!(b, encode_lookup(&mut b, T, b"")),
        frame!(b, encode_lookup(&mut b, T, &p[3])),
        frame!(b, encode_mkdir(&mut b, T, b"d\0e")),
        frame!(b, encode_unlink(&mut b, T, b"f")),
        frame!(b, encode_readdir(&mut b, T, b"", 0)),
        frame!(b, encode_readdir(&mut b, T, &p[2], u32::MAX)),
        frame!(b, encode_stat(&mut b, T, b"")),
        frame!(b, encode_stat(&mut b, T, &p[1])),
        frame!(b, encode_statfs(&mut b, T)),
    ]
}

/// 恰装满一页的子名 blob：80 个单字节名，NUL 连接 = 80 + 79 = 159 字节，
/// 加 80 个类型字节 = 239 ≤ [`DIR_PAGE_MAX`]。
fn names_full_page() -> Vec<u8> {
    let mut v = Vec::new();
    for i in 0..80u8 {
        if i > 0 {
            v.push(0);
        }
        v.push(b'a' + (i % 26));
    }
    v
}

/// 全部合法的 st=OK 应答帧与它的解析口（0 写应答 / 1 GET / 2 LIST / 3 READDIR /
/// 4 STAT / 5 STATFS）。
fn ok_reply_frames() -> Vec<(Vec<u8>, u8)> {
    let mut b = [0xEEu8; BUF];
    let statfs = Statfs {
        total_sectors: u32::MAX,
        spc: 128,
        cluster_count: 0,
        free_clusters: 7,
        sector_sz: 512,
    };
    vec![
        (frame!(b, encode_reply_wr(&mut b, T, ST_OK, 0)), 0),
        (frame!(b, encode_reply_wr(&mut b, T, ST_OK, u32::MAX)), 0),
        (frame!(b, encode_reply_get(&mut b, T, 0, b"", false)), 1),
        (frame!(b, encode_reply_get(&mut b, T, u32::MAX, &vec![0x5A; CHUNK], true)), 1),
        (frame!(b, encode_reply_list(&mut b, T, b"")), 2),
        (frame!(b, encode_reply_list(&mut b, T, b"a b c")), 2),
        (frame!(b, encode_reply_list(&mut b, T, &vec![b'n'; 255])), 2),
        (frame!(b, encode_reply_dir(&mut b, T, b"", &[], false)), 3),
        (frame!(b, encode_reply_dir(&mut b, T, b"a\0b", &[TYPE_FILE, TYPE_DIR], false)), 3),
        (frame!(b, encode_reply_dir(&mut b, T, b"x", &[TYPE_FILE], true)), 3),
        (frame!(b, encode_reply_dir(&mut b, T, &names_full_page(), &vec![TYPE_DIR; 80], true)), 3),
        (frame!(b, encode_reply_stat(&mut b, T, TYPE_FILE, 0)), 4),
        (frame!(b, encode_reply_stat(&mut b, T, TYPE_DIR, u32::MAX)), 4),
        (frame!(b, encode_reply_stat(&mut b, T, 0xFF, 7)), 4),
        (frame!(b, encode_reply_statfs(&mut b, T, &statfs)), 5),
    ]
}

/// 全部失败状态帧：恰 [`HDR`] 的状态面与恰 [`WR_HDR`] 的写应答失败面。
fn failure_reply_frames() -> Vec<Vec<u8>> {
    let mut b = [0xEEu8; BUF];
    let mut v = Vec::new();
    for st in STS {
        v.push(frame!(b, encode_reply_status(&mut b, T, st)));
        v.push(frame!(b, encode_reply_wr(&mut b, T, st, 42)));
    }
    v
}

/// 用解析出的字段把一帧请求编回去；解不出回 `None`。
fn reencode_request(m: &[u8]) -> Option<Vec<u8>> {
    let t = hdr_txid(m).unwrap_or(0);
    let mut b = [0xEEu8; BUF];
    let n = match parse_request(m)? {
        Req::Put { path, off, data, held } => encode_put(&mut b, t, held, path, off, data),
        Req::Trunc { path, size, held } => encode_trunc(&mut b, t, held, path, size),
        Req::Get { path, off } => encode_get(&mut b, t, path, off),
        Req::List => encode_list(&mut b, t),
        Req::Lookup { path } => encode_lookup(&mut b, t, path),
        Req::Mkdir { path } => encode_mkdir(&mut b, t, path),
        Req::Unlink { path } => encode_unlink(&mut b, t, path),
        Req::Readdir { path, start } => encode_readdir(&mut b, t, path, start),
        Req::Stat { path } => encode_stat(&mut b, t, path),
        Req::Statfs => encode_statfs(&mut b, t),
        Req::ForkSandbox { app_id } => encode_fork_sandbox(&mut b, t, app_id),
        Req::ReleaseSandbox { fork_txid } => encode_release_sandbox(&mut b, t, fork_txid),
    }?;
    Some(b[..n].to_vec())
}

/// 一帧应答在哪些解析口眼里是合法的成功帧：`(各自编回去的字节串, 读侧宽容的布尔
/// 字节的下标)`。GET 的 more（下标 10）与 READDIR 的 more（下标 6）读侧认任何非零
/// 为真、编回去归一成 1——除此之外必须逐字节相同。
fn reencode_reply(m: &[u8]) -> Vec<(Vec<u8>, Option<usize>)> {
    let t = hdr_txid(m).unwrap_or(0);
    let mut b = [0xEEu8; BUF];
    let mut outs = Vec::new();
    if let Some(Ok(now)) = parse_reply_wr(m) {
        if let Some(n) = encode_reply_wr(&mut b, t, ST_OK, now) {
            outs.push((b[..n].to_vec(), None));
        }
    }
    if let Some(Ok(g)) = parse_reply_get(m) {
        if let Some(n) = encode_reply_get(&mut b, t, g.off, g.data, g.more) {
            outs.push((b[..n].to_vec(), Some(10)));
        }
    }
    if let Some(Ok(names)) = parse_reply_list(m) {
        if let Some(n) = encode_reply_list(&mut b, t, names) {
            outs.push((b[..n].to_vec(), None));
        }
    }
    if let Some(Ok(d)) = parse_reply_dir(m) {
        if let Some(n) = encode_reply_dir(&mut b, t, d.names, d.ty, d.more) {
            outs.push((b[..n].to_vec(), Some(6)));
        }
    }
    if let Some(Ok((ty, size))) = parse_reply_stat(m) {
        if let Some(n) = encode_reply_stat(&mut b, t, ty, size) {
            outs.push((b[..n].to_vec(), None));
        }
    }
    if let Some(Ok(s)) = parse_reply_statfs(m) {
        if let Some(n) = encode_reply_statfs(&mut b, t, &s) {
            outs.push((b[..n].to_vec(), None));
        }
    }
    outs
}

/// 六个应答解析口全跑一遍（只验不 panic）。
fn parse_reply_everywhere(m: &[u8]) {
    let _ = parse_reply_wr(m);
    let _ = parse_reply_get(m);
    let _ = parse_reply_list(m);
    let _ = parse_reply_dir(m);
    let _ = parse_reply_stat(m);
    let _ = parse_reply_statfs(m);
}

/// 对一段字节做全套检查——请求口与六个应答口都不 panic，凡解得出 `Ok` 就逐字节
/// 编回去。回「解出了几个成功值」。
fn check_frame(m: &[u8]) -> usize {
    let mut decoded = 0usize;
    if parse_request(m).is_some() {
        decoded += 1;
        assert_eq!(reencode_request(m).as_deref(), Some(m), "{m:02x?}");
    }
    parse_reply_everywhere(m);
    for (o, soft) in reencode_reply(m) {
        decoded += 1;
        let same = o == m
            || soft.is_some_and(|i| {
                m[i] != 0
                    && o.len() == m.len()
                    && o[..i] == m[..i]
                    && o[i] == 1
                    && o[i + 1..] == m[i + 1..]
            });
        assert!(same, "{m:02x?} 解得出却编不回去：{o:02x?}");
    }
    decoded
}

#[test]
fn every_request_frame_round_trips_and_rejects_every_cut_and_extension() {
    let frames = request_frames();
    assert_eq!(frames.len(), 17);
    for f in &frames {
        assert_eq!(reencode_request(f).as_deref(), Some(f.as_slice()), "{f:02x?}");
        for cut in 0..f.len() {
            assert_eq!(parse_request(&f[..cut]), None, "{f:02x?} 截到 {cut}");
        }
        for extra in [0u8, 1, 0xEE, 0xFF] {
            let mut longer = f.clone();
            longer.push(extra);
            assert_eq!(parse_request(&longer), None, "{f:02x?} 拖一个字节 {extra:#x}");
        }
    }
}

#[test]
fn every_success_reply_round_trips_and_rejects_every_cut_and_extension() {
    let parse = |which: u8, m: &[u8]| -> Option<Result<(), u8>> {
        match which {
            0 => parse_reply_wr(m).map(|r| r.map(|_| ())),
            1 => parse_reply_get(m).map(|r| r.map(|_| ())),
            2 => parse_reply_list(m).map(|r| r.map(|_| ())),
            3 => parse_reply_dir(m).map(|r| r.map(|_| ())),
            4 => parse_reply_stat(m).map(|r| r.map(|_| ())),
            _ => parse_reply_statfs(m).map(|r| r.map(|_| ())),
        }
    };
    for (f, which) in ok_reply_frames() {
        assert_eq!(parse(which, &f), Some(Ok(())), "{f:02x?}");
        assert!(reencode_reply(&f).iter().any(|(o, _)| o == &f), "{f:02x?}：解得出就编回去");
        for cut in 0..f.len() {
            assert_eq!(parse(which, &f[..cut]), None, "{f:02x?} 截到 {cut}");
        }
        for extra in [0u8, 1, 0xEE, 0xFF] {
            let mut longer = f.clone();
            longer.push(extra);
            assert_eq!(parse(which, &longer), None, "{f:02x?} 拖一个字节 {extra:#x}");
        }
        check_frame(&f);
    }
}

#[test]
fn failure_status_faces_stay_exact_length_and_keep_their_status() {
    let mut b = [0xEEu8; BUF];
    for st in STS {
        // 恰 HDR 字节的失败状态面：六个解析口都认，都是同一个 st。
        let f = frame!(b, encode_reply_status(&mut b, T, st));
        assert_eq!(f.len(), HDR);
        assert_eq!(parse_reply_wr(&f), Some(Err(st)));
        assert_eq!(parse_reply_get(&f), Some(Err(st)));
        assert_eq!(parse_reply_list(&f), Some(Err(st)));
        assert_eq!(parse_reply_dir(&f), Some(Err(st)));
        assert_eq!(parse_reply_stat(&f), Some(Err(st)));
        assert_eq!(parse_reply_statfs(&f), Some(Err(st)));
        for cut in 0..HDR {
            assert_eq!(parse_reply_get(&f[..cut]), None);
        }
        for extra in [0u8, 1, 0xFF] {
            let mut longer = f.clone();
            longer.push(extra);
            parse_reply_everywhere(&longer);
            assert_eq!(parse_reply_wr(&longer), None, "状态面拖一个字节");
            assert_eq!(parse_reply_statfs(&longer), None);
        }
        check_frame(&f);
        // 写应答的失败面：恰 WR_HDR 字节、带 now；它的 HDR 前缀是合法的失败状态面。
        let w = frame!(b, encode_reply_wr(&mut b, T, st, 42));
        assert_eq!(w.len(), WR_HDR);
        assert_eq!(parse_reply_wr(&w), Some(Err(st)));
        assert_eq!(parse_reply_wr(&w[..HDR]), Some(Err(st)));
        for cut in 0..HDR {
            assert_eq!(parse_reply_wr(&w[..cut]), None);
        }
        let mut longer = w.clone();
        longer.push(0);
        assert_eq!(parse_reply_wr(&longer), None);
        check_frame(&w);
    }
    // 光秃秃的 st=OK 状态面：不是任何 op 的合法应答。
    let bare = frame!(b, encode_reply_status(&mut b, T, ST_OK));
    assert!(reencode_reply(&bare).is_empty());
    assert_eq!((STATFS_REPLY_LEN, WR_HDR, DIR_HDR), (25, HDR + 4, 7));
}

#[test]
fn bit_flips_and_random_buffers_never_panic_and_decodable_ones_reencode_identically() {
    let mut all = request_frames();
    all.extend(failure_reply_frames());
    all.extend(ok_reply_frames().into_iter().map(|(f, _)| f));
    let mut decoded = 0usize;
    // 合法帧、它们的每一种截断与拖尾、逐位翻转：喂全部解析口。
    for f in &all {
        decoded += check_frame(f);
        for cut in 0..f.len() {
            decoded += check_frame(&f[..cut]);
        }
        for extra in [0u8, 0xFF] {
            let mut m = f.clone();
            m.push(extra);
            decoded += check_frame(&m);
        }
        for bit in 0..f.len() * 8 {
            let mut m = f.clone();
            m[bit / 8] ^= 1 << (bit % 8);
            decoded += check_frame(&m);
        }
    }
    // 纯随机字节：不 panic；碰巧解得出的逐字节编回去。
    let mut rng = Rng(0xF5A0_2026);
    for len in 0..=BUF + 8 {
        for _ in 0..120 {
            let m: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            decoded += check_frame(&m);
            assert_eq!(hdr_txid(&m).is_some(), m.len() >= HDR);
        }
    }
    // 全部 256 个判别字节各当帧首字节：恰 HDR 时只有 LIST/STATFS 是请求；
    // HDR+1 时空路径读面（LOOKUP/STAT）也是请求。
    for op in 0..=255u8 {
        let five = [op, 0x11, 0x22, 0x33, 0x44];
        assert!(parse_request(&five).is_some() == (op == OP_LIST || op == OP_STATFS), "op {op:#x}");
        assert_eq!(parse_request(&[op]), None);
        let six = [op, 0x11, 0x22, 0x33, 0x44, 0];
        assert!(parse_request(&six).is_some() == (op == OP_LOOKUP || op == OP_STAT), "op {op:#x} 六字节");
        decoded += check_frame(&five);
        decoded += check_frame(&six);
    }
    assert!(decoded > 500, "样本里要有足量解得出的帧（{decoded}），否则断言是空话");
}

#[test]
fn the_more_byte_is_read_as_a_boolean_and_written_back_as_one() {
    let mut b = [0xEEu8; BUF];
    let mut g = frame!(b, encode_reply_get(&mut b, T, 4, b"ab", false));
    assert_eq!(g.len(), 13);
    assert_eq!(parse_reply_get(&g).unwrap().unwrap().more, false);
    for v in [1u8, 2, 0x80, 0xFF] {
        g[10] = v;
        assert_eq!(parse_reply_get(&g).unwrap().unwrap().more, true, "more 字节 {v:#x}");
        check_frame(&g);
    }
    g[10] = 0;
    assert_eq!(parse_reply_get(&g).unwrap().unwrap().more, false);
    let mut d = frame!(b, encode_reply_dir(&mut b, T, b"a", &[TYPE_FILE], false));
    assert_eq!(d.len(), DIR_HDR + 2);
    d[6] = 0xFF;
    assert_eq!(parse_reply_dir(&d).unwrap().unwrap().more, true);
    check_frame(&d);
    // 空页却报 more：拒（客户端不在空页上空转）——more 字节取什么非零值都一样。
    let mut e = frame!(b, encode_reply_dir(&mut b, T, b"", &[], false));
    assert_eq!(parse_reply_dir(&e).unwrap().unwrap().more, false);
    for v in [1u8, 2, 0xFF] {
        e[6] = v;
        assert_eq!(parse_reply_dir(&e), None, "空页报 more（{v:#x}）");
    }
}

/// 测试自己的项数：数 NUL（与被测的 `dir_count` 独立）。
fn dir_count_of(names: &[u8]) -> usize {
    if names.is_empty() {
        0
    } else {
        1 + names.iter().filter(|&&b| b == 0).count()
    }
}

#[test]
fn dir_page_never_breaks_its_invariants_and_always_encodes() {
    let mut rng = Rng(0xD1A0_2026);
    let (mut pushed, mut refused) = (0usize, 0usize);
    for _ in 0..3000 {
        let names_cap = rng.below(DIR_PAGE_MAX as u64 + 8) as usize;
        let ty_cap = rng.below(DIR_PAGE_MAX_CNT as u64 + 4) as usize;
        let mut names = vec![0xEEu8; names_cap];
        let mut ty = vec![0xEEu8; ty_cap];
        let mut page = DirPage::new(&mut names, &mut ty);
        for _ in 0..40 {
            let len = rng.below(60) as usize;
            let mut name: Vec<u8> = (0..len).map(|_| b'a' + rng.below(6) as u8).collect();
            // 坏名：空名，或带 NUL 的名——服务端名域不该出现，出现即拒。
            let bad = rng.below(6) == 0;
            if bad {
                if rng.below(2) == 0 {
                    name.push(0);
                } else {
                    name.clear();
                }
            }
            let t = if rng.below(2) == 0 { TYPE_FILE } else { TYPE_DIR };
            let before = (page.names().to_vec(), page.types().to_vec());
            if page.push(&name, t) {
                assert!(!bad && !name.is_empty(), "坏名进不了页");
                pushed += 1;
                assert_eq!(page.types().len(), before.1.len() + 1);
                assert_eq!(&page.types()[..before.1.len()], before.1.as_slice());
                assert_eq!(page.types()[page.count() - 1], t);
                assert!(page.names().ends_with(&name[..]));
            } else {
                refused += 1;
                assert_eq!(
                    (page.names(), page.types()),
                    (before.0.as_slice(), before.1.as_slice()),
                    "拒了不动页"
                );
            }
            assert!(page.names_len() <= names_cap && page.count() <= ty_cap, "不越界");
            assert!(page.names_len() + page.count() <= DIR_PAGE_MAX, "载荷帽");
        }
        // 装出来的页恒编得出去，解析回来是同一页。
        let more = page.count() > 0 && rng.below(2) == 0;
        let mut out = [0xEEu8; BUF];
        let n = encode_reply_dir(&mut out, T, page.names(), page.types(), more)
            .unwrap_or_else(|| panic!("页编得出去：{:?} {:?}", page.names(), page.types()));
        assert_eq!(
            parse_reply_dir(&out[..n]),
            Some(Ok(DirReply { names: page.names(), ty: page.types(), more }))
        );
        assert_eq!(dir_count_of(page.names()), page.count());
    }
    assert!(
        pushed > 5_000 && refused > 5_000,
        "样本里装进去 {pushed} 项、拒 {refused} 项——两类都要有足量"
    );
}
