//! CLI 壳——`--scan` / `--check` 两臂分发；解析/富化/执法/发射四纯函数全在
//! lib（W1，2026-11-25 拆出，bin 零逻辑）。

use std::fs;
use std::path::PathBuf;

use berry_sbom::{cyclonedx_json, check_licenses, enrich_licenses, parse_lock, ScanResult};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = std::env::current_dir()
        .ok()
        .and_then(|d| d.ancestors().find(|a| a.join(".git").exists()).map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));

    let mode = args.first().map(String::as_str).unwrap_or("--all");
    match mode {
        "--scan" => {
            let mut deps = parse_lock(&root.join("Cargo.lock"));
            let user_deps = parse_lock(&root.join("user/Cargo.lock"));
            let kernel_deps = parse_lock(&root.join("kernel/Cargo.lock"));
            deps.extend(user_deps);
            deps.extend(kernel_deps);
            enrich_licenses(&mut deps, &root);
            let violations = check_licenses(&deps);
            let result = ScanResult { deps, violations: violations.clone() };
            let json = cyclonedx_json(&result, 0);
            let out = root.join("sbom.json");
            fs::write(&out, &json).expect("写 sbom.json");
            eprintln!("sbom: {} 依赖 → {}（{} 违规）", result.deps.len(), out.display(), violations.len());
            for (name, lic) in &violations {
                eprintln!("  FAIL: {} = {}", name, lic);
            }
            if !violations.is_empty() {
                std::process::exit(1);
            }
        }
        "--check" => {
            let mut deps = parse_lock(&root.join("Cargo.lock"));
            let user_deps = parse_lock(&root.join("user/Cargo.lock"));
            let kernel_deps = parse_lock(&root.join("kernel/Cargo.lock"));
            deps.extend(user_deps);
            deps.extend(kernel_deps);
            enrich_licenses(&mut deps, &root);
            let violations = check_licenses(&deps);
            if violations.is_empty() {
                eprintln!("license-check: PASS（{} 依赖全在白名单）", deps.len());
            } else {
                eprintln!("license-check: FAIL（{} 违规）", violations.len());
                for (name, lic) in &violations {
                    eprintln!("  {}: {}", name, lic);
                }
                std::process::exit(1);
            }
        }
        _ => {
            eprintln!("用法: berry-sbom [--scan|--check]");
            eprintln!("  --scan  生成 CycloneDX 1.5 SBOM（sbom.json）+ 协议执法");
            eprintln!("  --check 仅协议白名单执法");
        }
    }
}
