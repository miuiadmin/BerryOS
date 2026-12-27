//! 只用于受信只读启动镜像的 app/*.bap。名字不是内容摘要或签名，
//! 安装包、可写来源不得复用此过渡许可。

#[path = "preloads.rs"]
mod preloads;
pub use preloads::FsGrant;
use preloads::PRELOADS;
pub const PIN_COUNT: usize = PRELOADS.len();

impl FsGrant {
    /// syscall 位图第 0 字要清除的进程创建、启动和强杀位。
    pub fn denied_process_calls(self) -> u64 {
        if self == Self::TerminalMain {
            0
        } else {
            (1u64 << 0x31) | (1u64 << 0x32) | (1u64 << 0x3B)
        }
    }
}

/// Measure only the fixed privileged identities. The array is built from PRELOADS
/// at build time and lives in the supervisor image, never beside the candidates.
/// The caller may retain this verdict only for its immutable boot VMO.
#[inline(never)]
pub fn matches_boot_content(
    id: &[u8],
    offset: u64,
    len: u64,
    pins: &[[u8; 32]; PIN_COUNT],
    scratch: &mut [u8],
    mut read: impl FnMut(u64, &mut [u8]) -> bool,
) -> bool {
    let Some(index) = PRELOADS
        .iter()
        .position(|(name, _, _)| name.as_bytes() == id)
    else {
        return true; // Not a privileged identity: boot_fs still rejects a rootfs request.
    };
    if len == 0
        || len > berry_manifest::BAP_MAX as u64
        || scratch.is_empty()
        || offset.checked_add(len).is_none()
    {
        return false;
    }
    let mut hash = berry_crypto::sha256::Sha256::new();
    let mut done = 0;
    while done < len {
        let count = (len - done).min(scratch.len() as u64) as usize;
        let chunk = &mut scratch[..count];
        if !read(offset + done, chunk) {
            return false;
        }
        hash.update(chunk);
        done += count as u64;
    }
    hash.finalize() == pins[index]
}

/// 调用方先核实包名和包内实际入口。None 拒绝整个启动，Absent 允许但不发文件句柄。
pub fn boot_fs(id: &str, entry: &str, fs: Option<&str>) -> Option<FsGrant> {
    match fs {
        None => Some(FsGrant::Absent),
        Some("$appdata") => Some(FsGrant::Sandbox),
        Some("rootfs") => PRELOADS
            .iter()
            .find_map(|&(name, path, grant)| (id == name && entry == path).then_some(grant)),
        Some(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_manifest::parse;

    #[test]
    fn pin_is_for_the_entire_package_and_exact_identity() {
        let bytes = [0x52; 1025];
        let mut pins = [[0; 32]; PRELOADS.len()];
        pins[0] = berry_crypto::sha256::digest(&bytes);
        let check = |id: &[u8], data: &[u8], fail: Option<u64>| {
            matches_boot_content(id, 3, data.len() as u64, &pins, &mut [0; 512], |at, dst| {
                if Some(at) == fail {
                    return false;
                }
                let pos = at as usize - 3;
                dst.copy_from_slice(&data[pos..pos + dst.len()]);
                true
            })
        };
        assert!(check(b"APPDEMO", &bytes, None));
        assert!(!check(b"TERMINAL", &bytes, None));
        assert!(!check(b"APPDEMO", &bytes[..1024], None));
        assert!(!check(b"APPDEMO", &bytes, Some(1027)));
        for at in [0, 511, 512, 1024] {
            let mut other = bytes;
            other[at] ^= 1;
            assert!(!check(b"APPDEMO", &other, None));
        }
        for (off, len) in [
            (0, 0),
            (u64::MAX, 2),
            (0, berry_manifest::BAP_MAX as u64 + 1),
        ] {
            assert!(!matches_boot_content(
                b"APPDEMO",
                off,
                len,
                &pins,
                &mut [0; 1],
                |_, _| panic!()
            ));
        }
        assert!(!matches_boot_content(
            b"APPDEMO",
            0,
            1,
            &pins,
            &mut [],
            |_, _| panic!()
        ));
        assert!(matches_boot_content(
            b"MMS",
            0,
            1,
            &pins,
            &mut [],
            |_, _| panic!()
        ));
        assert_eq!(boot_fs("MMS", "bin/messages", Some("rootfs")), None);
    }

    #[test]
    fn real_boot_catalog_matches_grants() {
        // 对拍现役 app/ 条目；不取 appstub 的资产兜底目录或 selftest/。
        let catalog = include_str!("../../../../tools/rootfs-manifest.toml");
        let mut seen = Vec::new();
        let mut permitted = Vec::new();
        for line in catalog.lines() {
            let Some(row) = line.trim().strip_prefix("\"app/") else {
                continue;
            };
            let (id, source) = row.split_once(".bap\" = ").unwrap();
            assert_eq!(source, format!("\"userbins/app/{id}.bap\""));
            let name = match id {
                "MMS" => "messages".into(),
                "TERMINAL" => "berry-term".into(),
                _ => id.to_ascii_lowercase(),
            };
            let path = format!("{}/../{name}/manifest.toml", env!("CARGO_MANIFEST_DIR"));
            let bytes = std::fs::read(path).unwrap();
            let m = parse(&bytes).unwrap();
            assert_eq!(m.id, id);
            assert_eq!(m.entry, format!("bin/{name}"));
            assert!(!seen.contains(&id));
            seen.push(id);
            let grant = boot_fs(m.id, m.entry, m.fs).unwrap();
            if matches!(id, "CONTACTS" | "MMS") {
                assert_eq!((m.fs, grant), (Some("$appdata"), FsGrant::Sandbox));
                assert_eq!(boot_fs(m.id, m.entry, Some("rootfs")), None);
            } else if m.fs == Some("rootfs") {
                assert!(matches!(grant, FsGrant::Main | FsGrant::TerminalMain));
                permitted.push((m.id.to_owned(), m.entry.to_owned(), grant));
            } else if m.fs == Some("$appdata") {
                // 方向 5.8：CONTACTS/MMS 声明 $appdata 私树（只读零页 Sandbox 授权）。
                assert_eq!(grant, FsGrant::Sandbox);
            } else {
                assert_eq!((m.fs, grant), (None, FsGrant::Absent));
                assert_eq!(boot_fs(m.id, m.entry, Some("rootfs")), None);
            }
        }
        assert_eq!(seen.len(), 10);
        assert_eq!(permitted.len(), PRELOADS.len());
        for (id, entry, grant) in PRELOADS {
            assert!(permitted.contains(&(id.into(), entry.into(), grant)));
        }
    }

    #[test]
    fn fail_closed_even_if_parser_grows_new_words() {
        let bytes = include_str!("../../berry-term/manifest.toml");
        for word in ["ROOTFS", "rootfs ", "private", "$APPDATA", ""] {
            assert!(parse(bytes.replace("rootfs", word).as_bytes()).is_err());
            assert_eq!(boot_fs("TERMINAL", "bin/berry-term", Some(word)), None);
        }
        for (id, entry) in [
            ("OTHER", "bin/berry-term"),
            ("terminal", "bin/berry-term"),
            ("TERMINAL", "bin/Berry-term"),
            ("TERMINAL", "bin/files"),
            ("FILES", "bin/berry-term"),
            ("FILES", "bin/files2"),
        ] {
            assert_eq!(boot_fs(id, entry, Some("rootfs")), None);
        }
    }

    #[test]
    fn process_exception_requires_terminal_main() {
        let source = include_str!("../../berry-term/manifest.toml");
        let private = source.replace("rootfs", "$appdata");
        let absent = source.replace("fs = [\"rootfs\"]", "");
        let other = include_str!("../../files/manifest.toml");
        let denied = (1u64 << 0x31) | (1u64 << 0x32) | (1u64 << 0x3B);
        for (text, expected) in [
            (source, 0),
            (&private, denied),
            (&absent, denied),
            (other, denied),
        ] {
            let m = parse(text.as_bytes()).unwrap();
            let grant = boot_fs(m.id, m.entry, m.fs).unwrap();
            assert_eq!(grant.denied_process_calls(), expected);
        }
    }

    #[test]
    fn no_implicit_grants() {
        for (id, entry) in [("OTHER", "bin/other"), ("TERMINAL", "bin/berry-term")] {
            assert_eq!(boot_fs(id, entry, None), Some(FsGrant::Absent));
            assert_eq!(boot_fs(id, entry, Some("$appdata")), Some(FsGrant::Sandbox));
        }
        for (id, entry, grant) in PRELOADS {
            assert_eq!(
                grant == FsGrant::TerminalMain,
                id == "TERMINAL" && entry == "bin/berry-term"
            );
        }
    }
}

/// `etc/load-policy.toml` 的档位判定（纯判定面；bin 侧 `tree_probe::product_locked`
/// 读到 `(len, bytes)` 后调用）。缺文件不在本函数面——调用方按既有 dev 默认。
/// 在场但空档 / 超帽 / 读败（`None`）/ 读回长度不符 / 坏档一律保守锁死；
/// 未知档不降级为宽容档。
pub fn policy_locked(len: u64, src: Option<&[u8]>) -> bool {
    use berry_crypto::admit::{parse_policy, Policy, POLICY_SRC_MAX};
    if len == 0 || len > POLICY_SRC_MAX as u64 {
        return true;
    }
    let Some(src) = src else { return true };
    if src.len() as u64 != len {
        return true;
    }
    match parse_policy(src) {
        Ok(Policy::ProductLocked) => true,
        Ok(_) => false,
        Err(_) => true,
    }
}

#[cfg(test)]
mod policy_lock_tests {
    use super::policy_locked;
    use berry_crypto::admit::POLICY_SRC_MAX;

    fn n(src: &[u8]) -> u64 {
        src.len() as u64
    }

    #[test]
    fn tiers_map_to_lock_state() {
        for (src, locked) in [
            (b"schema = 1\ntier = \"dev\"\n".as_slice(), false),
            (b"schema = 1\ntier = \"product-open\"\n".as_slice(), false),
            (b"schema = 1\ntier = \"product-locked\"\n".as_slice(), true),
            // smoke-signed-app.py 写入的正是这一形状；注释容许。
            (b"# policy\nschema = 1\ntier = \"product-locked\" # locked\n".as_slice(), true),
        ] {
            assert_eq!(policy_locked(n(src), Some(src)), locked, "{src:?}");
        }
    }

    #[test]
    fn absent_bytes_and_bad_bounds_lock() {
        let dev = b"schema = 1\ntier = \"dev\"\n";
        assert!(policy_locked(0, Some(&[]))); // 空档在场：锁
        assert!(policy_locked(POLICY_SRC_MAX as u64 + 1, Some(&[]))); // 超帽：锁
        assert!(policy_locked(n(dev), None)); // 读败：锁
        assert!(policy_locked(n(dev) + 1, Some(dev))); // 读回长度不符：锁
        assert!(policy_locked(n(dev) - 1, Some(dev)));
    }

    #[test]
    fn malformed_policy_never_downgrades_to_dev() {
        for src in [
            b"schema = 1\ntier = \"nope\"\n".as_slice(),       // 未知档
            b"schema = 2\ntier = \"dev\"\n".as_slice(),        // 坏 schema
            b"tier = \"dev\"\n".as_slice(),                      // 缺 schema
            b"schema = 1\n".as_slice(),                           // 缺 tier
            b"schema = 1\ntier = \"dev\"\ntier = \"dev\"\n".as_slice(), // 重复键
            b"schema = 1\ntier = dev\n".as_slice(),              // 引号错
            b"schema = 1\r\ntier = \"dev\"\n".as_slice(),      // CR 坏行
            b"schema = 1\nextra = 1\ntier = \"dev\"\n".as_slice(), // 未知键
        ] {
            assert!(policy_locked(n(src), Some(src)), "must lock: {src:?}");
        }
    }
}
