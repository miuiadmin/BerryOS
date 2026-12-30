### 方向 12.9g x86 signed TREE_QUERY 会话接线诊断（2026-12-27）

> 现行口径：以[统一标准](../x86桌面运行链与可插拔桌面-v1.0.md)为准；本轮仅保留历史证据，旧计划/缺口不再作为现状引用。

基线 `c22ff1c87`（12.9f）。本片在独立 park 分支 `park/x86-semtree-wiring` 保留完整 WIP 实现（HEAD `78c4780cc3e687776cff1650567a1fc13eaee3a1`）；切片分支不带入半成品，已回到 `origin/main`。本 round 只记录 x86 生产形 TREE_QUERY 接线的实测事实、阻断与后续切片边界。

#### 已实证的正向事实

- x86 产品仍使用既有 GPT/FAT16 盘布局、OVMF/q35/TCG 启动链；没有新增分区、没有改几何、没有新增 syscall ABI 或 wire op。
- x86 svcmgr 能建立独立 query pair，launcher 以现有 stdin gift 形接收 query server；另起 berryctl 子窗，processargs bootstrap 实测为 `X86 bootstrap berryctl gifts=6`。这证明 query pair、spawn grants、签名 VMO gift 的装配结构已到达客机。
- OVMF 串口顺序实测到：`svcmgr: spawn berryctl tree-query` → launcher 进入生产桌面并打 `LAUNCH ok` → berryctl 发送 query → launcher 接收 query 并生成 reply → svcmgr 回收 berryctl。生产桌面既有 `tier_wm/frame_present/client_frame/bounded_teardown` 结构未改变；本片只新增会话接线，未把未完成的客户端回读冒充语义树证据。
- x86 最小 berryctl 是 `#![no_std]`、无堆、固定 TREE_QUERY 导出器：仅发固定的三轮 TQ v1 请求，seq=2 使用容量 103，其余轮使用 `40*52` 上限；它不是通用 CLI，通用化留后续切片。
- x86 CPIO 仍为 `4,100,096 B`，四 MiB 归档帽未抬高；随盘只保留一字节 `etc/tree-query` 生产开关。公钥/公共签名常量只在编译期源码中，私钥不入仓、不入盘。

#### 精确阻断与两处有界实验

最终标记：

```text
SEMTREE x86 = NOT_PROVEN(reason=x86 channel receive/wait pre-copy EFAULT; user buffer touched+in-window)
```

**实验 A：客户端缓冲。** 在 berryctl 每次 receive 前先用户态写满 `MESSAGE[0..256]`，实测 map 地址为 `0x3006350`，长度 `256 B`，位于 berryctl 固定窗口 `[0x3000000, 0x3600000)` 内；预写前后行为一致。缓冲放置、长度与用户态写入状态均满足要求，客户端 `.bss` 懒映射不是根因。

**实验 B：内核拷贝点。** 在 x86 `Links::receive → bsh_channel::Session::copy_message` 回调加入地址/PTE 可写诊断；失败回读期间没有出现 `Session::copy_message` 的 `rc=-14` 记录，说明该回调及其 payload/handle 输出拷贝点没有被命中。此前使用 `OBJECT_WAIT_ONE` 的客户端路径硬失败为 EFAULT；改协作轮询后仍收不到 reply。结合 OVMF 已观测到 launcher receive/reply 顺序，阻断定位为 **x86 channel receive/wait 的 syscall dispatch 前置校验路径**，而非客户端缓冲或 `Session::copy_message` 内的 PTE 预检/拷贝回填。

因此，本片不再扩大内核改动：修复 x86 receive/wait 前置校验属于独立切片；当前半成品接线不会进入批 #13。

#### 尺寸与边界

- x86 内核同树 c22 基线 ELF `2,093,824 B`；本片有效段增量：`.text` `+2,192 B`、`.rodata` `+1,000 B`，`.data/.bss` 不变，合计 **+3,192 B**。文件尺寸因页对齐暂未增加；12.9g 合并后由主线统一复量，目标仍是 `<=2,097,152 B`。
- no_std berryctl：产品链接后约 **12,128 B**（独立直接构建含链接差异约 12 KiB）；已 stripped，远低于 70 KiB 预算。
- ROOTFS.CPI：**4,100,096 B**，帽 `4,194,304 B`，余 `94,208 B`。

#### 后续项

1. 独立切片修复 x86 `CHANNEL_RECV/OBJECT_WAIT_ONE` 的前置校验，补 host 正/负例并复现 `EFAULT` 地址/PTE 证据。
2. 修复切片通过后，从 `park/x86-semtree-wiring` 回迁 query pair、VMO alias/handle transfer、svcmgr/launcher/berryctl 接线。
3. 重新执行 OVMF 真实树导出、错误签名拒绝、无部分 VMO 输出和完整门禁；只有本轮实际观察到节点数/哈希/签名结论时才把 `SEMTREE` 标为 `PASS`。
4. 当前产品盘布局、ARM64 共享字节与公共 syscall/wire 台账均保持基线不变；VMware、VirtualBox、真机与稳态桌面继续 `NOT_RUN/NOT_PROVEN`。
