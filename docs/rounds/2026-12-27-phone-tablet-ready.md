### 方向 1.6 手机和平板参考模拟器 READY 启动快照（2026-12-27）

1.4 的 `phone` 指向只有 L1 声明的 R11s，`tablet` 缺实产 rootfs，P2 启动器与应用端点也没有握手证据。现将 R11s 单列为 `r11s-phone`，保持 `L1_ASSEMBLABLE` / `NOT_RUN`（无实机和厂商固件启动记录）。新增 `qemu-virt-phone` 和实产 `qemu-virt-tablet`，两份正选清单各自编译外壳，装配时对拍 INITRD 成员和壳 ELF。保留必需触控、图形、存储、电源和热控，按五形态总表加入必需网络；未将任何 required 转为 optional。初次手机实靴全局 `intent_default=interactive` 在 `it_sinkA: recv CH2` 返回 -11，参考配方改为保留未指定任务的调度器缺省，不动内核断言。

`python3 -B tools/smoke-form-ready-matrix.py --forms phone tablet r11s-phone --output out/logs/form-ready-matrix --write-doc` 实跑 AAVMF/pflash、QEMU/TCG `-icount shift=0,sleep=off`。两条均 `gui-inputd` 校准 ABS，外接键鼠缺席；APP_LIST 5/3 项、WM 订阅、输入轮询、首帧回调和归还后私有 ACK，12/12 必需服务确认。手机 480×1000、平板 800×600（`width_vp=800 split=true selected=0 placed=true`）；`sysinfo` 分别为 `BerryOS 0.2.1-beta.17 / aarch64 / qemu-virt / phone` 和 `tablet`，`berryctl ready` 逐字复核。两盘各 117440512 B，原始 rootfs 分别 12234752/10412032 B。镜像摘要见[验收矩阵](../虚拟机镜像与验收矩阵.md)，串口 SHA-256 分别为 `8307648a568a48cbfd9e54393cb3656b4b7fa70e0ad8f4e743b69e8b585cb839`、`b38d097518112ae328bf3bebde5cd4acd72ae6cacfc185aca62b7381d020e3ad`。

```text
READY_DIAG state=DEGRADED product=berryos-qemu-phone board=qemu-virt reason=OPTIONAL_DEGRADED target=keyboard cap=input:keyboard policy=optional detail=unavailable form=phone screen=present gpu=ok appd=present launcher=present net=ok
READY_DIAG state=DEGRADED product=berryos-qemu-tablet board=qemu-virt reason=OPTIONAL_DEGRADED target=keyboard cap=input:keyboard policy=optional detail=unavailable form=tablet screen=present gpu=ok appd=present launcher=present net=ok
READY_DIAG state=UNREADY product=berryos-qemu-tablet board=qemu-virt reason=PROBE_FAILED target=screen cap=display:primary policy=required detail=pending form=tablet screen=present gpu=pending appd=present launcher=present net=ok
```

第三行是同一平板盘普通 TCG 一次迟到反例（串口 `ab783c41a73b19fbf3aa0c7b56716864b72c3e9f76d4049b24295a7ba5485c7c`）：固定 1200 ms 窗关闭后才收到首帧 ACK，未追改快照。两条指令钟腿保留 vnet TCP/LSN 自检和两段 TIME_WAIT，阶段 1→28 已超过 1800 ms，整机时限、真实触控导航、宽窄重排交互、外设热插拔、能耗、真机及 Vendor HAL 均 `NOT_PROVEN`。

正式 `just build-user` 的 svcmgr `.bss_end=0x332c8`，距固定 pager 3384 B（基线 3656 B，门 2048 B），flat 212992 B。宿主 svcmgr 101、Rust 装配 37、产品分派 13、发布复核 9 通过；双盘 `verify-product-image`、产品契约与装配自检、板表和 R11s 摘要核验、desktop-steady 普通靴及 `after-inputd` / `before-launcher` 两次故障回滚实靴、BUI 装载/运行/事务/重载宿主门通过。BUI 热更新客机通道不在本次取证内。
