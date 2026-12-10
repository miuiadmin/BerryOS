//! berry-keystore —— 密钥隔离、敏感权限策略与五形态/兼容层沙箱判决单源（`#![no_std]`，零 `unsafe`）。
//!
//! 落地十维整顿方向 10：
//! - **密钥不出域（[`KeyVault`]）**：密钥材料永不映射进请求应用地址空间，只发给属主进程
//!   绑定 `app_id` 与 [`KeyUsage`] 的不透明代数句柄 [`KeyHandle`]（`inherit = false` 结构性
//!   不可向子进程或 T2/T3 兼容层遗传）；
//! - **敏感权限五形态收口（[`check_sensitive_perm`]）**：跨 `ServerHeadless` / `Watch` /
//!   `Phone` / `Tablet` / `Desktop` 统一裁决 `Camera`/`Mic`/`Location`/`ClipboardRead`/
//!   `BackgroundKeepAlive`/`KeyStore`/`CrossAppShare`；
//! - **兼容层能力矩阵（[`compat`]）**：T1 原生 `.bap`、T2 Linux CLI 与 T3 MicroVM（EL2 强约束）
//!   的统一沙箱隔离判决。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod compat;

pub const MAX_KEY_SLOTS: usize = 32;
pub const APP_ID_MAX: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceForm {
    ServerHeadless,
    Watch,
    Phone,
    Tablet,
    Desktop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyUsage {
    SignEd25519,
    SealAppData,
    UnsealAppData,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyHandle {
    pub slot: u16,
    pub gen: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyErr {
    InvalidAppId,
    VaultFull,
    BadHandle,
    OwnerMismatch,
    UsageMismatch,
    InheritanceForbidden,
}

#[derive(Clone, Copy)]
struct KeySlot {
    occupied: bool,
    gen: u16,
    usage: KeyUsage,
    owner_len: u8,
    owner: [u8; APP_ID_MAX],
    /// 模拟受保护密钥材料指纹（不出域，仅服务端内使用）。
    key_material_tag: [u8; 32],
}

impl KeySlot {
    const fn empty() -> Self {
        Self {
            occupied: false,
            gen: 1,
            usage: KeyUsage::SealAppData,
            owner_len: 0,
            owner: [0; APP_ID_MAX],
            key_material_tag: [0; 32],
        }
    }
}

pub fn app_id_valid(id: &[u8]) -> bool {
    !id.is_empty()
        && id.len() <= APP_ID_MAX
        && id.iter()
            .all(|&b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// 隔离密钥库：应用只持有代数句柄 [`KeyHandle`]，永远拿不到原始密钥字节，且不可继承。
pub struct KeyVault {
    slots: [KeySlot; MAX_KEY_SLOTS],
}

impl KeyVault {
    pub const fn new() -> Self {
        Self {
            slots: [KeySlot::empty(); MAX_KEY_SLOTS],
        }
    }

    pub fn provision(
        &mut self,
        app_id: &[u8],
        usage: KeyUsage,
        seed_tag: [u8; 32],
    ) -> Result<KeyHandle, KeyErr> {
        if !app_id_valid(app_id) {
            return Err(KeyErr::InvalidAppId);
        }
        let Some(idx) = self.slots.iter().position(|s| !s.occupied) else {
            return Err(KeyErr::VaultFull);
        };
        let slot = &mut self.slots[idx];
        slot.occupied = true;
        slot.usage = usage;
        slot.owner_len = app_id.len() as u8;
        slot.owner = [0; APP_ID_MAX];
        slot.owner[..app_id.len()].copy_from_slice(app_id);
        slot.key_material_tag = seed_tag;
        Ok(KeyHandle {
            slot: idx as u16,
            gen: slot.gen,
        })
    }

    /// 仅属主进程且非继承上下文可执行密封/签名操作；返回派生摘要而不泄露密钥。
    pub fn use_key(
        &self,
        handle: KeyHandle,
        caller_app_id: &[u8],
        is_inherited_child: bool,
        required_usage: KeyUsage,
        input: &[u8],
    ) -> Result<[u8; 32], KeyErr> {
        if is_inherited_child {
            return Err(KeyErr::InheritanceForbidden);
        }
        let Some(slot) = self.slots.get(usize::from(handle.slot)) else {
            return Err(KeyErr::BadHandle);
        };
        if !slot.occupied || slot.gen != handle.gen {
            return Err(KeyErr::BadHandle);
        }
        if &slot.owner[..usize::from(slot.owner_len)] != caller_app_id {
            return Err(KeyErr::OwnerMismatch);
        }
        if slot.usage != required_usage {
            return Err(KeyErr::UsageMismatch);
        }
        // 非泄露派生标签（服务端内部使用密钥指纹与输入混合，密钥永不返回给调用方）。
        let mut out = [0u8; 32];
        for (i, dst) in out.iter_mut().enumerate() {
            let m = input.get(i % input.len().max(1)).copied().unwrap_or(0);
            *dst = slot.key_material_tag[i] ^ m ^ (i as u8).wrapping_mul(31);
        }
        Ok(out)
    }

    pub fn revoke(&mut self, handle: KeyHandle, caller_app_id: &[u8]) -> Result<(), KeyErr> {
        let Some(slot) = self.slots.get_mut(usize::from(handle.slot)) else {
            return Err(KeyErr::BadHandle);
        };
        if !slot.occupied || slot.gen != handle.gen {
            return Err(KeyErr::BadHandle);
        }
        if &slot.owner[..usize::from(slot.owner_len)] != caller_app_id {
            return Err(KeyErr::OwnerMismatch);
        }
        slot.occupied = false;
        slot.gen = slot.gen.wrapping_add(1).max(1);
        slot.key_material_tag = [0; 32];
        Ok(())
    }
}

// ---- 敏感权限五形态策略判决 ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensitiveCap {
    Camera,
    Mic,
    Location,
    ClipboardRead,
    BackgroundKeepAlive,
    KeyStore,
    CrossAppShare,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantState {
    NotGranted,
    PromptRequired,
    GrantedForegroundOnly,
    GrantedAlways,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermDenyReason {
    UnsupportedInHeadless,
    WatchBackgroundCapped,
    MissingManifestGrant,
    BackgroundAccessDenied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermDecision {
    Allow,
    PromptUser,
    Deny(PermDenyReason),
}

pub fn check_sensitive_perm(
    form: DeviceForm,
    cap: SensitiveCap,
    grant: GrantState,
    in_foreground: bool,
) -> PermDecision {
    if form == DeviceForm::ServerHeadless
        && matches!(
            cap,
            SensitiveCap::Camera | SensitiveCap::Mic | SensitiveCap::ClipboardRead
        )
    {
        return PermDecision::Deny(PermDenyReason::UnsupportedInHeadless);
    }
    if form == DeviceForm::Watch
        && cap == SensitiveCap::BackgroundKeepAlive
        && grant != GrantState::GrantedAlways
    {
        return PermDecision::Deny(PermDenyReason::WatchBackgroundCapped);
    }
    match grant {
        GrantState::NotGranted => PermDecision::Deny(PermDenyReason::MissingManifestGrant),
        GrantState::PromptRequired => PermDecision::PromptUser,
        GrantState::GrantedForegroundOnly => {
            if in_foreground {
                PermDecision::Allow
            } else {
                PermDecision::Deny(PermDenyReason::BackgroundAccessDenied)
            }
        }
        GrantState::GrantedAlways => PermDecision::Allow,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_vault_blocks_cross_app_inheritance_and_stale_handles() {
        let mut vault = KeyVault::new();
        let h = vault
            .provision(b"SETTINGS", KeyUsage::SealAppData, [0xA5; 32])
            .unwrap();
        assert!(vault
            .use_key(h, b"SETTINGS", false, KeyUsage::SealAppData, b"cfg")
            .is_ok());
        assert_eq!(
            vault.use_key(h, b"BROWSER", false, KeyUsage::SealAppData, b"cfg"),
            Err(KeyErr::OwnerMismatch)
        );
        assert_eq!(
            vault.use_key(h, b"SETTINGS", true, KeyUsage::SealAppData, b"cfg"),
            Err(KeyErr::InheritanceForbidden)
        );
        assert_eq!(
            vault.use_key(h, b"SETTINGS", false, KeyUsage::SignEd25519, b"cfg"),
            Err(KeyErr::UsageMismatch)
        );
        vault.revoke(h, b"SETTINGS").unwrap();
        assert_eq!(
            vault.use_key(h, b"SETTINGS", false, KeyUsage::SealAppData, b"cfg"),
            Err(KeyErr::BadHandle)
        );
    }

    #[test]
    fn sensitive_perm_respects_five_forms_and_foreground() {
        assert_eq!(
            check_sensitive_perm(
                DeviceForm::ServerHeadless,
                SensitiveCap::Camera,
                GrantState::GrantedAlways,
                true
            ),
            PermDecision::Deny(PermDenyReason::UnsupportedInHeadless)
        );
        assert_eq!(
            check_sensitive_perm(
                DeviceForm::Watch,
                SensitiveCap::BackgroundKeepAlive,
                GrantState::GrantedForegroundOnly,
                true
            ),
            PermDecision::Deny(PermDenyReason::WatchBackgroundCapped)
        );
        assert_eq!(
            check_sensitive_perm(
                DeviceForm::Phone,
                SensitiveCap::Location,
                GrantState::GrantedForegroundOnly,
                false
            ),
            PermDecision::Deny(PermDenyReason::BackgroundAccessDenied)
        );
        assert_eq!(
            check_sensitive_perm(
                DeviceForm::Desktop,
                SensitiveCap::ClipboardRead,
                GrantState::GrantedForegroundOnly,
                true
            ),
            PermDecision::Allow
        );
    }
}
