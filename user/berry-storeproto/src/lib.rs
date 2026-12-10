//! berry-storeproto —— 商店协议 wire 首刀（pkgmgr 总体设计契约三条款 1「按需流式
//! 挂载扩展包」的协议面：`.agents/plans/pkgmgr/design.md` §三）。
//!
//! 家族形态照 berry-fsproto / berry-netproto：帧 = `op` 一字节加载荷，零 unsafe、
//! 零依赖、零 IO、零堆分配；`cfg_attr(not(test), no_std)`——库本体 no_std
//! （workspace none-target 全量构建可编），test 构建放开 std 仅为测试挂具。
//! 下载、验签、热注入的执行面不在本 crate；这里只有编解码与帽判定。
//!
//! ## wire v1（多字节一律小端；长度必须恰合——多一个字节也是畸形）
//!
//! | 面 | op | 载荷 |
//! |---|---|---|
//! | 请求（应用 → pkgmgr） | `0x10` | `id_len u8` ‖ 包标识 `1..=63`B ‖ `version u32` |
//! | 排队 | `0x20` | `position u32` |
//! | 下载进度 | `0x21` | `done u64` ‖ `total u64`（`done ≤ total`） |
//! | 验签中 | `0x22` | 空 |
//! | 就绪 | `0x23` | `handle u64`（非 0）‖ `sub_len u8` ‖ 子路径 `1..=64`B |
//! | 失败 | `0x24` | `reason u8`（[`Reason`] 的在册值） |
//!
//! - **op 值表单源** = [`op`]（契约未给取值，本刀定：请求 `0x10`，五态状态流连号
//!   `0x20..=0x24`，顺序即条款原文的次序）。不在册的 op 一律拒。
//! - 包标识与子路径按字符集执法（[`id_ok`] / [`subpath_ok`]）：子路径不许空段、
//!   `.`/`..` 段与首尾 `/`——句柄 + 子路径是「热注入 `/app/assets/` 视图的凭据面」，
//!   路径穿越在解码口就关上。
//! - 核心包帽：`< 20MiB`（[`core_pack_fits`]，恰 20MiB 拒、少一字节过）。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// op 值表（单源）。请求在 `0x10`；五态状态流连号 `0x20..=0x24`。
pub mod op {
    /// 请求：应用向 pkgmgr 要一个 AssetPack。
    pub const REQUEST: u8 = 0x10;
    /// 状态：排队中。
    pub const QUEUED: u8 = 0x20;
    /// 状态：下载进度。
    pub const PROGRESS: u8 = 0x21;
    /// 状态：验签中。
    pub const VERIFYING: u8 = 0x22;
    /// 状态：就绪。
    pub const READY: u8 = 0x23;
    /// 状态：失败。
    pub const FAILED: u8 = 0x24;

    /// 是不是五态状态流之一。
    pub const fn is_status(op: u8) -> bool {
        matches!(op, QUEUED..=FAILED)
    }
}

/// 包标识最长几个字节。
pub const ID_MAX: usize = 63;
/// 子路径最长几个字节。
pub const SUBPATH_MAX: usize = 64;
/// 一帧请求最长几个字节：op + 长度 + 标识 + 版本。
pub const REQUEST_MAX: usize = 1 + 1 + ID_MAX + 4;
/// 一帧状态最长几个字节：op + 句柄 + 长度 + 子路径。
pub const STATUS_MAX: usize = 1 + 8 + 1 + SUBPATH_MAX;
/// 一帧最长几个字节（请求与状态取大）。
pub const FRAME_MAX: usize = if REQUEST_MAX > STATUS_MAX { REQUEST_MAX } else { STATUS_MAX };
/// 核心包帽：20MiB（契约钉值「`< 20MiB` 秒装即用」）。
pub const CORE_PACK_MAX: u64 = 20 * 1024 * 1024;

/// 核心包够不够小：字节数必须**严格小于** [`CORE_PACK_MAX`]（恰 20MiB 拒、少一字节过）。
pub const fn core_pack_fits(bytes: u64) -> bool {
    bytes < CORE_PACK_MAX
}

/// 解析出的请求（借用入参的字节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackReq<'a> {
    /// 包标识。
    pub id: &'a str,
    /// 版本号。
    pub version: u32,
}

/// 失败理由（wire 上是在册的一字节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// 请求本身不合规。
    BadRequest,
    /// 没有这个包或版本。
    NotFound,
    /// 网络面失败。
    Network,
    /// 验签不过。
    Signature,
    /// 存储面失败（写不进、盘满……）。
    Storage,
}

impl Reason {
    /// 全部在册理由，按 wire 值升序。
    pub const ALL: [Reason; 5] = [
        Reason::BadRequest,
        Reason::NotFound,
        Reason::Network,
        Reason::Signature,
        Reason::Storage,
    ];

    /// wire 值。
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// 在册值之外的字节回 `None`。
    pub const fn from_code(code: u8) -> Option<Reason> {
        if code as usize >= Self::ALL.len() {
            None
        } else {
            Some(Self::ALL[code as usize])
        }
    }
}

/// pkgmgr 回给应用的一帧状态（借用入参的字节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status<'a> {
    /// 排队中，前面还有几件。
    Queued {
        /// 队列位置。
        position: u32,
    },
    /// 下载进度。
    Progress {
        /// 已下载字节。
        done: u64,
        /// 总字节。
        total: u64,
    },
    /// 验签中。
    Verifying,
    /// 就绪：句柄 + 包内子路径。
    Ready {
        /// 热注入 `/app/assets/` 视图的凭据（非 0）。
        handle: u64,
        /// 包内子路径（相对，不带首尾 `/`）。
        subpath: &'a str,
    },
    /// 失败。
    Failed {
        /// 理由。
        reason: Reason,
    },
}

/// 包标识合规：一到 [`ID_MAX`] 个字节，只含字母、数字、点、下划线与连字符，不是
/// `.` 也不是 `..`。
pub fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= ID_MAX
        && id != "."
        && id != ".."
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// 子路径合规：一到 [`SUBPATH_MAX`] 个字节，只含字母、数字、点、下划线、连字符与
/// `/`；不带首尾 `/`，没有空段，没有 `.` 与 `..` 段。
pub fn subpath_ok(subpath: &str) -> bool {
    if subpath.is_empty() || subpath.len() > SUBPATH_MAX {
        return false;
    }
    subpath.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
        && subpath.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

fn u32le(m: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([m[o], m[o + 1], m[o + 2], m[o + 3]])
}

fn u64le(m: &[u8], o: usize) -> u64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&m[o..o + 8]);
    u64::from_le_bytes(b)
}

/// 编一帧请求；标识不合规或 `out` 放不下回 `None`（`out` 不动）。
pub fn encode_request(out: &mut [u8], id: &str, version: u32) -> Option<usize> {
    if !id_ok(id) || out.len() < 2 + id.len() + 4 {
        return None;
    }
    out[0] = op::REQUEST;
    out[1] = id.len() as u8;
    out[2..2 + id.len()].copy_from_slice(id.as_bytes());
    out[2 + id.len()..6 + id.len()].copy_from_slice(&version.to_le_bytes());
    Some(6 + id.len())
}

/// 解一帧请求；op 不在册、标识不合规、长度不恰合都回 `None`。
pub fn parse_request(m: &[u8]) -> Option<PackReq<'_>> {
    if m.len() < 2 || m[0] != op::REQUEST {
        return None;
    }
    let id_len = m[1] as usize;
    if id_len == 0 || id_len > ID_MAX || m.len() != 2 + id_len + 4 {
        return None;
    }
    let id = core::str::from_utf8(&m[2..2 + id_len]).ok()?;
    if !id_ok(id) {
        return None;
    }
    Some(PackReq { id, version: u32le(m, 2 + id_len) })
}

/// 编一帧状态；域不合规（进度倒挂、句柄为 0、子路径不合规）或 `out` 放不下回
/// `None`（`out` 不动）。
pub fn encode_status(out: &mut [u8], s: &Status<'_>) -> Option<usize> {
    let need = match s {
        Status::Queued { .. } => 5,
        Status::Progress { .. } => 17,
        Status::Verifying => 1,
        Status::Ready { subpath, .. } => {
            if !subpath_ok(subpath) {
                return None;
            }
            10 + subpath.len()
        }
        Status::Failed { .. } => 2,
    };
    if out.len() < need {
        return None;
    }
    match s {
        Status::Queued { position } => {
            out[0] = op::QUEUED;
            out[1..5].copy_from_slice(&position.to_le_bytes());
        }
        Status::Progress { done, total } => {
            if done > total {
                return None;
            }
            out[0] = op::PROGRESS;
            out[1..9].copy_from_slice(&done.to_le_bytes());
            out[9..17].copy_from_slice(&total.to_le_bytes());
        }
        Status::Verifying => out[0] = op::VERIFYING,
        Status::Ready { handle, subpath } => {
            if *handle == 0 {
                return None;
            }
            out[0] = op::READY;
            out[1..9].copy_from_slice(&handle.to_le_bytes());
            out[9] = subpath.len() as u8;
            out[10..10 + subpath.len()].copy_from_slice(subpath.as_bytes());
        }
        Status::Failed { reason } => {
            out[0] = op::FAILED;
            out[1] = reason.code();
        }
    }
    Some(need)
}

/// 解一帧状态；op 不在册、域不合规、长度不恰合都回 `None`。
pub fn parse_status(m: &[u8]) -> Option<Status<'_>> {
    let op0 = *m.first()?;
    Some(match op0 {
        op::QUEUED => {
            if m.len() != 5 {
                return None;
            }
            Status::Queued { position: u32le(m, 1) }
        }
        op::PROGRESS => {
            if m.len() != 17 {
                return None;
            }
            let (done, total) = (u64le(m, 1), u64le(m, 9));
            if done > total {
                return None;
            }
            Status::Progress { done, total }
        }
        op::VERIFYING => {
            if m.len() != 1 {
                return None;
            }
            Status::Verifying
        }
        op::READY => {
            if m.len() < 10 {
                return None;
            }
            let sub_len = m[9] as usize;
            if sub_len == 0 || sub_len > SUBPATH_MAX || m.len() != 10 + sub_len {
                return None;
            }
            let handle = u64le(m, 1);
            let subpath = core::str::from_utf8(&m[10..10 + sub_len]).ok()?;
            if handle == 0 || !subpath_ok(subpath) {
                return None;
            }
            Status::Ready { handle, subpath }
        }
        op::FAILED => {
            if m.len() != 2 {
                return None;
            }
            Status::Failed { reason: Reason::from_code(m[1])? }
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试自己的小端写法（不借被测的编码器）：逐字段手拼。
    fn frame(parts: &[&[u8]]) -> std::vec::Vec<u8> {
        let mut v = std::vec::Vec::new();
        for p in parts {
            v.extend_from_slice(p);
        }
        v
    }

    #[test]
    fn request_round_trips_byte_for_byte() {
        let mut out = [0xEEu8; REQUEST_MAX + 8];
        let n = encode_request(&mut out, "com.acme.app", 0x0102_0304).unwrap();
        // 手拼的期望字节：op、标识长、标识、版本小端。
        let want = frame(&[&[op::REQUEST], &[12], b"com.acme.app", &[4, 3, 2, 1]]);
        assert_eq!(&out[..n], &want[..]);
        assert_eq!(&out[n..n + 8], &[0xEEu8; 8], "只写 need 个字节");
        let got = parse_request(&out[..n]).unwrap();
        assert_eq!(got, PackReq { id: "com.acme.app", version: 0x0102_0304 });
        let mut again = [0u8; REQUEST_MAX];
        assert_eq!(encode_request(&mut again, got.id, got.version), Some(n));
        assert_eq!(&again[..n], &want[..]);
        // 恰 63 字节的标识放得下；版本的两个极值。
        let long = "n".repeat(ID_MAX);
        assert_eq!(encode_request(&mut out, &long, u32::MAX), Some(REQUEST_MAX));
        assert_eq!(parse_request(&out[..REQUEST_MAX]).unwrap().version, u32::MAX);
        assert_eq!(encode_request(&mut out, "a", 0), Some(7));
        assert_eq!(parse_request(&out[..7]).unwrap().version, 0);
    }

    #[test]
    fn five_states_round_trip_byte_for_byte() {
        let cases: [Status<'_>; 6] = [
            Status::Queued { position: 3 },
            Status::Progress { done: 0, total: 1 },
            Status::Progress { done: 1 << 40, total: 1 << 40 },
            Status::Verifying,
            Status::Ready { handle: 0x0102_0304_0506_0708, subpath: "maps/level-2.bin" },
            Status::Failed { reason: Reason::Signature },
        ];
        for s in &cases {
            let mut out = [0xEEu8; STATUS_MAX + 8];
            let n = encode_status(&mut out, s).unwrap();
            assert_eq!(parse_status(&out[..n]), Some(*s), "{s:?}");
            let mut again = [0u8; STATUS_MAX];
            let m = encode_status(&mut again, s).unwrap();
            assert_eq!((m, &again[..m]), (n, &out[..n]), "{s:?}：两次编码逐字节相同");
        }
        // 手拼的期望字节各一。
        let mut out = [0xEEu8; STATUS_MAX];
        assert_eq!(encode_status(&mut out, &Status::Queued { position: 0x0102_0304 }), Some(5));
        assert_eq!(&out[..5], &frame(&[&[op::QUEUED], &[4, 3, 2, 1]])[..]);
        assert_eq!(encode_status(&mut out, &Status::Verifying), Some(1));
        assert_eq!(&out[..1], &[op::VERIFYING]);
        assert_eq!(encode_status(&mut out, &Status::Failed { reason: Reason::Network }), Some(2));
        assert_eq!(&out[..2], &[op::FAILED, 2]);
        assert_eq!(encode_status(&mut out, &Status::Progress { done: 1, total: 0x1_0000_0000 }), Some(17));
        assert_eq!(
            &out[..17],
            &frame(&[&[op::PROGRESS], &[1, 0, 0, 0, 0, 0, 0, 0], &[0, 0, 0, 0, 1, 0, 0, 0]])[..]
        );
        // op 1 + 句柄 8 + 子路径长 1 + "a" 1 = 11。
        assert_eq!(encode_status(&mut out, &Status::Ready { handle: 7, subpath: "a" }), Some(11));
        assert_eq!(&out[..11], &frame(&[&[op::READY], &[7, 0, 0, 0, 0, 0, 0, 0], &[1], b"a"])[..]);
        // 五个理由都在册、wire 值连号 0..=4，之外的字节解不出来。
        for (i, r) in Reason::ALL.iter().enumerate() {
            assert_eq!(r.code(), i as u8);
            assert_eq!(Reason::from_code(i as u8), Some(*r));
        }
        assert_eq!(Reason::from_code(5), None);
        assert_eq!(Reason::from_code(255), None);
    }

    #[test]
    fn unregistered_ops_and_truncated_inputs_are_refused() {
        // 没在册的 op：两个解析口都拒。
        for bad in [0u8, 1, 0x0F, 0x11, 0x1F, 0x25, 0x7F, 0xFF] {
            assert_eq!(parse_status(&[bad, 0, 0, 0, 0]), None, "status op {bad:#x}");
            assert_eq!(parse_request(&[bad, 1, b'a', 0, 0, 0, 0]), None, "request op {bad:#x}");
        }
        // 请求 op 不是状态、状态 op 不是请求。
        let mut out = [0u8; FRAME_MAX];
        let n = encode_request(&mut out, "pack", 1).unwrap();
        assert!(parse_status(&out[..n]).is_none());
        let n = encode_status(&mut out, &Status::Verifying).unwrap();
        assert!(parse_request(&out[..n]).is_none());
        assert!(!op::is_status(op::REQUEST) && op::is_status(op::QUEUED) && op::is_status(op::FAILED));
        assert!(!op::is_status(0x1F) && !op::is_status(0x25));
        // 每一帧的每一种截断（前缀）与拖尾（多一个字节）都拒。
        let frames: [std::vec::Vec<u8>; 4] = {
            let mut f0 = [0u8; REQUEST_MAX];
            let mut f1 = [0u8; STATUS_MAX];
            let mut f2 = [0u8; STATUS_MAX];
            let mut f3 = [0u8; STATUS_MAX];
            let a = encode_request(&mut f0, "com.acme.app", 9).unwrap();
            let b = encode_status(&mut f1, &Status::Queued { position: 1 }).unwrap();
            let c = encode_status(&mut f2, &Status::Progress { done: 1, total: 2 }).unwrap();
            let d = encode_status(&mut f3, &Status::Ready { handle: 1, subpath: "x/y.bin" }).unwrap();
            [f0[..a].to_vec(), f1[..b].to_vec(), f2[..c].to_vec(), f3[..d].to_vec()]
        };
        for f in &frames {
            let parse = |m: &[u8]| parse_status(m).map(|_| ()).or(parse_request(m).map(|_| ()));
            for cut in 0..f.len() {
                assert_eq!(parse(&f[..cut]), None, "{f:02x?} 截到 {cut}");
            }
            assert_eq!(parse(f), Some(()));
            let mut longer = f.clone();
            longer.push(0);
            assert_eq!(parse(&longer), None, "{f:02x?} 拖一个字节");
        }
        assert_eq!(parse_status(&[]), None);
        assert_eq!(parse_request(&[]), None);
    }

    #[test]
    fn core_pack_cap_is_strictly_below_twenty_mib() {
        assert_eq!(CORE_PACK_MAX, 20 * 1024 * 1024);
        assert!(!core_pack_fits(CORE_PACK_MAX), "恰 20MiB 拒");
        assert!(core_pack_fits(CORE_PACK_MAX - 1), "少一字节过");
        assert!(core_pack_fits(0));
        assert!(!core_pack_fits(CORE_PACK_MAX + 1));
        assert!(!core_pack_fits(u64::MAX));
    }

    #[test]
    fn out_of_domain_fields_never_encode_or_decode() {
        let mut out = [0xEEu8; FRAME_MAX];
        // 进度倒挂、零句柄、坏子路径：编不出，out 不动。
        for s in [
            Status::Progress { done: 2, total: 1 },
            Status::Ready { handle: 0, subpath: "a" },
            Status::Ready { handle: 1, subpath: "" },
            Status::Ready { handle: 1, subpath: "../x" },
            Status::Ready { handle: 1, subpath: "a/../b" },
            Status::Ready { handle: 1, subpath: "/a" },
            Status::Ready { handle: 1, subpath: "a/" },
            Status::Ready { handle: 1, subpath: "a//b" },
            Status::Ready { handle: 1, subpath: "." },
            Status::Ready { handle: 1, subpath: "a b" },
            Status::Ready { handle: 1, subpath: "a\\b" },
            Status::Ready { handle: 1, subpath: "地图/tile.bin" },
        ] {
            assert_eq!(encode_status(&mut out, &s), None, "{s:?}");
            assert_eq!(out, [0xEEu8; FRAME_MAX], "{s:?}：拒编不动 out");
        }
        // 坏标识：编不出；手拼出来也解不出。
        for id in ["", ".", "..", "a/b", "a b", "a\0b", "应用"] {
            assert_eq!(encode_request(&mut out, id, 1), None, "{id:?}");
            let f = frame(&[&[op::REQUEST], &[id.len() as u8], id.as_bytes(), &[1, 0, 0, 0]]);
            assert_eq!(parse_request(&f), None, "{id:?}");
        }
        let too_long = "n".repeat(ID_MAX + 1);
        assert_eq!(encode_request(&mut out, &too_long, 1), None);
        // 手拼的域外字节：进度倒挂、零句柄、未登记的理由。
        assert_eq!(parse_status(&frame(&[&[op::PROGRESS], &[2, 0, 0, 0, 0, 0, 0, 0], &[1, 0, 0, 0, 0, 0, 0, 0]])), None);
        assert_eq!(parse_status(&frame(&[&[op::READY], &[0; 8], &[1], b"a"])), None);
        assert_eq!(parse_status(&[op::FAILED, 5]), None);
        assert_eq!(parse_status(&[op::FAILED]), None);
        assert_eq!(parse_status(&[op::FAILED, 0, 0]), None);
        // 恰 64 字节的子路径放得下；65 解不出。
        let long = "n".repeat(SUBPATH_MAX);
        assert_eq!(encode_status(&mut out, &Status::Ready { handle: 1, subpath: &long }), Some(STATUS_MAX));
        assert!(parse_status(&out[..STATUS_MAX]).is_some());
        let mut f = frame(&[&[op::READY], &[1, 0, 0, 0, 0, 0, 0, 0], &[SUBPATH_MAX as u8 + 1], &[b'n'; SUBPATH_MAX + 1]]);
        assert_eq!(parse_status(&f), None);
        f[9] = 0;
        assert_eq!(parse_status(&f[..STATUS_MAX]), None, "零长子路径");
    }

    #[test]
    fn random_inputs_never_panic_and_decodable_ones_reencode_identically() {
        let mut rng = 0x5702_e_2026u64;
        let mut next = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let check = |m: &[u8], decoded: &mut usize| {
            let mut out = [0u8; FRAME_MAX];
            if let Some(r) = parse_request(m) {
                *decoded += 1;
                assert_eq!(
                    encode_request(&mut out, r.id, r.version).map(|n| out[..n].to_vec()).as_deref(),
                    Some(m),
                    "{m:02x?}"
                );
            }
            if let Some(s) = parse_status(m) {
                *decoded += 1;
                assert_eq!(
                    encode_status(&mut out, &s).map(|n| out[..n].to_vec()).as_deref(),
                    Some(m),
                    "{m:02x?}"
                );
            }
        };
        // 纯随机字节：不 panic；碰巧解得出的逐字节编回去。
        let mut decoded = 0usize;
        for len in 0..=FRAME_MAX + 4 {
            for _ in 0..300 {
                let m: std::vec::Vec<u8> = (0..len).map(|_| next() as u8).collect();
                check(&m, &mut decoded);
            }
        }
        // 合法帧逐位翻转：版本号与句柄的位翻了解得出，必须逐字节编回去；其余位解不出。
        let mut base = [0u8; FRAME_MAX];
        let n = encode_request(&mut base, "com.acme.app", 0x0102_0304).unwrap();
        let req = base[..n].to_vec();
        let n = encode_status(&mut base, &Status::Ready { handle: u64::MAX, subpath: "maps/level-2.bin" }).unwrap();
        let rdy = base[..n].to_vec();
        for f in [&req, &rdy] {
            for bit in 0..f.len() * 8 {
                let mut m = f.clone();
                m[bit / 8] ^= 1 << (bit % 8);
                check(&m, &mut decoded);
            }
        }
        // 全部 256 种单字节帧与「在册 op + 单字节载荷」都走一遍。
        for b in 0..=255u8 {
            assert_eq!(parse_status(&[b]).is_some(), b == op::VERIFYING);
            assert_eq!(parse_request(&[b]), None);
            let m = [b, 0];
            if b == op::FAILED {
                assert_eq!(parse_status(&m), Some(Status::Failed { reason: Reason::BadRequest }));
            } else {
                assert_eq!(parse_status(&m), None);
            }
        }
        assert!(decoded > 50, "样本里要有足量解得出的帧（{decoded}），否则断言是空话");
    }
}
