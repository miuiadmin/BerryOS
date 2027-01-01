//! PM 只读快照 v1。固定小端、无指针，不依赖 Rust 结构体布局。
//! 0x83/11：头 8B + 4 个物理域 × 20B + 32 个核 × 2B = 152B。
//! `duty` 是原始 EWMA 占空比 Q10，不是折过频/容的不变工作量。
use super::{EM_DOMAINS_MAX, EM_TIERS_MAX, UTIL_NR_CPU};

pub const SAMPLE_BYTES: usize = 8 + 20 * EM_DOMAINS_MAX + 2 * UTIL_NR_CPU;
const _: () = assert!(SAMPLE_BYTES == 152 && UTIL_NR_CPU == 32 && EM_DOMAINS_MAX == 4);

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Domain {
    pub mask: u32,
    pub tier: u32,
    pub capacity: u32,
    pub min_khz: u32,
    pub max_khz: u32,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Sample {
    pub online: u32,
    pub domains: [Domain; EM_DOMAINS_MAX],
    pub duty: [u32; UTIL_NR_CPU],
}

impl Sample {
    /// 缺席域全零；不同槽可以同档，但一个逻辑核只能由一个物理时钟域负责。
    pub fn valid(&self) -> bool {
        let mut seen = 0;
        for d in self.domains {
            if d == Domain::default() {
                continue;
            }
            if d.mask == 0
                || seen & d.mask != 0
                || d.tier >= EM_TIERS_MAX as u32
                || !(1..=1024).contains(&d.capacity)
                || d.min_khz == 0
                || d.min_khz > d.max_khz
            {
                return false;
            }
            seen |= d.mask;
        }
        seen != 0
            && seen == self.online
            && self
                .duty
                .iter()
                .enumerate()
                .all(|(cpu, &u)| u <= 1024 && (u == 0 || self.online & (1 << cpu) != 0))
    }

    pub fn encode(&self) -> Option<[u8; SAMPLE_BYTES]> {
        if !self.valid() {
            return None;
        }
        let mut out = [0; SAMPLE_BYTES];
        out[..4].copy_from_slice(b"BPM1");
        out[4..8].copy_from_slice(&self.online.to_le_bytes());
        let (domains, duty) = out[8..].split_at_mut(20 * EM_DOMAINS_MAX);
        for (row, d) in domains.chunks_exact_mut(20).zip(self.domains) {
            for (field, v) in row
                .chunks_exact_mut(4)
                .zip([d.mask, d.tier, d.capacity, d.min_khz, d.max_khz])
            {
                field.copy_from_slice(&v.to_le_bytes());
            }
        }
        for (field, v) in duty.chunks_exact_mut(2).zip(self.duty) {
            field.copy_from_slice(&(v as u16).to_le_bytes());
        }
        Some(out)
    }

    pub fn decode(raw: &[u8]) -> Option<Self> {
        if raw.len() != SAMPLE_BYTES || &raw[..4] != b"BPM1" {
            return None;
        }
        let mut out = Self {
            online: u32::from_le_bytes(raw[4..8].try_into().ok()?),
            ..Self::default()
        };
        let (domains, duty) = raw[8..].split_at(20 * EM_DOMAINS_MAX);
        for (row, d) in domains.chunks_exact(20).zip(&mut out.domains) {
            let field = |i: usize| u32::from_le_bytes([row[i], row[i + 1], row[i + 2], row[i + 3]]);
            *d = Domain {
                mask: field(0),
                tier: field(4),
                capacity: field(8),
                min_khz: field(12),
                max_khz: field(16),
            };
        }
        for (field, v) in duty.chunks_exact(2).zip(&mut out.duty) {
            *v = u32::from(u16::from_le_bytes([field[0], field[1]]));
        }
        out.valid().then_some(out)
    }
}

/// 0x83/12：BPM2 复用 v1 的时钟域与占空比布局，尾附在线核峰值访存停顿率。
/// 0 表示无加速请求，不代表设备一定有停顿计数器。
pub const SAMPLE_V2_BYTES: usize = SAMPLE_BYTES + 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleV2 {
    pub base: Sample,
    pub stall_q10: u32,
}

impl SampleV2 {
    pub fn encode(&self) -> Option<[u8; SAMPLE_V2_BYTES]> {
        if self.stall_q10 > 1024 { return None; }
        let mut bytes = [0; SAMPLE_V2_BYTES];
        bytes[..SAMPLE_BYTES].copy_from_slice(&self.base.encode()?);
        bytes[..4].copy_from_slice(b"BPM2");
        bytes[SAMPLE_BYTES..].copy_from_slice(&self.stall_q10.to_le_bytes());
        Some(bytes)
    }

    pub fn decode(raw: &[u8]) -> Option<Self> {
        if raw.len() != SAMPLE_V2_BYTES || &raw[..4] != b"BPM2" { return None; }
        let stall_q10 = u32::from_le_bytes(raw[SAMPLE_BYTES..].try_into().ok()?);
        if stall_q10 > 1024 { return None; }
        let mut v1 = [0; SAMPLE_BYTES];
        v1.copy_from_slice(&raw[..SAMPLE_BYTES]);
        v1[..4].copy_from_slice(b"BPM1");
        Some(Self { base: Sample::decode(&v1)?, stall_q10 })
    }
}

/// 0x83/13：BPM3 复用 v2 的时钟域/占空比/停顿率布局，尾附 K3/K4 读面 8B：
/// `accel_max_q12 u32`（最忙加速器 util，0 = 无加速器）｜`accel_n u8`（登记槽数）｜
/// `cstates_n u8`（生效 cstate 表长，0 = 缺省 4 级）｜`cpu_suspend u8`（PSCI CPU_SUSPEND 门）
/// ｜`freq_driver u8`（FreqDriver 已注册）。PM 消费方（berry-power）据此决定要不要等加速器
/// 空闲再提频、要不要给深睡留 residency。
pub const SAMPLE_V3_BYTES: usize = SAMPLE_V2_BYTES + 8;
const _: () = assert!(SAMPLE_V3_BYTES == 164);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleV3 {
    pub v2: SampleV2,
    pub accel_max_q12: u32,
    pub accel_n: u8,
    pub cstates_n: u8,
    pub cpu_suspend: u8,
    pub freq_driver: u8,
}
impl SampleV3 {
    pub fn encode(&self) -> Option<[u8; SAMPLE_V3_BYTES]> {
        if self.accel_max_q12 > 4096 || self.accel_n > 8 || self.cstates_n > 8 {
            return None;
        }
        let mut bytes = [0u8; SAMPLE_V3_BYTES];
        bytes[..SAMPLE_V2_BYTES].copy_from_slice(&self.v2.encode()?);
        bytes[..4].copy_from_slice(b"BPM3");
        let t = SAMPLE_V2_BYTES;
        bytes[t..t + 4].copy_from_slice(&self.accel_max_q12.to_le_bytes());
        bytes[t + 4] = self.accel_n;
        bytes[t + 5] = self.cstates_n;
        bytes[t + 6] = self.cpu_suspend;
        bytes[t + 7] = self.freq_driver;
        Some(bytes)
    }
    pub fn decode(raw: &[u8]) -> Option<Self> {
        if raw.len() != SAMPLE_V3_BYTES || &raw[..4] != b"BPM3" {
            return None;
        }
        let t = SAMPLE_V2_BYTES;
        let accel_max_q12 = u32::from_le_bytes(raw[t..t + 4].try_into().ok()?);
        let accel_n = raw[t + 4];
        let cstates_n = raw[t + 5];
        if accel_max_q12 > 4096 || accel_n > 8 || cstates_n > 8 {
            return None;
        }
        let mut v2 = [0u8; SAMPLE_V2_BYTES];
        v2.copy_from_slice(&raw[..SAMPLE_V2_BYTES]);
        v2[..4].copy_from_slice(b"BPM2");
        Some(Self {
            v2: SampleV2::decode(&v2)?,
            accel_max_q12,
            accel_n,
            cstates_n,
            cpu_suspend: raw[t + 6],
            freq_driver: raw[t + 7],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pm_v3_roundtrip_and_v2_compat() {
        let mut base = Sample { online: 1, ..Sample::default() };
        base.domains[0] = Domain { mask: 1, tier: 2, capacity: 850, min_khz: 300_000, max_khz: 1_100_000 };
        let v2 = SampleV2 { base, stall_q10: 512 };
        let v3 = SampleV3 { v2, accel_max_q12: 2048, accel_n: 2, cstates_n: 4, cpu_suspend: 1, freq_driver: 0 };
        let raw = v3.encode().expect("encode");
        assert_eq!(raw.len(), SAMPLE_V3_BYTES);
        assert_eq!(&raw[..4], b"BPM3");
        let back = SampleV3::decode(&raw).expect("decode");
        assert_eq!(back, v3, "往返");
        // v2 消费方读 v3 报文：前 156B 换魔数后仍是合法 v2（stall/domain 全在）
        let mut as_v2 = [0u8; SAMPLE_V2_BYTES];
        as_v2.copy_from_slice(&raw[..SAMPLE_V2_BYTES]);
        assert_eq!(SampleV2::decode(&as_v2), None, "v3 魔数 BPM3——v2 解码拒（不是静默截读）");
        as_v2[..4].copy_from_slice(b"BPM2");
        assert_eq!(SampleV2::decode(&as_v2), Some(v2), "换回 BPM2 后前段完整");
        // 域校验
        assert!(SampleV3 { accel_max_q12: 4097, ..v3 }.encode().is_none(), "accel 超 q12 拒");
        assert!(SampleV3 { accel_n: 9, ..v3 }.encode().is_none(), "accel_n 超 8 拒");
        assert!(SampleV3 { cstates_n: 9, ..v3 }.encode().is_none(), "cstates_n 超 8 拒");
        let mut bad = raw;
        bad[t_()] = 0xFF;
        bad[t_() + 1] = 0x10;
        assert!(SampleV3::decode(&bad).is_none(), "decode 同样校验 accel_max");
        assert!(SampleV3::decode(&raw[..SAMPLE_V3_BYTES - 1]).is_none(), "截断拒");
        let mut wrong = raw;
        wrong[3] = b'4';
        assert!(SampleV3::decode(&wrong).is_none(), "魔数错拒");
    }
    fn t_() -> usize {
        SAMPLE_V2_BYTES
    }

    #[test]
    fn pm_wire_rejects_truncation_overlap_and_stale_offline_load() {
        let mut s = Sample {
            online: 0x8000_0001,
            ..Sample::default()
        };
        let d = Domain {
            mask: 1,
            tier: 2,
            capacity: 850,
            min_khz: 300_000,
            max_khz: 1_000_000,
        };
        s.domains[0] = d;
        assert!(s.encode().is_none());
        s.domains[3] = Domain {
            mask: 1 << 31,
            max_khz: 2_000_000,
            ..d
        };
        s.duty[31] = 1024;
        let raw = s.encode().unwrap();
        assert_eq!(&raw[150..], &[0, 4]);
        assert_eq!(Sample::decode(&raw), Some(s));
        let extended = SampleV2 { base: s, stall_q10: 1024 };
        let mut bytes = extended.encode().unwrap();
        assert_eq!(SampleV2::decode(&bytes), Some(extended));
        assert_eq!(&bytes[SAMPLE_BYTES..], &[0, 4, 0, 0]);
        assert!(Sample::decode(&bytes[..SAMPLE_BYTES]).is_none());
        assert!(SampleV2::decode(&raw).is_none());
        for i in 0..SAMPLE_V2_BYTES { assert!(SampleV2::decode(&bytes[..i]).is_none()); }
        bytes[SAMPLE_BYTES] = 1;
        assert!(SampleV2::decode(&bytes).is_none());
        assert!(SampleV2 { base: s, stall_q10: u32::MAX }.encode().is_none());
        for end in 0..SAMPLE_BYTES {
            assert!(Sample::decode(&raw[..end]).is_none());
        }
        for (offset, value) in [
            (3, b'2'),
            (4, 0),
            (12, 4),
            (17, 5),
            (68, 1),
            (90, 4),
            (151, 5),
        ] {
            let mut bad = raw;
            bad[offset] = value;
            assert!(Sample::decode(&bad).is_none(), "offset {offset}");
        }
        s.domains[0].min_khz = 1_000_001;
        assert!(s.encode().is_none());
        s.domains[0] = Domain { mask: 0, ..d };
        s.online = 1 << 31;
        assert!(s.encode().is_none());
    }
}
