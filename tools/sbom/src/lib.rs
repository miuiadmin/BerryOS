//! berry-sbom——G1 刀 5：CycloneDX 1.5 SBOM 生成 + 开源协议阻断扫描。
//!
//! 功能：
//! 1. 扫描 workspace 的 Cargo.lock（依赖闭包）+ 各 Cargo.toml（元数据）
//! 2. 产出 CycloneDX 1.5 JSON 格式 SBOM
//! 3. 协议白名单执法——不在白名单的依赖即 FAIL（供应链阻断）
//!
//! 纯 std、无外部依赖（seal：SBOM 工具自身不引第三方——防递归污染）。
//!
//! lib 面（W1，2026-11-25）：解析/富化/执法/发射四纯函数从 bin 拆出，
//! `cargo test --manifest-path tools/sbom` 走 lib + tests；bin 只做分发。
//! 另有 §3.2 结构校验器 [`validate`]（自写最小 JSON 读法在 [`json`]），与 §5.2 的两把量尺
//! [`coverage`]、[`pollution`]（覆盖率与 GPL/AGPL 污染的分子分母，在 [`measure`]）。

pub mod json;
pub mod measure;
pub mod validate;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

pub use measure::{Coverage, Pollution, coverage, in_family, is_family_id, pollution};
pub use validate::{Violation, validate};

/// 允许的开源协议（OSI 认证 + 常见宽松）。
const ALLOWED_LICENSES: &[&str] = &[
    "MIT",
    "Apache-2.0",
    "ISC",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "0BSD",
    "Unlicense",
    "Zlib",
    "CC0-1.0",
    "MPL-2.0",
    "Unicode-3.0",
    "CDLA-Permissive-2.0",
];

/// Cargo.lock 依赖条目。
#[derive(Debug, Clone)]
pub struct DepEntry {
    pub name: String,
    pub version: String,
    pub source: Option<String>,
    pub license: Option<String>,
}

impl DepEntry {
    /// 这一条在 CycloneDX 里写不写得出 `purl`：带 `source` 的才写（远端依赖）；本地的自家 crate 没有。
    pub fn has_purl(&self) -> bool {
        self.source.is_some()
    }
}

/// 扫描结果。
pub struct ScanResult {
    pub deps: Vec<DepEntry>,
    pub violations: Vec<(String, String)>, // (name, license)
}

/// 从 Cargo.lock 解析依赖（[[package]] 节的 name/version/source）。
pub fn parse_lock(lock_path: &Path) -> Vec<DepEntry> {
    let Ok(text) = fs::read_to_string(lock_path) else {
        return Vec::new();
    };
    parse_lock_text(&text)
}

/// `parse_lock` 的纯文本面（selftest 注入点）——缺文件 = 空集，与 IO 面同判。
pub fn parse_lock_text(text: &str) -> Vec<DepEntry> {
    let mut deps = Vec::new();
    let mut cur_name = String::new();
    let mut cur_ver = String::new();
    let mut cur_src: Option<String> = None;
    for line in text.lines() {
        let t = line.trim();
        if t == "[[package]]" {
            if !cur_name.is_empty() {
                deps.push(DepEntry {
                    name: cur_name.clone(),
                    version: cur_ver.clone(),
                    source: cur_src.take(),
                    license: None,
                });
            }
            cur_name.clear();
            cur_ver.clear();
            cur_src = None;
        } else if let Some(v) = t.strip_prefix("name = ") {
            cur_name = v.trim_matches('\"').to_string();
        } else if let Some(v) = t.strip_prefix("version = ") {
            cur_ver = v.trim_matches('\"').to_string();
        } else if let Some(v) = t.strip_prefix("source = ") {
            cur_src = Some(v.trim_matches('\"').to_string());
        }
    }
    if !cur_name.is_empty() {
        deps.push(DepEntry {
            name: cur_name,
            version: cur_ver,
            source: cur_src,
            license: None,
        });
    }
    deps
}

/// 从 Cargo.toml 的 [package] license 字段补充协议信息（按 name 匹配）。
pub fn enrich_licenses(deps: &mut Vec<DepEntry>, workspace_root: &Path) {
    // 扫描仓内所有 Cargo.toml 的 license 字段——构建 name→license 映射。
    let mut license_map: BTreeMap<String, String> = BTreeMap::new();
    scan_tomls(workspace_root, &mut |name, license| {
        license_map.insert(name.to_string(), license.to_string());
    });
    enrich_from_map(deps, &license_map);
}

/// `enrich_licenses` 的纯映射面（selftest 注入点）。
pub fn enrich_from_map(deps: &mut [DepEntry], license_map: &BTreeMap<String, String>) {
    for dep in deps.iter_mut() {
        if let Some(l) = license_map.get(&dep.name) {
            dep.license = Some(l.clone());
        }
    }
}

/// Cargo.toml 文本 → (package name, license)；[package] 缺 name 或 license 均 None。
///
/// W1 修（2026-11-25）：旧形在遇到下一个 `[` 节头时以 `!in_pkg` 为冲刷条件——
/// 而此刻 `in_pkg` 仍为 true，冲刷永不触发，只有 [package] 恰为文件末节的
/// Cargo.toml 才能交出 license（仓内 222 份带 license 件仅 2 件命中）；现改为
/// 「离开 [package] 节即冲刷」。
pub fn package_license(text: &str) -> Option<(String, String)> {
    let mut in_pkg = false;
    let mut name = String::new();
    let mut license = String::new();
    let flush = |name: &str, license: &str| -> Option<(String, String)> {
        if !name.is_empty() && !license.is_empty() {
            Some((name.to_string(), license.to_string()))
        } else {
            None
        }
    };
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            if in_pkg {
                // 离开 [package] 节：先冲刷再切换（旧形此处不冲刷 = 漏/license 丢失根因）。
                if let Some(hit) = flush(&name, &license) {
                    return Some(hit);
                }
            }
            in_pkg = t == "[package]";
            name.clear();
            license.clear();
        } else if in_pkg {
            if let Some(v) = t.strip_prefix("name = ") {
                name = v.trim_matches('\"').to_string();
            } else if let Some(v) = t.strip_prefix("license = ") {
                license = v.trim_matches('\"').to_string();
            }
        }
    }
    if in_pkg {
        flush(&name, &license)
    } else {
        None
    }
}

fn scan_tomls(dir: &Path, cb: &mut dyn FnMut(&str, &str)) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let fname = entry.file_name().to_string_lossy().to_string();
        if fname.starts_with('.') || fname == "target" || fname == "out" || fname == "node_modules" {
            continue;
        }
        if p.is_dir() {
            scan_tomls(&p, cb);
        } else if fname == "Cargo.toml" {
            if let Ok(text) = fs::read_to_string(&p) {
                if let Some((name, license)) = package_license(&text) {
                    cb(&name, &license);
                }
            }
        }
    }
}

/// 协议白名单执法——返回违规 (name, license) 列表。
pub fn check_licenses(deps: &[DepEntry]) -> Vec<(String, String)> {
    deps.iter()
        .filter_map(|d| {
            // 无协议标注的本地件（无 source）——只警告不阻断（自家 crate）。
            if d.source.is_none() {
                return None;
            }
            // 远端依赖：协议须在白名单。
            match &d.license {
                Some(l) => {
                    let normalized = normalize_license(l);
                    if ALLOWED_LICENSES.contains(&normalized.as_str()) {
                        None
                    } else {
                        Some((d.name.clone(), l.clone()))
                    }
                }
                None => Some((d.name.clone(), "UNKNOWN".to_string())),
            }
        })
        .collect()
}

/// "Apache-2.0 OR MIT" → 取第一项（宽松优先）。
pub fn normalize_license(l: &str) -> String {
    l.split(" OR ").next().unwrap_or(l).trim().to_string()
}

/// 生成 CycloneDX 1.5 JSON。
pub fn cyclonedx_json(result: &ScanResult, _serial: u64) -> String {
    let mut json = String::new();
    let _ = write!(
        json,
        r#"{{"bomFormat":"CycloneDX","specVersion":"1.5","serialNumber":"urn:uuid:00000000-0000-4000-8000-000000000001","version":1,"metadata":{{"timestamp":"","tools":{{"components":[{{"type":"application","name":"berry-sbom","version":"0.1.0"}}]}},"component":{{"type":"operating-system","name":"BerryOS","version":"0.2.0"}}}},"components":["#
    );

    for (i, dep) in result.deps.iter().enumerate() {
        if i > 0 {
            json.push(',');
        }
        let _ = write!(
            json,
            r#"{{"type":"library","name":"{}","version":"{}""#,
            dep.name, dep.version
        );
        if dep.has_purl() {
            let _ = write!(json, r#","purl":"pkg:cargo/{}@{}""#, dep.name, dep.version);
            if let Some(ref s) = dep.source {
                let _ = write!(json, r#","externalReferences":[{{"url":"{}","type":"vcs"}}]"#, s);
            }
        }
        if let Some(ref l) = dep.license {
            let _ = write!(
                json,
                r#","licenses":[{{"license":{{"id":"{}"}}}}]"#,
                normalize_license(l)
            );
        }
        json.push('}');
    }

    json.push_str(r#"],"dependencies":[]}"#);
    json
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dep(name: &str, version: &str, source: Option<&str>, license: Option<&str>) -> DepEntry {
        DepEntry {
            name: name.to_string(),
            version: version.to_string(),
            source: source.map(str::to_string),
            license: license.map(str::to_string),
        }
    }

    #[test]
    fn lock_parse_two_packages_with_source_and_local() {
        let text = "\
# This file is automatically @generated by Cargo.
version = 3

[[package]]
name = \"berry-aokface\"
version = \"0.2.0\"

[[package]]
name = \"bitflags\"
version = \"2.9.0\"
source = \"registry+https://github.com/rust-lang/crates.io-index\"
checksum = \"abc\"
dependencies = [\"serde\"]
";
        let deps = parse_lock_text(text);
        assert_eq!(deps.len(), 2, "[[package]] 节计数 = 2（version = 3 顶层键不入账）");
        assert_eq!(
            (deps[0].name.as_str(), deps[0].version.as_str(), deps[0].source.as_deref()),
            ("berry-aokface", "0.2.0", None)
        );
        assert_eq!(
            (deps[1].name.as_str(), deps[1].version.as_str(), deps[1].source.as_deref()),
            ("bitflags", "2.9.0", Some("registry+https://github.com/rust-lang/crates.io-index"))
        );
        assert!(deps.iter().all(|d| d.license.is_none()), "lock 面不带 license");
    }

    #[test]
    fn lock_parse_empty_and_junk() {
        assert!(parse_lock_text("").is_empty());
        assert!(parse_lock_text("version = 3\n").is_empty(), "无 [[package]] 节 = 空集");
        let junk = parse_lock_text("[[package]]\nname = \"x\"\n");
        assert_eq!(junk.len(), 1);
        assert_eq!((junk[0].name.as_str(), junk[0].version.as_str()), ("x", ""), "缺 version = 空串非 panic");
    }

    #[test]
    fn lock_parse_missing_file_is_empty() {
        let d = std::env::temp_dir().join(format!("sbom-test-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        assert!(parse_lock(&d.join("nope.lock")).is_empty(), "缺文件 = 空集（kernel/Cargo.lock 缺席面）");
    }

    #[test]
    fn package_license_basic_then_lib_section() {
        let t = "[package]\nname = \"crate-a\"\nversion = \"0.1.0\"\nlicense = \"MIT\"\n\n[lib]\npath = \"x.rs\"\n";
        assert_eq!(package_license(t), Some(("crate-a".to_string(), "MIT".to_string())));
    }

    #[test]
    fn package_license_last_section_flush_at_eof() {
        let t = "[package]\nname = \"crate-b\"\nlicense = \"Apache-2.0\"\n";
        assert_eq!(package_license(t), Some(("crate-b".to_string(), "Apache-2.0".to_string())));
    }

    #[test]
    fn package_license_workspace_only_is_none() {
        assert_eq!(package_license("[workspace]\nmembers = [\"a\"]\n"), None);
    }

    #[test]
    fn package_license_dep_section_name_not_misread() {
        // [dependencies] 下的 name = 键不得被当成包名（旧形与新形同拒）。
        let t = "[package]\nname = \"crate-c\"\nlicense = \"ISC\"\n\n[dependencies]\nsomething = { path = \"../something\" }\n";
        assert_eq!(package_license(t), Some(("crate-c".to_string(), "ISC".to_string())));
    }

    #[test]
    fn package_license_dep_name_key_not_misread() {
        // 依赖节内 `name = ` 键（[dependencies.x] name = "..." 形）不得覆盖包名。
        let t = "[package]\nname = \"crate-d\"\nlicense = \"Zlib\"\n\n[dependencies.serde]\nname = \"serde_json\"\n";
        assert_eq!(package_license(t), Some(("crate-d".to_string(), "Zlib".to_string())));
    }

    #[test]
    fn package_license_no_license_field() {
        let t = "[package]\nname = \"crate-e\"\nversion = \"0.1.0\"\n\n[lib]\n";
        assert_eq!(package_license(t), None, "缺 license = None（非白名单面，enrich 不动）");
    }

    #[test]
    fn package_license_no_name_field() {
        let t = "[package]\nversion = \"0.1.0\"\nlicense = \"MIT\"\n\n[lib]\n";
        assert_eq!(package_license(t), None, "缺 name = None");
    }

    #[test]
    fn package_license_before_package_section_ignored() {
        // [package] 之前的节（罕见形）不得漏入。
        let t = "[lib]\nname = \"not-pkg\"\nlicense = \"MIT\"\n\n[package]\nname = \"crate-f\"\nlicense = \"0BSD\"\n";
        assert_eq!(package_license(t), Some(("crate-f".to_string(), "0BSD".to_string())));
    }

    #[test]
    fn enrich_applies_map_and_leaves_unmatched() {
        let mut deps = vec![
            dep("aok", "0.2.0", None, None),
            dep("bitflags", "2.9.0", Some("registry+https://github.com/rust-lang/crates.io-index"), None),
        ];
        let mut m = BTreeMap::new();
        m.insert("aok".to_string(), "Apache-2.0".to_string());
        enrich_from_map(&mut deps, &m);
        assert_eq!(deps[0].license.as_deref(), Some("Apache-2.0"));
        assert_eq!(deps[1].license, None, "映射缺席件不动");
    }

    #[test]
    fn check_local_without_license_passes() {
        let deps = vec![dep("aok", "0.2.0", None, None)];
        assert!(check_licenses(&deps).is_empty(), "无 source 本地件 = 自家 crate 不阻断");
    }

    #[test]
    fn check_local_with_odd_license_still_passes() {
        // 本地件（无 source）即便 license 非白名单也不阻断——source 才是远端判据，
        // license 缺席与否无关；防「无 source 且无 license」窄化形把自家 crate 误拒。
        let deps = vec![dep("own-crate", "0.1.0", None, Some("Proprietary"))];
        assert!(check_licenses(&deps).is_empty());
    }

    #[test]
    fn check_remote_unknown_license_fails() {
        let deps = vec![dep("x", "1.0.0", Some("registry+https://github.com/rust-lang/crates.io-index"), None)];
        assert_eq!(check_licenses(&deps), vec![("x".to_string(), "UNKNOWN".to_string())]);
    }

    #[test]
    fn check_remote_whitelisted_or_first_term() {
        let src = Some("registry+https://github.com/rust-lang/crates.io-index");
        let deps = vec![
            dep("a", "1", src, Some("MIT")),
            dep("b", "1", src, Some("MIT OR Apache-2.0")),
            dep("c", "1", src, Some("Apache-2.0 OR MIT")),
        ];
        assert!(check_licenses(&deps).is_empty(), "白名单与 OR 首项均在名单");
    }

    #[test]
    fn check_remote_non_whitelisted_fails_with_raw_license() {
        let src = Some("registry+https://github.com/rust-lang/crates.io-index");
        let deps = vec![dep("gpl-crate", "1.0.0", src, Some("GPL-3.0"))];
        assert_eq!(check_licenses(&deps), vec![("gpl-crate".to_string(), "GPL-3.0".to_string())]);
    }

    #[test]
    fn check_slash_dual_license_fails_under_current_rule() {
        // 现行规则只认 " OR " 分隔：`MIT/Apache-2.0`（斜杠双许可）整串不在白名单 → 违规。
        // 钉板现行行为而非主张正确——改规则（斜杠归一等）须同步改此腿与本行注。
        let src = Some("registry+https://github.com/rust-lang/crates.io-index");
        let deps = vec![dep("bitflags", "2.9.0", src, Some("MIT/Apache-2.0"))];
        assert_eq!(check_licenses(&deps), vec![("bitflags".to_string(), "MIT/Apache-2.0".to_string())]);
    }

    #[test]
    fn normalize_license_first_or_term_only() {
        assert_eq!(normalize_license("Apache-2.0 OR MIT"), "Apache-2.0");
        assert_eq!(normalize_license("MIT OR Apache-2.0 OR Zlib"), "MIT");
        assert_eq!(normalize_license("  ISC  "), "ISC", "无 OR 时两端 trim");
        assert_eq!(normalize_license("MIT/Apache-2.0"), "MIT/Apache-2.0", "斜杠不归一（现行）");
    }

    #[test]
    fn cyclonedx_shape_local_remote_and_licensed() {
        let src = Some("registry+https://github.com/rust-lang/crates.io-index");
        let result = ScanResult {
            deps: vec![
                dep("local-a", "0.1.0", None, None),
                dep("remote-b", "1.2.3", src, Some("Apache-2.0 OR MIT")),
            ],
            violations: Vec::new(),
        };
        let j = cyclonedx_json(&result, 0);
        assert!(j.starts_with(r#"{"bomFormat":"CycloneDX","specVersion":"1.5""#));
        assert!(j.ends_with(r#"],"dependencies":[]}"#));
        assert!(j.contains(r#"{"type":"library","name":"local-a","version":"0.1.0"}"#), "本地件无 purl/licenses 键：{j}");
        assert!(
            j.contains(r#""name":"remote-b","version":"1.2.3","purl":"pkg:cargo/remote-b@1.2.3","externalReferences":[{"url":"registry+https://github.com/rust-lang/crates.io-index","type":"vcs"}],"licenses":[{"license":{"id":"Apache-2.0"}}]"#),
            "远端件 purl + externalReferences + licenses（OR 取首项）：{j}"
        );
        assert!(!j.contains("violations"), "违规不入 SBOM 体");
    }

    #[test]
    fn cyclonedx_empty_deps_well_formed() {
        let result = ScanResult { deps: Vec::new(), violations: Vec::new() };
        let j = cyclonedx_json(&result, 0);
        assert!(j.contains(r#""components":[]"#), "零依赖 = 空数组非悬空逗号：{j}");
    }
}
