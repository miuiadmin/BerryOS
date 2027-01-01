//! berry-svcctl —— 可插拔桌面与服务热替换控制协议、就绪四态与 `.bui` 热重载门控纯函数库。
//!
//! 轮 07 落地记录（2026-12-17）：`OP_DESKTOP_PLUG`（op=7）首次接客机——
//! svcmgr serve（状态机真值源 [`DesktopEnvOverlay`]）+ berryctl `desktop
//! <status|install|uninstall>` 客户端（单行回执）；status 应答帧
//! [`encode_desktop_status_rep`]（6B 四元组）。运行期四链拉起（guifbd→
//! inputd→wmd→launcher 的通道拓扑重建）与 install 中途失败整组回退为
//! 后续片（本轮 install = svcctl 模型的资产面，运行位图不谎报）。
//! `$appdata` 私端租约的撤回不走本协议：由 `svcmgr` 以 `FS_CONTROL` 向
//! `fsmgr` 发送 experimental `OP_RELEASE_SANDBOX`，在 `AppSpawnTail/reap`
//! 与 Fresh/Migrated 失败面做有界补偿；本库的桌面引用计数不再被解释为
//! 文件沙箱端点的生命周期证据。
//!
//! 遵循十维整顿硬裁决 #3 与 #5：
//! - **独立协议**：不挤占已冻结 256B/18 槽的 `berry-psproto` v1，以 [`SVCCTL_MAGIC`]（`0x53`）
//!   定界服务控制面与 `desktop-env` 插拔控制面；
//! - **四态就绪合同**：[`ProductReadyState`]（`Booting`/`Ready`/`Degraded`/`Unready`）配结构化
//!   [`ReadyDiag`] 诊断帧（绝不静默伪装就绪）；
//! - **零残留桌面插拔**：[`DesktopEnvOverlay`] 以引用计数 + `[slot]` 清单驱动可逆启停/卸载，
//!   卸载完成必可机检归零回退纯无头命令行形态（`is_pure_headless() == true`）；
//! - **热重载沙箱边界**：[`authorize_reload`] 严守 `W^X` 与 `PT_DYNAMIC` 禁令，仅在
//!   `build_type != User && debuggable` 时放行纯数据 `.bui` TLV（`BUI1`）原地热刷新，
//!   Rust 代码与静态 ELF 走 `svcmgr` 温重启 + `berry-lifecycle` VMO 恢复，动态 `.so`/JIT 一律拒。

#![cfg_attr(not(test), no_std)]

pub use berry_pkgtx::desktop::{
    verify_desktop_layer_package, DesktopLayerPackage, DesktopResidue, DesktopResidueReceipt,
    DesktopTxnError, InstallPhase, InstallTxn, UninstallTxn, DESKTOP_LAYER_ASSET_COUNT,
    DESKTOP_LAYER_ASSETS, DESKTOP_LAYER_PACKAGE_ID,
};
mod restart;
pub use restart::*;
// Additive, read-only identity window in the kernel's existing sysver VMO.
pub const FORM_OFF: usize = 256;
pub const FORM_CAP: usize = 16;
pub mod product;

pub const SVCCTL_MAGIC: u8 = 0x53; // 'S'
pub const SVCCTL_VERSION: u8 = 1;
pub const SVCCTL_FRAME_MAX: usize = 256;
pub const SLOT_NAME_MAX: usize = 16;

pub const OP_SVC_LIST: u8 = 1;
pub const OP_SVC_START: u8 = 2;
pub const OP_SVC_STOP: u8 = 3;
pub const OP_SVC_RESTART: u8 = 4;
pub const OP_READY_STATE: u8 = 5;
pub const OP_READY_DIAG: u8 = 6;
pub const OP_DESKTOP_PLUG: u8 = 7;

pub const DESKTOP_ACTION_INSTALL: u8 = 1;
pub const DESKTOP_ACTION_UNINSTALL: u8 = 2;
pub const DESKTOP_ACTION_STATUS: u8 = 3;

pub const ST_OK: u8 = 0;
pub const ST_NOENT: u8 = 1;
pub const ST_BAD: u8 = 2;
pub const ST_BUSY: u8 = 3;
pub const ST_DENIED: u8 = 4;
pub const ST_FULL: u8 = 5;
pub const ST_IN_USE: u8 = 6;

/// 产品四态就绪状态（硬裁决 #3：无头/桌面共用单源状态机）。
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProductReadyState {
    Booting = 0,
    Ready = 1,
    Degraded = 2,
    Unready = 3,
}

impl ProductReadyState {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Booting),
            1 => Some(Self::Ready),
            2 => Some(Self::Degraded),
            3 => Some(Self::Unready),
            _ => None,
        }
    }
}

/// 就绪诊断信息（恰 27B 固定 wire）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadyDiag {
    pub state: ProductReadyState,
    pub degraded_mask: u32,
    pub err_code: i32,
    pub failed_slot_len: u8,
    pub failed_slot: [u8; SLOT_NAME_MAX],
}

impl ReadyDiag {
    pub const WIRE_LEN: usize = 27; // [st=0][state 1][degraded 4][err 4][len 1][slot 16] = 27

    pub fn new(state: ProductReadyState, degraded_mask: u32, err_code: i32, slot: &[u8]) -> Option<Self> {
        if slot.len() > SLOT_NAME_MAX {
            return None;
        }
        if !slot.is_empty() && !slot_name_valid(slot) {
            return None;
        }
        let mut failed_slot = [0u8; SLOT_NAME_MAX];
        failed_slot[..slot.len()].copy_from_slice(slot);
        Some(Self {
            state,
            degraded_mask,
            err_code,
            failed_slot_len: slot.len() as u8,
            failed_slot,
        })
    }

    /// 直接构造的诊断可能超长，仅返回数组内可读前缀；不替代 wire 校验。
    pub fn failed_slot_bytes(&self) -> &[u8] {
        &self.failed_slot[..usize::from(self.failed_slot_len).min(SLOT_NAME_MAX)]
    }
}


/// 受控重启健康判据（host-only 纯状态面；不触发 spawn、不发送 wire）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartHealth {
    Healthy,
    Degraded,
    Failed,
}

/// 重启策略。`required_degraded_mask` 中的任一位代表硬失败；其它降级位可运行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestartPolicy {
    pub max_attempts: u8,
    pub timeout_ticks: u32,
    pub required_degraded_mask: u32,
}

impl RestartPolicy {
    pub const fn new(max_attempts: u8, timeout_ticks: u32, required_degraded_mask: u32) -> Option<Self> {
        if max_attempts == 0 || timeout_ticks == 0 { return None; }
        Some(Self { max_attempts, timeout_ticks, required_degraded_mask })
    }
}

/// 重启事务状态。状态只记录观测与裁决，不代表客机已经执行重启。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartState {
    Idle,
    AwaitingReady,
    Healthy,
    Degraded,
    Failed,
    Exhausted,
}

/// 带代数的事件；代数由调用方持有，重复事件可幂等，旧代/跳代拒绝。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartEvent {
    Request { generation: u32 },
    Ready { generation: u32, diag: ReadyDiag },
    Tick { generation: u32, elapsed: u32 },
    Exited { generation: u32 },
    ResourceError { generation: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartError {
    InvalidGeneration,
    StaleGeneration,
    OutOfOrder,
    InvalidPolicy,
    Terminal,
}

/// 只读健康判据：Ready 且无目标失败槽为 Healthy；可选降级为 Degraded；
/// Booting/Unready 或目标失败槽均为 Failed。ReadyDiag 仍是观测，不是服务执行证明。
pub fn restart_health(diag: &ReadyDiag, policy: RestartPolicy) -> Result<RestartHealth, RestartError> {
    if policy.max_attempts == 0 || policy.timeout_ticks == 0 { return Err(RestartError::InvalidPolicy); }
    if diag.failed_slot_len != 0 { return Ok(RestartHealth::Failed); }
    Ok(match diag.state {
        ProductReadyState::Ready if diag.degraded_mask & policy.required_degraded_mask == 0 => {
            if diag.degraded_mask == 0 { RestartHealth::Healthy } else { RestartHealth::Degraded }
        }
        ProductReadyState::Degraded if diag.degraded_mask & policy.required_degraded_mask == 0 => RestartHealth::Degraded,
        _ => RestartHealth::Failed,
    })
}

/// 纯状态推进器。Request 只进入 AwaitingReady，不启动进程；资源/退出/超时
/// 失败在达到策略上限后进入 Exhausted，attempt 不回绕。
pub fn restart_step(
    state: &mut RestartState,
    generation: &mut u32,
    attempt: &mut u8,
    elapsed: &mut u32,
    event: RestartEvent,
    policy: RestartPolicy,
) -> Result<RestartState, RestartError> {
    if policy.max_attempts == 0 || policy.timeout_ticks == 0 { return Err(RestartError::InvalidPolicy); }
    let ev_gen = match event {
        RestartEvent::Request { generation } | RestartEvent::Ready { generation, .. }
        | RestartEvent::Tick { generation, .. } | RestartEvent::Exited { generation }
        | RestartEvent::ResourceError { generation } => generation,
    };
    if ev_gen == 0 { return Err(RestartError::InvalidGeneration); }
    // 先核代次再处理终态/幂等：未来的观测不能被静默吞掉，只有 Request 可开下一代。
    if ev_gen > *generation && (!matches!(event, RestartEvent::Request { .. })
        || generation.checked_add(1) != Some(ev_gen)) {
        return Err(RestartError::OutOfOrder);
    }
    if *state == RestartState::Exhausted { return Err(RestartError::Terminal); }
    if ev_gen < *generation { return Err(RestartError::StaleGeneration); }
    match event {
        RestartEvent::Request { generation: g } => {
            if g == *generation {
                return if *state == RestartState::AwaitingReady { Ok(*state) }
                    else { Err(RestartError::StaleGeneration) };
            }
            if *state == RestartState::AwaitingReady { return Err(RestartError::OutOfOrder); }
            *generation = g;
            *attempt = attempt.saturating_add(1);
            *elapsed = 0;
            *state = RestartState::AwaitingReady;
        }
        RestartEvent::Ready { diag, .. } => {
            if *state != RestartState::AwaitingReady { return Err(RestartError::OutOfOrder); }
            match restart_health(&diag, policy)? {
                RestartHealth::Healthy => *state = RestartState::Healthy,
                RestartHealth::Degraded => *state = RestartState::Degraded,
                RestartHealth::Failed => *state = RestartState::Failed,
            }
        }
        RestartEvent::Tick { elapsed: e, .. } => {
            if *state != RestartState::AwaitingReady { return Ok(*state); }
            *elapsed = elapsed.saturating_add(e);
            if *elapsed >= policy.timeout_ticks { *state = RestartState::Failed; }
        }
        RestartEvent::Exited { .. } | RestartEvent::ResourceError { .. } => {
            if *state != RestartState::AwaitingReady { return Ok(*state); }
            *state = RestartState::Failed;
        }
    }
    if *state == RestartState::Failed && *attempt >= policy.max_attempts { *state = RestartState::Exhausted; }
    Ok(*state)
}
/// 校验服务槽位名：`1..=16B` ASCII `[a-z0-9_-]`，首字符为小写字母或数字。
pub fn slot_name_valid(name: &[u8]) -> bool {
    if name.is_empty() || name.len() > SLOT_NAME_MAX {
        return false;
    }
    if !(name[0].is_ascii_lowercase() || name[0].is_ascii_digit()) {
        return false;
    }
    name.iter()
        .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvcCtlReq<'a> {
    List,
    Start { slot: &'a [u8] },
    Stop { slot: &'a [u8] },
    Restart { slot: &'a [u8] },
    ReadyState,
    ReadyDiag,
    DesktopPlug { action: u8 },
    WarmRestart(RestartPlan<'a>),
}

/// 编码 `SvcCtlReq`：帧格式 `[magic=0x53][ver=1][op][...]`。
pub fn encode_req(out: &mut [u8], req: SvcCtlReq<'_>) -> Option<usize> {
    if out.len() < 3 {
        return None;
    }
    out[0] = SVCCTL_MAGIC;
    out[1] = SVCCTL_VERSION;
    match req {
        SvcCtlReq::List => {
            out[2] = OP_SVC_LIST;
            Some(3)
        }
        SvcCtlReq::ReadyState => {
            out[2] = OP_READY_STATE;
            Some(3)
        }
        SvcCtlReq::ReadyDiag => {
            out[2] = OP_READY_DIAG;
            Some(3)
        }
        SvcCtlReq::DesktopPlug { action } => {
            if !matches!(
                action,
                DESKTOP_ACTION_INSTALL | DESKTOP_ACTION_UNINSTALL | DESKTOP_ACTION_STATUS
            ) || out.len() < 4
            {
                return None;
            }
            out[2] = OP_DESKTOP_PLUG;
            out[3] = action;
            Some(4)
        }
        SvcCtlReq::WarmRestart(plan) => plan.encode(out),
        SvcCtlReq::Start { slot } | SvcCtlReq::Stop { slot } | SvcCtlReq::Restart { slot } => {
            if !slot_name_valid(slot) || out.len() < 4 + slot.len() {
                return None;
            }
            out[2] = match req {
                SvcCtlReq::Start { .. } => OP_SVC_START,
                SvcCtlReq::Stop { .. } => OP_SVC_STOP,
                _ => OP_SVC_RESTART,
            };
            out[3] = slot.len() as u8;
            out[4..4 + slot.len()].copy_from_slice(slot);
            Some(4 + slot.len())
        }
    }
}

/// 严格解析 `SvcCtlReq`（截断/尾随/野魔数/非法槽名一律 `None`）。
pub fn parse_req(buf: &[u8]) -> Option<SvcCtlReq<'_>> {
    if buf.len() < 3 || buf[0] != SVCCTL_MAGIC || buf[1] != SVCCTL_VERSION {
        return None;
    }
    match buf[2] {
        OP_SVC_LIST => (buf.len() == 3).then_some(SvcCtlReq::List),
        OP_WARM_RESTART => RestartPlan::parse(buf).map(SvcCtlReq::WarmRestart),
        OP_READY_STATE => (buf.len() == 3).then_some(SvcCtlReq::ReadyState),
        OP_READY_DIAG => (buf.len() == 3).then_some(SvcCtlReq::ReadyDiag),
        OP_DESKTOP_PLUG => {
            if buf.len() != 4 {
                return None;
            }
            let action = buf[3];
            matches!(
                action,
                DESKTOP_ACTION_INSTALL | DESKTOP_ACTION_UNINSTALL | DESKTOP_ACTION_STATUS
            )
            .then_some(SvcCtlReq::DesktopPlug { action })
        }
        op @ (OP_SVC_START | OP_SVC_STOP | OP_SVC_RESTART) => {
            let len = usize::from(*buf.get(3)?);
            if buf.len() != 4 + len {
                return None;
            }
            let slot = &buf[4..];
            if !slot_name_valid(slot) {
                return None;
            }
            Some(match op {
                OP_SVC_START => SvcCtlReq::Start { slot },
                OP_SVC_STOP => SvcCtlReq::Stop { slot },
                _ => SvcCtlReq::Restart { slot },
            })
        }
        _ => None,
    }
}

/// 编码 `ReadyDiag` 应答（恰 27B）：`[ST_OK][state][degraded_mask LE][err_code LE][slot_len][slot 16B zero-padded]`。
pub fn encode_ready_diag_rep(out: &mut [u8], diag: &ReadyDiag) -> Option<usize> {
    let len = usize::from(diag.failed_slot_len);
    if len > SLOT_NAME_MAX || out.len() < ReadyDiag::WIRE_LEN {
        return None;
    }
    if len > 0 && !slot_name_valid(&diag.failed_slot[..len]) {
        return None;
    }
    if diag.failed_slot[len..].iter().any(|&b| b != 0) {
        return None;
    }
    out[0] = ST_OK;
    out[1] = diag.state as u8;
    out[2..6].copy_from_slice(&diag.degraded_mask.to_le_bytes());
    out[6..10].copy_from_slice(&diag.err_code.to_le_bytes());
    out[10] = diag.failed_slot_len;
    out[11..11 + SLOT_NAME_MAX].copy_from_slice(&diag.failed_slot);
    Some(ReadyDiag::WIRE_LEN)
}

pub fn parse_ready_diag_rep(buf: &[u8]) -> Option<Result<ReadyDiag, u8>> {
    if buf.is_empty() {
        return None;
    }
    let st = buf[0];
    if st != ST_OK {
        return (buf.len() == 1).then_some(Err(st));
    }
    if buf.len() != ReadyDiag::WIRE_LEN {
        return None;
    }
    let state = ProductReadyState::from_u8(buf[1])?;
    let degraded_mask = u32::from_le_bytes([buf[2], buf[3], buf[4], buf[5]]);
    let err_code = i32::from_le_bytes([buf[6], buf[7], buf[8], buf[9]]);
    let len = usize::from(buf[10]);
    if len > SLOT_NAME_MAX {
        return None;
    }
    if len > 0 && !slot_name_valid(&buf[11..11 + len]) {
        return None;
    }
    if buf[11 + len..ReadyDiag::WIRE_LEN].iter().any(|&b| b != 0) {
        return None;
    }
    let mut failed_slot = [0u8; SLOT_NAME_MAX];
    failed_slot[..len].copy_from_slice(&buf[11..11 + len]);
    Some(Ok(ReadyDiag {
        state,
        degraded_mask,
        err_code,
        failed_slot_len: buf[10],
        failed_slot,
    }))
}

// ---- 可插拔桌面 `desktop-env` 引用计数与零残留卸载状态机（支柱 4） ----

pub const DESKTOP_SLOTS: [&[u8]; 4] = [b"guifbd", b"gui-inputd", b"gui-wmd", b"berry-launcher"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopEnvOverlay {
    installed: bool,
    running_mask: u8,
    active_refs: u16,
    mounted_assets: u8,
    layer_verified: bool,
    residue_receipt: Option<DesktopResidueReceipt>,
}

impl DesktopEnvOverlay {
    /// 初始态为纯净无头命令行（零桌面槽、零挂载资产）。
    pub const fn new_headless() -> Self {
        Self {
            installed: false,
            running_mask: 0,
            active_refs: 0,
            mounted_assets: 0,
            layer_verified: false,
            residue_receipt: None,
        }
    }

    pub const fn is_pure_headless(&self) -> bool {
        !self.installed && self.running_mask == 0 && self.active_refs == 0 && self.mounted_assets == 0
    }

    pub fn install(&mut self) -> Result<(), u8> {
        if self.installed {
            return Ok(());
        }
        self.installed = true;
        self.mounted_assets = 3; // fonts + symbols + desktop-bap
        self.layer_verified = false;
        self.residue_receipt = None;
        Ok(())
    }

    /// Install a signed desktop layer and start all four desktop children as
    /// one bounded transaction.  This is the online path; the legacy
    /// `install` method above remains the protocol-model operation used by
    /// the 4.1/4.3 selftests.
    pub fn online_install(&mut self, package: &DesktopLayerPackage<'_>) -> Result<(), u8> {
        if self.installed {
            return Err(ST_BUSY);
        }
        let mut tx = InstallTxn::begin(DesktopResidue::zero());
        tx.verify(package).map_err(|_| ST_DENIED)?;
        let staged = DesktopResidue {
            layer_files: DESKTOP_LAYER_ASSET_COUNT as u32,
            mounts: 1,
            font_cache_entries: 1,
            font_cache_bytes: 4096,
            gui_processes: 0,
            slots: 0,
            handles: 0,
            gifts: 0,
        };
        tx.stage(staged).map_err(|_| ST_BAD)?;
        let started = DesktopResidue {
            gui_processes: 4,
            slots: 4,
            handles: 4,
            gifts: 4,
            ..staged
        };
        tx.start(started).map_err(|_| ST_BAD)?;
        tx.commit().map_err(|_| ST_BAD)?;
        self.installed = true;
        self.running_mask = 0x0f;
        self.mounted_assets = 3;
        self.layer_verified = true;
        self.residue_receipt = None;
        Ok(())
    }

    pub fn start_slot(&mut self, slot_idx: usize) -> Result<(), u8> {
        if !self.installed {
            return Err(ST_NOENT);
        }
        if slot_idx >= DESKTOP_SLOTS.len() {
            return Err(ST_BAD);
        }
        self.running_mask |= 1u8 << slot_idx;
        Ok(())
    }

    pub fn stop_all_slots(&mut self) {
        self.running_mask = 0;
    }

    /// 新引用只从运行中的桌面槽取得；停止后旧引用仍须各自释放。
    pub fn acquire_ref(&mut self) -> Result<u16, u8> {
        if !self.installed || self.running_mask == 0 {
            return Err(ST_NOENT);
        }
        self.active_refs = self.active_refs.checked_add(1).ok_or(ST_FULL)?;
        Ok(self.active_refs)
    }

    pub fn release_ref(&mut self) -> Result<u16, u8> {
        if self.active_refs == 0 {
            return Err(ST_BAD);
        }
        self.active_refs -= 1;
        Ok(self.active_refs)
    }

    /// 零残留卸载：仅当全部桌面服务已停且活跃 GUI 引用归零时放行，彻底清除挂载资产。
    pub fn uninstall(&mut self) -> Result<(), u8> {
        if !self.installed {
            return Err(ST_NOENT);
        }
        if self.active_refs != 0 || self.running_mask != 0 {
            return Err(ST_IN_USE);
        }
        self.installed = false;
        self.mounted_assets = 0;
        self.layer_verified = false;
        self.residue_receipt = None;
        Ok(())
    }

    /// Stop, drain and remove a verified online layer.  Active clients are
    /// rejected before touching any state.  Once the old references are zero,
    /// teardown is reverse-order and the final state is checked by the
    /// explicit zero-residue receipt.
    pub fn online_uninstall(&mut self) -> Result<DesktopResidueReceipt, u8> {
        if !self.installed {
            return Err(ST_NOENT);
        }
        if self.active_refs != 0 {
            return Err(ST_IN_USE);
        }
        let old = *self;
        let mut tx = UninstallTxn::begin(DesktopResidue::zero(), self.active_refs);
        while tx.refs_remaining() != 0 {
            tx.drain_one().map_err(|_| ST_BUSY)?;
        }
        tx.stop_reverse().map_err(|_| ST_IN_USE)?;
        self.running_mask = 0;
        self.installed = false;
        self.mounted_assets = 0;
        self.layer_verified = false;
        let receipt = match tx.remove_layer(self.residue()) {
            Ok(receipt) => receipt,
            Err(_) => {
                *self = old;
                return Err(ST_BAD);
            }
        };
        self.residue_receipt = Some(receipt);
        Ok(receipt)
    }

    /// Tracked resource snapshot used by the online receipt gate.
    pub const fn residue(&self) -> DesktopResidue {
        if !self.installed {
            return DesktopResidue::zero();
        }
        DesktopResidue {
            layer_files: DESKTOP_LAYER_ASSET_COUNT as u32,
            mounts: 1,
            font_cache_entries: 1,
            font_cache_bytes: 4096,
            gui_processes: self.running_mask.count_ones(),
            slots: self.running_mask.count_ones(),
            handles: self.running_mask.count_ones(),
            gifts: self.running_mask.count_ones(),
        }
    }

    /// Whether the online package was admitted through the signed verifier.
    pub const fn layer_verified(&self) -> bool { self.layer_verified }

    /// Last successful uninstall receipt, if this overlay has been removed by
    /// the online path.
    pub const fn residue_receipt(&self) -> Option<DesktopResidueReceipt> { self.residue_receipt }

    /// 只读快照（轮 07 客机接入：`desktop status` 应答的真值源——
    /// installed / 运行位图 / 活跃引用 / 挂载资产四元组）。
    pub fn snapshot(&self) -> DesktopEnvStatus {
        DesktopEnvStatus {
            installed: self.installed,
            running_mask: self.running_mask,
            active_refs: self.active_refs,
            mounted_assets: self.mounted_assets,
        }
    }
}

/// `desktop status` 的四元组真值（ [`DesktopEnvOverlay::snapshot`] 产）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopEnvStatus {
    pub installed: bool,
    pub running_mask: u8,
    pub active_refs: u16,
    pub mounted_assets: u8,
}

/// Wire invariant: running_mask uses only the four desktop-slot bits; an
/// uninstalled overlay is all-zero; installed overlays expose three protocol
/// model assets. `installed + mask=0 + active_refs>0` is the legal drain state
/// after slots stop and before the last reference is released.
impl DesktopEnvStatus {
    fn valid(&self) -> bool {
        const RUNNING_MASK: u8 = (1u8 << DESKTOP_SLOTS.len()) - 1;
        const MOUNTED_ASSETS: u8 = 3;
        if self.running_mask & !RUNNING_MASK != 0 {
            return false;
        }
        if !self.installed {
            return self.running_mask == 0 && self.active_refs == 0 && self.mounted_assets == 0;
        }
        self.mounted_assets == MOUNTED_ASSETS
    }
}


/// `[st=ST_OK][installed 0/1][running_mask][refs_lo][refs_hi][assets]`。
/// 错误面 = 单字节 `[st]`（install/uninstall 的 1B 约定同形）。
pub const DESKTOP_STATUS_REP_LEN: usize = 6;

pub fn encode_desktop_status_rep(out: &mut [u8], s: &DesktopEnvStatus) -> Option<usize> {
    if out.len() < DESKTOP_STATUS_REP_LEN || !s.valid() {
        return None;
    }
    out[0] = ST_OK;
    out[1] = u8::from(s.installed);
    out[2] = s.running_mask;
    out[3] = (s.active_refs & 0xff) as u8;
    out[4] = (s.active_refs >> 8) as u8;
    out[5] = s.mounted_assets;
    Some(DESKTOP_STATUS_REP_LEN)
}

pub fn parse_desktop_status_rep(buf: &[u8]) -> Option<DesktopEnvStatus> {
    if buf.len() != DESKTOP_STATUS_REP_LEN || buf[0] != ST_OK || buf[1] > 1 {
        return None;
    }
    let status = DesktopEnvStatus {
        installed: buf[1] != 0,
        running_mask: buf[2],
        active_refs: u16::from_le_bytes([buf[3], buf[4]]),
        mounted_assets: buf[5],
    };
    status.valid().then_some(status)
}

// ---- 分层热重载与沙箱硬防线兼容门控（硬裁决 #5：支柱 6 vs 9-10） ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildType {
    User,
    UserDebug,
    Eng,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReloadPayloadKind {
    PureBuiTlv,
    RustStaticElf,
    DynamicSoOrJit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReloadDenyReason {
    UserBuildForbidden,
    DebuggableRequired,
    DynamicCodeForbidden,
    InvalidBuiTlv,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReloadRoute {
    HotReloadInPlace,
    WarmRestartViaSvcmgr,
    Denied(ReloadDenyReason),
}

pub const BUI_MAGIC: [u8; 4] = *b"BUI1";
pub const BUI_VERSION: u16 = 1;
pub const BUI_MAX_NODES: u16 = 256;

/// 严格校验纯数据 `.bui` TLV 负荷：`[BUI1][ver u16][node_count u16]` 后接紧凑 `[tag u8][len u16][val...]`。
/// 必须恰好含 `node_count` 条记录，数据标签限 `0x01..=0x7f`；不允许截断或尾随字节。
pub fn validate_bui_tlv(blob: &[u8]) -> bool {
    if blob.len() < 8 || blob[0..4] != BUI_MAGIC {
        return false;
    }
    let ver = u16::from_le_bytes([blob[4], blob[5]]);
    let nodes = u16::from_le_bytes([blob[6], blob[7]]);
    if ver != BUI_VERSION || nodes == 0 || nodes > BUI_MAX_NODES {
        return false;
    }
    let mut off = 8usize;
    for _ in 0..nodes {
        let Some(header) = blob.get(off..).and_then(|tail| tail.get(..3)) else {
            return false;
        };
        if !(1..=0x7f).contains(&header[0]) {
            return false;
        }
        let vlen = usize::from(u16::from_le_bytes([header[1], header[2]]));
        off = match off.checked_add(3).and_then(|x| x.checked_add(vlen)) {
            Some(next) if next <= blob.len() => next,
            _ => return false,
        };
    }
    off == blob.len()
}

/// 分层热重载路由仲裁（严守 `W^X` 与 `PT_DYNAMIC` 禁令）。
pub fn authorize_reload(
    build: BuildType,
    debuggable: bool,
    kind: ReloadPayloadKind,
    bui_blob: &[u8],
) -> ReloadRoute {
    if matches!(build, BuildType::User) {
        return ReloadRoute::Denied(ReloadDenyReason::UserBuildForbidden);
    }
    if !debuggable {
        return ReloadRoute::Denied(ReloadDenyReason::DebuggableRequired);
    }
    match kind {
        ReloadPayloadKind::DynamicSoOrJit => {
            ReloadRoute::Denied(ReloadDenyReason::DynamicCodeForbidden)
        }
        ReloadPayloadKind::RustStaticElf => ReloadRoute::WarmRestartViaSvcmgr,
        ReloadPayloadKind::PureBuiTlv => {
            if validate_bui_tlv(bui_blob) {
                ReloadRoute::HotReloadInPlace
            } else {
                ReloadRoute::Denied(ReloadDenyReason::InvalidBuiTlv)
            }
        }
    }
}

/// 每次替换由可信的消费端从自身构建和当前权限记录重新取得。这里只做
/// 本地路由，不签发权限，不从 BUI 请求读取策略，也不替代内核或端点检查。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiReloadContext {
    pub build: BuildType,
    pub debuggable: bool,
    pub trusted: bool,
    pub permission_granted: bool,
}

/// BUI 会话替换失败原因。失败路径不写入任一缓冲，也不改变当前代数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiReloadError {
    UntrustedCaller,
    PermissionDenied,
    RouteDenied(ReloadDenyReason),
    StaleGeneration { expected: u64, current: u64 },
    AppRejected,
    BufferTooSmall { required: usize, capacity: usize },
    GenerationExhausted,
    FallbackForbidden,
}

/// 一次提交的结果；重复字节在同一期望代数下返回 `changed == false`，不推进代数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiApplyReceipt {
    pub generation: u64,
    pub len: usize,
    pub changed: bool,
}

/// 当前 BUI 的只读快照。快照借用会话，不持有句柄，也不复制数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiSnapshot<'a> {
    pub generation: u64,
    pub bytes: &'a [u8],
}

/// 借用两个调用者提供的固定缓冲，执行 BUI1 纯数据快照的有界替换。
///
/// 首次装载和后续替换都经过 `apply`。独占可变借用保证切换中没有读取者；
/// 返回的快照只能活到下次修改前。该类型不执行代码，也不传递或保存授权。
pub struct BuiReloadSession<'a> {
    active: &'a mut [u8],
    staging: &'a mut [u8],
    active_len: usize,
    generation: u64,
}

impl<'a> BuiReloadSession<'a> {
    /// 建立空会话；第一次提交仍须通过完整 BUI1 与授权门。
    pub fn new_empty(active: &'a mut [u8], staging: &'a mut [u8]) -> Self {
        active.fill(0);
        staging.fill(0);
        Self {
            active,
            staging,
            active_len: 0,
            generation: 0,
        }
    }

    pub fn snapshot(&self) -> BuiSnapshot<'_> {
        BuiSnapshot {
            generation: self.generation,
            bytes: &self.active[..self.active_len],
        }
    }

    /// 先重验本次调用策略和精确代数，再检查预算和应用语义；
    /// 重复内容不推进代数，但仍执行所有门。策略来源必须独立于请求字节。
    pub fn apply<F>(
        &mut self,
        context: BuiReloadContext,
        expected_generation: u64,
        candidate: &[u8],
        app_validate: F,
    ) -> Result<BuiApplyReceipt, BuiReloadError>
    where
        F: FnOnce(&[u8]) -> bool,
    {
        if !context.trusted {
            return Err(BuiReloadError::UntrustedCaller);
        }
        if !context.permission_granted {
            return Err(BuiReloadError::PermissionDenied);
        }
        match authorize_reload(
            context.build,
            context.debuggable,
            ReloadPayloadKind::PureBuiTlv,
            candidate,
        ) {
            ReloadRoute::HotReloadInPlace => {}
            ReloadRoute::Denied(reason) => return Err(BuiReloadError::RouteDenied(reason)),
            // PureBuiTlv can never select the restart route; keep this arm explicit so
            // a future policy extension cannot silently execute a fallback here.
            ReloadRoute::WarmRestartViaSvcmgr => return Err(BuiReloadError::FallbackForbidden),
        }
        if expected_generation != self.generation {
            return Err(BuiReloadError::StaleGeneration {
                expected: expected_generation,
                current: self.generation,
            });
        }
        let capacity = core::cmp::min(self.active.len(), self.staging.len());
        if candidate.len() > capacity {
            return Err(BuiReloadError::BufferTooSmall {
                required: candidate.len(),
                capacity,
            });
        }
        if !app_validate(candidate) {
            return Err(BuiReloadError::AppRejected);
        }

        let current = &self.active[..self.active_len];
        if candidate == current {
            return Ok(BuiApplyReceipt {
                generation: self.generation,
                len: self.active_len,
                changed: false,
            });
        }

        let next_generation = self
            .generation
            .checked_add(1)
            .ok_or(BuiReloadError::GenerationExhausted)?;

        // staging 从构造起保持全零；写完再换槽，只擦除旧代的有效长度。
        self.staging[..candidate.len()].copy_from_slice(candidate);
        core::mem::swap(&mut self.active, &mut self.staging);
        self.staging[..self.active_len].fill(0);
        self.active_len = candidate.len();
        self.generation = next_generation;

        Ok(BuiApplyReceipt {
            generation: self.generation,
            len: self.active_len,
            changed: true,
        })
    }

}

/// Host-only APP_RELOAD ACK 投影；不代表 wire 或 guest 执行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppReloadAck {
    Applied { generation: u64, changed: bool },
    Rejected(BuiReloadError),
}

/// APP_RELOAD 单槽生命周期结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppReloadDispatch {
    Accepted,
    Duplicate(AppReloadAck),
    Busy,
    StaleRequestId,
}

/// 单请求、单 ACK 的 host 控制夹具；ACK 必须显式消费后才能接收下一请求。
#[derive(Debug, Default)]
pub struct AppReloadHost {
    last_id: u64,
    pending: Option<(u64, AppReloadAck)>,
}

impl AppReloadHost {
    pub const fn new() -> Self {
        Self { last_id: 0, pending: None }
    }

    pub fn dispatch<F>(
        &mut self,
        session: &mut BuiReloadSession<'_>,
        request_id: u64,
        expected_generation: u64,
        candidate: &[u8],
        context: BuiReloadContext,
        app_validate: F,
    ) -> AppReloadDispatch
    where
        F: FnOnce(&[u8]) -> bool,
    {
        if let Some((id, ack)) = self.pending.as_ref() {
            return if *id == request_id {
                AppReloadDispatch::Duplicate(ack.clone())
            } else {
                AppReloadDispatch::Busy
            };
        }
        if request_id == 0 || request_id <= self.last_id {
            return AppReloadDispatch::StaleRequestId;
        }
        let ack = match session.apply(context, expected_generation, candidate, app_validate) {
            Ok(receipt) => AppReloadAck::Applied {
                generation: receipt.generation,
                changed: receipt.changed,
            },
            Err(error) => AppReloadAck::Rejected(error),
        };
        self.last_id = request_id;
        self.pending = Some((request_id, ack));
        AppReloadDispatch::Accepted
    }

    pub fn peek_ack(&self) -> Option<(u64, &AppReloadAck)> {
        self.pending.as_ref().map(|(id, ack)| (*id, ack))
    }

    pub fn take_ack(&mut self) -> Option<(u64, AppReloadAck)> {
        self.pending.take()
    }
}

// ---- guest APP_RELOAD transaction (6.1) ---------------------------------
//
// `AppReloadHost` above intentionally remains the small host ACK adapter used
// by older tests. Guest traffic uses this separate transaction type so a host
// ACK can never accidentally become an authorization or a capability grant.

pub const APP_RELOAD_APP_ID_MAX: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppReloadDebugGift {
    pub build: BuildType,
    pub debuggable: bool,
    pub app_id: [u8; APP_RELOAD_APP_ID_MAX],
    pub app_id_len: u8,
    /// Capability epoch captured when the gift was issued. It is observed,
    /// never changed by a view transaction.
    pub capability_epoch: u64,
}

impl AppReloadDebugGift {
    pub fn new(build: BuildType, debuggable: bool, app_id: &[u8], capability_epoch: u64) -> Option<Self> {
        if !berry_guiproto::app_reload::valid_app_id(app_id) {
            return None;
        }
        let mut id = [0u8; APP_RELOAD_APP_ID_MAX];
        id[..app_id.len()].copy_from_slice(app_id);
        Some(Self { build, debuggable, app_id: id, app_id_len: app_id.len() as u8, capability_epoch })
    }

    pub fn app_id_bytes(&self) -> &[u8] {
        &self.app_id[..usize::from(self.app_id_len).min(APP_RELOAD_APP_ID_MAX)]
    }

    /// User builds never carry a debug gift. Keeping this predicate next to
    /// the gift makes the production-isolation rule visible to callers.
    pub const fn admits_route(&self) -> bool {
        let n = self.app_id_len as usize;
        matches!(self.build, BuildType::UserDebug | BuildType::Eng) && self.debuggable
            && n <= self.app_id.len()
            && berry_guiproto::app_reload::valid_app_id(self.app_id.split_at(n).0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestReloadError {
    DebugGiftRequired,
    AppIdentityMismatch,
    StaleRequestId,
    DuplicateRequest,
    Busy,
    StaleGeneration { expected: u64, current: u64 },
    FrameOutOfOrder { expected: u64, got: u64 },
    RenderRejected,
    SemanticRejected,
    Bui(BuiReloadError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuestReloadReceipt {
    pub request_id: u64,
    pub generation: u64,
    pub committed_frame: u64,
    pub changed: bool,
    pub capability_epoch: u64,
}

/// Guest-side APP_RELOAD transaction. The caller supplies the explicit debug
/// gift and the app-owned double buffer; no syscall or berry-psproto revision
/// is involved. Render and semantic checks run before the atomic BUI swap.
pub struct GuestAppReloadSession<'a> {
    session: BuiReloadSession<'a>,
    app_id: [u8; APP_RELOAD_APP_ID_MAX],
    app_id_len: u8,
    last_request_id: u64,
    committed_frame: u64,
    capability_epoch: u64,
    busy: bool,
}

impl<'a> GuestAppReloadSession<'a> {
    pub fn new(active: &'a mut [u8], staging: &'a mut [u8], app_id: &[u8], capability_epoch: u64) -> Option<Self> {
        let gift = AppReloadDebugGift::new(BuildType::UserDebug, true, app_id, capability_epoch)?;
        Some(Self {
            session: BuiReloadSession::new_empty(active, staging),
            app_id: gift.app_id,
            app_id_len: gift.app_id_len,
            last_request_id: 0,
            committed_frame: 0,
            capability_epoch,
            busy: false,
        })
    }

    pub fn snapshot(&self) -> BuiSnapshot<'_> { self.session.snapshot() }
    pub const fn last_request_id(&self) -> u64 { self.last_request_id }
    pub const fn committed_frame(&self) -> u64 { self.committed_frame }
    pub const fn capability_epoch(&self) -> u64 { self.capability_epoch }
    pub const fn is_busy(&self) -> bool { self.busy }

    /// Apply one guest request after obtaining a fresh explicit gift. Request
    /// ids are consumed even for rejected attempts, preventing replay after an
    /// ACK was lost. Capabilities are immutable and never read from BUI bytes.
    pub fn apply<F, G>(
        &mut self,
        gift: AppReloadDebugGift,
        request_id: u64,
        expected_generation: u64,
        payload: &[u8],
        frame: u64,
        render_check: F,
        semantic_check: G,
    ) -> Result<GuestReloadReceipt, GuestReloadError>
    where
        F: FnOnce(&[u8]) -> bool,
        G: FnOnce(&[u8]) -> bool,
    {
        let request = berry_guiproto::app_reload::AppReloadRequest {
            request_id, expected_generation, app_id: gift.app_id_bytes(), payload,
        };
        self.apply_request(gift, request, frame, render_check, semantic_check)
    }

    fn apply_request<F, G>(
        &mut self,
        gift: AppReloadDebugGift,
        request: berry_guiproto::app_reload::AppReloadRequest<'_>,
        frame: u64,
        render_check: F,
        semantic_check: G,
    ) -> Result<GuestReloadReceipt, GuestReloadError>
    where
        F: FnOnce(&[u8]) -> bool,
        G: FnOnce(&[u8]) -> bool,
    {
        let berry_guiproto::app_reload::AppReloadRequest {
            request_id, expected_generation, app_id, payload,
        } = request;
        if self.busy { return Err(GuestReloadError::Busy); }
        if request_id == 0 || request_id <= self.last_request_id {
            return if request_id == self.last_request_id && request_id != 0 {
                Err(GuestReloadError::DuplicateRequest)
            } else {
                Err(GuestReloadError::StaleRequestId)
            };
        }
        self.last_request_id = request_id;
        if !gift.admits_route() || gift.capability_epoch != self.capability_epoch {
            return Err(GuestReloadError::DebugGiftRequired);
        }
        if app_id != gift.app_id_bytes() || app_id != &self.app_id[..usize::from(self.app_id_len)] {
            return Err(GuestReloadError::AppIdentityMismatch);
        }
        let current = self.session.snapshot();
        if expected_generation != current.generation {
            return Err(GuestReloadError::StaleGeneration { expected: expected_generation, current: current.generation });
        }
        let changed = payload != current.bytes;
        if changed && frame != self.committed_frame.saturating_add(1) {
            return Err(GuestReloadError::FrameOutOfOrder { expected: self.committed_frame.saturating_add(1), got: frame });
        }
        self.busy = true;
        let context = BuiReloadContext {
            build: gift.build,
            debuggable: gift.debuggable,
            trusted: true,
            permission_granted: true,
        };
        // Use the inner transaction's single validation point, after parsing
        // and capacity checks but before staging (also on identical data).
        let mut rejected = GuestReloadError::RenderRejected;
        let result = self.session.apply(context, expected_generation, payload, |bytes| {
            if !render_check(bytes) { return false; }
            rejected = GuestReloadError::SemanticRejected;
            semantic_check(bytes)
        });
        self.busy = false;
        let receipt = result.map_err(|error| match error {
            BuiReloadError::AppRejected => rejected,
            other => GuestReloadError::Bui(other),
        })?;
        if receipt.changed { self.committed_frame = frame; }
        Ok(GuestReloadReceipt {
            request_id,
            generation: receipt.generation,
            committed_frame: self.committed_frame,
            changed: receipt.changed,
            capability_epoch: self.capability_epoch,
        })
    }

    /// Decode a versioned request and emit its bounded ACK. A malformed frame
    /// with a nonzero request id gets BAD_FRAME; a frame with no trustworthy id
    /// is dropped instead of guessing an identity.
    pub fn handle_wire<F, G>(
        &mut self,
        gift: AppReloadDebugGift,
        frame: &[u8],
        committed_frame: u64,
        out: &mut [u8],
        render_check: F,
        semantic_check: G,
    ) -> Option<usize>
    where
        F: FnOnce(&[u8]) -> bool,
        G: FnOnce(&[u8]) -> bool,
    {
        // Reserve every possible reply *before* consuming an id or publishing
        // a snapshot. This is a local output failure, not a guest rejection.
        const COMMIT: &[u8] = b"committed";
        const BAD: &[u8] = b"bad frame";
        const REJECT: &[u8] = b"rejected";
        let longest = COMMIT.len().max(BAD.len()).max(REJECT.len());
        if out.len() < berry_guiproto::app_reload::APP_RELOAD_ACK_HEADER_LEN + longest {
            return None;
        }
        let parsed = berry_guiproto::app_reload::parse_app_reload_request(frame);
        let request_id = frame.get(8..16)
            .and_then(|b| b.try_into().ok())
            .map(u64::from_le_bytes)
            .filter(|id| *id != 0)?;
        let (status, generation, diag) = match parsed {
            None => (berry_guiproto::app_reload::AppReloadStatus::BadFrame, self.session.snapshot().generation, BAD),
            Some(req) => match self.apply_request(gift, req, committed_frame, render_check, semantic_check) {
                Ok(r) => (berry_guiproto::app_reload::AppReloadStatus::Applied, r.generation, COMMIT),
                Err(e) => {
                    let st = match e {
                        GuestReloadError::DebugGiftRequired | GuestReloadError::AppIdentityMismatch => berry_guiproto::app_reload::AppReloadStatus::Unauthorized,
                        GuestReloadError::StaleRequestId | GuestReloadError::StaleGeneration { .. } | GuestReloadError::FrameOutOfOrder { .. } => berry_guiproto::app_reload::AppReloadStatus::Stale,
                        GuestReloadError::DuplicateRequest => berry_guiproto::app_reload::AppReloadStatus::Duplicate,
                        GuestReloadError::Busy => berry_guiproto::app_reload::AppReloadStatus::Busy,
                        _ => berry_guiproto::app_reload::AppReloadStatus::Rejected,
                    };
                    (st, self.session.snapshot().generation, REJECT)
                }
            },
        };
        let ack = berry_guiproto::app_reload::AppReloadAck {
            request_id,
            status,
            generation,
            committed_frame: self.committed_frame,
            diagnostic: diag,
        };
        berry_guiproto::app_reload::encode_app_reload_ack(out, &ack)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_state_machine_health_cap_timeout_and_idempotency() {
        let p = RestartPolicy::new(2, 3, 0x04).unwrap();
        let good = ReadyDiag::new(ProductReadyState::Ready, 0, 0, b"").unwrap();
        let degraded = ReadyDiag::new(ProductReadyState::Degraded, 0x01, 0, b"").unwrap();
        let required_bad = ReadyDiag::new(ProductReadyState::Ready, 0x04, 0, b"gui-wmd").unwrap();
        assert_eq!(restart_health(&good, p), Ok(RestartHealth::Healthy));
        assert_eq!(restart_health(&degraded, p), Ok(RestartHealth::Degraded));
        assert_eq!(restart_health(&required_bad, p), Ok(RestartHealth::Failed));
        let mut s = RestartState::Idle; let mut gen = 0; let mut attempt = 0; let mut elapsed = 0;
        assert_eq!(restart_step(&mut s,&mut gen,&mut attempt,&mut elapsed,RestartEvent::Request{generation:1},p),Ok(RestartState::AwaitingReady));
        assert_eq!(attempt,1);
        assert_eq!(restart_step(&mut s,&mut gen,&mut attempt,&mut elapsed,RestartEvent::Request{generation:1},p),Ok(RestartState::AwaitingReady));
        assert_eq!(restart_step(&mut s,&mut gen,&mut attempt,&mut elapsed,RestartEvent::Ready{generation:1,diag:good},p),Ok(RestartState::Healthy));
        assert_eq!(restart_step(&mut s,&mut gen,&mut attempt,&mut elapsed,RestartEvent::Ready{generation:1,diag:good},p),Err(RestartError::OutOfOrder));
        assert_eq!(restart_step(&mut s,&mut gen,&mut attempt,&mut elapsed,RestartEvent::Request{generation:0},p),Err(RestartError::InvalidGeneration));
        assert_eq!(restart_step(&mut s,&mut gen,&mut attempt,&mut elapsed,RestartEvent::Request{generation:1},p),Err(RestartError::StaleGeneration));
        assert_eq!(restart_step(&mut s,&mut gen,&mut attempt,&mut elapsed,RestartEvent::Request{generation:2},p),Ok(RestartState::AwaitingReady));
        assert_eq!(restart_step(&mut s,&mut gen,&mut attempt,&mut elapsed,RestartEvent::Tick{generation:2,elapsed:3},p),Ok(RestartState::Exhausted));
        assert_eq!(restart_step(&mut s,&mut gen,&mut attempt,&mut elapsed,RestartEvent::Request{generation:3},p),Err(RestartError::Terminal));
    }

    #[test]
    fn restart_state_machine_resource_error_and_old_generation() {
        use RestartEvent::*;
        let p = RestartPolicy::new(3, 5, 0).unwrap();
        let mut s = RestartState::Idle;
        let (mut gen, mut attempt, mut elapsed) = (0, 0, 0);
        let mut step = |event| {
            let before = (s, gen, attempt, elapsed);
            let result = restart_step(&mut s, &mut gen, &mut attempt, &mut elapsed, event, p);
            if result.is_err() {
                assert_eq!((s, gen, attempt, elapsed), before);
            }
            result
        };
        let diag = ReadyDiag::new(ProductReadyState::Ready, 0, 0, b"").unwrap();
        let rejected = Err(RestartError::OutOfOrder);
        assert_eq!(step(Request { generation: 2 }), rejected);
        assert_eq!(step(Exited { generation: 1 }), rejected);
        assert_eq!(step(Request { generation: 1 }), Ok(RestartState::AwaitingReady));
        assert_eq!(step(Request { generation: 2 }), rejected);
        assert_eq!(step(ResourceError { generation: 1 }), Ok(RestartState::Failed));
        assert_eq!(step(ResourceError { generation: 2 }), rejected);
        assert_eq!(step(Request { generation: 3 }), rejected);
        assert_eq!(step(Request { generation: 2 }), Ok(RestartState::AwaitingReady));
        assert_eq!(step(Ready { generation: 1, diag }), Err(RestartError::StaleGeneration));
        assert_eq!(step(Ready { generation: 2, diag }), Ok(RestartState::Healthy));
        assert_eq!(step(Tick { generation: 3, elapsed: 1 }), rejected);
        assert_eq!(step(Ready { generation: 3, diag }), rejected);
        assert_eq!((gen, attempt), (2, 2));
    }

    #[test]
    fn oversized_public_failed_slot_is_unhealthy() {
        let policy = RestartPolicy::new(2, 5, 0).unwrap();
        let mut diag = ReadyDiag::new(ProductReadyState::Ready, 0, 0, b"").unwrap();
        for len in [17, u8::MAX] {
            diag.failed_slot_len = len;
            assert_eq!(diag.failed_slot_bytes().len(), SLOT_NAME_MAX);
            assert_eq!(restart_health(&diag, policy), Ok(RestartHealth::Failed));
        }
    }

    #[test]
    fn svcctl_req_roundtrip_and_rejects() {
        let mut buf = [0u8; 64];
        for req in [
            SvcCtlReq::List,
            SvcCtlReq::ReadyState,
            SvcCtlReq::ReadyDiag,
            SvcCtlReq::DesktopPlug { action: DESKTOP_ACTION_INSTALL },
            SvcCtlReq::DesktopPlug { action: DESKTOP_ACTION_UNINSTALL },
            SvcCtlReq::Start { slot: b"gui-wmd" },
            SvcCtlReq::Stop { slot: b"guifbd" },
            SvcCtlReq::Restart { slot: b"berry-launcher" },
        ] {
            let n = encode_req(&mut buf, req).expect("encode");
            assert_eq!(parse_req(&buf[..n]), Some(req));
            assert_eq!(parse_req(&buf[..n - 1]), None, "truncated");
            let mut ext = [0u8; 65];
            ext[..n].copy_from_slice(&buf[..n]);
            assert_eq!(parse_req(&ext[..n + 1]), None, "trailing");
        }
        assert_eq!(encode_req(&mut buf, SvcCtlReq::Start { slot: b"BAD_SLOT" }), None);
        assert_eq!(encode_req(&mut buf, SvcCtlReq::DesktopPlug { action: 99 }), None);
        assert_eq!(parse_req(&[0x50, 1, OP_SVC_LIST]), None);
    }

    #[test]
    fn ready_diag_codec_roundtrip_and_padding_check() {
        let diag = ReadyDiag::new(ProductReadyState::Degraded, 0x05, -16, b"gui-wmd").unwrap();
        let mut out = [0u8; 32];
        let n = encode_ready_diag_rep(&mut out, &diag).unwrap();
        assert_eq!(n, ReadyDiag::WIRE_LEN);
        assert_eq!(parse_ready_diag_rep(&out[..n]), Some(Ok(diag)));

        // 非零尾垫片必须拒
        out[26] = 1;
        assert_eq!(parse_ready_diag_rep(&out[..n]), None);
        // 错误码单字节面
        assert_eq!(parse_ready_diag_rep(&[ST_IN_USE]), Some(Err(ST_IN_USE)));
    }

    #[test]
    fn desktop_env_overlay_refcount_and_zero_residue_uninstall() {
        let mut ov = DesktopEnvOverlay::new_headless();
        assert!(ov.is_pure_headless());
        ov.install().unwrap();
        ov.start_slot(0).unwrap();
        ov.acquire_ref().unwrap();
        assert_eq!(ov.uninstall(), Err(ST_IN_USE));
        ov.release_ref().unwrap();
        assert_eq!(ov.uninstall(), Err(ST_IN_USE), "slot still running");
        ov.stop_all_slots();
        ov.uninstall().unwrap();
        assert!(ov.is_pure_headless());
    }

    #[test]
    fn online_install_requires_signed_verified_layer_and_starts_all_slots() {
        let good = DesktopLayerPackage {
            package_id: DESKTOP_LAYER_PACKAGE_ID,
            signed: true,
            verified: true,
            asset_count: DESKTOP_LAYER_ASSET_COUNT,
        };
        let bad = DesktopLayerPackage { signed: false, ..good };
        let mut ov = DesktopEnvOverlay::new_headless();
        assert_eq!(ov.online_install(&bad), Err(ST_DENIED));
        assert!(ov.is_pure_headless(), "failed verification must preserve pre-state");
        ov.online_install(&good).unwrap();
        assert_eq!(ov.snapshot().running_mask, 0x0f);
        assert!(ov.layer_verified());
    }

    #[test]
    fn online_uninstall_active_client_is_in_use_then_receipts_zero() {
        let good = DesktopLayerPackage {
            package_id: DESKTOP_LAYER_PACKAGE_ID,
            signed: true,
            verified: true,
            asset_count: DESKTOP_LAYER_ASSET_COUNT,
        };
        let mut ov = DesktopEnvOverlay::new_headless();
        ov.online_install(&good).unwrap();
        ov.acquire_ref().unwrap();
        assert_eq!(ov.online_uninstall(), Err(ST_IN_USE));
        assert_eq!(ov.snapshot().running_mask, 0x0f);
        ov.release_ref().unwrap();
        let receipt = ov.online_uninstall().unwrap();
        assert!(receipt.residue_zero);
        assert!(ov.is_pure_headless());
        assert_eq!(ov.residue_receipt(), Some(receipt));
    }

    #[test]
    fn stopped_desktop_drains_existing_refs_without_admitting_new_ones() {
        let mut overlay = DesktopEnvOverlay::new_headless();
        overlay.install().unwrap();
        assert_eq!(overlay.acquire_ref(), Err(ST_NOENT), "installation is not a running desktop");
        overlay.start_slot(0).unwrap();
        assert_eq!(overlay.acquire_ref(), Ok(1));
        overlay.stop_all_slots();
        assert_eq!(overlay.acquire_ref(), Err(ST_NOENT), "stopped slots cannot admit new refs");
        assert_eq!(overlay.uninstall(), Err(ST_IN_USE), "stopping does not erase an existing ref");
        assert_eq!(overlay.release_ref(), Ok(0));
        overlay.start_slot(0).unwrap();
        assert_eq!(overlay.acquire_ref(), Ok(1), "restart reopens admission");
        overlay.stop_all_slots();
        assert_eq!(overlay.release_ref(), Ok(0));
        overlay.uninstall().unwrap();
        assert!(overlay.is_pure_headless());
    }

    #[test]
    fn desktop_status_wire_roundtrip_and_rejects() {
        let ov = DesktopEnvOverlay::new_headless();
        let mut buf = [0u8; DESKTOP_STATUS_REP_LEN];
        let n = encode_desktop_status_rep(&mut buf, &ov.snapshot()).unwrap();
        assert_eq!(n, DESKTOP_STATUS_REP_LEN);
        let back = parse_desktop_status_rep(&buf).unwrap();
        assert_eq!(back, DesktopEnvStatus {
            installed: false, running_mask: 0, active_refs: 0, mounted_assets: 0,
        });
        let mut ov = DesktopEnvOverlay::new_headless();
        ov.install().unwrap();
        ov.start_slot(3).unwrap();
        ov.start_slot(0).unwrap();
        ov.acquire_ref().unwrap();
        ov.acquire_ref().unwrap();
        encode_desktop_status_rep(&mut buf, &ov.snapshot()).unwrap();
        let back = parse_desktop_status_rep(&buf).unwrap();
        assert_eq!(back, DesktopEnvStatus {
            installed: true, running_mask: 0b1001, active_refs: 2, mounted_assets: 3,
        });
        assert_eq!(parse_desktop_status_rep(&buf[..5]), None);
        let mut bad = buf;
        bad[0] = ST_IN_USE;
        assert_eq!(parse_desktop_status_rep(&bad), None);
        let mut bad = buf;
        bad[1] = 2;
        assert_eq!(parse_desktop_status_rep(&bad), None);
        for (installed, mask, refs, assets) in [
            (true, 0x10, 0, 3),
            (false, 0, 1, 0),
            (false, 0, 0, 1),
            (false, 1, 0, 0),
            (true, 0, 0, 0),
            (true, 0, 0, 4),
        ] {
            let status = DesktopEnvStatus { installed, running_mask: mask, active_refs: refs, mounted_assets: assets };
            assert_eq!(encode_desktop_status_rep(&mut buf, &status), None);
            buf[0] = ST_OK;
            buf[1] = u8::from(installed);
            buf[2] = mask;
            buf[3..5].copy_from_slice(&refs.to_le_bytes());
            buf[5] = assets;
            assert_eq!(parse_desktop_status_rep(&buf), None);
        }
        let draining = DesktopEnvStatus { installed: true, running_mask: 0, active_refs: 2, mounted_assets: 3 };
        assert_eq!(encode_desktop_status_rep(&mut buf, &draining), Some(DESKTOP_STATUS_REP_LEN));
    }

    #[test]
    fn bui_requires_a_nonzero_data_tag() {
        let one = [b'B', b'U', b'I', b'1', 1, 0, 1, 0, 1, 0, 0];
        assert!(validate_bui_tlv(&one));
        let mut zero_tag = one;
        zero_tag[8] = 0;
        assert!(!validate_bui_tlv(&zero_tag), "tag zero is reserved");
    }

    #[test]
    fn bui_requires_exact_count() {
        let two = [b'B', b'U', b'I', b'1', 1, 0, 2, 0, 1, 0, 0, 2, 0, 0];
        assert!(validate_bui_tlv(&two));
        let mut wrong_count = two;
        wrong_count[6] = 1;
        assert!(!validate_bui_tlv(&wrong_count), "undeclared records must be rejected");
        assert!(!validate_bui_tlv(&two[..two.len() - 3]), "missing records must be rejected");
    }

    const DEBUG: BuiReloadContext = BuiReloadContext {
        build: BuildType::UserDebug, debuggable: true, trusted: true, permission_granted: true,
    };
    const LONG: &[u8] = b"BUI1\x01\x00\x01\x00\x04\x03\x00new";
    const SHORT: &[u8] = b"BUI1\x01\x00\x01\x00\x04\x02\x00ok";

    #[test]
    fn bounded_bui_session_swaps_once_and_erases_the_old_slot() {
        let mut active = [0xa5; 32];
        let mut staging = [0x5a; 16];
        {
            let mut session = BuiReloadSession::new_empty(&mut active, &mut staging);
            session.apply(DEBUG, 0, LONG, |_| true).unwrap();
            let got = session.apply(DEBUG, 1, SHORT, |_| true).unwrap();
            assert_eq!(got, BuiApplyReceipt { generation: 2, len: SHORT.len(), changed: true });
            assert_eq!(session.snapshot().bytes, SHORT);
            let duplicate = session.apply(DEBUG, 2, SHORT, |_| true).unwrap();
            assert_eq!(duplicate, BuiApplyReceipt { changed: false, ..got });
        }
        assert_eq!(&active[..SHORT.len()], SHORT);
        assert!(active[SHORT.len()..].iter().all(|&byte| byte == 0));
        assert_eq!(staging, [0; 16]);
    }

    #[test]
    fn bounded_bui_session_revalidates_before_any_application_callback() {
        let mut active = [0; 32];
        let mut staging = [0; 13];
        let mut session = BuiReloadSession::new_empty(&mut active, &mut staging);
        session.apply(DEBUG, 0, SHORT, |_| true).unwrap();
        let never = |_: &[u8]| -> bool { panic!("candidate escaped preflight") };
        let untrusted = BuiReloadContext { trusted: false, ..DEBUG };
        let locked = BuiReloadContext { debuggable: false, ..DEBUG };
        assert_eq!(session.apply(untrusted, 1, SHORT, never), Err(BuiReloadError::UntrustedCaller));
        assert_eq!(session.apply(locked, 1, SHORT, never),
            Err(BuiReloadError::RouteDenied(ReloadDenyReason::DebuggableRequired)));
        assert_eq!(session.apply(DEBUG, 1, LONG, never),
            Err(BuiReloadError::BufferTooSmall { required: LONG.len(), capacity: 13 }));
        assert_eq!(session.snapshot(), BuiSnapshot { generation: 1, bytes: SHORT });
    }

    #[test]
    fn bounded_bui_session_never_wraps_generation() {
        let mut active = [0; 32];
        let mut staging = [0; 32];
        let mut session = BuiReloadSession::new_empty(&mut active, &mut staging);
        session.apply(DEBUG, 0, LONG, |_| true).unwrap();
        session.generation = u64::MAX;
        assert_eq!(session.apply(DEBUG, u64::MAX, SHORT, |_| true),
            Err(BuiReloadError::GenerationExhausted));
        assert_eq!(session.snapshot(), BuiSnapshot { generation: u64::MAX, bytes: LONG });
    }

    #[test]
    fn bui_hot_reload_sandbox_matrix() {
        let valid_bui = [
            b'B', b'U', b'I', b'1', // magic
            1, 0, // ver=1
            1, 0, // node_count=1
            0x01, 2, 0, b'o', b'k', // tag=1 len=2 "ok"
        ];
        assert_eq!(
            authorize_reload(BuildType::UserDebug, true, ReloadPayloadKind::PureBuiTlv, &valid_bui),
            ReloadRoute::HotReloadInPlace
        );
        assert_eq!(
            authorize_reload(BuildType::User, true, ReloadPayloadKind::PureBuiTlv, &valid_bui),
            ReloadRoute::Denied(ReloadDenyReason::UserBuildForbidden)
        );
        assert_eq!(
            authorize_reload(BuildType::Eng, false, ReloadPayloadKind::PureBuiTlv, &valid_bui),
            ReloadRoute::Denied(ReloadDenyReason::DebuggableRequired)
        );
        assert_eq!(
            authorize_reload(BuildType::Eng, true, ReloadPayloadKind::DynamicSoOrJit, &[]),
            ReloadRoute::Denied(ReloadDenyReason::DynamicCodeForbidden)
        );
        assert_eq!(
            authorize_reload(BuildType::Eng, true, ReloadPayloadKind::RustStaticElf, &[]),
            ReloadRoute::WarmRestartViaSvcmgr
        );
        let evil_tag = [b'B', b'U', b'I', b'1', 1, 0, 1, 0, 0x80, 1, 0, 0];
        assert_eq!(
            authorize_reload(BuildType::Eng, true, ReloadPayloadKind::PureBuiTlv, &evil_tag),
            ReloadRoute::Denied(ReloadDenyReason::InvalidBuiTlv)
        );
    }
}

/// 装载期 BUI 时钟覆盖的首片解析（客机 berry-launcher 消费同形函数）：
/// 只接受恰好一个纯文本（tag=0x04）节点作为状态栏时钟文本；任何坏帧
/// （截断/尾随/坏魔数/坏版本/零节点/超帽/禁用标签/多文本/空文本）都返回
/// None——调用方保留旧树。这是**装载换代**，不是运行期热替换。
pub fn parse_bui_clock_override(blob: &[u8], max_text: usize) -> Option<&[u8]> {
    if blob.len() < 11 || &blob[..4] != BUI_MAGIC || u16::from_le_bytes([blob[4], blob[5]]) != BUI_VERSION {
        return None;
    }
    let count = u16::from_le_bytes([blob[6], blob[7]]) as usize;
    if count == 0 || count > BUI_MAX_NODES as usize { return None; }
    let mut off = 8usize;
    let mut text: Option<&[u8]> = None;
    for _ in 0..count {
        let (tag, len, next) = match off.checked_add(3).and_then(|n| blob.get(n..).map(|_| n)) {
            Some(header_end) => {
                let tag = blob[off];
                let len = usize::from(u16::from_le_bytes([blob[off + 1], blob[off + 2]]));
                (tag, len, header_end + len)
            }
            None => return None,
        };
        if next > blob.len() || tag == 0 || tag >= 0x80 { return None; }
        if tag == 0x04 {
            let val = &blob[next - len..next];
            if text.is_some() || val.is_empty() || val.len() > max_text { return None; }
            text = Some(val);
        }
        off = next;
    }
    if off != blob.len() { return None; }
    text
}

#[cfg(test)]
mod bui_clock_tests {
    use super::parse_bui_clock_override;
    const MAX: usize = 16;
    #[test]
    fn accepts_single_text_node() {
        let blob = b"BUI1\x01\x00\x01\x00\x04\x05\x00hello";
        assert_eq!(parse_bui_clock_override(blob, MAX), Some(&b"hello"[..]));
    }
    #[test]
    fn rejects_truncated_trailing_and_bad_frames() {
        let blob = b"BUI1\x01\x00\x01\x00\x04\x05\x00hello";
        let bad = [
            &blob[..blob.len() - 1],
            b"NOPE\x01\x00\x01\x00\x04\x05\x00hello" as &[u8],
            b"BUI1\x01\x00\x01\x00\x80\x05\x00hello" as &[u8],
            b"BUI1\x01\x00\x02\x00\x04\x05\x00hello" as &[u8],
            b"BUI1\x01\x00\x01\x00\x04\x11\x00hello-extended!!" as &[u8],
            b"BUI1\x01\x00\x01\x00\x04\x00\x00" as &[u8],
        ];
        for b in bad { assert!(parse_bui_clock_override(b, MAX).is_none(), "must reject {b:?}"); }
    }
    #[test]
    fn mirrors_validate_bui_tlv_boundary() {
        // 非文本节点合法存在时不覆盖时钟（返回 None），但整帧仍须过 TLV 校验。
        let other = b"BUI1\x01\x00\x01\x00\x07\x03\x00abc";
        assert!(super::validate_bui_tlv(other));
        assert_eq!(parse_bui_clock_override(other, MAX), None);
    }
}
