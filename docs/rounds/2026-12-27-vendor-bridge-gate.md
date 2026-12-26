### 方向 3.4 Vendor HAL 兼容桥隔离合同静态门（2026-12-27）

BSP §3.2.1 追加 `bridge.toml` 声明格式。`tools/check-vendor-bridge.py` 与合成自检接入 `just test-host`，检查桥位置、独占受限 EL0 进程、冻结 L1 槽位、缺席与崩溃降级、闭源件逐项披露、SMMU 或锁内 D7；复用板表冻结合同与发行锁校验。合成显示桥及 35 个定向拒例通过，包括核心换名可选依赖、独立用户工作区传递依赖和重算锁摘要后的错绑。真实库存为 0，离线核对 74 个 Cargo 工作区。未交付桥，R11s 保持 `L1_ASSEMBLABLE`；QEMU `NOT_RUN`，运行时 Bridge Cage、DMA 隔离和真机行为 `NOT_PROVEN`。
