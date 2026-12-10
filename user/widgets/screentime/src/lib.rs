//! berry-screentime——G5 刀 20：屏幕使用时间本地加密防篡改记账。
//!
//! 绑定单调时钟+前台焦点：秒级统计应用活跃时长；SHA-256 链式哈希
//! 防篡改（block N 的 hash = SHA256(block N-1 hash || data N)）。
//!
//! 纯面纪律：时间累计/哈希链/焦点切换 = 零 I/O 纯函数。
//!
//! **防篡改面的边界**：哈希链是无密钥的 SHA-256——能证明「块与块之间没被
//! 单独改过」，挡不住能把整条链连同哈希一起重算的对手；「本地加密」那一半
//! （密钥或硬件信任根）不在本 crate，归接线刀。
#![cfg_attr(not(test), no_std)]

const NS_PER_SEC: u64 = 1_000_000_000;

/// SHA-256（FIPS 180-4；纯实现，零依赖、零分配——本 crate 不引 berry-crypto，
/// 标准向量在测试里钉板）。
pub fn sha256(data: &[u8]) -> [u8; 32] {
    /// 前三十二个素数的立方根的小数部分 × 2^32（FIPS 180-4 §4.2.2）。
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    /// 前八个素数的平方根的小数部分 × 2^32（初始哈希值）。
    const H0: [u32; 8] =
        [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];

    fn compress(h: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, word) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut v = *h;
        for (i, &k) in K.iter().enumerate() {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7].wrapping_add(s1).wrapping_add(ch).wrapping_add(k).wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v[7] = v[6];
            v[6] = v[5];
            v[5] = v[4];
            v[4] = v[3].wrapping_add(t1);
            v[3] = v[2];
            v[2] = v[1];
            v[1] = v[0];
            v[0] = t1.wrapping_add(t2);
        }
        for (a, b) in h.iter_mut().zip(v.iter()) {
            *a = a.wrapping_add(*b);
        }
    }

    let mut h = H0;
    let full_blocks = data.len() / 64;
    let mut block = [0u8; 64];
    for chunk in data.chunks_exact(64) {
        block.copy_from_slice(chunk);
        compress(&mut h, &block);
    }
    // 尾块填充：0x80、补零、末尾 64 位大端的位长——余下不足 56 字节填一块，否则两块。
    let rem = &data[full_blocks * 64..];
    let mut tail = [0u8; 128];
    tail[..rem.len()].copy_from_slice(rem);
    tail[rem.len()] = 0x80;
    let tail_len = if rem.len() < 56 { 64 } else { 128 };
    let bit_len = (data.len() as u64).wrapping_mul(8);
    tail[tail_len - 8..tail_len].copy_from_slice(&bit_len.to_be_bytes());
    block.copy_from_slice(&tail[..64]);
    compress(&mut h, &block);
    if tail_len == 128 {
        block.copy_from_slice(&tail[64..]);
        compress(&mut h, &block);
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// 单条使用记录——应用+起止时戳。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsageRecord {
    pub app_id: u32,
    /// 开始时刻（ns 单调钟）。
    pub start_ns: u64,
    /// 结束时刻。
    pub end_ns: u64,
}

impl UsageRecord {
    /// 活跃时长（ns）。
    pub fn duration_ns(&self) -> u64 {
        self.end_ns.saturating_sub(self.start_ns)
    }

    /// 活跃时长（秒——向下取整）。
    pub fn duration_secs(&self) -> u64 {
        self.duration_ns() / NS_PER_SEC
    }
}

/// 防篡改区块——哈希链节点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeBlock {
    pub records: [UsageRecord; 4],
    pub count: usize,
    /// 前块哈希。
    pub prev_hash: [u8; 32],
    /// 本块哈希 = SHA256(prev_hash || 记录数 || 在册记录)。
    pub hash: [u8; 32],
}

impl TimeBlock {
    /// 一块最多装的记录数。
    pub const CAP: usize = 4;

    pub fn genesis() -> TimeBlock {
        TimeBlock {
            records: [UsageRecord { app_id: 0, start_ns: 0, end_ns: 0 }; 4],
            count: 0,
            prev_hash: [0; 32],
            hash: sha256(&[]),
        }
    }

    /// 块里在册的记录。`count` 是持久化字段，读回来的块可能带野值——按容量钳住，
    /// 校验面不因一个坏计数下溢 panic（钳过之后哈希自然对不上）。
    fn live(&self) -> &[UsageRecord] {
        &self.records[..self.count.min(Self::CAP)]
    }

    /// 创建下一块（含本块全部记录；多过 [`Self::CAP`] 的记录不进块，按返回的
    /// `count` 对账）。
    pub fn next(prev: &TimeBlock, recs: &[UsageRecord]) -> TimeBlock {
        let count = recs.len().min(Self::CAP);
        let mut block = TimeBlock {
            records: [UsageRecord { app_id: 0, start_ns: 0, end_ns: 0 }; 4],
            count,
            prev_hash: prev.hash,
            hash: [0; 32],
        };
        block.records[..count].copy_from_slice(&recs[..count]);
        block.hash = block.rehash();
        block
    }

    /// 重算本块哈希（`prev_hash || 记录数 || 在册记录`）。记录数单独进摘要：
    /// 哈希输入是定长缓冲，记录数之外的字节恒零——不把计数算进去，把计数调大
    /// 「多出几条零记录」就验不出来。
    fn rehash(&self) -> [u8; 32] {
        let mut input = [0u8; 32 + 1 + 4 * 24];
        input[..32].copy_from_slice(&self.prev_hash);
        input[32] = self.live().len() as u8;
        for (i, r) in self.live().iter().enumerate() {
            let off = 33 + i * 24;
            input[off..off + 4].copy_from_slice(&r.app_id.to_le_bytes());
            input[off + 4..off + 12].copy_from_slice(&r.start_ns.to_le_bytes());
            input[off + 12..off + 20].copy_from_slice(&r.end_ns.to_le_bytes());
        }
        sha256(&input)
    }

    /// 验证哈希链——重算本块哈希，并与前块哈希对接。记录、记录数、前块哈希任一
    /// 被改过都报 false。
    pub fn verify_chain(&self, prev: &TimeBlock) -> bool {
        self.prev_hash == prev.hash && self.rehash() == self.hash
    }
}

/// 焦点追踪器——记录前台应用切换。
pub struct FocusTracker {
    pub current_app: u32,
    /// 当前段的起点（对齐到单调钟的整秒边界）。
    pub session_start: u64,
    /// 按应用累计秒数（定容 8 应用）。
    pub app_secs: [(u32, u64); 8],
    pub app_count: usize,
}

impl FocusTracker {
    /// 应用表容量。
    pub const APP_CAP: usize = 8;

    pub fn new(now_ns: u64) -> FocusTracker {
        FocusTracker {
            current_app: 0,
            session_start: now_ns,
            app_secs: [(0, 0); 8],
            app_count: 0,
        }
    }

    /// 焦点切换——结算前一应用的时长并开新段。
    ///
    /// 记账按单调钟的整秒边界切分：每个到期的整秒记给该秒结束时在前台的应用；
    /// 新段的起点对齐到 `now_ns` 之前的那个整秒边界——不足一秒的零头不丢。
    /// 此前每次切换都把零头清掉，切得越快记得越少（每 0.9 秒切一次的应用永远
    /// 记不上一秒）；现在所有应用的累计秒数之和恒等于经过的整秒数。
    ///
    /// 时钟回拨（`now_ns` 早于段起点）时不结算、起点不动——回拨的那一段等钟
    /// 追上来只记一遍。应用表满了（[`Self::APP_CAP`] 个之后）新应用不再入表，
    /// 它在前台的时间不记账。
    pub fn switch(&mut self, new_app: u32, now_ns: u64) {
        if now_ns >= self.session_start {
            let elapsed = (now_ns - self.session_start) / NS_PER_SEC;
            if elapsed > 0 {
                let live = self.app_count.min(Self::APP_CAP);
                for slot in self.app_secs[..live].iter_mut() {
                    if slot.0 == self.current_app {
                        slot.1 = slot.1.saturating_add(elapsed);
                        break;
                    }
                }
            }
            self.session_start = now_ns - (now_ns % NS_PER_SEC);
        }
        // 新应用注册（若未见过）
        let live = self.app_count.min(Self::APP_CAP);
        self.app_count = live;
        let known = self.app_secs[..live].iter().any(|(id, _)| *id == new_app);
        if !known && live < Self::APP_CAP {
            self.app_secs[live] = (new_app, 0);
            self.app_count = live + 1;
        }
        self.current_app = new_app;
    }

    /// 某应用的累计秒数。
    pub fn app_seconds(&self, app_id: u32) -> u64 {
        self.app_secs[..self.app_count.min(Self::APP_CAP)]
            .iter()
            .find(|(id, _)| *id == app_id)
            .map(|(_, s)| *s)
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn usage_record_duration() {
        let r = UsageRecord { app_id: 1, start_ns: 1_000_000_000, end_ns: 61_000_000_000 };
        assert_eq!(r.duration_secs(), 60);
    }

    #[test]
    fn hash_chain_genesis_next_verify() {
        let g = TimeBlock::genesis();
        let recs = [UsageRecord { app_id: 42, start_ns: 0, end_ns: 5_000_000_000 },
                     UsageRecord { app_id: 43, start_ns: 5_000_000_000, end_ns: 8_000_000_000 }];
        let b1 = TimeBlock::next(&g, &recs);
        assert!(b1.verify_chain(&g));
        let b2 = TimeBlock::next(&b1, &recs);
        assert!(b2.verify_chain(&b1));
    }

    #[test]
    fn hash_chain_tamper_detected() {
        let g = TimeBlock::genesis();
        let recs = [UsageRecord { app_id: 42, start_ns: 0, end_ns: 5_000_000_000 }];
        let mut b1 = TimeBlock::next(&g, &recs);
        // 篡改记录
        b1.records[0].app_id = 999;
        assert!(!b1.verify_chain(&g), "篡改后哈希不匹配");
    }

    #[test]
    fn focus_tracker_accumulate() {
        let mut ft = FocusTracker::new(0);
        ft.switch(10, 0);
        ft.switch(20, 30_000_000_000); // app 10 用 30s
        ft.switch(10, 50_000_000_000); // app 20 用 20s
        ft.switch(10, 80_000_000_000); // app 10 又 30s
        assert_eq!(ft.app_seconds(10), 60); // 30+30
        assert_eq!(ft.app_seconds(20), 20);
    }

    // ---- SHA-256 标准向量与填充边界 ----

    /// FIPS 180-4 的三条标准向量，外加块填充的各条边界（55 / 56 / 63 / 64 / 65 /
    /// 119 / 120 字节——一块还是两块、余下恰为零）与一段长输入。期望值取自
    /// Python `hashlib`（独立实现）。
    #[test]
    fn sha256_standard_vectors_and_padding_boundaries() {
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        let cases: [(usize, &str); 8] = [
            (55, "e7313d333c272e639f790978283f9eb392e843d0f29b7016828bb1daa4aac70b"),
            (56, "4324d65f3c103567f5589c710bc08f8523f929a9272e3af36fc968e52abc6c27"),
            (63, "81c80242132f230c3bd41b3e63bbcff16107339549214a99614ff26664625055"),
            (64, "39e3d7b6b5d075d37d053ad89b24b41bef4f3c29760c84447cab3f3be1882241"),
            (65, "aacca6ff74fdbb296d165a45cecfa04e5127bc008770fbbdd48006f2d2fae95e"),
            (119, "9ce7368e4daf32341631b492e80359dc9f594b48453cd0dd5bf0b19279cc177e"),
            (120, "7836b787757e95e58b3ca5aec90b1b004e8deba1e50e9675af9cabf1a13a04b5"),
            (1000, "1e9bc38cbf860b9ec31918b065f9b52476c549a782e0e7990bed8ce3868d2371"),
        ];
        for (n, want) in cases {
            let data: Vec<u8> = (0..n).map(|i| ((i * 7 + 3) & 0xFF) as u8).collect();
            assert_eq!(hex(&sha256(&data)), want, "长度 {n}");
        }
    }

    /// 一个字节的差别就换整张摘要（此前的桩哈希只看输入长度与前 24 字节）。
    #[test]
    fn sha256_covers_every_input_byte() {
        let base = [0u8; 200];
        for pos in [0usize, 23, 24, 31, 32, 63, 64, 100, 199] {
            let mut data = base;
            data[pos] ^= 0x01;
            assert_ne!(sha256(&data), sha256(&base), "第 {pos} 字节改了摘要不变");
        }
        // 只差在尾部零头的两段输入也不相同（长度进摘要）。
        assert_ne!(sha256(&[1u8, 2, 3, 0]), sha256(&[1u8, 2, 3]));
    }

    // ---- 哈希链的对抗面 ----

    fn two_records() -> [UsageRecord; 2] {
        [
            UsageRecord { app_id: 42, start_ns: 0, end_ns: 5_000_000_000 },
            UsageRecord { app_id: 43, start_ns: 5_000_000_000, end_ns: 8_000_000_000 },
        ]
    }

    /// 记录的每个字段、记录数、前块哈希、记录次序任一被改过都报 false。
    #[test]
    fn hash_chain_rejects_every_single_field_tamper() {
        let g = TimeBlock::genesis();
        let b1 = TimeBlock::next(&g, &two_records());
        assert!(b1.verify_chain(&g));

        let mut t = b1;
        t.records[0].start_ns += 1;
        assert!(!t.verify_chain(&g), "start_ns");
        let mut t = b1;
        t.records[1].end_ns -= 1;
        assert!(!t.verify_chain(&g), "end_ns");
        let mut t = b1;
        t.records[1].app_id = 44;
        assert!(!t.verify_chain(&g), "第二条记录的 app_id");
        let mut t = b1;
        t.records.swap(0, 1);
        assert!(!t.verify_chain(&g), "记录换序");
        let mut t = b1;
        t.count = 1;
        assert!(!t.verify_chain(&g), "记录数改小");
        let mut t = b1;
        t.count = 2 + 1;
        assert!(!t.verify_chain(&g), "记录数改大（多出一条零记录）");
        let mut t = b1;
        t.prev_hash[31] ^= 0x80;
        assert!(!t.verify_chain(&g), "前块哈希");
        let mut t = b1;
        t.hash[0] ^= 0x01;
        assert!(!t.verify_chain(&g), "本块哈希");

        // 换一个前块来接：哈希对不上。
        let other = TimeBlock::next(&g, &[]);
        assert!(!b1.verify_chain(&other));
    }

    /// `count` 是持久化字段：读回来的块带野值（远超容量）时校验面不 panic，照常
    /// 报违律。
    #[test]
    fn hash_chain_survives_a_corrupt_record_count() {
        let g = TimeBlock::genesis();
        let mut b1 = TimeBlock::next(&g, &two_records());
        b1.count = 200;
        assert!(!b1.verify_chain(&g));
        b1.count = usize::MAX;
        assert!(!b1.verify_chain(&g));
        // 记录数恰为容量时哈希照算照验。
        let four = TimeBlock::next(&g, &two_records()).records;
        let full = TimeBlock::next(&g, &[four[0], four[1], two_records()[0], two_records()[1]]);
        assert_eq!(full.count, 4);
        assert!(full.verify_chain(&g));
    }

    /// 一块最多装四条：多出的不进块，`count` 如实报四条；空块也能成链。
    #[test]
    fn block_caps_at_four_records() {
        let g = TimeBlock::genesis();
        let six: Vec<UsageRecord> = (0..6u32)
            .map(|i| UsageRecord { app_id: i, start_ns: u64::from(i) * 10, end_ns: u64::from(i) * 10 + 5 })
            .collect();
        let b = TimeBlock::next(&g, &six);
        assert_eq!(b.count, 4);
        assert_eq!(&b.records[..4], &six[..4]);
        assert!(b.verify_chain(&g));
        let empty = TimeBlock::next(&g, &[]);
        assert_eq!(empty.count, 0);
        assert!(empty.verify_chain(&g));
        let next = TimeBlock::next(&empty, &six[..4]);
        assert!(next.verify_chain(&empty));
    }

    // ---- 焦点记账的边界 ----

    /// 每 0.9 秒切一次：此前每次切换都把不足一秒的零头丢掉，十分钟也记不上一秒；
    /// 现在各应用累计秒数之和恒等于经过的整秒数。
    #[test]
    fn rapid_switching_does_not_lose_screen_time() {
        let mut ft = FocusTracker::new(0);
        ft.switch(1, 0);
        let step = 900_000_000u64;
        for i in 1..=100u64 {
            ft.switch(((i % 2) + 1) as u32, i * step);
        }
        let total = ft.app_seconds(1) + ft.app_seconds(2);
        assert_eq!(total, (100 * step) / 1_000_000_000, "切换 100 次（90 秒）之后");
        // 每次切换记 1 秒给切换前在前台的那个应用；第 11、21、…、91 次落回同一个整秒，
        // 那 9 次不记。偶数次的 50 次记给应用 2；奇数次的 49 次扣掉 9 次零头记给应用 1。
        assert_eq!(ft.app_seconds(1), 40);
        assert_eq!(ft.app_seconds(2), 50);
        assert_eq!(ft.session_start, 90_000_000_000, "段起点对齐到整秒边界");
    }

    /// 时钟回拨：那一拍不结算、起点不动，回拨段等钟追上来只记一遍。
    #[test]
    fn clock_rollback_is_not_counted_twice() {
        let mut ft = FocusTracker::new(0);
        ft.switch(1, 0);
        ft.switch(2, 100_000_000_000);
        assert_eq!(ft.app_seconds(1), 100);
        ft.switch(3, 90_000_000_000); // 回拨 10 秒
        assert_eq!(ft.app_seconds(2), 0);
        assert_eq!(ft.session_start, 100_000_000_000, "起点不跟着往回走");
        ft.switch(4, 105_000_000_000);
        assert_eq!(ft.app_seconds(3), 5, "只记追上来的那 5 秒");
    }

    /// 应用表满 8 个之后，第 9 个应用不入表、它在前台的时间不记账，在表的 8 个照记；
    /// `app_count` 是公开字段，带野值时读面与记账面都不 panic。
    #[test]
    fn app_table_is_capped_at_eight() {
        let mut ft = FocusTracker::new(0);
        for app in 1..=9u32 {
            ft.switch(app, u64::from(app) * 10_000_000_000);
        }
        ft.switch(1, 100_000_000_000);
        assert_eq!(ft.app_count, 8);
        assert_eq!(ft.app_seconds(9), 0, "第 9 个应用不入表");
        // 应用 1 的那 10 秒是第 20 秒切走时记的；第 90 到 100 秒那一段属于第 9 个应用，不记。
        assert_eq!(ft.app_seconds(1), 10);
        let mut total = 0;
        for app in 1..=8u32 {
            total += ft.app_seconds(app);
        }
        assert_eq!(total, 80, "在表的 8 个应用各 10 秒");

        let mut broken = FocusTracker::new(0);
        broken.app_count = usize::MAX;
        broken.switch(7, 5_000_000_000);
        assert_eq!(broken.app_count, 8, "野值按容量钳住");
        assert_eq!(broken.app_seconds(7), 0);
        broken.switch(7, 15_000_000_000);
        assert_eq!(broken.app_seconds(7), 0, "表满：第 9 个应用不入表");
    }
}
