//! devmgr v2 —— DTB 驱动匹配、非重叠 MMIO 资源池与外设 DMA/SMMU 隔离门。
//!
//! 对齐硬裁决 #1（SDM660+ 四层板级解耦与 Stage 5 Vendor HAL 隔离）：
//! - 以运行时 DTB `compatible` / `reg` / `status` / `iommus` 为唯一拓扑事实源；
//! - 拒绝重叠 MMIO 物理窗口（结构性防多驱动抢同一外设寄存器页）；
//! - 任何 `requires_smmu = true` 的外部 DMA 设备在缺 `iommus` 绑定时显式标记
//!   `smmu_bound = false`（需 ADR-82-D7 显式披露，Stage 5 严禁隐式放行）。

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write as _;

use berry_dtbface::{cstr_at, prop_u64, rd32};
use crate::{enumerate, driver_for, BadMagic, DeviceInventory, DriverBinding, SlotReader};

/// 设备树输入的板级分流。只有显式的 `QemuVirt` 允许退回编译期 virtio-mmio
/// 几何；真实板（当前先收 SDM660）缺少运行时 DTB 时直接报错。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardKind {
    QemuVirt,
    QcomSdm660,
}

impl BoardKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::QemuVirt => "qemu-virt",
            Self::QcomSdm660 => "qcom-sdm660",
        }
    }

    pub const fn requires_runtime_dtb(self) -> bool {
        matches!(self, Self::QcomSdm660)
    }
}

/// DTB 输入的来源标签。运行时句柄和 host fixture 共用同一只只读字节适配器，
/// fixture 只用于 host 测试，不得冒充 guest 运行时证据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DtbSourceKind {
    RuntimeDtbVmo,
    HostFixture,
    VirtioFallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DtbGiftHandle(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DtbSourceError {
    Missing,
    Empty,
    Unreadable,
}

/// 有界只读 DTB 来源。真正的 bootstrap gift 句柄在内核/VMO 接线就绪后由
/// 上层填入 `bytes`；当前 host 夹具和 guest 适配器都不提供写路径。
pub trait DtbSource {
    fn kind(&self) -> DtbSourceKind;
    fn gift_handle(&self) -> Option<DtbGiftHandle>;
    fn bytes(&self) -> Result<&[u8], DtbSourceError>;
}

#[derive(Debug, Clone, Copy)]
pub struct BootstrapGiftDtbSource<'a> {
    pub handle: DtbGiftHandle,
    pub bytes: &'a [u8],
}

impl<'a> BootstrapGiftDtbSource<'a> {
    pub const fn new(handle: DtbGiftHandle, bytes: &'a [u8]) -> Self {
        Self { handle, bytes }
    }
}

impl DtbSource for BootstrapGiftDtbSource<'_> {
    fn kind(&self) -> DtbSourceKind {
        DtbSourceKind::RuntimeDtbVmo
    }

    fn gift_handle(&self) -> Option<DtbGiftHandle> {
        Some(self.handle)
    }

    fn bytes(&self) -> Result<&[u8], DtbSourceError> {
        if self.handle.0 == 0 {
            return Err(DtbSourceError::Missing);
        }
        if self.bytes.is_empty() {
            return Err(DtbSourceError::Empty);
        }
        Ok(self.bytes)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct HostFixtureDtbSource<'a> {
    pub bytes: &'a [u8],
}

impl<'a> HostFixtureDtbSource<'a> {
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }
}

impl DtbSource for HostFixtureDtbSource<'_> {
    fn kind(&self) -> DtbSourceKind {
        DtbSourceKind::HostFixture
    }

    fn gift_handle(&self) -> Option<DtbGiftHandle> {
        None
    }

    fn bytes(&self) -> Result<&[u8], DtbSourceError> {
        if self.bytes.is_empty() {
            return Err(DtbSourceError::Empty);
        }
        Ok(self.bytes)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MmioRegion {
    pub base: u64,
    pub size: u64,
}

impl MmioRegion {
    pub const fn end(self) -> Option<u64> {
        self.base.checked_add(self.size)
    }
}

const FDT_MAGIC: u32 = 0xD00D_FEED;
const FDT_BEGIN_NODE: u32 = 0x1;
const FDT_END_NODE: u32 = 0x2;
const FDT_PROP: u32 = 0x3;
const FDT_NOP: u32 = 0x4;
const FDT_END: u32 = 0x9;
const FDT_HEADER_LEN: usize = 40;
const MAX_DEPTH: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverIsolation {
    DirectEl0Cap,
    BridgeCageRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DtbDriverSpec {
    pub compatible: &'static str,
    pub driver_slot: &'static str,
    pub isolation: DriverIsolation,
    pub requires_smmu: bool,
}

pub const DTB_DRIVER_TABLE: &[DtbDriverSpec] = &[
    DtbDriverSpec {
        compatible: "arm,pl011",
        driver_slot: "pl011-uart",
        isolation: DriverIsolation::DirectEl0Cap,
        requires_smmu: false,
    },
    DtbDriverSpec {
        compatible: "qcom,qup-uart",
        driver_slot: "qcom-uartdm",
        isolation: DriverIsolation::DirectEl0Cap,
        requires_smmu: false,
    },
    DtbDriverSpec {
        compatible: "qcom,sdhci-msm",
        driver_slot: "qcom-sdhci",
        isolation: DriverIsolation::BridgeCageRequired,
        requires_smmu: true,
    },
    DtbDriverSpec {
        compatible: "qcom,ufshc",
        driver_slot: "qcom-ufshc",
        isolation: DriverIsolation::BridgeCageRequired,
        requires_smmu: true,
    },
    DtbDriverSpec {
        compatible: "qcom,dwc3-msm",
        driver_slot: "qcom-dwc3",
        isolation: DriverIsolation::BridgeCageRequired,
        requires_smmu: true,
    },
    DtbDriverSpec {
        compatible: "qcom,sdm660-mdss",
        driver_slot: "qcom-mdss-fb",
        isolation: DriverIsolation::BridgeCageRequired,
        requires_smmu: true,
    },
    DtbDriverSpec {
        compatible: "qcom,adreno-512",
        driver_slot: "qcom-adreno512-bridge",
        isolation: DriverIsolation::BridgeCageRequired,
        requires_smmu: true,
    },
    DtbDriverSpec {
        compatible: "virtio,mmio",
        driver_slot: "virtio-mmio-bus",
        isolation: DriverIsolation::DirectEl0Cap,
        requires_smmu: false,
    },
];

/// 兼容字符串的收敛表。高通同一块外设在不同固件世代里会出现 UARTDM/GENI、
/// UFSHC 和 MDSS-MDP 的别名；别名只改变匹配键，不改变驱动槽位或隔离政策。
fn compatible_alias(s: &str) -> Option<(&'static str, &'static str)> {
    let (actual, canonical) = match s {
        "qcom,qup-uartdm" => ("qcom,qup-uartdm", "qcom,qup-uart"),
        "qcom,uartdm" => ("qcom,uartdm", "qcom,qup-uart"),
        "qcom,msm-uartdm" => ("qcom,msm-uartdm", "qcom,qup-uart"),
        "qcom,msm-uartdm-v1.1" => ("qcom,msm-uartdm-v1.1", "qcom,qup-uart"),
        "qcom,msm-uartdm-v1.2" => ("qcom,msm-uartdm-v1.2", "qcom,qup-uart"),
        "qcom,msm-uartdm-v1.3" => ("qcom,msm-uartdm-v1.3", "qcom,qup-uart"),
        "qcom,msm-uartdm-v1.4" => ("qcom,msm-uartdm-v1.4", "qcom,qup-uart"),
        "qcom,geni-uart" => ("qcom,geni-uart", "qcom,qup-uart"),
        "qcom,geni-debug-uart" => ("qcom,geni-debug-uart", "qcom,qup-uart"),
        "qcom,msm-geni-uart" => ("qcom,msm-geni-uart", "qcom,qup-uart"),
        "qcom,ufshc-qmp" => ("qcom,ufshc-qmp", "qcom,ufshc"),
        "qcom,ufs" => ("qcom,ufs", "qcom,ufshc"),
        "qcom,mdss-mdp" => ("qcom,mdss-mdp", "qcom,sdm660-mdss"),
        "qcom,mdss_mdp" => ("qcom,mdss_mdp", "qcom,sdm660-mdss"),
        "qcom,sdhci-msm-v5" => ("qcom,sdhci-msm-v5", "qcom,sdhci-msm"),
        _ => return None,
    };
    Some((actual, canonical))
}

pub fn driver_spec_for_compatible(s: &str) -> Option<&'static DtbDriverSpec> {
    let canonical = compatible_alias(s).map(|(_, c)| c).unwrap_or(s);
    DTB_DRIVER_TABLE.iter().find(|d| d.compatible == canonical)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DtbDeviceRecord {
    /// 只对匹配成功的设备分配的稳定顺序槽（从 0 开始，按 DTB 结构顺序）。
    pub slot: usize,
    pub node_name: String,
    pub compatible: &'static str,
    pub driver_slot: &'static str,
    /// `reg` 的第一个元组：驱动的主寄存器块。
    pub mmio: MmioRegion,
    /// `reg` 里其余的元组，按设备树里的顺序；只有一段的设备为空。每一段都进了资源池
    /// 的账——重叠判定对余段一样算数。
    pub mmio_extra: Vec<MmioRegion>,
    pub isolation: DriverIsolation,
    pub requires_smmu: bool,
    pub smmu_bound: bool,
    /// DTB `interrupts` 的归一化 IRQ 号列表；`irq` 是首个 IRQ 的便捷视图。
    pub irqs: Vec<u32>,
    pub irq: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DtbInventory {
    pub devices: Vec<DtbDeviceRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DtbScanError {
    MalformedDtb,
    MmioOverlap { a_base: u64, b_base: u64 },
}

#[derive(Default)]
struct ResourceLedger {
    claimed: Vec<MmioRegion>,
}

impl ResourceLedger {
    fn claim(&mut self, region: MmioRegion) -> Result<(), DtbScanError> {
        let Some(end) = region.end() else {
            return Err(DtbScanError::MalformedDtb);
        };
        if region.size == 0 {
            return Ok(());
        }
        for existing in &self.claimed {
            let ex_end = existing.end().unwrap_or(u64::MAX);
            if region.base < ex_end && end > existing.base {
                return Err(DtbScanError::MmioOverlap {
                    a_base: existing.base,
                    b_base: region.base,
                });
            }
        }
        self.claimed.push(region);
        Ok(())
    }
}

#[derive(Clone, Default)]
struct NodeFrame {
    name: String,
    addr_cells: Option<usize>,
    size_cells: Option<usize>,
    disabled: bool,
    compat_raw: Vec<u8>,
    reg_raw: Vec<u8>,
    interrupts_raw: Vec<u8>,
    has_iommus: bool,
}

const fn align4(n: usize) -> usize {
    (n + 3) & !3
}

fn match_compatible(compat_raw: &[u8]) -> Option<(&'static DtbDriverSpec, &'static str)> {
    for part in compat_raw.split(|&b| b == 0) {
        if part.is_empty() {
            continue;
        }
        if let Ok(s) = core::str::from_utf8(part) {
            if let Some(spec) = driver_spec_for_compatible(s) {
                // Keep the actual DTB spelling in the inventory so a task book can
                // explain which firmware alias was observed. The driver table still
                // owns the canonical policy and slot.
                return Some((spec, compatible_alias(s).map(|(actual, _)| actual).unwrap_or(spec.compatible)));
            }
        }
    }
    None
}

fn inherited_cells(stack: &[NodeFrame]) -> (usize, usize) {
    let mut ac = 2usize;
    let mut sc = 2usize;
    // 子节点从最近祖先继承 #address-cells / #size-cells（不含自身）。
    let parent_end = stack.len().saturating_sub(1);
    for frame in &stack[..parent_end] {
        if let Some(v) = frame.addr_cells {
            ac = v;
        }
        if let Some(v) = frame.size_cells {
            sc = v;
        }
    }
    (ac, sc)
}

fn decode_interrupts(raw: &[u8]) -> Result<Vec<u32>, DtbScanError> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    if raw.len() % 4 != 0 {
        return Err(DtbScanError::MalformedDtb);
    }
    let mut cells = Vec::with_capacity(raw.len() / 4);
    let mut off = 0;
    while off < raw.len() {
        cells.push(rd32(raw, off).ok_or(DtbScanError::MalformedDtb)?);
        off += 4;
    }
    // GIC bindings use (type, number, flags) tuples.  For simple one-cell
    // interrupt controllers, every cell is already an IRQ number.  Preserve
    // multiple tuples in DTB order and reject a partial GIC tuple.
    if cells.len() >= 3 && cells.len() % 3 == 0 && cells[0] <= 1 {
        let mut irqs = Vec::with_capacity(cells.len() / 3);
        for tuple in cells.chunks_exact(3) {
            irqs.push(tuple[1]);
        }
        Ok(irqs)
    } else {
        Ok(cells)
    }
}

pub fn enumerate_dtb(dtb: &[u8]) -> Result<DtbInventory, DtbScanError> {
    if rd32(dtb, 0) != Some(FDT_MAGIC) {
        return Err(DtbScanError::MalformedDtb);
    }
    let totalsize = rd32(dtb, 4).ok_or(DtbScanError::MalformedDtb)? as usize;
    let off_struct = rd32(dtb, 8).ok_or(DtbScanError::MalformedDtb)? as usize;
    let off_strings = rd32(dtb, 12).ok_or(DtbScanError::MalformedDtb)? as usize;
    if totalsize < FDT_HEADER_LEN || totalsize > dtb.len() {
        return Err(DtbScanError::MalformedDtb);
    }
    let dt = &dtb[..totalsize];
    if off_struct >= dt.len() || off_strings >= dt.len() {
        return Err(DtbScanError::MalformedDtb);
    }
    let strings = &dt[off_strings..];

    let mut stack: Vec<NodeFrame> = Vec::new();
    let mut ledger = ResourceLedger::default();
    let mut devices: Vec<DtbDeviceRecord> = Vec::new();
    let mut off = off_struct;

    loop {
        let tok = rd32(dt, off).ok_or(DtbScanError::MalformedDtb)?;
        match tok {
            FDT_BEGIN_NODE => {
                off = off.checked_add(4).ok_or(DtbScanError::MalformedDtb)?;
                let (name_b, len) = cstr_at(dt, off).ok_or(DtbScanError::MalformedDtb)?;
                off = off
                    .checked_add(align4(len))
                    .ok_or(DtbScanError::MalformedDtb)?;
                if stack.len() >= MAX_DEPTH {
                    return Err(DtbScanError::MalformedDtb);
                }
                let name = core::str::from_utf8(name_b)
                    .map_err(|_| DtbScanError::MalformedDtb)?
                    .into();
                stack.push(NodeFrame {
                    name,
                    ..NodeFrame::default()
                });
            }
            FDT_PROP => {
                let len = rd32(dt, off.checked_add(4).ok_or(DtbScanError::MalformedDtb)?)
                    .ok_or(DtbScanError::MalformedDtb)? as usize;
                let nameoff = rd32(dt, off.checked_add(8).ok_or(DtbScanError::MalformedDtb)?)
                    .ok_or(DtbScanError::MalformedDtb)? as usize;
                let data_off = off.checked_add(12).ok_or(DtbScanError::MalformedDtb)?;
                let next = data_off
                    .checked_add(align4(len))
                    .ok_or(DtbScanError::MalformedDtb)?;
                let data_end = data_off.checked_add(len).ok_or(DtbScanError::MalformedDtb)?;
                if data_end > dt.len() {
                    return Err(DtbScanError::MalformedDtb);
                }
                off = next;
                let (pname, _) = cstr_at(strings, nameoff).ok_or(DtbScanError::MalformedDtb)?;
                let Some(top) = stack.last_mut() else {
                    return Err(DtbScanError::MalformedDtb);
                };
                let val = &dt[data_off..data_end];
                // 值域不在这里查：I2C、SPI 一类总线按规范写 `#size-cells = <0>`，与驱动表无关；
                // 只有绑得上驱动的设备才用得到格数——那时不是 1 或 2 才判畸形（见 END_NODE）。
                // 在入口就拒会把整棵树连坐掉（真机 DTB 上这类总线是常态）。
                if pname == b"#address-cells" {
                    let v = prop_u64(dt, data_off, len).ok_or(DtbScanError::MalformedDtb)? as usize;
                    top.addr_cells = Some(v);
                } else if pname == b"#size-cells" {
                    let v = prop_u64(dt, data_off, len).ok_or(DtbScanError::MalformedDtb)? as usize;
                    top.size_cells = Some(v);
                } else if pname == b"status" {
                    if val.starts_with(b"disabled") {
                        top.disabled = true;
                    }
                } else if pname == b"compatible" {
                    top.compat_raw.clear();
                    top.compat_raw.extend_from_slice(val);
                } else if pname == b"reg" {
                    top.reg_raw.clear();
                    top.reg_raw.extend_from_slice(val);
                } else if pname == b"interrupts" {
                    top.interrupts_raw.clear();
                    top.interrupts_raw.extend_from_slice(val);
                } else if pname == b"iommus" {
                    top.has_iommus = true;
                }
            }
            FDT_END_NODE => {
                off = off.checked_add(4).ok_or(DtbScanError::MalformedDtb)?;
                let (ac, sc) = inherited_cells(&stack);
                let frame = stack.pop().ok_or(DtbScanError::MalformedDtb)?;
                if !frame.disabled && !frame.compat_raw.is_empty() && !frame.reg_raw.is_empty() {
                    if let Some((spec, matched_compatible)) = match_compatible(&frame.compat_raw) {
                        // 格数只认 1 和 2，只对绑得上驱动的设备查（先查再乘，免得离谱的格数溢出）。
                        if !(1..=2).contains(&ac) || !(1..=2).contains(&sc) {
                            return Err(DtbScanError::MalformedDtb);
                        }
                        let ab = ac * 4;
                        let sb = sc * 4;
                        let stride = ab + sb;
                        if frame.reg_raw.len() < stride || frame.reg_raw.len() % stride != 0 {
                            return Err(DtbScanError::MalformedDtb);
                        }
                        // `reg` 可带多个元组——一个设备几段寄存器。每段各是一个 MMIO 窗，每段都
                        // 进账本：只登第一段的话，后几段的重叠与溢出判定都看不见，别台设备的
                        // 窗压上来就成了漏网。
                        let mut windows: Vec<MmioRegion> =
                            Vec::with_capacity(frame.reg_raw.len() / stride);
                        let mut reg_off = 0;
                        while reg_off < frame.reg_raw.len() {
                            let base = prop_u64(&frame.reg_raw, reg_off, ab)
                                .ok_or(DtbScanError::MalformedDtb)?;
                            let size = prop_u64(&frame.reg_raw, reg_off + ab, sb)
                                .ok_or(DtbScanError::MalformedDtb)?;
                            let window = MmioRegion { base, size };
                            ledger.claim(window)?;
                            windows.push(window);
                            reg_off += stride;
                        }
                        let Some(&mmio) = windows.first() else {
                            return Err(DtbScanError::MalformedDtb);
                        };
                        let mmio_extra = windows.get(1..).unwrap_or(&[]).to_vec();
                        let irqs = decode_interrupts(&frame.interrupts_raw)?;
                        devices.push(DtbDeviceRecord {
                            slot: devices.len(),
                            node_name: frame.name,
                            compatible: matched_compatible,
                            driver_slot: spec.driver_slot,
                            mmio,
                            mmio_extra,
                            isolation: spec.isolation,
                            requires_smmu: spec.requires_smmu,
                            smmu_bound: !spec.requires_smmu || frame.has_iommus,
                            irq: irqs.first().copied(),
                            irqs,
                        });
                    }
                }
            }
            FDT_NOP => {
                off = off.checked_add(4).ok_or(DtbScanError::MalformedDtb)?;
            }
            FDT_END => break,
            _ => return Err(DtbScanError::MalformedDtb),
        }
    }

    if !stack.is_empty() {
        return Err(DtbScanError::MalformedDtb);
    }
    Ok(DtbInventory { devices })
}

pub fn render_dtb_inventory(inv: &DtbInventory) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "devmgr-v2: dtb bound {} devices", inv.devices.len());
    for d in &inv.devices {
        let iso = match d.isolation {
            DriverIsolation::DirectEl0Cap => "el0-cap",
            DriverIsolation::BridgeCageRequired => "bridge-cage",
        };
        let smmu = if !d.requires_smmu {
            "none"
        } else if d.smmu_bound {
            "smmu-ok"
        } else {
            "adr82-d7-nosmmu"
        };
        let _ = write!(
            out,
            "  slot={} {} [{}] -> {} mmio=0x{:x}+0x{:x}",
            d.slot, d.node_name, d.compatible, d.driver_slot, d.mmio.base, d.mmio.size
        );
        for w in &d.mmio_extra {
            let _ = write!(out, ",+0x{:x}+0x{:x}", w.base, w.size);
        }
        let _ = write!(out, " iso={} dma={} irq=", iso, smmu);
        if d.irqs.is_empty() {
            out.push('-');
        } else {
            for (i, irq) in d.irqs.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{}", irq);
            }
        }
        out.push('\n');
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanState {
    Ready,
    Degraded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanMarker {
    D7,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmmuPlan {
    NotRequired,
    Bound,
    D7Degraded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbsentPolicy {
    /// 串口、存储、网络和其他基础通路的驱动缺席只记观察项，不阻塞基础就绪。
    BaseReadinessUnaffected,
    /// Vendor HAL/Bridge Cage 缺席或崩溃只降级该设备槽，不阻塞基础就绪。
    VendorHalOptional,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantPlan {
    ObservationOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimitivePlan {
    PendingKernelPrimitives,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourcePlanEntry {
    pub slot: usize,
    pub node_name: String,
    pub compatible: &'static str,
    pub driver_slot: &'static str,
    pub mmio: Vec<MmioRegion>,
    pub irqs: Vec<u32>,
    pub smmu: SmmuPlan,
    pub bridge_cage: bool,
    pub absent_policy: AbsentPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourcePlan {
    pub board: BoardKind,
    pub source: DtbSourceKind,
    pub state: PlanState,
    pub markers: Vec<PlanMarker>,
    pub entries: Vec<ResourcePlanEntry>,
    pub grants: GrantPlan,
    pub primitive_state: PrimitivePlan,
    pub base_ready: bool,
    /// 观察计划阶段永不声称 Stage 5/L4 已获授权；D7 时这两个字段仍为 false。
    pub stage5_allowed: bool,
    pub l4_allowed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardInventory {
    pub board: BoardKind,
    pub source: DtbSourceKind,
    pub dtb: Option<DtbInventory>,
    pub virtio: Option<DeviceInventory>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardScanError {
    MissingRuntimeDtb,
    DtbSource(DtbSourceError),
    Dtb(DtbScanError),
    MissingVirtioSource,
    Virtio(BadMagic),
    Plan(PlanBuildError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanBuildError {
    VirtioGeometryOverflow,
}

impl ResourcePlan {
    pub fn from_dtb(board: BoardKind, source: DtbSourceKind, inv: &DtbInventory) -> Self {
        let mut entries = Vec::with_capacity(inv.devices.len());
        let mut d7 = false;
        for d in &inv.devices {
            let smmu = if !d.requires_smmu {
                SmmuPlan::NotRequired
            } else if d.smmu_bound {
                SmmuPlan::Bound
            } else {
                d7 = true;
                SmmuPlan::D7Degraded
            };
            entries.push(ResourcePlanEntry {
                slot: d.slot,
                node_name: d.node_name.clone(),
                compatible: d.compatible,
                driver_slot: d.driver_slot,
                mmio: core::iter::once(d.mmio)
                    .chain(d.mmio_extra.iter().copied())
                    .collect(),
                irqs: d.irqs.clone(),
                smmu,
                bridge_cage: matches!(d.isolation, DriverIsolation::BridgeCageRequired),
                absent_policy: if matches!(d.isolation, DriverIsolation::BridgeCageRequired) {
                    AbsentPolicy::VendorHalOptional
                } else {
                    AbsentPolicy::BaseReadinessUnaffected
                },
            });
        }
        Self {
            board,
            source,
            state: if d7 { PlanState::Degraded } else { PlanState::Ready },
            markers: if d7 { vec![PlanMarker::D7] } else { Vec::new() },
            entries,
            grants: GrantPlan::ObservationOnly,
            primitive_state: PrimitivePlan::PendingKernelPrimitives,
            base_ready: true,
            stage5_allowed: false,
            l4_allowed: false,
        }
    }

    pub fn from_virtio(
        board: BoardKind,
        inv: &DeviceInventory,
        mmio_base: u64,
        mmio_stride: u64,
    ) -> Result<Self, PlanBuildError> {
        let mut entries = Vec::with_capacity(inv.devices.len());
        for d in &inv.devices {
            let base = mmio_base
                .checked_add((d.slot as u64).checked_mul(mmio_stride).ok_or(PlanBuildError::VirtioGeometryOverflow)?)
                .ok_or(PlanBuildError::VirtioGeometryOverflow)?;
            let (compatible, driver_slot) = match driver_for(d.device_id) {
                Some(binding) => (binding.kind_to_compatible(), binding.driver),
                None => ("virtio,unknown", "unbound"),
            };
            entries.push(ResourcePlanEntry {
                slot: d.slot,
                node_name: alloc::format!("virtio@{:x}", base),
                compatible,
                driver_slot,
                mmio: vec![MmioRegion { base, size: mmio_stride }],
                irqs: Vec::new(),
                smmu: SmmuPlan::NotRequired,
                bridge_cage: false,
                absent_policy: AbsentPolicy::BaseReadinessUnaffected,
            });
        }
        Ok(Self {
            board,
            source: DtbSourceKind::VirtioFallback,
            state: PlanState::Ready,
            markers: Vec::new(),
            entries,
            grants: GrantPlan::ObservationOnly,
            primitive_state: PrimitivePlan::PendingKernelPrimitives,
            base_ready: true,
            stage5_allowed: false,
            l4_allowed: false,
        })
    }
}

impl DriverBinding {
    fn kind_to_compatible(&self) -> &'static str {
        match self.kind {
            "blk" => "virtio,block",
            "net" => "virtio,net",
            "input" => "virtio,input",
            "gpu" => "virtio,gpu",
            "console" => "virtio,console",
            "rng" => "virtio,rng",
            _ => "virtio,unknown",
        }
    }
}

pub fn enumerate_board(
    board: BoardKind,
    dtb: Option<&dyn DtbSource>,
    virtio: Option<&mut dyn SlotReader>,
) -> Result<BoardInventory, BoardScanError> {
    if board.requires_runtime_dtb() {
        let source = dtb.ok_or(BoardScanError::MissingRuntimeDtb)?;
        let bytes = source.bytes().map_err(BoardScanError::DtbSource)?;
        let inventory = enumerate_dtb(bytes).map_err(BoardScanError::Dtb)?;
        return Ok(BoardInventory {
            board,
            source: source.kind(),
            dtb: Some(inventory),
            virtio: None,
        });
    }

    let reader = virtio.ok_or(BoardScanError::MissingVirtioSource)?;
    let inventory = enumerate(reader).map_err(BoardScanError::Virtio)?;
    Ok(BoardInventory {
        board,
        source: DtbSourceKind::VirtioFallback,
        dtb: None,
        virtio: Some(inventory),
    })
}

pub fn resource_plan(
    inventory: &BoardInventory,
    mmio_base: u64,
    mmio_stride: u64,
) -> Result<ResourcePlan, PlanBuildError> {
    match (&inventory.dtb, &inventory.virtio) {
        (Some(dtb), None) => Ok(ResourcePlan::from_dtb(inventory.board, inventory.source, dtb)),
        (None, Some(virtio)) => ResourcePlan::from_virtio(inventory.board, virtio, mmio_base, mmio_stride),
        _ => Ok(ResourcePlan {
            board: inventory.board,
            source: inventory.source,
            state: PlanState::Degraded,
            markers: vec![PlanMarker::D7],
            entries: Vec::new(),
            grants: GrantPlan::ObservationOnly,
            primitive_state: PrimitivePlan::PendingKernelPrimitives,
            base_ready: false,
            stage5_allowed: false,
            l4_allowed: false,
        }),
    }
}

pub fn enumerate_and_plan(
    board: BoardKind,
    dtb: Option<&dyn DtbSource>,
    virtio: Option<&mut dyn SlotReader>,
    mmio_base: u64,
    mmio_stride: u64,
) -> Result<(BoardInventory, ResourcePlan), BoardScanError> {
    let inventory = enumerate_board(board, dtb, virtio)?;
    let plan = resource_plan(&inventory, mmio_base, mmio_stride).map_err(BoardScanError::Plan)?;
    Ok((inventory, plan))
}

pub fn render_resource_plan(plan: &ResourcePlan) -> String {
    let mut out = String::new();
    let state = match plan.state {
        PlanState::Ready => "READY",
        PlanState::Degraded => "DEGRADED",
    };
    let marker = if plan.markers.iter().any(|m| matches!(m, PlanMarker::D7)) {
        "D7"
    } else {
        "none"
    };
    let source = match plan.source {
        DtbSourceKind::RuntimeDtbVmo => "runtime-dtb-vmo",
        DtbSourceKind::HostFixture => "host-fixture",
        DtbSourceKind::VirtioFallback => "virtio-fallback",
    };
    let stage5 = if plan.stage5_allowed { "allowed" } else { "blocked" };
    let l4 = if plan.l4_allowed { "allowed" } else { "blocked" };
    let _ = writeln!(
        out,
        "resource-plan:v1 board={} source={} state={} marker={} grants=OBSERVATION_ONLY primitive=KERNEL_PENDING base_ready={} stage5={} l4={}",
        plan.board.name(),
        source,
        state,
        marker,
        plan.base_ready,
        stage5,
        l4
    );
    for e in &plan.entries {
        let _ = write!(
            out,
            "  slot={} node={} compatible={} driver={} mmio=",
            e.slot, e.node_name, e.compatible, e.driver_slot
        );
        for (i, region) in e.mmio.iter().enumerate() {
            if i > 0 {
                out.push(';');
            }
            let _ = write!(out, "0x{:x}+0x{:x}", region.base, region.size);
        }
        out.push_str(" irq=");
        if e.irqs.is_empty() {
            out.push('-');
        } else {
            for (i, irq) in e.irqs.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{}", irq);
            }
        }
        let smmu = match e.smmu {
            SmmuPlan::NotRequired => "none",
            SmmuPlan::Bound => "bound",
            SmmuPlan::D7Degraded => "D7",
        };
        let absent = match e.absent_policy {
            AbsentPolicy::BaseReadinessUnaffected => "base-ready",
            AbsentPolicy::VendorHalOptional => "vendor-hal-optional",
        };
        let _ = writeln!(
            out,
            " smmu={} bridge_cage={} absent={}",
            smmu, e.bridge_cage, absent
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SlotRegs, SLOT_EMPTY, VIRTIO_MAGIC, VIRTIO_VERSION_MODERN};

    fn compile_dts(src: &str) -> Option<Vec<u8>> {
        if std::process::Command::new("dtc").arg("-v").output().is_err() {
            return None;
        }
        let out = std::process::Command::new("dtc")
            .arg("-I")
            .arg("dts")
            .arg("-O")
            .arg("dtb")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .and_then(|mut c| {
                use std::io::Write;
                c.stdin.take().unwrap().write_all(src.as_bytes())?;
                c.wait_with_output()
            })
            .expect("dtc failed");
        assert!(out.status.success());
        Some(out.stdout)
    }

    #[test]
    fn enumerates_sdm660_devices_and_tracks_smmu_and_disabled() {
        let Some(dtb) = compile_dts(
            r#"/dts-v1/;
/ {
    #address-cells = <0x02>;
    #size-cells = <0x02>;
    soc {
        #address-cells = <0x02>;
        #size-cells = <0x02>;
        serial@c1b0000 {
            compatible = "qcom,qup-uart";
            reg = <0x00 0x0c1b0000 0x00 0x1000>;
            status = "okay";
        };
        gpu@5000000 {
            compatible = "qcom,adreno-512";
            reg = <0x00 0x05000000 0x00 0x100000>;
            iommus = <0x01 0x00>;
        };
        mdss@c900000 {
            compatible = "qcom,sdm660-mdss";
            reg = <0x00 0x0c900000 0x00 0x80000>;
        };
        usb@a800000 {
            compatible = "qcom,dwc3-msm";
            reg = <0x00 0x0a800000 0x00 0x40000>;
            status = "disabled";
        };
    };
};
"#,
        ) else {
            return;
        };

        let inv = enumerate_dtb(&dtb).expect("enumerate");
        assert_eq!(inv.devices.len(), 3);
        assert_eq!(inv.devices[0].driver_slot, "qcom-uartdm");
        assert_eq!(inv.devices[0].isolation, DriverIsolation::DirectEl0Cap);
        assert!(inv.devices[0].smmu_bound);
        assert_eq!(inv.devices[1].driver_slot, "qcom-adreno512-bridge");
        assert_eq!(inv.devices[1].isolation, DriverIsolation::BridgeCageRequired);
        assert!(inv.devices[1].smmu_bound);
        assert_eq!(inv.devices[2].driver_slot, "qcom-mdss-fb");
        assert!(!inv.devices[2].smmu_bound, "missing iommus must flag ADR-82-D7");

        let rendered = render_dtb_inventory(&inv);
        assert!(rendered.contains("qcom-adreno512-bridge"));
        assert!(rendered.contains("adr82-d7-nosmmu"));
    }

    #[test]
    fn rejects_overlapping_mmio_windows() {
        let Some(dtb) = compile_dts(
            r#"/dts-v1/;
/ {
    #address-cells = <0x02>;
    #size-cells = <0x02>;
    uart@9000000 {
        compatible = "arm,pl011";
        reg = <0x00 0x09000000 0x00 0x2000>;
    };
    virtio@9001000 {
        compatible = "virtio,mmio";
        reg = <0x00 0x09001000 0x00 0x1000>;
    };
};
"#,
        ) else {
            return;
        };

        assert_eq!(
            enumerate_dtb(&dtb),
            Err(DtbScanError::MmioOverlap {
                a_base: 0x0900_0000,
                b_base: 0x0900_1000
            })
        );
    }

    // ---- 对拍存活分诊补钉（2026-12-09）：手搭 FDT 钉恰等边界 ----
    //
    // 上面两条测试靠宿主 `dtc` 编译 DTS；没有 `dtc` 的机器上它们静默跳过。下面的边界用手搭的
    // blob（大端、规范布局：40 字节头 + 结构块 + 字符串块），不依赖宿主工具。期望值手算。

    /// 手搭 FDT。
    struct Fdt {
        structure: Vec<u8>,
        strings: Vec<u8>,
    }

    impl Fdt {
        fn new() -> Self {
            Fdt { structure: Vec::new(), strings: Vec::new() }
        }
        fn u32(&mut self, v: u32) {
            self.structure.extend_from_slice(&v.to_be_bytes());
        }
        fn pad(&mut self) {
            while self.structure.len() % 4 != 0 {
                self.structure.push(0);
            }
        }
        fn begin(&mut self, name: &str) {
            self.u32(FDT_BEGIN_NODE);
            self.structure.extend_from_slice(name.as_bytes());
            self.structure.push(0);
            self.pad();
        }
        fn end_node(&mut self) {
            self.u32(FDT_END_NODE);
        }
        fn prop(&mut self, name: &str, val: &[u8]) {
            self.u32(FDT_PROP);
            self.u32(val.len() as u32);
            self.u32(self.strings.len() as u32);
            self.strings.extend_from_slice(name.as_bytes());
            self.strings.push(0);
            self.structure.extend_from_slice(val);
            self.pad();
        }
        fn cells(&mut self, name: &str, v: u32) {
            self.prop(name, &v.to_be_bytes());
        }
        /// 两格地址 + 两格大小的 `reg`（`#address-cells = <2>`、`#size-cells = <2>`）。
        fn reg(&mut self, base: u64, size: u64) {
            let mut v = base.to_be_bytes().to_vec();
            v.extend_from_slice(&size.to_be_bytes());
            self.prop("reg", &v);
        }
        fn interrupts(&mut self, values: &[u32]) {
            let mut v = Vec::with_capacity(values.len() * 4);
            for value in values {
                v.extend_from_slice(&value.to_be_bytes());
            }
            self.prop("interrupts", &v);
        }
        fn iommus(&mut self) {
            self.prop("iommus", &0x01u32.to_be_bytes());
        }
        /// 根节点：格数 2/2。
        fn root(&mut self) {
            self.begin("");
            self.cells("#address-cells", 2);
            self.cells("#size-cells", 2);
        }
        /// 一个在驱动表里的设备节点。
        fn dev(&mut self, name: &str, compatible: &str, base: u64, size: u64) {
            self.begin(name);
            let mut c = compatible.as_bytes().to_vec();
            c.push(0);
            self.prop("compatible", &c);
            self.reg(base, size);
            self.end_node();
        }
        /// `reg` 带几段的设备节点：每段按给定的格数写「地址 + 大小」。
        fn dev_multi(
            &mut self,
            name: &str,
            compatible: &str,
            addr_cells: u32,
            size_cells: u32,
            windows: &[(u64, u64)],
        ) {
            self.begin(name);
            let mut c = compatible.as_bytes().to_vec();
            c.push(0);
            self.prop("compatible", &c);
            let mut v = Vec::new();
            for (base, size) in windows {
                match addr_cells {
                    2 => v.extend_from_slice(&base.to_be_bytes()),
                    _ => v.extend_from_slice(&(*base as u32).to_be_bytes()),
                }
                match size_cells {
                    2 => v.extend_from_slice(&size.to_be_bytes()),
                    _ => v.extend_from_slice(&(*size as u32).to_be_bytes()),
                }
            }
            self.prop("reg", &v);
            self.end_node();
        }
        fn finish(mut self) -> Vec<u8> {
            self.u32(FDT_END);
            let mut out = vec![0u8; FDT_HEADER_LEN];
            out.extend_from_slice(&self.structure);
            let off_strings = out.len() as u32;
            out.extend_from_slice(&self.strings);
            let total = out.len() as u32;
            out[0..4].copy_from_slice(&FDT_MAGIC.to_be_bytes());
            out[4..8].copy_from_slice(&total.to_be_bytes());
            out[8..12].copy_from_slice(&(FDT_HEADER_LEN as u32).to_be_bytes());
            out[12..16].copy_from_slice(&off_strings.to_be_bytes());
            out
        }
    }

    /// 相邻的 MMIO 窗不撞：前窗的尾恰是后窗的头。真机设备在总线上就是肩并肩排的——
    /// 把相邻当重叠，真 DTB 一台设备都绑不上。
    #[test]
    fn adjacent_mmio_windows_do_not_collide() {
        let mut f = Fdt::new();
        f.root();
        f.dev("virtio@9001000", "virtio,mmio", 0x0900_1000, 0x1000);
        f.dev("uart@9000000", "arm,pl011", 0x0900_0000, 0x1000); // 先声明后窗、再声明前窗
        f.dev("uart@9002000", "arm,pl011", 0x0900_2000, 0x2000);
        f.dev("uart@9004000", "arm,pl011", 0x0900_4000, 0); // 零长窗不占账
        f.dev("virtio@9004000", "virtio,mmio", 0x0900_4000, 0x1000);
        f.end_node();
        let inv = enumerate_dtb(&f.finish()).expect("相邻不撞");
        let mmio: Vec<MmioRegion> = inv.devices.iter().map(|d| d.mmio).collect();
        assert_eq!(
            mmio,
            [
                MmioRegion { base: 0x0900_1000, size: 0x1000 },
                MmioRegion { base: 0x0900_0000, size: 0x1000 },
                MmioRegion { base: 0x0900_2000, size: 0x2000 },
                MmioRegion { base: 0x0900_4000, size: 0 },
                MmioRegion { base: 0x0900_4000, size: 0x1000 },
            ]
        );
        // 真重叠仍拒：前窗只比「贴到后窗的头」多出 1 字节也算。
        let mut f = Fdt::new();
        f.root();
        f.dev("uart@9000000", "arm,pl011", 0x0900_0000, 0x1001);
        f.dev("virtio@9001000", "virtio,mmio", 0x0900_1000, 0x1000);
        f.end_node();
        assert_eq!(
            enumerate_dtb(&f.finish()),
            Err(DtbScanError::MmioOverlap { a_base: 0x0900_0000, b_base: 0x0900_1000 })
        );
    }

    /// 头声称的长度越过切片：报畸形，不是切片越界 panic。总长小于头长、魔数不对同理。
    #[test]
    fn blob_shorter_than_its_header_claims_is_malformed_not_a_panic() {
        let mut f = Fdt::new();
        f.root();
        f.dev("uart@9000000", "arm,pl011", 0x0900_0000, 0x2000);
        f.end_node();
        let good = f.finish();
        assert_eq!(enumerate_dtb(&good).unwrap().devices.len(), 1);
        // 头里的总长比切片大 4 字节。
        let mut lying = good.clone();
        lying[4..8].copy_from_slice(&((good.len() + 4) as u32).to_be_bytes());
        assert_eq!(enumerate_dtb(&lying), Err(DtbScanError::MalformedDtb));
        // 切片被截到只剩头：同理。
        assert_eq!(enumerate_dtb(&good[..FDT_HEADER_LEN]), Err(DtbScanError::MalformedDtb));
        // 总长小于头长。
        let mut tiny = good.clone();
        tiny[4..8].copy_from_slice(&36u32.to_be_bytes());
        assert_eq!(enumerate_dtb(&tiny), Err(DtbScanError::MalformedDtb));
        // 魔数不对。
        let mut magic = good.clone();
        magic[0..4].copy_from_slice(&0xD00D_FEEDu32.swap_bytes().to_be_bytes());
        assert_eq!(enumerate_dtb(&magic), Err(DtbScanError::MalformedDtb));
    }

    /// 嵌套帽：12 层合法，第 13 层拒。（最里层放一个无关心的属性——字符串块为空且贴在
    /// 末尾的退化 DTB 是另一回事，这里不碰它。）
    #[test]
    fn nesting_cap_is_twelve_levels() {
        let mut f = Fdt::new();
        for _ in 0..11 {
            f.begin("");
        }
        f.begin("");
        f.prop("model", b"x\0");
        for _ in 0..12 {
            f.end_node();
        }
        assert!(enumerate_dtb(&f.finish()).is_ok(), "12 层合法");
        // 第 13 层：最里层同样带着那个属性，拒的原因只能是深度。
        let mut f = Fdt::new();
        for _ in 0..12 {
            f.begin("");
        }
        f.begin("");
        f.prop("model", b"x\0");
        for _ in 0..13 {
            f.end_node();
        }
        assert_eq!(enumerate_dtb(&f.finish()), Err(DtbScanError::MalformedDtb), "第 13 层拒");
    }

    /// 格数只认 1 和 2，但只对绑得上驱动的设备算数：I2C、SPI 一类总线按规范写
    /// `#size-cells = <0>`，与驱动表无关，不能让它们把整棵树判成畸形（真机 DTB 上是常态）。
    /// 设备自己继承到的格数不是 1 或 2 才是畸形——解不出 `reg`。合法组合按节点自己的格数
    /// 覆写祖先的。
    #[test]
    fn cell_counts_are_checked_only_where_they_are_used() {
        for (name, v) in [("#address-cells", 0u32), ("#address-cells", 3), ("#size-cells", 0), ("#size-cells", 3)] {
            let mut f = Fdt::new();
            f.root();
            f.begin("i2c@c1b0000");
            f.cells("#address-cells", 1);
            f.cells(name, v);
            f.prop("compatible", b"qcom,i2c-qup\0");
            f.end_node();
            f.dev("serial@c1f0000", "qcom,qup-uart", 0x0c1f_0000, 0x1000);
            f.end_node();
            let inv = enumerate_dtb(&f.finish()).expect("无关节点的格数不该连坐");
            assert_eq!(inv.devices.len(), 1, "{name} = {v}");
            assert_eq!(inv.devices[0].mmio, MmioRegion { base: 0x0c1f_0000, size: 0x1000 });
        }
        for (name, v) in [("#address-cells", 0u32), ("#address-cells", 3), ("#size-cells", 0), ("#size-cells", 3)] {
            let mut f = Fdt::new();
            f.begin("");
            f.cells("#address-cells", 2);
            f.cells("#size-cells", 2);
            f.cells(name, v); // 根上后写的胜出，设备继承到的就是这个
            f.dev("serial@c1b0000", "qcom,qup-uart", 0x0c1b_0000, 0x1000);
            f.end_node();
            assert_eq!(enumerate_dtb(&f.finish()), Err(DtbScanError::MalformedDtb), "设备继承到 {name} = {v}");
        }
        // 离谱的格数（两格写法的 2^62，地址、大小各一例）：先查值域再乘 4，不溢出。
        for name in ["#address-cells", "#size-cells"] {
            let mut f = Fdt::new();
            f.begin("");
            f.prop(name, &0x4000_0000_0000_0000u64.to_be_bytes());
            f.dev("serial@c1b0000", "qcom,qup-uart", 0x0c1b_0000, 0x1000);
            f.end_node();
            assert_eq!(enumerate_dtb(&f.finish()), Err(DtbScanError::MalformedDtb), "{name} = 2^62");
        }
        // 子节点覆写：总线下一格地址、一格大小；`reg` = 地址 u32 + 大小 u32。
        let mut f = Fdt::new();
        f.begin("");
        f.cells("#address-cells", 1);
        f.cells("#size-cells", 1);
        f.begin("bus");
        f.cells("#address-cells", 2);
        f.begin("serial@c1b0000");
        let mut v = 0x0c1b_0000u64.to_be_bytes().to_vec();
        v.extend_from_slice(&0x1000u32.to_be_bytes());
        f.prop("compatible", b"qcom,qup-uart\0");
        f.prop("reg", &v);
        f.end_node();
        f.end_node();
        f.end_node();
        let inv = enumerate_dtb(&f.finish()).unwrap();
        assert_eq!(inv.devices.len(), 1);
        assert_eq!(inv.devices[0].mmio, MmioRegion { base: 0x0c1b_0000, size: 0x1000 }, "大小沿用父节点的 1 格");
    }

    /// `reg` 的长度必须是「地址格数 + 大小格数」的整倍数：多一格、少一格都畸形。
    #[test]
    fn reg_length_must_be_a_whole_number_of_cell_tuples() {
        let mut f = Fdt::new();
        f.root();
        f.begin("serial@c1b0000");
        f.prop("compatible", b"qcom,qup-uart\0");
        f.prop("reg", &[0, 0, 0, 0, 0x0c, 0x1b, 0, 0, 0, 0, 0, 0, 0, 0x10, 0, 0, 0, 0, 0, 0x5c]);
        f.end_node();
        f.end_node();
        assert_eq!(enumerate_dtb(&f.finish()), Err(DtbScanError::MalformedDtb), "20 字节：多一格");
        let mut f = Fdt::new();
        f.root();
        f.begin("serial@c1b0000");
        f.prop("compatible", b"qcom,qup-uart\0");
        f.prop("reg", &[0, 0, 0, 0, 0x0c, 0x1b, 0, 0, 0, 0, 0x10]);
        f.end_node();
        f.end_node();
        assert_eq!(enumerate_dtb(&f.finish()), Err(DtbScanError::MalformedDtb), "12 字节：少一格");
    }

    /// `reg` 可带多个元组（规范：任意多对「地址 + 长度」），设备就有几个 MMIO 窗，每一个
    /// 都进账本。真机上多段寄存器的控制器常这么写（高通的 SDHCI、DWC3 一类）。只登第一段
    /// 的话，别台设备的窗压在后几段上判定看不见——「硬拦截任何重叠 MMIO 窗」就有漏网。
    /// 窗按左闭右开算：[0xc0b4000, 0xc0b5000) 与 UART 的 [0xc0b5000, 0xc0b6000) 不相交，
    /// 所以第二段长 0x1001 才相交、长 0x1000 只是相邻。
    #[test]
    fn every_reg_tuple_is_ledgered_against_overlaps() {
        // 第二段伸进另一台设备的窗：谁先声明都拒，报的是相交的那一对（a = 先入账的）。
        for (uart_first, want) in [
            (false, DtbScanError::MmioOverlap { a_base: 0x0c0b_4000, b_base: 0x0c0b_5000 }),
            (true, DtbScanError::MmioOverlap { a_base: 0x0c0b_5000, b_base: 0x0c0b_4000 }),
        ] {
            let mut f = Fdt::new();
            f.root();
            if uart_first {
                f.dev("uart@c0b5000", "arm,pl011", 0x0c0b_5000, 0x1000);
            }
            f.dev_multi(
                "sdhci@c0b0000",
                "qcom,sdhci-msm",
                2,
                2,
                &[(0x0c0b_0000, 0x2000), (0x0c0b_4000, 0x1001)],
            );
            if !uart_first {
                f.dev("uart@c0b5000", "arm,pl011", 0x0c0b_5000, 0x1000);
            }
            f.end_node();
            assert_eq!(enumerate_dtb(&f.finish()), Err(want), "UART 先声明 = {uart_first}");
        }
        // 只差 1 字节：第二段恰好贴到 UART 的头，不相交。
        let mut f = Fdt::new();
        f.root();
        f.dev_multi(
            "sdhci@c0b0000",
            "qcom,sdhci-msm",
            2,
            2,
            &[(0x0c0b_0000, 0x2000), (0x0c0b_4000, 0x1000)],
        );
        f.dev("uart@c0b5000", "arm,pl011", 0x0c0b_5000, 0x1000);
        f.end_node();
        assert_eq!(
            enumerate_dtb(&f.finish()).expect("第二段与 UART 只是相邻").devices.len(),
            2
        );
        // 别台设备的窗整个落在后一段里：也拒。
        let mut f = Fdt::new();
        f.root();
        f.dev("uart@c0b4800", "arm,pl011", 0x0c0b_4800, 0x10);
        f.dev_multi(
            "sdhci@c0b0000",
            "qcom,sdhci-msm",
            2,
            2,
            &[(0x0c0b_0000, 0x2000), (0x0c0b_4000, 0x1000)],
        );
        f.end_node();
        assert_eq!(
            enumerate_dtb(&f.finish()),
            Err(DtbScanError::MmioOverlap { a_base: 0x0c0b_4800, b_base: 0x0c0b_4000 })
        );
        // 第三段同样算数。
        let mut f = Fdt::new();
        f.root();
        f.dev("uart@c0c00000", "arm,pl011", 0x0c0c_0000, 0x100);
        f.dev_multi(
            "sdhci@c0b0000",
            "qcom,sdhci-msm",
            2,
            2,
            &[(0x0c0b_0000, 0x2000), (0x0c0b_4000, 0x1000), (0x0c0c_0000, 0x100)],
        );
        f.end_node();
        assert_eq!(
            enumerate_dtb(&f.finish()),
            Err(DtbScanError::MmioOverlap { a_base: 0x0c0c_0000, b_base: 0x0c0c_0000 })
        );
        // 自己的两段相交：同样拒——同一台设备的窗在账本里没有豁免。
        let mut f = Fdt::new();
        f.root();
        f.dev_multi(
            "sdhci@c0b0000",
            "qcom,sdhci-msm",
            2,
            2,
            &[(0x0c0b_0000, 0x2000), (0x0c0b_1000, 0x1000)],
        );
        f.end_node();
        assert_eq!(
            enumerate_dtb(&f.finish()),
            Err(DtbScanError::MmioOverlap { a_base: 0x0c0b_0000, b_base: 0x0c0b_1000 })
        );
        // 后段的基址 + 长度溢出 u64：畸形，与第一段溢出同罚。
        let mut f = Fdt::new();
        f.root();
        f.dev_multi(
            "sdhci@c0b0000",
            "qcom,sdhci-msm",
            2,
            2,
            &[(0x0c0b_0000, 0x2000), (u64::MAX - 0x10, 0x20)],
        );
        f.end_node();
        assert_eq!(enumerate_dtb(&f.finish()), Err(DtbScanError::MalformedDtb));
    }

    /// 记录如实带全每一段：第一段是 `mmio`，其余按设备树里的顺序在 `mmio_extra`；清单上
    /// 余段印成 `,+基址+长度`。格数不对称（两格地址一格大小、一格地址两格大小）时步长
    /// 照样是「地址宽度 + 大小宽度」。
    #[test]
    fn every_reg_tuple_is_recorded() {
        let mut f = Fdt::new();
        f.root();
        f.dev_multi(
            "sdhci@c0b0000",
            "qcom,sdhci-msm",
            2,
            2,
            &[(0x0c0b_0000, 0x2000), (0x0c0b_2000, 0x400), (0x0c1b_0000, 0x100)],
        );
        f.dev("uart@c0b2400", "arm,pl011", 0x0c0b_2400, 0x100); // 紧贴第二段的尾
        f.end_node();
        let inv = enumerate_dtb(&f.finish()).expect("几段互不相交");
        assert_eq!(inv.devices.len(), 2);
        assert_eq!(inv.devices[0].mmio, MmioRegion { base: 0x0c0b_0000, size: 0x2000 });
        assert_eq!(
            inv.devices[0].mmio_extra,
            [
                MmioRegion { base: 0x0c0b_2000, size: 0x400 },
                MmioRegion { base: 0x0c1b_0000, size: 0x100 },
            ]
        );
        assert_eq!(inv.devices[0].driver_slot, "qcom-sdhci");
        assert!(inv.devices[1].mmio_extra.is_empty(), "只有一段的设备没有余段");
        let rendered = render_dtb_inventory(&inv);
        assert!(
            rendered.contains("mmio=0xc0b0000+0x2000,+0xc0b2000+0x400,+0xc1b0000+0x100 iso="),
            "{rendered}"
        );
        assert!(rendered.contains("mmio=0xc0b2400+0x100 iso="), "{rendered}");
        // 格数不对称：每段 12 字节，两段照样各解各的。
        for (ac, sc) in [(2u32, 1u32), (1, 2)] {
            let mut f = Fdt::new();
            f.begin("");
            f.cells("#address-cells", ac);
            f.cells("#size-cells", sc);
            f.dev_multi(
                "sdhci@c0b0000",
                "qcom,sdhci-msm",
                ac,
                sc,
                &[(0x0c0b_0000, 0x2000), (0x0c0b_4000, 0x1000)],
            );
            f.end_node();
            let inv = enumerate_dtb(&f.finish()).expect("不对称格数的两段");
            assert_eq!(
                inv.devices[0].mmio,
                MmioRegion { base: 0x0c0b_0000, size: 0x2000 },
                "{ac}/{sc}"
            );
            assert_eq!(
                inv.devices[0].mmio_extra,
                [MmioRegion { base: 0x0c0b_4000, size: 0x1000 }],
                "{ac}/{sc}"
            );
        }
        // 零长的后段不占账（别台设备可以占同一基址），记录里照列。
        let mut f = Fdt::new();
        f.root();
        f.dev_multi(
            "sdhci@c0b0000",
            "qcom,sdhci-msm",
            2,
            2,
            &[(0x0c0b_0000, 0x2000), (0x0c0b_4000, 0)],
        );
        f.dev("uart@c0b4000", "arm,pl011", 0x0c0b_4000, 0x1000);
        f.end_node();
        let inv = enumerate_dtb(&f.finish()).expect("零长后段不占账");
        assert_eq!(
            inv.devices[0].mmio_extra,
            [MmioRegion { base: 0x0c0b_4000, size: 0 }]
        );
        assert_eq!(inv.devices[1].mmio, MmioRegion { base: 0x0c0b_4000, size: 0x1000 });
    }

    fn qcom_plan_fixture() -> Vec<u8> {
        let mut f = Fdt::new();
        f.root();
        f.begin("serial@c1b0000");
        f.prop("compatible", b"qcom,msm-uartdm\0");
        f.reg(0x0c1b_0000, 0x1000);
        f.interrupts(&[0, 33, 4]);
        f.end_node();
        f.begin("ufs@1d84000");
        f.prop("compatible", b"qcom,ufshc\0");
        f.reg(0x01d8_4000, 0x1000);
        f.interrupts(&[0, 111, 4]);
        f.iommus();
        f.end_node();
        f.begin("mdp@c900000");
        f.prop("compatible", b"qcom,mdss-mdp\0");
        f.reg(0x0c90_0000, 0x80000);
        f.interrupts(&[0, 55, 4]);
        f.end_node();
        f.end_node();
        f.finish()
    }

    #[test]
    fn qcom_aliases_irq_slots_and_resource_plan_are_deterministic() {
        let dtb = qcom_plan_fixture();
        let inv = enumerate_dtb(&dtb).expect("qcom fixture");
        assert_eq!(inv.devices.len(), 3);
        assert_eq!((inv.devices[0].slot, inv.devices[0].compatible, inv.devices[0].irq),
                   (0, "qcom,msm-uartdm", Some(33)));
        assert_eq!((inv.devices[1].slot, inv.devices[1].driver_slot, inv.devices[1].irq),
                   (1, "qcom-ufshc", Some(111)));
        assert_eq!((inv.devices[2].slot, inv.devices[2].compatible, inv.devices[2].irq),
                   (2, "qcom,mdss-mdp", Some(55)));
        assert_eq!(inv.devices[1].mmio_extra.len(), 0);
        assert!(inv.devices[1].smmu_bound);
        assert!(!inv.devices[2].smmu_bound);

        let source = HostFixtureDtbSource::new(&dtb);
        let (board, plan) = enumerate_and_plan(
            BoardKind::QcomSdm660,
            Some(&source),
            None,
            0,
            0,
        )
        .expect("host fixture route");
        assert_eq!(board.source, DtbSourceKind::HostFixture);
        assert_eq!(plan.state, PlanState::Degraded);
        assert_eq!(plan.markers, vec![PlanMarker::D7]);
        assert!(plan.base_ready, "Vendor HAL 缺席不影响基础就绪");
        assert!(!plan.stage5_allowed);
        assert!(!plan.l4_allowed);
        assert_eq!(plan.entries[0].absent_policy, AbsentPolicy::BaseReadinessUnaffected);
        assert_eq!(plan.entries[2].absent_policy, AbsentPolicy::VendorHalOptional);
        assert!(plan.entries[2].bridge_cage);
        let rendered_a = render_resource_plan(&plan);
        let rendered_b = render_resource_plan(&plan);
        assert_eq!(rendered_a, rendered_b, "ResourcePlan rendering must be byte-identical");
        assert!(rendered_a.contains("state=DEGRADED marker=D7"));
        assert!(rendered_a.contains("stage5=blocked l4=blocked"));
        assert!(rendered_a.contains("irq=33") && rendered_a.contains("irq=111") && rendered_a.contains("irq=55"));
        assert!(rendered_a.contains("grants=OBSERVATION_ONLY"));
    }

    #[test]
    fn qcom_requires_runtime_dtb_and_qemu_explicitly_falls_back_to_virtio() {
        assert_eq!(
            enumerate_board(BoardKind::QcomSdm660, None, None),
            Err(BoardScanError::MissingRuntimeDtb)
        );

        struct Bus {
            slots: [SlotRegs; crate::MMIO_SLOTS],
        }
        impl Bus {
            fn new() -> Self {
                Self { slots: [SLOT_EMPTY; crate::MMIO_SLOTS] }
            }
        }
        impl crate::SlotReader for Bus {
            fn read_slot(&mut self, slot: usize) -> SlotRegs {
                self.slots[slot]
            }
        }
        let mut bus = Bus::new();
        bus.slots[7] = SlotRegs {
            magic: VIRTIO_MAGIC,
            version: VIRTIO_VERSION_MODERN,
            device_id: crate::DEVICE_ID_BLOCK,
            vendor_id: 0x554d_4551,
        };
        let inventory = enumerate_board(BoardKind::QemuVirt, None, Some(&mut bus)).expect("virtio fallback");
        assert_eq!(inventory.source, DtbSourceKind::VirtioFallback);
        assert!(inventory.dtb.is_none());
        let plan = resource_plan(&inventory, 0x0a00_0000, 0x200).expect("virtio plan");
        assert_eq!(plan.source, DtbSourceKind::VirtioFallback);
        assert_eq!(plan.entries[0].slot, 7);
        assert_eq!(plan.entries[0].mmio[0], MmioRegion { base: 0x0a00_0e00, size: 0x200 });
        assert_eq!(plan.state, PlanState::Ready);
    }

    #[test]
    fn malformed_runtime_dtb_is_hard_reject() {
        let source = HostFixtureDtbSource::new(&[0u8; 40]);
        assert!(matches!(
            enumerate_board(BoardKind::QcomSdm660, Some(&source), None),
            Err(BoardScanError::Dtb(DtbScanError::MalformedDtb))
        ));
    }
}
