//! berry-pkgtx —— 卸载意图日志 v1 编解码与五方顺序状态机纯核 crate（pkgmgr 总体
//! 设计契约四「五方两阶段零残留原子卸载」的算法面：`.agents/plans/pkgmgr/design.md` §四）。
//!
//! **草案 v1、非冻结面**：意图日志的布局由本刀定，真实消费者接线时可以改。
//!
//! 家族形态照 berry-aiproto：零 unsafe、零 IO、零堆分配；唯一的依赖是仓内的
//! berry-lifecycle（校验和单源）。`cfg_attr(not(test), no_std)`——库本体 no_std
//! （workspace none-target 全量构建可编），test 构建放开 std 仅为测试挂具。五方
//! （appd / workmgr / notifyd / intentd / keystored / BerryFS / 块池）的真实 RPC 与
//! 落盘不在本 crate：这里只有日志的字节形与「下一步该谁、能不能擦」的判定。
//!
//! ## 两阶段（节题的落刀口径）
//!
//! 1. **意图落盘**：用户确认卸载时先写一条卸载意图日志（[`Tx::begin`] + [`Tx::encode`]），
//!    再开始派发——中途掉电，重启后从日志恢复（[`decode`]），从首个未确认步续跑。
//! 2. **清账擦除**：五方全确认之后才允许擦除日志（[`Tx::erase`]）；提前擦除是 loud 拒。
//!    擦除之后再做水位对账（[`audit::reconcile`]）——日志还在时对账恒拒。
//!
//! ## 意图日志 v1（74 字节定长，多字节小端）
//!
//! | 偏移 | 长 | 字段 |
//! |---|---|---|
//! | 0 | 4 | magic `UTX` + 版本 `1` |
//! | 4 | 1 | `app_id_len`（1..=63） |
//! | 5 | 63 | 应用标识，NUL 填充（填充段必须干净） |
//! | 68 | 1 | `cursor`：已确认的步数（0..=5） |
//! | 69 | 1 | `acks`：五方确认位（第 i 位 = 第 i+1 步已确认）——确认是严格按序的，所以它恒为前缀掩码 |
//! | 70 | 4 | CRC-32（`berry-lifecycle::crc32`，覆盖前 70 字节） |
//!
//! 任一字段越域、确认位不是前缀、校验和不对都是 loud 拒（[`TxErr`]）——半写、翻转、
//! 别的文件冒充，在 [`decode`] 一道被咬住。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

use berry_lifecycle::crc32;

pub mod audit;
pub mod desktop;

/// 应用标识最长几个字节。
pub const APP_ID_MAX: usize = 63;
/// 意图日志的长度（字节）。
pub const LOG_LEN: usize = 74;
/// 五方步数。
pub const STEPS: usize = 5;

const MAGIC: [u8; 4] = *b"UTX\x01";
const OFF_ID_LEN: usize = 4;
const OFF_ID: usize = 5;
const OFF_CURSOR: usize = OFF_ID + APP_ID_MAX;
const OFF_ACKS: usize = OFF_CURSOR + 1;
const OFF_CRC: usize = OFF_ACKS + 1;

/// 卸载的五步，顺序即条款 1 到 5 的次序（判别值 = 零基步号）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 条款 1：指令 appd 终止目标 Job 全部进程并销毁内存墓碑槽。
    KillJobs,
    /// 条款 2：指令 workmgr、notifyd、intentd 原子注销定时唤醒、屏幕通知、快捷方式与 App Links 路由表。
    RevokeRoutes,
    /// 条款 3：指令 keystored 永久擦除该应用命名空间绑定的全部私钥与硬件计数器槽。
    WipeKeys,
    /// 条款 4：指令 BerryFS 销毁 `/app/data/<id>`、`/app/cache/<id>` 的 Inode 子树及派生 FBE 目录密钥。
    DestroyData,
    /// 条款 5：递减 `/data/pkg/cas/` 对应块引用计数（归零即回收物理空间）。
    DecrCasRefs,
}

impl Step {
    /// 全部五步，按条款次序。
    pub const ALL: [Step; STEPS] = [
        Step::KillJobs,
        Step::RevokeRoutes,
        Step::WipeKeys,
        Step::DestroyData,
        Step::DecrCasRefs,
    ];

    /// 条款号（1 到 5）。
    pub const fn n(self) -> u8 {
        self as u8 + 1
    }

    /// 零基步号。
    pub const fn index(self) -> usize {
        self as usize
    }

    /// 这一步的执行方。
    pub const fn actor(self) -> &'static str {
        match self {
            Step::KillJobs => "appd",
            Step::RevokeRoutes => "workmgr/notifyd/intentd",
            Step::WipeKeys => "keystored",
            Step::DestroyData => "BerryFS",
            Step::DecrCasRefs => "pkgmgr",
        }
    }
}

/// 应用标识合规：一到 [`APP_ID_MAX`] 个字节，只含字母、数字、点、下划线与连字符，不是
/// `.` 也不是 `..`。
pub fn app_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= APP_ID_MAX
        && id != "."
        && id != ".."
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// 状态机与日志面的错。都是 loud。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxErr {
    /// 应用标识不合规。
    BadAppId,
    /// `out` 放不下一条日志（一个字节都不写）。
    NoRoom,
    /// 日志结构越域（长度、magic、标识长、游标、确认位、填充……）。
    BadLog(&'static str),
    /// 校验和不对（半写或翻转）。
    BadChecksum,
    /// 越序确认：`got` 不是此刻该确认的那一步（`expected` = 此刻期望的那一步，`None` = 五步都已确认）。
    OutOfOrder {
        /// 传来确认的那一步。
        got: Step,
        /// 此刻期望被确认的那一步。
        expected: Option<Step>,
    },
    /// 五方还没全确认就想擦除日志。
    NotDone,
}

/// 一次卸载事务：应用标识 + 已确认到第几步。状态只在 [`Tx::confirm`] 里按序前进。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tx {
    id: [u8; APP_ID_MAX],
    id_len: u8,
    cursor: u8,
}

/// `cursor` 步已确认时的前缀掩码（0..=5 依次为 `0b00000`..=`0b11111`）。
const fn mask(cursor: u8) -> u8 {
    let n = if cursor as usize >= STEPS { STEPS } else { cursor as usize };
    ((1u16 << n) - 1) as u8
}

impl Tx {
    /// 开一笔卸载事务（意图落盘之前的状态：零步确认）。标识不合规是 [`TxErr::BadAppId`]。
    pub fn begin(app_id: &str) -> Result<Tx, TxErr> {
        if !app_id_ok(app_id) {
            return Err(TxErr::BadAppId);
        }
        let mut id = [0u8; APP_ID_MAX];
        id[..app_id.len()].copy_from_slice(app_id.as_bytes());
        Ok(Tx { id, id_len: app_id.len() as u8, cursor: 0 })
    }

    /// 应用标识。
    pub fn app_id(&self) -> &str {
        core::str::from_utf8(&self.id[..self.id_len as usize]).unwrap_or("")
    }

    /// 已确认的步数（0..=5）。
    pub fn confirmed(&self) -> usize {
        self.cursor as usize
    }

    /// 下一个该派发的步（首个未确认步）；五步都确认了是 `None`。前一步没确认，这一步
    /// 就一直回来——已确认的步不会再出现（重放不重发）。
    pub fn next(&self) -> Option<Step> {
        Step::ALL.get(self.cursor as usize).copied()
    }

    /// 五方全确认。
    pub fn all_confirmed(&self) -> bool {
        self.cursor as usize == STEPS
    }

    /// 确认一步：只有「此刻该确认的那一步」收得下，越序、重复、全部确认之后的确认都是
    /// [`TxErr::OutOfOrder`]，状态不动。确认之后调用方应重新落盘日志（[`Self::encode`]）。
    pub fn confirm(&mut self, step: Step) -> Result<(), TxErr> {
        let expected = self.next();
        if expected != Some(step) {
            return Err(TxErr::OutOfOrder { got: step, expected });
        }
        self.cursor += 1;
        Ok(())
    }

    /// 清账擦除的许可：五方全确认才给；否则 [`TxErr::NotDone`]。
    pub fn erase(&self) -> Result<(), TxErr> {
        if self.all_confirmed() {
            Ok(())
        } else {
            Err(TxErr::NotDone)
        }
    }

    /// 把日志编成 74 字节写进 `out`，回长度；放不下是 [`TxErr::NoRoom`]（不动 `out`）。
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, TxErr> {
        if out.len() < LOG_LEN {
            return Err(TxErr::NoRoom);
        }
        out[..4].copy_from_slice(&MAGIC);
        out[OFF_ID_LEN] = self.id_len;
        out[OFF_ID..OFF_CURSOR].copy_from_slice(&self.id);
        out[OFF_CURSOR] = self.cursor;
        out[OFF_ACKS] = mask(self.cursor);
        let crc = crc32(&out[..OFF_CRC]);
        out[OFF_CRC..LOG_LEN].copy_from_slice(&crc.to_le_bytes());
        Ok(LOG_LEN)
    }
}

/// 从持久化的日志恢复事务（掉电重放）。长度、magic、标识、游标、确认位、填充、校验和
/// 任何一处不对都是 loud 拒。
pub fn decode(m: &[u8]) -> Result<Tx, TxErr> {
    if m.len() != LOG_LEN {
        return Err(TxErr::BadLog("len"));
    }
    if m[..4] != MAGIC {
        return Err(TxErr::BadLog("magic"));
    }
    let id_len = m[OFF_ID_LEN] as usize;
    if id_len == 0 || id_len > APP_ID_MAX {
        return Err(TxErr::BadLog("id-len"));
    }
    if m[OFF_ID + id_len..OFF_CURSOR].iter().any(|&b| b != 0) {
        return Err(TxErr::BadLog("pad"));
    }
    let (cursor, acks) = (m[OFF_CURSOR], m[OFF_ACKS]);
    if cursor as usize > STEPS || acks != mask(cursor) {
        return Err(TxErr::BadLog("cursor"));
    }
    let id = core::str::from_utf8(&m[OFF_ID..OFF_ID + id_len]).map_err(|_| TxErr::BadLog("id"))?;
    if !app_id_ok(id) {
        return Err(TxErr::BadLog("id"));
    }
    let want = crc32(&m[..OFF_CRC]);
    if want.to_le_bytes() != m[OFF_CRC..] {
        return Err(TxErr::BadChecksum);
    }
    let mut buf = [0u8; APP_ID_MAX];
    buf.copy_from_slice(&m[OFF_ID..OFF_CURSOR]);
    Ok(Tx { id: buf, id_len: id_len as u8, cursor })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 走到「已确认 k 步」的事务与它落盘的日志。
    fn walked(k: usize) -> (Tx, [u8; LOG_LEN]) {
        let mut tx = Tx::begin("com.acme.app").unwrap();
        for step in Step::ALL.iter().take(k) {
            tx.confirm(*step).unwrap();
        }
        let mut log = [0xEEu8; LOG_LEN];
        tx.encode(&mut log).unwrap();
        (tx, log)
    }

    #[test]
    fn five_steps_go_in_contract_order_and_only_then_can_the_log_be_erased() {
        let mut tx = Tx::begin("com.acme.app").unwrap();
        assert_eq!(tx.confirmed(), 0);
        for (i, step) in Step::ALL.iter().enumerate() {
            assert_eq!(step.n() as usize, i + 1, "判别值即条款序");
            assert_eq!(tx.next(), Some(*step), "第 {} 步在该确认之前一直回来", i + 1);
            assert_eq!(tx.next(), Some(*step));
            assert_eq!(tx.erase(), Err(TxErr::NotDone), "没走完不许擦");
            tx.confirm(*step).unwrap();
            assert_eq!(tx.confirmed(), i + 1);
            assert_eq!(tx.all_confirmed(), i + 1 == STEPS, "只有第五步确认之后才算全确认");
        }
        assert_eq!(tx.next(), None, "五步都确认了就没有下一步");
        assert!(tx.all_confirmed());
        assert_eq!(tx.erase(), Ok(()));
        assert_eq!(tx.app_id(), "com.acme.app");
        // 全确认之后再来一次确认：拒，不动。
        assert_eq!(tx.confirm(Step::DecrCasRefs), Err(TxErr::OutOfOrder { got: Step::DecrCasRefs, expected: None }));
        assert!(tx.all_confirmed());
    }

    #[test]
    fn replay_after_power_loss_resumes_at_the_first_unconfirmed_step() {
        for k in 0..=STEPS {
            let (tx, log) = walked(k);
            // 掉电重启：只凭日志恢复。
            let mut restored = decode(&log).unwrap();
            assert_eq!(restored, tx, "恢复出同样的事务（已确认 {k} 步）");
            assert_eq!(restored.confirmed(), k);
            // 续跑：从第 k+1 步起，前 k 步不再出现。
            let mut sent = std::vec::Vec::new();
            while let Some(step) = restored.next() {
                sent.push(step);
                let mut again = [0u8; LOG_LEN];
                restored.encode(&mut again).unwrap();
                restored = decode(&again).unwrap();
                restored.confirm(step).unwrap();
            }
            assert_eq!(sent, Step::ALL[k..].to_vec(), "重放不重发前 {k} 步");
            assert_eq!(restored.erase(), Ok(()));
        }
    }

    #[test]
    fn out_of_order_or_repeated_confirmation_is_refused_and_leaves_the_state_alone() {
        let mut tx = Tx::begin("app").unwrap();
        // 一步没确认就想确认后面的：拒。
        for step in Step::ALL.iter().skip(1) {
            assert_eq!(
                tx.confirm(*step),
                Err(TxErr::OutOfOrder { got: *step, expected: Some(Step::KillJobs) }),
                "{step:?}"
            );
            assert_eq!(tx, Tx::begin("app").unwrap(), "拒了不动状态");
        }
        tx.confirm(Step::KillJobs).unwrap();
        // 重复确认已确认过的：拒。
        assert_eq!(tx.confirm(Step::KillJobs), Err(TxErr::OutOfOrder { got: Step::KillJobs, expected: Some(Step::RevokeRoutes) }));
        assert_eq!(tx.confirmed(), 1);
        // 跳着确认：拒。
        assert_eq!(tx.confirm(Step::WipeKeys), Err(TxErr::OutOfOrder { got: Step::WipeKeys, expected: Some(Step::RevokeRoutes) }));
        assert_eq!(tx.confirmed(), 1);
        tx.confirm(Step::RevokeRoutes).unwrap();
        assert_eq!(tx.confirmed(), 2);
        // 擦除许可：还差三步。
        assert_eq!(tx.erase(), Err(TxErr::NotDone));
    }

    #[test]
    fn a_single_bit_flipped_anywhere_in_the_log_is_refused() {
        let (_, log) = walked(3);
        assert!(decode(&log).is_ok());
        let mut by_field = std::collections::BTreeMap::new();
        for bit in 0..LOG_LEN * 8 {
            let mut bad = log;
            bad[bit / 8] ^= 1 << (bit % 8);
            let err = decode(&bad).unwrap_err();
            *by_field.entry(std::format!("{err:?}")).or_insert(0usize) += 1;
        }
        // 592 个单比特翻转全拒；校验和那一道独立兜住「结构看着还对」的翻转。
        let total: usize = by_field.values().sum();
        assert_eq!(total, LOG_LEN * 8);
        assert!(by_field.contains_key("BadChecksum"), "{by_field:?}");
        // 两处同位翻转（标识里翻一位、校验和里也翻一位）这种 CRC 管不到的，交给结构执法的
        // 面能挡多少挡多少——不在单比特的验收面里。
    }

    #[test]
    fn structurally_damaged_logs_are_refused_by_name() {
        let (_, log) = walked(2);
        let at = |o: usize, v: u8| {
            let mut m = log;
            m[o] = v;
            m
        };
        // 长度：短一个字节、长一个字节、空。
        assert_eq!(decode(&log[..LOG_LEN - 1]), Err(TxErr::BadLog("len")));
        let mut longer = log.to_vec();
        longer.push(0);
        assert_eq!(decode(&longer), Err(TxErr::BadLog("len")));
        assert_eq!(decode(&[]), Err(TxErr::BadLog("len")));
        // magic 与版本。
        assert_eq!(decode(&at(0, b'X')), Err(TxErr::BadLog("magic")));
        assert_eq!(decode(&at(3, 2)), Err(TxErr::BadLog("magic")));
        // 标识长 0 / 64。
        assert_eq!(decode(&at(OFF_ID_LEN, 0)), Err(TxErr::BadLog("id-len")));
        assert_eq!(decode(&at(OFF_ID_LEN, 64)), Err(TxErr::BadLog("id-len")));
        // 填充段不干净（校验和先重算，单看结构）。
        let mut m = log;
        m[OFF_ID + 12] = b'x';
        let c = crc32(&m[..OFF_CRC]);
        m[OFF_CRC..].copy_from_slice(&c.to_le_bytes());
        assert_eq!(decode(&m), Err(TxErr::BadLog("pad")));
        // 游标越域（6）与确认位不是前缀（游标 2 却只有第 2 位）。
        for (o, v) in [(OFF_CURSOR, 6), (OFF_ACKS, 0b010), (OFF_ACKS, 0)] {
            let mut m = log;
            m[o] = v;
            let c = crc32(&m[..OFF_CRC]);
            m[OFF_CRC..].copy_from_slice(&c.to_le_bytes());
            assert_eq!(decode(&m), Err(TxErr::BadLog("cursor")), "偏移 {o} 写 {v}");
        }
        // 全零与全 0xFF 的缓冲：magic 先拒；校验和错的（结构全对、CRC 字节翻一位）单列。
        assert_eq!(decode(&[0u8; LOG_LEN]), Err(TxErr::BadLog("magic")));
        assert_eq!(decode(&[0xFFu8; LOG_LEN]), Err(TxErr::BadLog("magic")));
        // 标识里的字节换成斜杠（校验和重算过）：结构执法拒。
        let mut m = log;
        m[OFF_ID] = b'/';
        let c = crc32(&m[..OFF_CRC]);
        m[OFF_CRC..].copy_from_slice(&c.to_le_bytes());
        assert_eq!(decode(&m), Err(TxErr::BadLog("id")));
        assert_eq!(decode(&at(OFF_CRC, log[OFF_CRC] ^ 1)), Err(TxErr::BadChecksum));
        assert_eq!(decode(&at(OFF_CRC + 3, log[OFF_CRC + 3] ^ 0x80)), Err(TxErr::BadChecksum));
    }

    #[test]
    fn encoding_is_deterministic_and_the_layout_is_pinned() {
        let (tx, log) = walked(3);
        assert_eq!(&log[..4], b"UTX\x01");
        assert_eq!(log[OFF_ID_LEN], 12);
        assert_eq!(&log[OFF_ID..OFF_ID + 12], b"com.acme.app");
        assert!(log[OFF_ID + 12..OFF_CURSOR].iter().all(|&b| b == 0));
        assert_eq!((log[OFF_CURSOR], log[OFF_ACKS]), (3, 0b111));
        assert_eq!(&log[OFF_CRC..], &crc32(&log[..OFF_CRC]).to_le_bytes());
        let mut again = [0u8; LOG_LEN];
        assert_eq!(tx.encode(&mut again), Ok(LOG_LEN));
        assert_eq!(again, log);
        assert_eq!(decode(&again).unwrap(), tx);
        // 编出的日志恒解得回来（每一步都试），且每步的游标与确认位逐一等于独立的前缀掩码。
        let want_masks: [u8; STEPS + 1] = [0b00000, 0b00001, 0b00011, 0b00111, 0b01111, 0b11111];
        for (k, &want_ack) in want_masks.iter().enumerate() {
            let (tx, log) = walked(k);
            assert_eq!(
                (log[OFF_CURSOR], log[OFF_ACKS]),
                (k as u8, want_ack),
                "已确认 {k} 步的前缀掩码应为 {want_ack:#07b}"
            );
            assert_eq!(decode(&log).unwrap(), tx);
        }
        // 游标 5 配 0b100000（缺少 - 1 的旧坏字节）必须被结构执法拒。
        let mut stale_all = walked(STEPS).1;
        stale_all[OFF_ACKS] = 1 << STEPS;
        let c = crc32(&stale_all[..OFF_CRC]);
        stale_all[OFF_CRC..].copy_from_slice(&c.to_le_bytes());
        assert_eq!(decode(&stale_all), Err(TxErr::BadLog("cursor")));
        // 放不下：拒且不动 out。
        let mut small = [0xEEu8; LOG_LEN - 1];
        assert_eq!(tx.encode(&mut small), Err(TxErr::NoRoom));
        assert_eq!(small, [0xEEu8; LOG_LEN - 1]);
        // 标识：恰 63 字节合规；空、点、斜杠、空白、非 ASCII、64 字节都不合规。
        assert_eq!(Tx::begin(""), Err(TxErr::BadAppId));
        assert_eq!(Tx::begin("."), Err(TxErr::BadAppId));
        assert_eq!(Tx::begin("a/b"), Err(TxErr::BadAppId));
        assert_eq!(Tx::begin("a b"), Err(TxErr::BadAppId));
        assert_eq!(Tx::begin("应用"), Err(TxErr::BadAppId));
        let too_long = "n".repeat(APP_ID_MAX + 1);
        assert_eq!(Tx::begin(&too_long), Err(TxErr::BadAppId));
        let long = "n".repeat(APP_ID_MAX);
        let tx = Tx::begin(&long).unwrap();
        let mut m = [0u8; LOG_LEN];
        tx.encode(&mut m).unwrap();
        assert_eq!(decode(&m).unwrap().app_id(), long);
    }

    #[test]
    fn random_buffers_never_panic_and_decode_to_nothing() {
        let mut rng = 0x2026_1208u64;
        let mut next = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let mut ok = 0usize;
        for len in 0..=LOG_LEN + 40 {
            for _ in 0..200 {
                let m: std::vec::Vec<u8> = (0..len).map(|_| next() as u8).collect();
                if decode(&m).is_ok() {
                    ok += 1;
                }
            }
        }
        assert_eq!(ok, 0, "纯随机字节不该凑出一条能过校验和的日志");
    }

    #[test]
    fn random_lifecycle_replays_and_audit_reconcile_match_reference_model() {
        use crate::audit::{reconcile, AuditErr, Levels};

        let mut rng: u64 = 0x9E37_79B9_2026_1209;
        let mut next = || -> u64 {
            rng = rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = rng;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        let want_masks: [u8; STEPS + 1] = [0b00000, 0b00001, 0b00011, 0b00111, 0b01111, 0b11111];
        let ids = ["a", "com.berry.notes", "pkg-01_v2", &"k".repeat(APP_ID_MAX)];

        let mut replays = 0usize;
        let mut completed = 0usize;
        let mut out_of_orders = 0usize;

        for seed in 0..30usize {
            let id = ids[seed % ids.len()];
            let mut tx = Tx::begin(id).unwrap();
            let mut cur = 0usize;
            let mut log = [0u8; LOG_LEN];
            assert_eq!(tx.encode(&mut log), Ok(LOG_LEN));
            let mut log_erased = false;
            let base = Levels {
                disk_used_blocks: 500 + seed as u64,
                keystored_slots: 8,
                notifyd_entries: 12,
                workmgr_entries: 3,
                extra: &[10, 20],
            };

            for _ in 0..120usize {
                let before = tx;
                match next() % 6 {
                    0 | 1 => {
                        let step = if next() % 2 == 0 && cur < STEPS {
                            Step::ALL[cur]
                        } else {
                            Step::ALL[(next() as usize) % STEPS]
                        };
                        let got = tx.confirm(step);
                        let expected = Step::ALL.get(cur).copied();
                        if expected == Some(step) {
                            assert_eq!(got, Ok(()));
                            cur += 1;
                            assert_eq!(tx.encode(&mut log), Ok(LOG_LEN));
                            assert_eq!((log[OFF_CURSOR], log[OFF_ACKS]), (cur as u8, want_masks[cur]));
                        } else {
                            assert_eq!(got, Err(TxErr::OutOfOrder { got: step, expected }));
                            assert_eq!(tx, before, "越序/重复确认不得改状态");
                            out_of_orders += 1;
                        }
                    }
                    2 => {
                        let restored = decode(&log).unwrap();
                        assert_eq!(restored, tx);
                        assert_eq!(restored.app_id(), id);
                        tx = restored;
                        replays += 1;
                    }
                    3 => {
                        let mut bad = log;
                        let bit = (next() as usize) % (LOG_LEN * 8);
                        bad[bit / 8] ^= 1 << (bit % 8);
                        assert!(decode(&bad).is_err(), "单比特翻转须被拒");
                    }
                    4 => {
                        let got = tx.erase();
                        if cur == STEPS {
                            assert_eq!(got, Ok(()));
                            log_erased = true;
                        } else {
                            assert_eq!(got, Err(TxErr::NotDone));
                        }
                    }
                    _ => {
                        if !log_erased {
                            assert_eq!(reconcile(false, &base, &base), Err(AuditErr::LogPresent));
                        } else {
                            assert_eq!(reconcile(true, &base, &base), Ok(()));
                            let mut leaky = base;
                            leaky.disk_used_blocks += 1;
                            assert_eq!(
                                reconcile(true, &base, &leaky),
                                Err(AuditErr::Mismatch {
                                    item: 0,
                                    baseline: base.disk_used_blocks,
                                    now: leaky.disk_used_blocks,
                                })
                            );
                        }
                    }
                }
                assert_eq!(tx.confirmed(), cur);
                assert_eq!(tx.all_confirmed(), cur == STEPS);
                assert_eq!(tx.next(), Step::ALL.get(cur).copied());
            }
            if cur == STEPS {
                assert_eq!(tx.erase(), Ok(()));
                completed += 1;
            }
        }
        assert!(replays > 200 && completed >= 20 && out_of_orders > 200);
    }
}
