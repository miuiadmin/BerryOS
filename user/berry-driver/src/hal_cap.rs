//! `berry-driver::hal_cap` —— DeviceCap 三铸件（MMIO 窗 + 中断 + BTI/SMMU）与 Vendor HAL 隔离门控。
//!
//! 对齐十维整顿方向 3（骁龙 660+ 真机驱动与 Vendor HAL 桥接隔离）、方向 10（结构性无未授权句柄）
//! 及硬裁决 #1：
//! - 任何外置 DMA Vendor HAL 在 Stage 5 / `L4_SUPPORTED`（`strict_smmu = true`）下必须携带已绑定
//!   的硬件 SMMU domain（`smmu_domain_id = Some(id)`），否则硬拒 `SmmuRequiredForExternalDma`；
//! - Stage 0–3 早期 Bring-up 显式标注 `IsolationMode::BringupNoSmmuDisclosure`，允许无 DMA
//!   单向控制面或有边界披露的试跑；
//! - 零 `unsafe`、零全局状态、纯能力几何校验，供 `devmgr` 与驱动桥接层共享。

/// 设备能力物理页粒度（4 KiB）。
pub const CAP_PAGE_SIZE: u64 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HalCapError {
    /// MMIO 基址或长度未按 4 KiB 页对齐或长度为 0。
    UnalignedMmioWindow,
    /// MMIO 区间发生地址溢出。
    MmioOverflow,
    /// 声明需要 DMA，但未授予 BTI 能力或 IOVA 上限为 0。
    MissingBtiForDma,
    /// Stage 5 / L4_SUPPORTED 严格模式下外置 DMA 缺少硬件 SMMU domain 隔离。
    SmmuRequiredForExternalDma,
    /// Vendor HAL 进程试图越权申请核态/全局特权域（非隔离域）。
    PrivilegedDomainDenied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsolationMode {
    /// 纯软件/无外部 DMA 的标准用户态驱动服务。
    NoDmaUserDriver,
    /// Stage 0–3 早期真机 Bring-up（`ADR-82-D7` 显式披露无 SMMU）。
    BringupNoSmmuDisclosure,
    /// Stage 5 / L4_SUPPORTED 硬件强制 SMMU IOVA 域隔离。
    SmmuDomainEnforced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MmioCap {
    pub phys_base: u64,
    pub len_bytes: u64,
    pub read_only: bool,
}

impl MmioCap {
    pub fn validate(&self) -> Result<(), HalCapError> {
        if self.len_bytes == 0
            || (self.phys_base & (CAP_PAGE_SIZE - 1)) != 0
            || (self.len_bytes & (CAP_PAGE_SIZE - 1)) != 0
        {
            return Err(HalCapError::UnalignedMmioWindow);
        }
        if self.phys_base.checked_add(self.len_bytes).is_none() {
            return Err(HalCapError::MmioOverflow);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IrqCap {
    pub irq_num: u32,
    pub level_triggered: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DmaBtiCap {
    pub smmu_domain_id: Option<u32>,
    pub max_iova_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceCapBundle {
    pub mmio: MmioCap,
    pub irq: Option<IrqCap>,
    pub bti: Option<DmaBtiCap>,
    pub requires_dma: bool,
    pub isolation: IsolationMode,
}

impl DeviceCapBundle {
    /// 校验设备三铸件能力包是否符合隔离与硬裁决边界。
    ///
    /// - `strict_smmu = true`（Stage 5 / `L4_SUPPORTED` 生产门）：一旦 `requires_dma` 为真，
    ///   必须具备 `IsolationMode::SmmuDomainEnforced` 且 `bti.smmu_domain_id.is_some()`。
    pub fn validate(&self, strict_smmu: bool) -> Result<(), HalCapError> {
        self.mmio.validate()?;
        if !self.requires_dma {
            return Ok(());
        }
        let bti = self.bti.ok_or(HalCapError::MissingBtiForDma)?;
        if bti.max_iova_bytes == 0 {
            return Err(HalCapError::MissingBtiForDma);
        }
        match self.isolation {
            IsolationMode::NoDmaUserDriver => Err(HalCapError::PrivilegedDomainDenied),
            IsolationMode::BringupNoSmmuDisclosure => {
                if strict_smmu {
                    Err(HalCapError::SmmuRequiredForExternalDma)
                } else {
                    Ok(())
                }
            }
            IsolationMode::SmmuDomainEnforced => {
                if bti.smmu_domain_id.is_some() {
                    Ok(())
                } else {
                    Err(HalCapError::SmmuRequiredForExternalDma)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_mmio() -> MmioCap {
        MmioCap {
            phys_base: 0x0500_0000,
            len_bytes: 0x4000,
            read_only: false,
        }
    }

    #[test]
    fn mmio_alignment_and_overflow_gates() {
        assert_eq!(sample_mmio().validate(), Ok(()));
        assert_eq!(
            MmioCap { phys_base: 0x1001, len_bytes: 4096, read_only: false }.validate(),
            Err(HalCapError::UnalignedMmioWindow)
        );
        assert_eq!(
            MmioCap { phys_base: 0x1000, len_bytes: 0, read_only: true }.validate(),
            Err(HalCapError::UnalignedMmioWindow)
        );
        assert_eq!(
            MmioCap { phys_base: u64::MAX - 4095, len_bytes: 8192, read_only: true }.validate(),
            Err(HalCapError::MmioOverflow)
        );
    }

    #[test]
    fn vendor_hal_dma_requires_smmu_under_strict_l4() {
        let bringup = DeviceCapBundle {
            mmio: sample_mmio(),
            irq: Some(IrqCap { irq_num: 332, level_triggered: true }),
            bti: Some(DmaBtiCap { smmu_domain_id: None, max_iova_bytes: 16 * 1024 * 1024 }),
            requires_dma: true,
            isolation: IsolationMode::BringupNoSmmuDisclosure,
        };
        assert_eq!(bringup.validate(false), Ok(()));
        assert_eq!(bringup.validate(true), Err(HalCapError::SmmuRequiredForExternalDma));

        let smmu_ok = DeviceCapBundle {
            isolation: IsolationMode::SmmuDomainEnforced,
            bti: Some(DmaBtiCap { smmu_domain_id: Some(7), max_iova_bytes: 64 * 1024 * 1024 }),
            ..bringup
        };
        assert_eq!(smmu_ok.validate(true), Ok(()));
    }

    #[test]
    fn no_dma_driver_and_missing_bti_boundaries() {
        let no_dma = DeviceCapBundle {
            mmio: sample_mmio(),
            irq: None,
            bti: None,
            requires_dma: false,
            isolation: IsolationMode::NoDmaUserDriver,
        };
        assert_eq!(no_dma.validate(true), Ok(()));

        let missing_bti = DeviceCapBundle { requires_dma: true, ..no_dma };
        assert_eq!(missing_bti.validate(false), Err(HalCapError::MissingBtiForDma));
    }

    /// 对拍存活分诊补钉：页对齐判据的掩码是「页长减一」——恰一页、三页、五页（位 12 时有时无）
    /// 都合法；离整页差一字节都拒。期望值手算。
    #[test]
    fn mmio_length_mask_admits_every_whole_number_of_pages() {
        for pages in [1u64, 2, 3, 5, 4097] {
            let cap = MmioCap { phys_base: 0x0500_0000, len_bytes: pages * CAP_PAGE_SIZE, read_only: false };
            assert_eq!(cap.validate(), Ok(()), "{pages} 页");
        }
        for len in [CAP_PAGE_SIZE - 1, CAP_PAGE_SIZE + 1, 3 * CAP_PAGE_SIZE - 1, 3 * CAP_PAGE_SIZE + 1] {
            let cap = MmioCap { phys_base: 0x0500_0000, len_bytes: len, read_only: false };
            assert_eq!(cap.validate(), Err(HalCapError::UnalignedMmioWindow), "长度 {len:#x}");
        }
        // 基址同理：低 12 位里有任何一位都不行。
        for base in [0x0500_0001u64, 0x0500_0800, 0x0500_0FFF] {
            let cap = MmioCap { phys_base: base, len_bytes: CAP_PAGE_SIZE, read_only: false };
            assert_eq!(cap.validate(), Err(HalCapError::UnalignedMmioWindow), "基址 {base:#x}");
        }
    }
}
