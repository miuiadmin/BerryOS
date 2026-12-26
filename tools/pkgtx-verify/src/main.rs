//! 装配期桌面层包验签 CLI（切片 4.5 Option B）。
//!
//! 把 4.4 夹具信封 `<id>:<signed|unsigned>:<verified|unverified>:assets=<n>`
//! 解析成 [`DesktopLayerPackage`] 证明位，**判定只由
//! [`verify_desktop_layer_package`] 给出**——同一 `berry-pkgtx` 校验器，
//! berry-assemble 不另写一套简化校验。启动期（svcmgr）不再验签：包字节在
//! rootfs 内，由 release.lock 的 cpio/镜像摘要覆盖；签名 = 装配期这一道。
//!
//! 退出码：0 = 通过；1 = berry-pkgtx 拒；2 = 用法/信封格式错误。

use std::{env, fs, process::ExitCode};

use berry_pkgtx::desktop::{verify_desktop_layer_package, DesktopLayerPackage};

/// 严格四段信封 → 证明位；任一段不在词表内即 None（格式错，非校验拒）。
fn parse_envelope(data: &[u8]) -> Option<DesktopLayerPackage<'_>> {
    let text = core::str::from_utf8(data).ok()?;
    let mut parts = text.splitn(4, ':');
    let package_id = parts.next()?;
    let signed = match parts.next()? {
        "signed" => true,
        "unsigned" => false,
        _ => return None,
    };
    let verified = match parts.next()? {
        "verified" => true,
        "unverified" => false,
        _ => return None,
    };
    let asset_count = parts.next()?.strip_prefix("assets=")?.parse::<u8>().ok()?;
    Some(DesktopLayerPackage { package_id, signed, verified, asset_count })
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.len() != 2 {
        eprintln!("usage: pkgtx-verify <envelope-file>");
        return ExitCode::from(2);
    }
    let data = match fs::read(&args[1]) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("pkgtx-verify: read {}: {e}", args[1]);
            return ExitCode::from(2);
        }
    };
    let Some(package) = parse_envelope(&data) else {
        eprintln!("pkgtx-verify: bad envelope (want <id>:<signed|unsigned>:<verified|unverified>:assets=<n>)");
        return ExitCode::from(2);
    };
    match verify_desktop_layer_package(&package) {
        Ok(()) => {
            println!("pkgtx: desktop layer ok id={} assets={}", package.package_id, package.asset_count);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("pkgtx: desktop layer refused {e:?}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_envelope;
    use berry_pkgtx::desktop::{verify_desktop_layer_package, LayerVerifyError};

    #[test]
    fn envelope_grammar_maps_onto_the_pkgtx_proof() {
        let good = parse_envelope(b"desktop-env:signed:verified:assets=6").unwrap();
        assert_eq!(verify_desktop_layer_package(&good), Ok(()));
        let unsigned = parse_envelope(b"desktop-env:unsigned:verified:assets=6").unwrap();
        assert_eq!(verify_desktop_layer_package(&unsigned), Err(LayerVerifyError::Unsigned));
        let tampered = parse_envelope(b"desktop-env:signed:verified:assets=7").unwrap();
        assert_eq!(verify_desktop_layer_package(&tampered), Err(LayerVerifyError::AssetCount));
        let foreign = parse_envelope(b"other-env:signed:verified:assets=6").unwrap();
        assert_eq!(verify_desktop_layer_package(&foreign), Err(LayerVerifyError::WrongPackage));
        for bad in [b"".as_slice(), b"desktop-env:signed:verified", b"desktop-env:maybe:verified:assets=6",
                    b"desktop-env:signed:verified:assets=x", b"desktop-env:signed:verified:assets=6:extra"] {
            assert!(parse_envelope(bad).is_none(), "{bad:?}");
        }
    }
}
