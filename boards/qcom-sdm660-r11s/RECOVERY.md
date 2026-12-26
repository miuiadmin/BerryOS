# OPPO R11s (`qcom-sdm660-r11s`) Stage 0–5 救砖回滚与真机 Bring-up 手册

Status: active — 2026-12-13
Board: `qcom-sdm660-r11s` (`tools/boards/qcom-sdm660-r11s.toml`)
Support Level: `L1_ASSEMBLABLE`（尚未实机刷写，严格禁止跳级宣告）

### 先核对声明，不把可装配当成已启动

```sh
python3 tools/board_check.py tools/boards/qcom-sdm660-r11s.toml --product-manifest products/qcom-sdm660-r11s-phone/product.toml --local-inputs products/qcom-sdm660-r11s-phone/local-inputs.toml
```

此检查仅冻结本仓两份文件的 SHA-256 和配对关系。产品内核摘要和可选 ADSP 固件摘要仍是全零占位；没有已验证的四仓发行锁、实际恢复记录或本板启动证据。以下各阶段都是准入条件，不是测试报告。

## 1. Stage 0：先救砖、后刷机（强制准入门）

在任何自定义 `boot.img` 刷写前，必须按顺序完成以下全部动作并留存日志：

1. **记录设备基线**：
   - 主板修订号（`r11s-pvt` 等）与出厂 ColorOS /基带版本号；
   - 通过 `fastboot getvar all` 采集分区表、引导槽与当前内核命令行。
2. **全量备份原厂关键分区**：
   - 必须备份 `boot`、`recovery`、`dtbo`、`modem`、`persist`、`efs1`、`efs2`；
   - 对每份备份镜像计算 `sha256sum` 并写入离线恢复归档（严禁只备 `boot`）。
3. **验证至少一次原厂回滚演练**：
   - 方法 A（首选）：`fastboot flash boot stock-boot.img && fastboot reboot` 验证可完整回到原厂系统；
   - 方法 B（兜底救砖）：短接主板 EDL 9008 测试点进入 Qualcomm HS-USB QDLoader 9008，用 Firehose / `edl` 工具验证 `boot` 分区可写回并正常冷启。

## 2. Stage 1：无串口 / 焊点串口早启可观测（host/design-only 预备）

> **证据边界（2026-12-26）**：下列 DTB parser、no-map 扣减和 UARTDM/GIC 选择
> 目前只有 host/design 夹具与源码接线证据；未取得 R11s Android ABL 冷启动串口或
> ramoops 日志前，不能把它们记作 Stage 0/1 runtime evidence，板级支持等级仍为
> `L1_ASSEMBLABLE`。

- **引导入口**：`android-aboot-img`（`entry_abi = "linux-arm64-image-fdt"`，`x0 = runtime FDT PA`，`entry_el = "el1"`）。
- **串口与黑匣子**：
  - 主板测试点焊出 `qcom-uartdm`（`115200 8N1`）或使用 `ramoops` 环形黑匣子（`soc/qcom-sdm660` `RamoopsRing`，跨热重启回读）。
- **内存与禁映校验**：
   - 设计目标（host/design-only）：运行时通过 `dtbface::parse_dram_regions`、`parse_nomap_regions` 与 `subtract_nomap` 精确扣减 QHEE/TZ/Hyp 与 MPSS/ADSP/CDSP/Venus PIL 的 `/reserved-memory` `no-map` 保留区；真机扣减表仍待 Stage 1 日志；
  - 缓存维护严格遵循非一致性 DMA 规范（`dma_coherent = false`，`cache_line_bytes = 64`）。

## 3. Stage 2–4：核态外设、存储与显示梯次

1. **Stage 2**：GICv3（`v3`）+ 19.2 MHz 通用定时器 IRQ + 只读运行时 DTB VMO 交付 `devmgr v2` + 无头纯命令行 Shell（`bsh`）串口交互。
2. **Stage 3**：PSCI `smc` 拉起 8 核 big.LITTLE（`4+4`）与 SGI 往返、eMMC/UFS 持久写重启验证、USB DWC3 网络闭环。
3. **Stage 4**：MDSS/MIPI-DSI 面板点亮（`360vp` / `60 Hz`）、真实触控 IRQ 与息屏零周期轮询停帧。

## 4. Stage 5：Vendor HAL 隔离与固件锁定

- Adreno 512（`qcom,adreno-512`）、Audio、Camera、Modem 与 PIL 固件接入时必须把厂商桥服务隔离在 EL0 Bridge Cage 中，要求 SMMU 隔离或显式 `ADR-82-D7` 披露，并在 `tools/boards/qcom-sdm660-r11s.toml` 与 `release.lock.toml` 中锁死闭源 `[blob]` 五字段（`license` / `origin` / `sha256` / `size` / `usage`）。
- 未完成 EL2 控制权移交前，禁止对该板宣称 `T3MicroVm`（由 `berry-keystore::compat::admit_compat_tier` 诚实拒收）。
