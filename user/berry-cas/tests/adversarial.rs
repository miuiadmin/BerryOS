//! berry-cas 对抗边界测试（2026-12-07 P0 急单 URG-20261207-052459-9231bc）。
//!
//! 内容寻址的截断与校验边界。内联单测钉的是算法形状与单点翻转；这边专打
//! 整块级的截短/接长/张冠李戴、总块数谎报、空块与空包同根的特例、随机篡改
//! 下的「Verified 当且仅当逐块对得上」，以及登记簿整笔生效与路径拼装的
//! 遍历边界。只走公开 API，期望值按模块头注的契约手写。

use berry_cas::merkle::{empty_root, leaf_hash, Peaks, Verifier};
use berry_cas::registry::{cas_path, name_ok, user_app, version_view, Error, Registry, PATH_MAX};
use berry_cas::{Outcome, Status, BLOCK};
use berry_crypto::sha512::digest256;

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

/// 第 salt 号块体：字节随位置与盐变，长度由调用方给。
fn body(len: usize, salt: u8) -> Vec<u8> {
    (0..len).map(|j| (j as u8).wrapping_mul(7) ^ salt ^ (j >> 8) as u8).collect()
}

fn root_of(leaves: &[[u8; 32]]) -> [u8; 32] {
    let mut p = Peaks::new();
    for &l in leaves {
        assert!(p.push(l));
    }
    p.root()
}

/// 一块被截短（每一刀）、接长（每种单字节尾巴、整块翻倍）、或配了别的叶：
/// 当场判坏，验证器状态一字不动；原块随后喂进去照样验过。
#[test]
fn every_truncation_or_extension_of_a_block_is_bad_and_leaves_the_verifier_alone() {
    for len in [1usize, 2, 31, 32, 33, 63, 64, 65, 200, 511, BLOCK] {
        let good = body(len, 0x5a);
        let leaf = leaf_hash(&good);
        let mut v = Verifier::new(leaf, 1);
        let cuts: Vec<usize> = if len <= 300 {
            (0..len).collect()
        } else {
            vec![0, 1, 2, len / 2 - 1, len / 2, len - 2, len - 1]
        };
        for cut in cuts {
            let before = *v.peaks();
            assert_eq!(v.feed(0, &good[..cut], leaf), Outcome::Bad, "len={len} 截到 {cut}");
            assert_eq!((*v.peaks(), v.accepted(), v.status()), (before, 0, Status::Feeding));
        }
        for extra in [0u8, 1, 0x7f, 0x80, 0xff] {
            let mut long = good.clone();
            long.push(extra);
            assert_eq!(v.feed(0, &long, leaf), Outcome::Bad, "len={len} 接一字节 {extra:#x}");
        }
        let mut doubled = good.clone();
        doubled.extend_from_slice(&good);
        assert_eq!(v.feed(0, &doubled, leaf), Outcome::Bad, "len={len} 整块翻倍");
        // 同一块体配别的叶（树头表张冠李戴）：同样当场判坏。
        assert_eq!(v.feed(0, &good, leaf_hash(&body(len, 0x5a ^ 1))), Outcome::Bad, "len={len}");
        assert_eq!((v.accepted(), v.status()), (0, Status::Feeding));
        assert_eq!(v.feed(0, &good, leaf), Outcome::Accepted, "len={len}");
        assert_eq!(v.status(), Status::Verified);
        assert_eq!(v.feed(0, &good, leaf), Outcome::Duplicate);
        assert_eq!(v.status(), Status::Verified);
    }
}

/// 总块数谎报的两个方向都验不过：报少了，收齐「报的数」即下结论、前缀的根
/// 对不上（前缀恰是满树也一样）；报多了，真块喂完还在等、永远不下结论。
#[test]
fn a_wrong_declared_block_count_never_verifies() {
    const N: u64 = 10;
    let blocks: Vec<Vec<u8>> = (0..N).map(|i| body(40 + i as usize * 7, i as u8)).collect();
    let leaves: Vec<[u8; 32]> = blocks.iter().map(|b| leaf_hash(b)).collect();
    let root = root_of(&leaves);
    let mut v = Verifier::new(root, N);
    for (i, (b, l)) in blocks.iter().zip(&leaves).enumerate() {
        assert_eq!(v.feed(i as u64, b, *l), Outcome::Accepted);
    }
    assert_eq!(v.status(), Status::Verified, "如实报：收齐即验过");
    // 每个真前缀都不下结论。
    for k in 0..N {
        let mut v = Verifier::new(root, N);
        for i in 0..k {
            v.feed(i, &blocks[i as usize], leaves[i as usize]);
        }
        assert_eq!(v.status(), Status::Feeding, "收了 {k} 块");
    }
    for m in [1u64, 2, 5, 8, 9] {
        let mut v = Verifier::new(root, m);
        for i in 0..m {
            assert_eq!(v.feed(i, &blocks[i as usize], leaves[i as usize]), Outcome::Accepted);
        }
        assert_eq!(v.status(), Status::RootMismatch, "报 {m} 块");
        assert_eq!(v.feed(m, &blocks[m as usize], leaves[m as usize]), Outcome::OutOfRange);
    }
    // 报多了：真块喂完还在等；第 N 块起仍在「报的数」之内，来者不拒、逐块折进树里
    // ——补到报的数，折出的根必对不上；补不满就永远 Feeding。两个方向都到不了 Verified。
    for m in [N + 1, N * 100, u64::MAX] {
        let mut v = Verifier::new(root, m);
        for i in 0..N {
            assert_eq!(v.feed(i, &blocks[i as usize], leaves[i as usize]), Outcome::Accepted);
        }
        assert_eq!((v.accepted(), v.status()), (N, Status::Feeding), "报 {m} 块");
        let filler = body(33, 0x11);
        assert_eq!(v.feed(N, &filler, leaf_hash(&filler)), Outcome::Accepted, "报 {m} 块：第 N 块照收");
        let want = if m == N + 1 { Status::RootMismatch } else { Status::Feeding };
        assert_eq!((v.accepted(), v.status()), (N + 1, want), "报 {m} 块");
    }
    for m in N + 1..=48 {
        let mut v = Verifier::new(root, m);
        for i in 0..m {
            let filler = body(9 + i as usize, i as u8);
            let (b, l) = if i < N {
                (&blocks[i as usize], leaves[i as usize])
            } else {
                let l = leaf_hash(&filler);
                (&filler, l)
            };
            assert_eq!(v.feed(i, b, l), Outcome::Accepted);
        }
        assert_eq!(v.status(), Status::RootMismatch, "拿任意块补到报的 {m} 块");
    }
}

/// 零块的包与「一个空块」的包同根：区分它们的只有总块数——所以总块数必须
/// 随根一起被签名覆盖，否则前者可以被说成后者（或反过来，卡在 Feeding）。
#[test]
fn an_empty_block_and_an_empty_package_share_a_root() {
    let e = digest256(&[]);
    assert_eq!((empty_root(), leaf_hash(b"")), (e, e));
    assert_eq!(Verifier::new(e, 0).status(), Status::Verified, "零块包：不用喂");
    let mut one = Verifier::new(e, 1);
    assert_eq!(one.status(), Status::Feeding, "一个空块的包：得把那块喂进来");
    assert_eq!(one.feed(0, b"x", e), Outcome::Bad);
    assert_eq!(one.feed(0, b"", e), Outcome::Accepted);
    assert_eq!(one.status(), Status::Verified);
}

/// 随机篡改：块体翻位/截短（叶不动）当场判坏；块体与叶一起换（表被动过）
/// 单块过得去、收齐必是 RootMismatch；原样才 Verified。
#[test]
fn verified_holds_only_when_every_block_matches_the_signed_tree() {
    let mut rng = Rng(0xCA5);
    let mut tampered_table = 0usize;
    for _ in 0..400 {
        let n = rng.below(24) as usize;
        let mut blocks: Vec<Vec<u8>> = Vec::new();
        let mut leaves = Vec::new();
        for _ in 0..n {
            let b: Vec<u8> = (0..rng.below(70)).map(|_| rng.next() as u8).collect();
            leaves.push(leaf_hash(&b));
            blocks.push(b);
        }
        let root = root_of(&leaves);
        let mode = rng.below(4);
        let at = rng.below(n.max(1) as u64) as usize;
        match mode {
            1 if n > 0 => {
                // 块体动、叶不动
                if blocks[at].is_empty() {
                    blocks[at].push(1);
                } else {
                    let k = rng.below(blocks[at].len() as u64) as usize;
                    blocks[at][k] ^= 1 << rng.below(8);
                }
            }
            2 if n > 0 => {
                // 块体与叶一起换：树头表被动过
                let mut other = body(1 + rng.below(50) as usize, rng.next() as u8);
                if other == blocks[at] {
                    other[0] ^= 0xff;
                }
                leaves[at] = leaf_hash(&other);
                blocks[at] = other;
                tampered_table += 1;
            }
            3 if n > 0 => {
                if blocks[at].is_empty() {
                    blocks[at].push(7);
                } else {
                    blocks[at].pop();
                }
            }
            _ => {}
        }
        let mut v = Verifier::new(root, n as u64);
        let mut hit_bad = false;
        for i in 0..n {
            match v.feed(i as u64, &blocks[i], leaves[i]) {
                Outcome::Accepted => {}
                out => {
                    assert_eq!(out, Outcome::Bad, "mode={mode} n={n} i={i}");
                    assert_eq!(i, at, "判坏的块正是被动过的那块");
                    hit_bad = true;
                    break;
                }
            }
        }
        let want = match mode {
            1 | 3 if n > 0 => {
                assert!(hit_bad);
                Status::Feeding
            }
            2 if n > 0 => Status::RootMismatch,
            _ => Status::Verified,
        };
        assert_eq!(v.status(), want, "mode={mode} n={n}");
    }
    assert!(tampered_table > 50, "样本里要有足量「表被动过」的包（{tampered_table}）");
}

/// 登记簿整笔生效：一笔里混着不认识的键、归零的键、塞不下的量——整笔拒，
/// 表一个字节不动（克隆对拍）；归零的条目再装即复活、不另开物理条目。
#[test]
fn registry_batches_are_all_or_nothing_and_zero_ref_entries_revive() {
    let k = |i: u64| digest256(&i.to_be_bytes());
    let mut r = Registry::<4, 2>::new();
    assert_eq!(r.install(&[k(1), k(2), k(3)]), Ok(3));
    assert_eq!(r.link_user(7, "app"), Ok(true));
    // 塞不下的一笔：3 + 2 个新键 > 4 槽——整笔拒，表不动。
    let before = r;
    assert_eq!(r.install(&[k(5), k(6)]), Err(Error::Full));
    assert_eq!(r, before);
    // 不认识的键混在一笔里：整笔拒。
    assert_eq!(r.uninstall(&[k(1), k(99)]), Err(Error::Unknown(k(99))));
    assert_eq!(r, before);
    // 卸 k(2) 归零；再把归零的键混进一笔：整笔拒，同笔里 k(1) 的计数不动。
    assert_eq!(r.uninstall(&[k(2)]), Ok(1));
    assert_eq!(r.refs(&k(2)), Some(0));
    let before = r;
    assert_eq!(r.uninstall(&[k(1), k(2)]), Err(Error::Exhausted(k(2))));
    assert_eq!(r, before);
    assert!(!r.remove(&k(1)), "还有引用的键摘不掉");
    assert_eq!(r, before);
    // 再装归零的键：条目复活（不占新槽），同笔里新键才占槽。
    assert_eq!(r.install(&[k(2), k(4)]), Ok(1));
    assert_eq!((r.len(), r.refs(&k(2)), r.in_use()), (4, Some(1), 4));
    assert_eq!(r.install(&[k(4), k(4), k(2)]), Ok(0), "都已认识，重复键只算一次");
    assert_eq!((r.refs(&k(4)), r.refs(&k(2))), (Some(2), Some(2)));
    // 回收摘掉一个归零条目，腾出的槽给下一笔用。
    assert_eq!(r.uninstall(&[k(3)]), Ok(1));
    assert!(r.remove(&k(3)));
    assert_eq!(r.len(), 3);
    assert_eq!(r.install(&[k(3)]), Ok(1), "回收之后再装是新条目");
    assert_eq!(r.refs(&k(3)), Some(1));
    // 安装位：同用户同名只记一次、满员报 FULL、撤了腾位。
    assert_eq!(r.link_user(7, "app"), Ok(false));
    assert_eq!(r.link_user(8, "app"), Ok(true));
    assert_eq!(r.link_user(9, "app"), Err(Error::Full));
    assert_eq!(r.unlink_user(7, "nope"), Ok(false));
    assert_eq!(r.unlink_user(7, "app"), Ok(true));
    assert_eq!(r.link_user(9, "app"), Ok(true));
    assert_eq!(r.users(), 2);
    assert!(r.has_user(9, "app") && !r.has_user(7, "app"));
}

/// 路径遍历边界：名字带不了分隔符与 `@`（路径才拆得回去）；最长的合法名
/// 拼出的三条路径都在 [`PATH_MAX`] 内；放不下就报错，调用方的缓冲一字节不动。
#[test]
fn names_cannot_carry_a_separator_and_paths_fit_or_refuse_cleanly() {
    for bad in [
        "", ".", "..", "a/b", "a\\b", "a@b", "a:b", "a\0b", "a\nb", " app", "app ", "应用", "a;b",
        &"n".repeat(64),
    ] {
        assert!(!name_ok(bad), "{bad:?}");
    }
    for ok in ["a", "0", "A.b_C-9", "a.b.c", ".hidden", "trailing.", "-lead", &"n".repeat(63)] {
        assert!(name_ok(ok), "{ok:?}");
    }
    let hash = [0xabu8; 32];
    let hex = "ab".repeat(32);
    let long = "n".repeat(63);
    let text = |buf: &[u8], n: usize| String::from_utf8(buf[..n].to_vec()).unwrap();
    let mut out = [0xEEu8; PATH_MAX];
    let n = cas_path(&hash, &mut out).unwrap();
    let cas = text(&out, n);
    assert_eq!(cas, format!("/data/pkg/cas/{hex}"));
    let n = version_view(&long, &long, &mut out).unwrap();
    let view = text(&out, n);
    assert_eq!(view, format!("/app/pkg/{long}@{long}/"));
    let n = user_app(u32::MAX, &long, &mut out).unwrap();
    let user = text(&out, n);
    assert_eq!(user, format!("/data/user/4294967295/app/{long}"));
    assert_eq!(user_app(0, "x", &mut out), Ok("/data/user/0/app/x".len()));
    for (app, ver) in [("a/b", "1"), ("a@b", "1"), ("a", ".."), ("", "1"), (long.as_str(), "v@")] {
        assert_eq!(version_view(app, ver, &mut out), Err(Error::BadName), "{app:?}@{ver:?}");
    }
    assert_eq!(user_app(5, "a/b", &mut out), Err(Error::BadName));
    // 放不下就报错，调用方的缓冲一字节不动；恰合照写。
    for small in 0..cas.len() {
        let mut buf = vec![0xEEu8; small];
        assert_eq!(cas_path(&hash, &mut buf), Err(Error::NoRoom));
        assert!(buf.iter().all(|&b| b == 0xEE));
    }
    let mut exact = vec![0xEEu8; view.len()];
    assert_eq!(version_view(&long, &long, &mut exact), Ok(view.len()));
    assert_eq!(exact.as_slice(), view.as_bytes());
}
