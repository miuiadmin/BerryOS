//! 沙箱排除与重封装分诊核（backup-sync 契约二条款 3——「沙箱排除纪律」）。
//!
//! 一个备份条目进来，三种去向之一：
//!
//! - **排除**：`/app/cache/<id>` 下的临时可再生缓存；显式绑定单机硬件、不可
//!   导出的设备私钥（[`Disposition::Exclude`]，带理由）。
//! - **重封装迁出**：其余按应用策略可迁出的密码学密钥——只产出「经备份包装
//!   密钥重封装」的迁出请求（[`Disposition::Rewrap`]），不外泄原始密钥字节。
//! - **纳入**：其余路径原样进备份流（[`Disposition::Include`]）。
//!
//! 形契约（本刀定，落决策行）：
//!
//! - **分诊只看两件事实**：沙箱内的路径与条目的材料类别（[`Material`]），
//!   都由调用方给。本核不读文件、不碰 `keystored`；重封装本身是 `keystored`
//!   的事，归它的面。
//! - **「不外泄原始密钥字节」靠类型**：分诊的入参里没有密钥字节的容身之
//!   处，迁出请求（[`MigrationRequest`]）里也只有密钥的指代与动作。
//! - **缓存路径** = `/app/cache/<id>` 本身或它下面的任何路径，`<id>` 是非空
//!   的一个路径段。`.` 与 `..` 不算 id——本核不替调用方做路径归一，id 位置
//!   是这两段的路径按「其余路径」纳入：宁可多备一份，不靠字面上的路径段
//!   把数据排除掉。判定只看 id 这一段：`/app/cacheX`、
//!   `/app/data/<id>/cache/…`、`/app/cache//x`（空 id）都不是缓存。
//! - **缓存优先于密钥**：缓存目录下哪怕是密钥也是可再生的，理由记缓存。

/// 条目的材料类别（调用方给的事实）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Material {
    /// 不是密钥材料的普通数据。
    Data,
    /// 显式绑定单机硬件、不可导出的设备私钥。
    HardwareBoundKey,
    /// 按应用策略可迁出的密码学密钥。
    PolicyKey,
}

/// 一个待分诊的备份条目：沙箱内的路径与材料类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    /// 沙箱内的路径，形如 `/app/data/<id>/…` 或 `/app/cache/<id>/…`。
    pub path: &'a str,
    /// 材料类别。
    pub material: Material,
}

/// 排除在远程备份流外的理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exclusion {
    /// `/app/cache/<id>` 下的临时可再生缓存。
    RegenerableCache,
    /// 显式绑定单机硬件、不可导出的设备私钥。
    HardwareBoundKey,
}

/// 迁出时要对密钥做的动作。本刀只有一种：经备份包装密钥重封装。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// 经备份包装密钥重封装后迁出。
    RewrapWithBackupWrappingKey,
}

/// 迁出请求：只有密钥的指代与动作，没有密钥字节。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MigrationRequest<'a> {
    /// 密钥的指代（条目在沙箱内的路径）。
    pub key_ref: &'a str,
    /// 要做的动作。
    pub action: Action,
}

/// 一个条目的去向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition<'a> {
    /// 纳入远程备份流。
    Include,
    /// 排除在远程备份流外。
    Exclude(Exclusion),
    /// 只产出「经备份包装密钥重封装」的迁出请求。
    Rewrap(MigrationRequest<'a>),
}

/// 是不是 `/app/cache/<id>` 或它下面的路径。
pub fn is_cache_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/app/cache/") else {
        return false;
    };
    let id = rest.split('/').next().unwrap_or("");
    !matches!(id, "" | "." | "..")
}

/// 给一个条目定去向。
pub fn triage<'a>(entry: &Entry<'a>) -> Disposition<'a> {
    if is_cache_path(entry.path) {
        return Disposition::Exclude(Exclusion::RegenerableCache);
    }
    match entry.material {
        Material::Data => Disposition::Include,
        Material::HardwareBoundKey => Disposition::Exclude(Exclusion::HardwareBoundKey),
        Material::PolicyKey => Disposition::Rewrap(MigrationRequest {
            key_ref: entry.path,
            action: Action::RewrapWithBackupWrappingKey,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(path: &str, material: Material) -> Disposition<'_> {
        triage(&Entry { path, material })
    }

    #[test]
    fn cache_paths_are_excluded_whatever_the_material() {
        for path in [
            "/app/cache/com.example.app",
            "/app/cache/com.example.app/",
            "/app/cache/com.example.app/tmp.db",
            "/app/cache/com.example.app/deep/dir/file.bin",
            "/app/cache/x",
            "/app/cache/a b/c",
            "/app/cache/a/../b",
        ] {
            assert!(is_cache_path(path), "{path}");
            for material in [Material::Data, Material::HardwareBoundKey, Material::PolicyKey] {
                // 缓存优先于密钥：理由记缓存。
                assert_eq!(d(path, material), Disposition::Exclude(Exclusion::RegenerableCache), "{path}");
            }
        }
    }

    #[test]
    fn cache_lookalikes_are_not_cache() {
        for path in [
            "/app/cache",
            "/app/cache/",
            "/app/cache//x",
            "/app/cachex/a",
            "/app/caches/a/b",
            "/app/cachee",
            "/app/data/com.example.app/cache/tmp.db",
            "/app/data/com.example.app/files/app/cache/x",
            "/data/app/cache/x",
            "app/cache/x",
            "/App/cache/x",
            "/app//cache/x",
            "/app/cache/../data/x",
            "/app/cache/./x",
            "",
            "/",
        ] {
            assert!(!is_cache_path(path), "{path}");
            assert_eq!(d(path, Material::Data), Disposition::Include, "{path}");
        }
    }

    #[test]
    fn app_data_and_other_paths_are_included() {
        for path in [
            "/app/data/com.example.app",
            "/app/data/com.example.app/",
            "/app/data/com.example.app/db.sqlite",
            "/app/data/com.example.app/files/照片 2026.jpg",
            "/app/data",
            "/app/data/",
            "/home/user/notes.txt",
            "/etc/config",
            "/app/keys/com.example.app/device.key",
            "/app",
            "",
        ] {
            assert_eq!(d(path, Material::Data), Disposition::Include, "{path}");
        }
    }

    #[test]
    fn hardware_bound_private_keys_are_excluded() {
        for path in [
            "/app/data/com.example.app/keys/device.key",
            "/app/keys/com.example.app/device.key",
            "/app/data/com.example.app/device.key",
        ] {
            assert_eq!(d(path, Material::HardwareBoundKey), Disposition::Exclude(Exclusion::HardwareBoundKey), "{path}");
        }
    }

    #[test]
    fn policy_keys_only_produce_rewrap_requests() {
        for path in [
            "/app/data/com.example.app/keys/blob.key",
            "/app/keys/com.example.app/blob.key",
            "/home/user/.keys/blob.key",
        ] {
            assert_eq!(
                d(path, Material::PolicyKey),
                Disposition::Rewrap(MigrationRequest {
                    key_ref: path,
                    action: Action::RewrapWithBackupWrappingKey,
                }),
                "{path}"
            );
        }
    }

    #[test]
    fn material_decides_for_non_cache_paths() {
        let path = "/app/data/com.example.app/keys/k1";
        assert_eq!(d(path, Material::Data), Disposition::Include);
        assert_eq!(d(path, Material::HardwareBoundKey), Disposition::Exclude(Exclusion::HardwareBoundKey));
        assert!(matches!(d(path, Material::PolicyKey), Disposition::Rewrap(_)));
    }

    /// 一条混合流：逐条分诊，去向齐全、次序不变；密钥条目的去向里只有「排
    /// 除」或「重封装请求」，绝没有「纳入」。
    #[test]
    fn a_mixed_stream_gets_every_disposition_in_order() {
        let entries = [
            Entry { path: "/app/data/com.a/db.sqlite", material: Material::Data },
            Entry { path: "/app/cache/com.a/tmp.db", material: Material::Data },
            Entry { path: "/app/data/com.a/keys/device.key", material: Material::HardwareBoundKey },
            Entry { path: "/app/data/com.a/keys/blob.key", material: Material::PolicyKey },
            Entry { path: "/app/cache/com.a/stale.key", material: Material::PolicyKey },
            Entry { path: "/home/user/a.txt", material: Material::Data },
            Entry { path: "/app/data/com.b/keys/device.key", material: Material::HardwareBoundKey },
        ];
        let got: Vec<Disposition> = entries.iter().map(triage).collect();
        assert_eq!(
            got,
            vec![
                Disposition::Include,
                Disposition::Exclude(Exclusion::RegenerableCache),
                Disposition::Exclude(Exclusion::HardwareBoundKey),
                Disposition::Rewrap(MigrationRequest {
                    key_ref: "/app/data/com.a/keys/blob.key",
                    action: Action::RewrapWithBackupWrappingKey,
                }),
                Disposition::Exclude(Exclusion::RegenerableCache),
                Disposition::Include,
                Disposition::Exclude(Exclusion::HardwareBoundKey),
            ]
        );
        for (e, g) in entries.iter().zip(&got) {
            if e.material != Material::Data {
                assert_ne!(g, &Disposition::Include, "密钥条目 {} 不会被原样纳入", e.path);
            }
            match g {
                Disposition::Rewrap(req) => assert_eq!(req.key_ref, e.path),
                _ => {}
            }
        }
    }

    /// id 位置的单字节穷举：除了「.」（一个点）与「/」（把 id 截成空），
    /// 每个字节值都算一个 id。
    #[test]
    fn cache_id_is_any_nonempty_segment_except_dots() {
        let mut cache = 0usize;
        for b in 1u8..=255 {
            let path = format!("/app/cache/{}", char::from(b));
            let expect = !matches!(b, b'.' | b'/');
            assert_eq!(is_cache_path(&path), expect, "id 字节 {b}");
            let want = if expect {
                Disposition::Exclude(Exclusion::RegenerableCache)
            } else {
                Disposition::Include
            };
            assert_eq!(d(&path, Material::Data), want, "id 字节 {b}");
            if expect {
                cache += 1;
            }
        }
        assert_eq!(cache, 253);
        // 多字节 UTF-8 的 id 同样算；两个点不算。
        assert!(is_cache_path("/app/cache/应用"));
        assert!(is_cache_path("/app/cache/应用/x"));
        assert!(!is_cache_path("/app/cache/../x"));
    }
}
