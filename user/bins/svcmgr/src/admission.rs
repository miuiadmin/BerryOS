//! 只用于受信只读启动镜像的 app/*.bap。名字不是内容摘要或签名，
//! 安装包、可写来源不得复用此过渡许可。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FsGrant {
    Absent,
    Sandbox,
    Main,
    TerminalMain,
}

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

// justfile build-user 的真实入口；tools/rootfs-manifest.toml 决定入镜像的包。
const PRELOADS: [(&str, &str, FsGrant); 7] = [
    ("APPDEMO", "bin/appdemo", FsGrant::Main),
    ("BROWSER", "bin/browser", FsGrant::Main),
    ("CAMERA", "bin/camera", FsGrant::Main),
    ("FILES", "bin/files", FsGrant::Main),
    ("PHOTOS", "bin/photos", FsGrant::Main),
    ("SETTINGS", "bin/settings", FsGrant::Main),
    ("TERMINAL", "bin/berry-term", FsGrant::TerminalMain),
];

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
            if m.fs == Some("rootfs") {
                assert!(matches!(grant, FsGrant::Main | FsGrant::TerminalMain));
                permitted.push((m.id.to_owned(), m.entry.to_owned(), grant));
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
