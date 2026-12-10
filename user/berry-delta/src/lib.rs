//! berry-delta —— 块级差量计划纯核 crate（pkgmgr 总体设计契约二条款 1「块级差分
//! 下载」的算法面：`.agents/plans/pkgmgr/design.md` §二）。
//!
//! 家族形态照 berry-aiproto：零 unsafe、零 IO、零堆分配；唯一的依赖是仓内的
//! berry-crypto。`cfg_attr(not(test), no_std)`——库本体 no_std（workspace
//! none-target 全量构建可编），test 构建放开 std 仅为测试挂具。
//!
//! ## 差量计划（v1）
//!
//! 输入本地 `@<old_ver>` 与远端 `@<new_ver>` 两份块哈希清单，逐块给出取法
//! （[`Source`]）：哈希在本地有 = 复用；本地没有、但远端为它给了补丁且补丁的
//! 基线块在本地 = 以那块为基线合成；其余整块取回。复用优先于补丁（内容没变
//! 就不必合成）。计划只读两张清单，不触网、不读盘。
//!
//! 代价（v1 的已知界）：取法逐块现算、旧清单**线性查表**——O(新块数 × 旧块数)
//! 次哈希比较。包到上万块（2GiB / 64KiB ≈ 3 万块）时是十亿量级的比较，索引化
//! （调用方预排序后二分，或分页索引）留下一刀；本刀不分配，所以不在里面建表。
//!
//! ## 合成核（v1）
//!
//! [`synthesize`] 以调用方注入的闭包把补丁字节施加到基线块上——补丁格式与
//! 编解码（zstd 字典补丁自研还是另裁）不在本 crate，补丁字节对它是**不透明**的。
//! 合成结果一律用 `berry-crypto::sha512::digest256` 复核目标块哈希，不符即拒
//! （`None` 不作数）：补丁损坏、基线拿错、闭包写错，都在这一道被咬住。
//!
//! ## 来源核（v1）
//!
//! `key_lineage` 防降级水位与「异钥覆盖同名包须持合法轮换证明链」**不另立判定**：
//! [`check_upgrade`] 只是把签名信封交给 `berry-crypto::admit::verify_signed`
//! （锚走链：零链须锚钥即信封钥，带链须逐节点轮换签名验过）、把版本号交给
//! `berry-crypto::ledger::check_ver`（回降即拒）两道单源串起来。完整 Merkle 根
//! 复验归 berry-cas 流式验证核的接线刀。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

use berry_crypto::admit::{verify_signed, SigOk};
use berry_crypto::envelope::DIGEST_LEN;
use berry_crypto::ledger::{check_ver, Anchor, LedgerErr};
use berry_crypto::sha512::digest256;

/// 块哈希的长度（字节）：SHA-512/256，即 `digest256` 的输出长。
pub const HASH_LEN: usize = 32;

/// 计划里一块的取法。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// 本地 `@<old_ver>` 的第几块原样复用（哈希相同）。
    Reuse(u32),
    /// 以本地第几块为基线，施加远端给的补丁合成。
    Patch(u32),
    /// 本地没有可用的基线，从远端整块取回。
    Fetch,
}

/// 远端为一个新块给出的补丁：以旧版本的某一块（按哈希指认）为基线。基线不在
/// 本地时这条补丁用不上，那一块只能整块取回。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Patch {
    /// 它是 `@<new_ver>` 的第几块。
    pub new_index: u32,
    /// 基线块的哈希。
    pub base: [u8; HASH_LEN],
}

/// 一份计划的三类计数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// 复用的块数。
    pub reused: u32,
    /// 合成的块数。
    pub patched: u32,
    /// 整块取回的块数。
    pub fetched: u32,
}

impl Stats {
    /// 三类之和（= 新版本的块数）。
    pub fn total(&self) -> u32 {
        self.reused + self.patched + self.fetched
    }

    /// 取回流量（字节）：整块取回的按 `block_bytes` 算，合成的按调用方报的
    /// `patch_bytes` 算（补丁格式不在本 crate，大小由调用方给）。`None` = 乘加溢出。
    pub fn traffic_bytes(&self, block_bytes: u64, patch_bytes: u64) -> Option<u64> {
        (self.fetched as u64)
            .checked_mul(block_bytes)?
            .checked_add((self.patched as u64).checked_mul(patch_bytes)?)
    }
}

/// 计划面的错。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// 调用方给的 `out` 放不下整份计划（一份都不写）。
    NoRoom,
    /// 补丁施加不了（闭包拒了，或报的长度越出输出缓冲）。
    BadPatch,
    /// 合成结果的哈希不是目标块的哈希。
    HashMismatch,
}

/// 差量计划：对 `@<new_ver>` 的每一块给出取法。只读三份输入，不分配。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan<'a> {
    old: &'a [[u8; HASH_LEN]],
    new: &'a [[u8; HASH_LEN]],
    patches: &'a [Patch],
}

fn position(list: &[[u8; HASH_LEN]], hash: &[u8; HASH_LEN]) -> Option<u32> {
    list.iter().position(|h| h == hash).map(|i| i as u32)
}

impl<'a> Plan<'a> {
    /// 由两份块哈希清单与远端给的补丁表建计划。
    pub fn new(old: &'a [[u8; HASH_LEN]], new: &'a [[u8; HASH_LEN]], patches: &'a [Patch]) -> Self {
        Plan { old, new, patches }
    }

    /// 新版本的块数。
    pub fn len(&self) -> usize {
        self.new.len()
    }

    /// 一个块也没有。
    pub fn is_empty(&self) -> bool {
        self.new.is_empty()
    }

    /// 新版本第 `i` 块的取法；没有这一块回 `None`。
    pub fn step(&self, i: usize) -> Option<Source> {
        let hash = self.new.get(i)?;
        if let Some(j) = position(self.old, hash) {
            return Some(Source::Reuse(j)); // 内容没变：复用优先于补丁
        }
        for p in self.patches {
            if p.new_index as usize == i {
                if let Some(j) = position(self.old, &p.base) {
                    return Some(Source::Patch(j));
                }
            }
        }
        Some(Source::Fetch)
    }

    /// 把整份计划写进 `out`（第 `i` 项 = 新版本第 `i` 块的取法），回计数。
    /// `out` 放不下是 [`Error::NoRoom`]，一个都不写。
    pub fn write(&self, out: &mut [Source]) -> Result<Stats, Error> {
        if out.len() < self.new.len() {
            return Err(Error::NoRoom);
        }
        let mut stats = Stats::default();
        for i in 0..self.new.len() {
            out[i] = self.step(i).unwrap_or(Source::Fetch);
            match out[i] {
                Source::Reuse(_) => stats.reused += 1,
                Source::Patch(_) => stats.patched += 1,
                Source::Fetch => stats.fetched += 1,
            }
        }
        Ok(stats)
    }

    /// 只算计数、不写计划。
    pub fn stats(&self) -> Stats {
        let mut stats = Stats::default();
        for i in 0..self.new.len() {
            match self.step(i) {
                Some(Source::Reuse(_)) => stats.reused += 1,
                Some(Source::Patch(_)) => stats.patched += 1,
                _ => stats.fetched += 1,
            }
        }
        stats
    }
}

/// 合成新块：`apply` 把 `patch`（不透明字节）施加到基线块 `base` 上，结果写进
/// `out` 并回有效长（`None` = 施加不了）。合成结果一律以 `target`（新块的哈希）
/// 复核——[`Error::BadPatch`] / [`Error::HashMismatch`] 时 `out` 里的字节不作数。
pub fn synthesize(
    base: &[u8],
    patch: &[u8],
    target: &[u8; HASH_LEN],
    out: &mut [u8],
    apply: &mut dyn FnMut(&[u8], &[u8], &mut [u8]) -> Option<usize>,
) -> Result<usize, Error> {
    let n = apply(base, patch, out).ok_or(Error::BadPatch)?;
    if n > out.len() {
        return Err(Error::BadPatch);
    }
    if digest256(&out[..n]) != *target {
        return Err(Error::HashMismatch);
    }
    Ok(n)
}

/// 来源核的错：签名信封那道（berry-crypto 的 `Reason`）或防降级那道。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpgradeErr {
    /// `verify_signed` 拒了（结构、回声、锚走链、顶签名）。
    Sig(berry_crypto::admit::Reason),
    /// 版本号低于本地水位（回降）。
    Rollback(LedgerErr),
}

/// 升级包的来源核：签名信封按 `berry-crypto::admit::verify_signed` 单源验——异钥
/// （不是锚钥）又没有合法轮换证明链的信封在这里被拒；过了再按
/// `berry-crypto::ledger::check_ver` 核版本号不低于本地水位 `ver_max`。本 crate
/// 不另立任何判定。
pub fn check_upgrade(
    anchors: &[Anchor],
    lineage_echo: &[u8],
    bap_digest: &[u8; DIGEST_LEN],
    manifest_digest: &[u8; DIGEST_LEN],
    sig: &[u8],
    new_ver: u32,
    ver_max: u32,
) -> Result<SigOk, UpgradeErr> {
    let ok = verify_signed(anchors, lineage_echo, bap_digest, manifest_digest, sig).map_err(UpgradeErr::Sig)?;
    check_ver(new_ver, ver_max).map_err(UpgradeErr::Rollback)?;
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_crypto::admit::Reason;
    use berry_crypto::ed25519::{public_key, sign};
    use berry_crypto::envelope::{
        rot_message, top_message, ChainNode, SigEnvelopeV1, SigErr, ALG_ED25519_SHA512_256, CHAIN_NODES_MAX,
        ENVELOPE_MAX, LINEAGE_MAX, ROT_MSG_MAX, TOP_MSG_MAX,
    };
    use berry_crypto::ledger::AnchorType;
    use std::vec;
    use std::vec::Vec;

    const BLOCK: u64 = 64 * 1024;

    /// 第 `i` 块的哈希；`salt` 区分不同版本的同号块。
    fn h(i: u32, salt: u8) -> [u8; HASH_LEN] {
        digest256(&[salt, (i >> 24) as u8, (i >> 16) as u8, (i >> 8) as u8, i as u8])
    }

    #[test]
    fn five_percent_changed_blocks_cost_under_ten_percent_of_the_traffic() {
        const N: usize = 200;
        let old: Vec<[u8; HASH_LEN]> = (0..N as u32).map(|i| h(i, 1)).collect();
        let mut new = old.clone();
        for i in (0..N).step_by(20) {
            new[i] = h(i as u32, 2); // 每 20 块换 1 块 = 10 块 = 5%
        }
        let plan = Plan::new(&old, &new, &[]);
        let s = plan.stats();
        assert_eq!((s.reused, s.patched, s.fetched, s.total()), (190, 0, 10, 200));
        let traffic = s.traffic_bytes(BLOCK, 0).unwrap();
        assert!(traffic * 10 < N as u64 * BLOCK, "取回流量 {traffic} 须严格小于整包的 10%");
        let mut out = [Source::Fetch; N];
        assert_eq!(plan.write(&mut out), Ok(s));
        for i in 0..N {
            let want = if new[i] == old[i] { Source::Reuse(i as u32) } else { Source::Fetch };
            assert_eq!(out[i], want, "第 {i} 块");
        }
        // 有补丁可用时这 10 块走合成：整块取回归零。
        let patches: Vec<Patch> = (0..N)
            .filter(|&i| new[i] != old[i])
            .map(|i| Patch { new_index: i as u32, base: old[0] })
            .collect();
        let s = Plan::new(&old, &new, &patches).stats();
        assert_eq!((s.reused, s.patched, s.fetched), (190, 10, 0));
        assert_eq!(s.traffic_bytes(BLOCK, 1024), Some(10 * 1024), "流量只剩补丁本身");
    }

    #[test]
    fn identical_lists_fetch_nothing_even_when_reordered() {
        let old: Vec<[u8; HASH_LEN]> = (0..50u32).map(|i| h(i, 1)).collect();
        assert_eq!(Plan::new(&old, &old, &[]).stats(), Stats { reused: 50, patched: 0, fetched: 0 });
        let mut shuffled = old.clone();
        shuffled.rotate_left(17);
        let plan = Plan::new(&old, &shuffled, &[]);
        assert_eq!(plan.stats().fetched, 0, "换个次序也还是同一批块");
        for (i, want) in shuffled.iter().enumerate() {
            let j = old.iter().position(|x| x == want).unwrap() as u32;
            assert_eq!(plan.step(i), Some(Source::Reuse(j)));
        }
        assert!(Plan::new(&old, &[], &[]).is_empty());
        assert_eq!(plan.len(), 50);
        assert_eq!(plan.step(999), None);
        assert_eq!(
            Plan::new(&[], &old, &[]).stats(),
            Stats { reused: 0, patched: 0, fetched: 50 },
            "本地一块都没有：全部取回"
        );
        // 流量算术溢出如实报 None，不回绕。
        assert_eq!(Stats { reused: 0, patched: 0, fetched: u32::MAX }.traffic_bytes(u64::MAX, 0), None);
    }

    #[test]
    fn patches_route_through_a_base_that_is_local() {
        let old: Vec<[u8; HASH_LEN]> = (0..8u32).map(|i| h(i, 1)).collect();
        let mut new = old[..4].to_vec(); // 0..3 没变
        new.extend([h(100, 2), h(101, 2), h(102, 2), h(103, 2)]); // 4..7 是新块
        let patches = [
            Patch { new_index: 4, base: old[0] },    // 基线在本地 → 合成
            Patch { new_index: 5, base: old[7] },    // 基线在本地 → 合成
            Patch { new_index: 6, base: h(555, 9) }, // 基线不在本地 → 只能取回
            Patch { new_index: 0, base: old[3] },    // 给「没变的块」的补丁：复用优先，不理
            Patch { new_index: 99, base: old[1] },   // 指到不存在的块：不理
        ];
        let plan = Plan::new(&old, &new, &patches);
        let steps: Vec<Source> = (0..new.len()).map(|i| plan.step(i).unwrap()).collect();
        assert_eq!(
            steps,
            vec![
                Source::Reuse(0),
                Source::Reuse(1),
                Source::Reuse(2),
                Source::Reuse(3),
                Source::Patch(0),
                Source::Patch(7),
                Source::Fetch,
                Source::Fetch,
            ]
        );
        assert_eq!(plan.stats(), Stats { reused: 4, patched: 2, fetched: 2 });
    }

    #[test]
    fn write_refuses_a_short_buffer_without_writing_anything() {
        let old = [h(1, 1), h(2, 1)];
        let new = [h(1, 1), h(3, 2), h(4, 2)];
        let plan = Plan::new(&old, &new, &[]);
        let mut out = [Source::Fetch; 2];
        assert_eq!(plan.write(&mut out), Err(Error::NoRoom));
        assert_eq!(out, [Source::Fetch; 2]);
        let mut out = [Source::Fetch; 5];
        assert_eq!(plan.write(&mut out[..3]), Ok(Stats { reused: 1, patched: 0, fetched: 2 }));
        assert_eq!(out, [Source::Reuse(0), Source::Fetch, Source::Fetch, Source::Fetch, Source::Fetch]);
    }

    #[test]
    fn synthesis_is_judged_by_the_target_hash() {
        let base = b"the quick brown fox jumps over the lazy dog".to_vec();
        let mut want = base.clone();
        want[0] ^= 0x20;
        want[1] ^= 0x01;
        let patch: Vec<u8> = base.iter().zip(&want).map(|(b, w)| b ^ w).collect();
        let target = digest256(&want);
        // 测试自己的补丁格式：逐字节异或。
        let mut xor = |b: &[u8], p: &[u8], out: &mut [u8]| -> Option<usize> {
            if b.len() != p.len() || out.len() < b.len() {
                return None;
            }
            for i in 0..b.len() {
                out[i] = b[i] ^ p[i];
            }
            Some(b.len())
        };
        let mut out = [0xEEu8; 64];
        let n = synthesize(&base, &patch, &target, &mut out, &mut xor).unwrap();
        assert_eq!(&out[..n], &want[..]);
        // 补丁与基线对不上：闭包拒。
        assert_eq!(synthesize(&base, &patch[..5], &target, &mut out, &mut xor), Err(Error::BadPatch));
        // 拿错基线 / 目标哈希给错：闭包施展得开，哈希对不上。
        let mut wrong_base = base.clone();
        wrong_base[2] ^= 0xff;
        assert_eq!(synthesize(&wrong_base, &patch, &target, &mut out, &mut xor), Err(Error::HashMismatch));
        assert_eq!(synthesize(&base, &patch, &digest256(&base), &mut out, &mut xor), Err(Error::HashMismatch));
        // 输出缓冲太短：闭包拒。
        let mut tiny = [0u8; 4];
        assert_eq!(synthesize(&base, &patch, &target, &mut tiny, &mut xor), Err(Error::BadPatch));
        // 闭包谎报长度（越出输出缓冲）：不当数。
        let mut liar = |_: &[u8], _: &[u8], _: &mut [u8]| Some(usize::MAX);
        assert_eq!(synthesize(&base, &patch, &target, &mut out, &mut liar), Err(Error::BadPatch));
        // 空补丁空基线合成空块：目标得是空串的哈希。
        let empty = digest256(&[]);
        let mut nothing = |_: &[u8], _: &[u8], _: &mut [u8]| Some(0);
        assert_eq!(synthesize(b"", b"", &empty, &mut out, &mut nothing), Ok(0));
        assert_eq!(synthesize(b"", b"", &target, &mut out, &mut nothing), Err(Error::HashMismatch));
    }

    /// 造一份信封：`anchor_sk` 是锚的私钥；`chain_sk` 是轮换链上依次的新钥（每个
    /// 节点由上一把钥签）；顶签名由链尾那把（零链 = 锚钥）签。
    fn envelope(
        anchor_sk: &[u8; 32],
        chain_sk: &[[u8; 32]],
        lineage: &[u8],
        gen: u32,
        bap: &[u8; DIGEST_LEN],
        man: &[u8; DIGEST_LEN],
    ) -> Vec<u8> {
        let top_sk = chain_sk.last().unwrap_or(anchor_sk);
        let mut e = SigEnvelopeV1 {
            alg_id: ALG_ED25519_SHA512_256,
            lineage: [0; LINEAGE_MAX],
            lineage_len: lineage.len(),
            gen,
            pk: public_key(top_sk),
            pending: None,
            chain: [ChainNode { new_pk: [0; 32], rot_sig: [0; 64] }; CHAIN_NODES_MAX],
            chain_len: chain_sk.len(),
            top_sig: [0; 64],
        };
        e.lineage[..lineage.len()].copy_from_slice(lineage);
        let mut old_sk = *anchor_sk;
        for (node, sk) in e.chain.iter_mut().zip(chain_sk) {
            let new_pk = public_key(sk);
            let mut msg = [0u8; ROT_MSG_MAX];
            let n = rot_message(&public_key(&old_sk), &new_pk, gen, lineage, &mut msg).unwrap();
            node.new_pk = new_pk;
            node.rot_sig = sign(&old_sk, &msg[..n]);
            old_sk = *sk;
        }
        let mut buf = vec![0u8; ENVELOPE_MAX];
        let header_len = e.header_len();
        let len = e.encode(&mut buf).unwrap();
        let mut msg = [0u8; TOP_MSG_MAX];
        let n = top_message(&buf[..header_len], bap, man, &mut msg).unwrap();
        e.top_sig = sign(top_sk, &msg[..n]);
        assert_eq!(e.encode(&mut buf).unwrap(), len);
        buf[..len].to_vec()
    }

    #[test]
    fn a_foreign_key_without_a_rotation_chain_is_rejected_and_a_legal_chain_passes() {
        let (a, b, c) = ([0x11u8; 32], [0x22u8; 32], [0x33u8; 32]);
        let lineage = b"com-acme-app";
        let (bap, man) = (digest256(b"new package"), digest256(b"manifest"));
        let anchors = [Anchor { pk: public_key(&a), ty: AnchorType::System }];
        let run = |sig: &[u8], echo: &[u8]| check_upgrade(&anchors, echo, &bap, &man, sig, 5, 4);
        // 开发者 A 自己签（零链：锚钥即信封钥）：过，当前钥是 A 的。
        let ok = run(&envelope(&a, &[], lineage, 1, &bap, &man), lineage).unwrap();
        assert_eq!((ok.pk, ok.chain_len), (public_key(&a), 0));
        // 异钥 B 直接签、没有轮换链：锚走链的零链面拒。
        let err = run(&envelope(&b, &[], lineage, 1, &bap, &man), lineage).unwrap_err();
        assert_eq!(err, UpgradeErr::Sig(Reason::Sig(SigErr::KeyMismatch)));
        // A 依次轮换到 B 再到 C（每一步由上一把钥签），C 签顶：过，当前钥 = C，链长 2。
        let ok = run(&envelope(&a, &[b, c], lineage, 2, &bap, &man), lineage).unwrap();
        assert_eq!((ok.pk, ok.chain_len), (public_key(&c), 2));
        // 伪造轮换链（B 自己签「→ B」而不是 A 签）：拒。
        let err = run(&envelope(&b, &[b], lineage, 2, &bap, &man), lineage).unwrap_err();
        assert_eq!(err, UpgradeErr::Sig(Reason::Sig(SigErr::RotSigBad)));
        // 链合法但顶签名被翻了一位：拒。
        let mut tampered = envelope(&a, &[b], lineage, 2, &bap, &man);
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert_eq!(run(&tampered, lineage), Err(UpgradeErr::Sig(Reason::Sig(SigErr::TopSigBad))));
        // lineage 回声不符 / 包体摘要被换：拒。
        let err = run(&envelope(&a, &[], lineage, 1, &bap, &man), b"other-lineage").unwrap_err();
        assert_eq!(err, UpgradeErr::Sig(Reason::Sig(SigErr::LineageEcho)));
        let swapped = digest256(b"someone else's package");
        assert!(check_upgrade(&anchors, lineage, &swapped, &man, &envelope(&a, &[], lineage, 1, &bap, &man), 5, 4).is_err());
    }

    #[test]
    fn a_version_below_the_local_watermark_is_a_rollback() {
        let a = [0x11u8; 32];
        let lineage = b"com-acme-app";
        let (bap, man) = (digest256(b"pkg"), digest256(b"man"));
        let anchors = [Anchor { pk: public_key(&a), ty: AnchorType::System }];
        let sig = envelope(&a, &[], lineage, 1, &bap, &man);
        let chk = |ver: u32, ver_max: u32| check_upgrade(&anchors, lineage, &bap, &man, &sig, ver, ver_max);
        assert!(chk(4, 4).is_ok(), "同版本重装是幂等面");
        assert!(chk(5, 4).is_ok(), "升级");
        assert_eq!(chk(3, 4), Err(UpgradeErr::Rollback(LedgerErr::VerRollback)));
        assert_eq!(chk(0, 1), Err(UpgradeErr::Rollback(LedgerErr::VerRollback)));
        // 签名就不过的包：先报签名，轮不到水位。
        assert!(matches!(check_upgrade(&anchors, lineage, &bap, &man, &sig[..3], 9, 1), Err(UpgradeErr::Sig(_))));
    }

    #[test]
    fn random_manifests_multiple_patch_candidates_and_synthesis_match_reference_model() {
        let mut rng: u64 = 0xDE17_A202_6120_9001;
        let mut next = || -> u64 {
            rng = rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = rng;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };

        let mut hit_fallback_patch = 0usize;
        let mut hit_reuse_beats_patch = 0usize;
        let mut hit_synth_ok = 0usize;
        let mut hit_synth_tamper = 0usize;

        for _seed in 0..30u32 {
            let old_len = (next() % 24) as usize;
            let new_len = (next() % 28) as usize;
            let mut old_blocks: Vec<Vec<u8>> = (0..old_len)
                .map(|i| {
                    if i > 0 && next() % 5 == 0 {
                        vec![(i - 1) as u8; 32]
                    } else {
                        (0..32).map(|k| (next() as u8) ^ (k as u8)).collect()
                    }
                })
                .collect();
            if old_len >= 2 {
                // 故意制造一对同哈希重复块，验证 Reuse / Patch 稳定取首次出现下标。
                old_blocks[old_len - 1] = old_blocks[0].clone();
            }
            let old_hashes: Vec<[u8; HASH_LEN]> = old_blocks.iter().map(|b| digest256(b)).collect();

            let mut new_blocks: Vec<Vec<u8>> = Vec::with_capacity(new_len);
            let mut patches: Vec<Patch> = Vec::new();
            for i in 0..new_len {
                match next() % 4 {
                    0 if !old_blocks.is_empty() => {
                        let src = (next() as usize) % old_blocks.len();
                        new_blocks.push(old_blocks[src].clone());
                        if next() % 2 == 0 {
                            patches.push(Patch { new_index: i as u32, base: old_hashes[0] });
                            hit_reuse_beats_patch += 1;
                        }
                    }
                    1 if !old_blocks.is_empty() => {
                        let src = (next() as usize) % old_blocks.len();
                        let mut nb = old_blocks[src].clone();
                        nb[0] ^= 0x5A;
                        nb[17] ^= 0xA5;
                        new_blocks.push(nb);
                        // 首条候选基线不在本地、次条在本地：验证回退到第二条。
                        patches.push(Patch { new_index: i as u32, base: digest256(b"absent-base") });
                        patches.push(Patch { new_index: i as u32, base: old_hashes[src] });
                        hit_fallback_patch += 1;
                    }
                    _ => {
                        let nb: Vec<u8> = (0..32).map(|_| next() as u8).collect();
                        new_blocks.push(nb);
                        if next() % 3 == 0 {
                            patches.push(Patch { new_index: i as u32, base: digest256(b"missing") });
                        }
                    }
                }
            }
            let new_hashes: Vec<[u8; HASH_LEN]> = new_blocks.iter().map(|b| digest256(b)).collect();

            let plan = Plan::new(&old_hashes, &new_hashes, &patches);
            assert_eq!((plan.len(), plan.is_empty()), (new_len, new_len == 0));
            assert_eq!(plan.step(new_len), None);

            let mut want_steps = Vec::with_capacity(new_len);
            let mut want_stats = Stats::default();
            for (i, nh) in new_hashes.iter().enumerate() {
                let s = if let Some(j) = old_hashes.iter().position(|h| h == nh) {
                    want_stats.reused += 1;
                    Source::Reuse(j as u32)
                } else if let Some(j) = patches
                    .iter()
                    .filter(|p| p.new_index as usize == i)
                    .find_map(|p| old_hashes.iter().position(|h| *h == p.base))
                {
                    want_stats.patched += 1;
                    Source::Patch(j as u32)
                } else {
                    want_stats.fetched += 1;
                    Source::Fetch
                };
                assert_eq!(plan.step(i), Some(s));
                want_steps.push(s);
            }
            assert_eq!(plan.stats(), want_stats);
            assert_eq!(want_stats.total() as usize, new_len);

            if new_len > 0 {
                let mut short = vec![Source::Fetch; new_len - 1];
                assert_eq!(plan.write(&mut short), Err(Error::NoRoom));
                assert!(short.iter().all(|&s| s == Source::Fetch));
            }
            let mut got_steps = vec![Source::Fetch; new_len];
            assert_eq!(plan.write(&mut got_steps), Ok(want_stats));
            assert_eq!(got_steps, want_steps);

            let mut xor = |b: &[u8], p: &[u8], out: &mut [u8]| -> Option<usize> {
                if b.len() != p.len() || out.len() < b.len() {
                    return None;
                }
                for k in 0..b.len() {
                    out[k] = b[k] ^ p[k];
                }
                Some(b.len())
            };
            let mut out = [0u8; 64];
            for (i, step) in got_steps.iter().enumerate() {
                if let Source::Patch(j) = *step {
                    let base = &old_blocks[j as usize];
                    let target_bytes = &new_blocks[i];
                    let mut pbytes: Vec<u8> = base.iter().zip(target_bytes).map(|(a, b)| a ^ b).collect();
                    let n = synthesize(base, &pbytes, &new_hashes[i], &mut out, &mut xor).unwrap();
                    assert_eq!(&out[..n], target_bytes.as_slice());
                    hit_synth_ok += 1;
                    pbytes[0] ^= 1;
                    assert_eq!(
                        synthesize(base, &pbytes, &new_hashes[i], &mut out, &mut xor),
                        Err(Error::HashMismatch)
                    );
                    hit_synth_tamper += 1;
                }
            }
        }
        assert!(hit_fallback_patch > 20 && hit_reuse_beats_patch > 10 && hit_synth_ok > 20 && hit_synth_tamper == hit_synth_ok);
    }
}
