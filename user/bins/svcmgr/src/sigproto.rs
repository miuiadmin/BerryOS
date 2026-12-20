//! P3 验签链协议锁（方向 9 防旁路首片）：svcmgr 产侧纯面外迁。
//!
//! 链路：本模块编码 argv 五参 + eco 词表 → spawn `bin/berry-verify` →
//! 消费侧 `hex8`/`parse_argv`（user/bins/berry-verify/src/main.rs）解析
//! 几何。**双侧不可共享 crate**——svcmgr 尺寸墙终裁（34 号 §98-2：
//! berry-crypto 链入 +1772B 结构性不可行；verify 是独立 bin），故协议
//! 锁定形态 = **双侧金向量测试钉同一张表**：改任一侧编码 → 该侧测试
//! 即红；表值双侧失同步 → 两侧注释互指「双侧同改」兜底。
//!
//! **wire 契约**：8 个小写 hex 字符 = 32 位偏移，最高位数字在前。产侧
//! 对 `u64` 只发低 32 位（cpio 几何域）；消费侧对 `len≠8`/大写/非 hex
//! 一律拒。原 main.rs `p3_hex8` 原文搬家（行为零漂移——同函数体）。

/// 产侧 hex8 定宽发射（berry-verify `hex8` 解析的产侧镜像——双侧金向量
/// 钉板：见本文件与 berry-verify `tests` 的同名 GOLDEN 表）。
pub fn hex8_encode(out: &mut [u8; 8], v: u64) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for i in 0..8 {
        out[7 - i] = HEX[((v >> (i * 4)) & 0xf) as usize];
    }
}

/// 五参 argv 几何编码（argv[1..=5] 序 = bap_off/bap_len/sig_off/sig_len/
/// pk_off——与 berry-verify `parse_argv` 的字段序互为镜像）。
pub fn verify_argv(
    out: &mut [[u8; 8]; 5],
    bap_off: u64,
    bap_len: u64,
    sig_off: u64,
    sig_len: u64,
    pk_off: u64,
) {
    hex8_encode(&mut out[0], bap_off);
    hex8_encode(&mut out[1], bap_len);
    hex8_encode(&mut out[2], sig_off);
    hex8_encode(&mut out[3], sig_len);
    hex8_encode(&mut out[4], pk_off);
}

/// eco `why` 词表（`eco: app <id> <why>`——七态精确拼写钉板；改拼写即
/// lib 测试红 + 既有 smoke 的 eco 行对拍面失同步）。
pub const ECO_SIG_OK: &[u8] = b"sig ok";
pub const ECO_SIG_BAD: &[u8] = b"sig bad";
pub const ECO_SIG_HANG: &[u8] = b"sig hang";
pub const ECO_SIG_NOSVC: &[u8] = b"sig nosvc";
pub const ECO_SIG_NOPK: &[u8] = b"sig nopk";
pub const ECO_SIG_SPAWN: &[u8] = b"sig spawn";
pub const ECO_SIG_DUP: &[u8] = b"sig dup";
/// product-locked 档拒绝进入 spawn 批；不改既有 sig bad 词义。
pub const ECO_SIG_REFUSED: &[u8] = b"sig-refused";

#[cfg(test)]
mod tests {
    use super::*;

    /// 协议金向量（与 berry-verify `tests::WIRE_GOLDEN` 同表——双侧同改；
    /// unilateral 编码漂移在本侧即红）。含截断形态：wire 32 位，u64 高
    /// 32 位不发（消费侧永不收到 >8 字符，其拒收面由消费侧测试钉）。
    const GOLDEN: &[(u64, &[u8; 8])] = &[
        (0x0000_0000, b"00000000"),
        (0x0000_0001, b"00000001"),
        (0x0000_000a, b"0000000a"),
        (0x0000_00ff, b"000000ff"),
        (0x1234_5678, b"12345678"),
        (0xdead_beef, b"deadbeef"),
        (0xffff_ffff, b"ffffffff"),
        (0x1_0000_0002, b"00000002"),
    ];

    #[test]
    fn wire_hex8_golden_encode() {
        for (v, s) in GOLDEN {
            let mut out = [0u8; 8];
            hex8_encode(&mut out, *v);
            assert_eq!(&out, *s, "encode {v:#x}");
        }
    }

    #[test]
    fn wire_hex8_is_lowercase_msb_first() {
        let mut out = [0u8; 8];
        hex8_encode(&mut out, 0xab_cd_1234);
        assert_eq!(&out, b"abcd1234");
        // 大写一律不出（消费侧拒大写——金向量之外的字面钉板）。
        assert!(out.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()));
    }

    #[test]
    fn wire_argv_order_matches_consumer_geom() {
        // 字段序 = 消费侧 parse_argv 的 Geom 构造序（bap_off/bap_len/
        // sig_off/sig_len/pk_off）——错序即双侧几何互换，验签必错包。
        let mut out = [[0u8; 8]; 5];
        verify_argv(&mut out, 1, 2, 0xdead_beef, 4, 5);
        assert_eq!(&out[0], b"00000001");
        assert_eq!(&out[1], b"00000002");
        assert_eq!(&out[2], b"deadbeef");
        assert_eq!(&out[3], b"00000004");
        assert_eq!(&out[4], b"00000005");
    }

    #[test]
    fn eco_word_table_is_exact() {
        // 七态精确拼写 + eco_app 24B why 帽内。
        let table = [
            (ECO_SIG_OK, "sig ok"),
            (ECO_SIG_BAD, "sig bad"),
            (ECO_SIG_HANG, "sig hang"),
            (ECO_SIG_NOSVC, "sig nosvc"),
            (ECO_SIG_NOPK, "sig nopk"),
            (ECO_SIG_SPAWN, "sig spawn"),
            (ECO_SIG_DUP, "sig dup"),
            (ECO_SIG_REFUSED, "sig-refused"),
        ];
        for (word, s) in table {
            assert_eq!(word, s.as_bytes());
            assert!(word.len() <= 24);
        }
        // 互异（拼写撞车 = eco 分型不可辨）。
        let mut seen: [&[u8]; 8] = [b""; 8];
        for (i, (word, _)) in table.iter().enumerate() {
            assert!(!seen[..i].contains(word));
            seen[i] = word;
        }
    }
}
