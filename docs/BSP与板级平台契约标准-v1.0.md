# BSP 与板级平台契约标准
Type: standard
Status: current
Updated: 2026-12-13
Version: 1.1.1

本标准是 BerryOS 面向真机移植、板级支持包（BSP）、高通骁龙 660 及后续商用手机平台驱动桥接、多仓拓扑治理与整机发布完整性的跨模块契约总纲。本标准承接[多形态产品与板级组合规范](多形态产品与板级组合规范-v1.0.md)、[驱动模型设计](驱动模型设计-v1.0.md)、[产品配置层与槽位合同设计](产品配置层与槽位合同设计-v1.1.md) 与[架构决策](架构决策.md) 并行线 #82 / #83，对所有新增芯片族、板级包、厂商兼容桥与整机交付组合具有强制约束力。

## 1. 四层硬件解耦模型（Arch / SoC / Board / Product）

BerryOS 将硬件适配与产品装配严格解耦为四个正交层级，依赖方向严格单向向下声明、向上抽象，禁止任何跨层逆向渗透：

```text
Product（产品形态与装配配置：服务集合、外壳、品牌、预算、BCTS 场景）
   │  正交组合（同板可配多形态，同产品可跨多板）
   ▼
Board（板级支持包 BSP：引导适配、运行时 FDT、外设接线、固件来源、镜像封装、救砖与实机证据）
   │  引用共享芯片族实现，不复制芯片族代码
   ▼
SoC（芯片族平台层：GIC/ITS、SMMUv3、EarlyConsole、Clock/Reset/Regulator/PinCtrl/PowerDomain、PIL、通用控制器）
   │  消费跨架构核心原语，不侵入 ISA 核心
   ▼
Arch（ISA 核心层：CPU/MMU/异常/通用定时器/上下文切换，留主仓 arch/<isa>）
```

### 1.1 四层职责与禁止事项总表

| 层级 | 核心职责 | 归属边界 | 绝对禁令 |
|---|---|---|---|
| `Arch` | ISA 级 CPU 启动、异常向量、MMU 页表与 TLB 同步、架构通用定时器、上下文切换、用户态访问防护（`PAN` / `SMAP`） | 留主仓 `arch/<isa>`，经 `berry-hal` 窄 Trait 向内核暴露（见 [hal 总体设计](../.agents/plans/hal/design.md)） | 零板级物理地址常量、零芯片族控制器逻辑、零营销机型 `#[cfg]` 或 Cargo feature 分支 |
| `SoC` | 芯片族级中断与 DMA 平台硬件、早期串口 IP、时钟/复位/稳压/引脚/电源域服务、多子系统 PIL 固件装载与保留内存能力、芯片族通用控制器后端 | 按芯片族共享（先分目录，按需拆芯片族仓）；除 boot 关键豁免件外全住 EL0 用户态 | 绝不按手机营销型号复制实现；绝不绕过 `devmgr` 能力授权直接访问硬件 |
| `Board` | 引导交接适配、运行时 FDT 与内存/保留区描述、面板/触控/传感器/PMIC 等板级接线、固件版本锁定、镜像封装、救砖恢复方案与实机证据 | 一机一板级描述（聚合港口仓或独立板级仓）；原厂提取物与开源源码隔离 | 不得以静态库存 `.dts` 替代运行时交接证据；不得以虚拟输入或空桩伪造实机通过 |
| `Product` | 服务集合与槽位替换声明、交互外壳、区域化与品牌资产、资源/能耗预算、产品验收用例 | 与 `Board` 正交；遵循[产品配置层与槽位合同设计](产品配置层与槽位合同设计-v1.1.md) 双键模型 | 不得从手机默认镜像反向推断产品依赖；不得把机型私有接口暴露给公共服务或应用 |

### 1.2 `Arch`（ISA 核心层）

`Arch` 层仅承载指令集架构本身定义的机制，必须做到换 SoC、换主板时零修改：

- 涵盖范围：入口汇编桩与特权级规范化、异常向量表与陷阱帧访问、多级页表管理与跨核 TLB 同步、架构通用定时器（如 ARM64 `CNTVCT_EL0` / `CNTV_CVAL_EL0`）、整数与 FPSIMD 上下文切换、系统调用陷入与返回机械。
- 解耦要求：内核、内存管理、调度器与 IPC 仅通过 `berry-hal` 跨架构 Trait 消费 `Arch` 层，不直接硬编码特定架构或开发板的物理基址。
- 零板级污染：`arch/<isa>` 中存量面向仿真环境的板级硬编码常量（如固定 RAM 窗口基址或仿真专用外设地址）仅作历史过渡，所有新增真机路径严禁向 `arch/<isa>` 添加任何机型或板级常量。

### 1.3 `SoC`（芯片族平台层）

`SoC` 层封装同一芯片族内跨多款终端共享的片上系统平台能力，按芯片族复用、绝不按手机型号复制：

- **中断与消息中断平台**：GICv2 / GICv3（`ICC_*_EL1` + `GICR` 亲和路由）自适应初始化、`EOImode = 1` 硬件分离式用户态中断直通，以及面向 PCIe 等设备的 GICv3 ITS 与 LPI 翻译域（细则见 [hal 总体设计](../.agents/plans/hal/design.md)）。
- **DMA 硬件隔离**：SMMUv3 设备域管理与 Stage-1 / Stage-2 页表绑定，与连续锁页 DMA VMO 及缓存维护原语联动，构成用户态驱动能力安全的硬件后盾（见[安全与硬件隔离设计](安全与硬件隔离设计-v1.0.md)）。
- **早期控制台 IP（`EarlyConsole`）**：提供按 IP 类型分派的极简轮询串口后端，覆盖 ARM PL011、高通 UARTDM、高通 GENI SE 与标准 8250 / 16550；基址与类型只能来自引导交接参数或运行时 FDT `stdout-path` / `compatible` 解析，禁止编译期写死单板地址。
- **平台资源治理服务**：Clock（时钟树）、Reset（复位控制）、Regulator（稳压供电）、PinCtrl（引脚复用与上下拉）与 PowerDomain（电源域与低功耗状态）作为芯片族用户态基础服务运行，向同芯片族外设驱动提供标准 L1 控制接口。
- **多子系统 PIL 与保留内存能力**：封装面向 Modem、ADSP、CDSP、视频编解码等协处理器的固件分段装载、安全监控器验签调用与 carved-out 保留内存能力授权机械（详见第 3.3 节）。
- **芯片族控制器后端**：UFS / eMMC 主控、USB DWC3、I2C / SPI / SPMI 总线控制器、显示主控（如 MDSS / DPU）与芯片族通用 DMA 引擎均归入 `SoC` 层，以持证用户态驱动包形态分发（遵循[驱动模型设计](驱动模型设计-v1.0.md)）。

### 1.4 `Board`（板级支持包 BSP）

`Board` 层描述一块具体硬件主板（含明确硬件修订号）将芯片族能力装配为可启动、可恢复整机的全部差异信息：

- **引导适配与交接**：声明所采用的引导链路（UEFI BerryBoot、Linux `Image` / U-Boot `booti`、或 Android `boot.img` / ABL chainload），并提供对应的打包入口与交接参数映射。
- **运行时硬件描述**：提供面向该板修订的 DTBO 叠加片段或固件配置要求，明确实际可用 DRAM 段、`/reserved-memory` 布局与 `ramoops` 坐标来源。
- **板级外设接线**：以数据声明方式绑定该板搭载的显示面板、触控 IC、PMIC、电池电量计、传感器、按键、音频编解码器与射频前端，不复制 `SoC` 控制器代码。
- **固件来源与版本锁定**：登记全部必需固件的来源、许可、版本及 SHA-256 摘要，并遵守 `[blob]` 披露红线。
- **镜像封装规范**：明确输出分区镜像格式——标准服务器/PC/开发板采用 UEFI GPT A/B 镜像（支持回滚槽切换），安卓手机平台支持 Android `boot.img` / ABL chainload 与 DTBO 分区封装。
- **救砖与实机证据**：必须附带可复现的原厂恢复/救砖操作规程，以及与硬件修订号、原厂引导固件版本强绑定的真机 Bring-up 证据。
- **板级硬件能力上报**：结合静态 `BoardDesc` 与运行时硬件探测归并输出标准化 `HardwareCaps`，唯一喂给零 `unsafe` crate `berry-tierface`（`tierface/`）计算六维能力分级（详见第 2.5 节与 [能力分级与弹性伸缩架构规范](能力分级与弹性伸缩架构规范-v1.0.md)），严禁将机型名透传给子系统做分支判断。
- **仿真板定位裁决**：**`qemu-virt` 只是板级矩阵中的一块参考仿真板，绝不是 ARM64 架构的缺省板**。除 `qemu-virt` 自身板级描述外，任何公共服务、驱动框架、构建脚本默认逻辑或产品清单都不得隐式假设 `qemu-virt` 的内存基址、virtio-mmio 槽位布局、PL011 固定基址或模拟输入设备存在。

### 1.5 `Product`（产品形态与装配层）

`Product` 层与 `Board` 层完全正交：

- 同一 `Board` 可装配为无头服务器、开发调试终端、手机或平板产品；同一 `Product` 亦可在参考仿真板与多款真机板上分别装配并回归验证。
- 产品清单沿用[产品配置层与槽位合同设计](产品配置层与槽位合同设计-v1.1.md) 的 `[platform]` 合同面与 `[product]` 自由面双键结构，不新增「产品形态」硬编码分支；能力裁剪与外壳选择完全发生在装配阶段，而非在全量手机镜像上事后隐藏入口（承[多形态产品与板级组合规范](多形态产品与板级组合规范-v1.0.md)）。

---

## 2. 真机引导交接与 ACPI / DTB 统一裁决

### 2.1 三类引导入口与零假设现场契约

BerryOS 内核与板级引导适配层统一支持以下三类标准入口，按入口魔数或打包头自动识别并收口到同一套内核早期初始化流：

| 入口类别 | 典型平台 | 交接寄存器与格式 | 适用场景 |
|---|---|---|---|
| UEFI（BerryBoot） | ARM64 SBSA 服务器、桌面/开发板、`x86_64` UEFI 设备、支持 UEFI 的手机链式引导 | `x0 = BerryHandoff` 物理地址（魔数 `BRYH`，双侧偏移表编译期断言同步） | 标准 GPT A/B 分区、签名验真与度量链主路径 |
| ARM64 Linux `Image` / U-Boot `booti` | 嵌入式开发板、单板机、U-Boot 引导的 ARM64 设备 | 遵循 ARM64 Linux 64 字节 `Image` 头约定，`x0 = fdt_paddr`（FDT 大端魔数 `0xD00D_FEED`），`x1..x3 = 0` | 通用嵌入式与标准 U-Boot 真机移植 |
| Android `boot.img` / ABL chainload | 高通骁龙 660+ 等消费级安卓手机与平板 | 由厂商 ABL 加载 `boot.img`（v0–v4）并叠加 `dtbo` 后以 `Image` 协议交接内核（`x0 = fdt_paddr`），或经 ABL 链式加载 BerryBoot 阶段再转交 `BerryHandoff` | 保留原厂前级安全引导（PBL / XBL / TZ / QHEE / ABL）的消费机无拆机移植 |

所有入口进入内核早期汇编桩时，强制执行以下**现场零假设契约**：

1. **特权级（EL）零假设**：内核入口必须同时容忍以 **EL2** 或 **EL1** 进入。处于 EL2 时，仅初始化必要的虚拟化控制与通用定时器访问位（如 `CNTHCTL_EL2`、`CNTVOFF_EL2`）后按内核模式策略留驻或受控降至 EL1；处于 EL1 时，绝不尝试访问任何 EL2 系统寄存器，自动标记当前平台无 EL2 能力（对接第 3.4 节）。
2. **中断屏蔽零假设**：入口首拍立即将 `DAIF` 四位全屏蔽，不依赖前级引导器已关闭 IRQ / FIQ / SError。
3. **MMU 与 Cache 零假设**：不假设前级引导器遗留的页表结构或恒等映射范围。若进入时 MMU 为关闭态，直接净化所需区间并建立内核页表；若进入时 MMU 或 D-Cache 处于开启态（常见于部分厂商 UEFI 或 ABL 现场），引导适配桩或早期入口须先完成脏数据刷回、页表切换与 TLB / I-Cache 失效，确保后续页表与物理内存直映完全受控。
4. **寄存器与栈零假设**：除交接协议约定的 `x0` 外，其余通用寄存器、栈指针与浮点状态均视为未定义；内核仅在完成 `.bss` 清理与安全引导栈就位后进入 Rust 主初始化流。

### 2.2 DTB 到 VMO 铸造链（运行时硬件拓扑真源）

在所有采用 FDT 的真机与仿真平台上，设备树从引导交接到用户态 `devmgr` 消费必须严格经过四步铸造链：

1. **交接来源与边界校验**：内核从 `BerryHandoff.fdt_paddr`（UEFI 路）或入口 `x0`（Linux `Image` / `booti` / ABL 路）取得物理地址。解析逻辑必须为纯函数、零 panic：先校验物理地址落在已确认的合法内存区间内，再验证大端魔数 `0xD00D_FEED`、头部最小长度（40 字节）与 `totalsize` 边界，畸形或越界输入一律按缺席安全降级并记录响亮诊断日志。
2. **物理页强制保留**：在 `mm::init` 构建物理页帧分配器时，必须优先将 `[align_down(fdt_paddr, 4 KiB), align_up(fdt_paddr + totalsize, 4 KiB))` 整页区间标记为已占用只读保留页，严禁分配器将其划给内核堆、页表池或普通用户 VMO。
3. **只读 DTB VMO 铸造**：内核将该保留物理页区间封装为只读物理后备 VMO（`Vmo` 权限严格限定为 `READ | MAP`，禁止 `WRITE` 与 `decommit`，销毁不归还系统自由帧池）。
4. **经 `RootResource` 交付 `devmgr`**：内核在启动首个系统编排进程时，通过初始能力包将 DTB VMO 句柄与根硬件授权凭据 `RootResource` 一并移交 `devmgr`。`devmgr` 在用户态遍历 DTB VMO 建立「未认领设备资源池」，并按驱动包 `[hw]` 匹配键独占派生 MMIO 窗 VMO、`Interrupt` 转发对象与 DMA 隔离域（见[驱动模型设计](驱动模型设计-v1.0.md)）。

**证据红线**：源码仓库中保存的静态 `.dts` 或预编译 `.dtb` 仅作为构建输入或人工排障参考，**库存设备树绝不等于运行时交接证据**。真机运行时的实际硬件拓扑（包括 ABL 现场修补的 DRAM 大小、面板 ID、`kaslr-seed`、启动原因及动态保留区）必须以内核从引导现场实际接收并铸造的运行时 DTB VMO 为唯一事实源。

### 2.3 ACPI 与 FDT 冲突统一裁决

为彻底消除 ARM64 生态中 ACPI 与 FDT 双轨并存引发的适配分裂，本标准作出统一裁决：

- **嵌入式、手机、平板、手表等 ARM64 平台**：**默认且唯一要求 FDT（DTB）**，明确不要求厂商固件提供 ACPI 表，不在手机与穿戴设备上人为维护 ACPI DSDT 转换层。
- **服务器 ARM64 SBSA 与 `x86_64` UEFI 平台**：允许以 ACPI 作为主硬件枚举源。`BerryHandoff` 结构体遵循尾部 add-only 演进规则，在需要启用 ACPI 的协议版本中于结构尾追加可选字段 `acpi_rsdp_pa: u64`（缺席时恒填 `0`，双侧偏移表断言同步升级 `HANDOFF_VERSION`）。内核对 ACPI 表的处理遵循与 DTB 相同的只读保留与能力交付原则，由用户态 ACPI 解析与设备管理组件消费，不将完整 AML 解释器塞入微内核。
- **双源共存仲裁**：若同一引导交接中 `fdt_paddr` 与 `acpi_rsdp_pa` 同时非零，必须依据平台类别择一作为设备枚举真源——ARM64 移动与嵌入式板固定以 FDT 为准，ARM64 SBSA 与 `x86_64` 服务器板固定以 ACPI 为准，严禁混用两套表导致设备重复认领或中断号冲突。
- **板表执法**：`tools/board_check.py` 按 `[board].arch` 条件化——`x86_64` 板表省略 `entry_el`、`gic_version`、`psci_conduit` 与 `dtb_source`（无 AArch64 特权级、GIC/PSCI 与 DTB，不得伪填），`acpi_allowed` 必须为 `true`；`aarch64` 板表四字段必填。`tools/boards/x86-uefi-virt.toml` 保持 `L1_ASSEMBLABLE`：x86-headless 产品盘的 OVMF 串口 `bsh>` 回执只是产品 boot-smoke 证据腿（`berry.x86-headless-product.v1`），不是板级 `L2_SIM_BOOTED`——`tools/board_evidence.py` Stage2 与 `release.lock` 仍是 FDT/`entry_el` 口径，x86 的 ACPI/UEFI 收据与 READY/UNREADY 负例另立架构条件化 slice 后再升档。

### 2.4 动态多段 DRAM 与 `/reserved-memory` 规范

真机物理内存布局天然分段且布满安全固件与协处理器保留区，本标准废除一切早期仿真期内存假设：

- **废除固定基址与连续窗口假设**：正式废除固定 `RAM_BASE = 0x4000_0000`、单一连续 DRAM 区间以及固定位于物理内存顶端的 `ramoops` 地址常量假设。`arch/aarch64` 中残留的仿真常量不得被任何真机板级包引用。
- **动态多段物理内存表**：内核早期内存初始化必须支持由 UEFI `GetMemoryMap` 快照或运行时 DTB `/memory` 节点（支持多个 `reg` 段，如高通 SoC 常见的低段与高地址分段 DRAM）构造动态物理内存段表，物理帧分配器与内核高半直映页表均按实际段表动态建构。
- **`/reserved-memory` 与 `memreserve` 强扣减**：帧分配器启用前，必须全量解析 FDT `memreserve` 保留块与 `/reserved-memory` 全部子节点，将 TrustZone、QHEE / Hyp、Modem、ADSP、CDSP、Venus、WLAN、引导帧缓冲与 `ramoops` 等物理区间从可用 DRAM 中强制扣减。
- **`no-map` 硬件防火墙红线**：凡在 `/reserved-memory` 中声明 `no-map` 属性的保留区间，**严禁被编入内核高半直映页表或任何可缓存内存映射**。在启用 XPU / 内存区域保护的高通等商用 SoC 上，CPU 对受保护 `no-map` 区间的推测性预取即可触发致命外部中止（SError），因此页表映射前必须按段精确挖空 `no-map` 区域。
- **`ramoops` 动态定址**：持久崩溃黑匣子区优先取自 `BerryHandoff.ramoops_pa / ramoops_len` 或运行时 DTB `/reserved-memory` 下兼容 `ramoops` 的节点坐标；仅当两者均缺席且板级显式声明保留策略时，才可由板级引导适配层分配并在交接结构中显式传入。

### 2.5 板级硬件能力上报与 `HardwareCaps` 输出契约

为保证调度、内存、图形、电源、显示与动效策略跨板一致且零机型硬编码，板级层须严格履行以下能力上报契约（完整六维分级与弹性伸缩规则以 [能力分级与弹性伸缩架构规范](能力分级与弹性伸缩架构规范-v1.0.md) 为单一事实源）：

1. **`BoardDesc` 与运行时探测归并输出 `HardwareCaps`**：静态 `BoardDesc`（仅提供无法由寄存器或总线直接探测的板级元数据，如额定电池能量、散热壳温帽与面板物理参数声明）只进入装配计划的 expected metadata；启动期 collector 以 `/cpus`、EFI/DTB 内存图、GOP/PCI/电源事实为准（缺席填零并向下收敛），统一归并为只读 28B `HardwareCaps`，作为唯一输入喂给零 `unsafe` crate `berry-tierface`（`tierface/`）计算六维能力分级基线。
2. **运行时实测优先于静态声明**：当静态 `BoardDesc` 与运行时硬件探测结果冲突（例如可选 GPU 桥或高刷模式实机缺席）时，必须以运行时实测能力为准并向下保守收敛，严禁凭静态声明虚报能力档位。
3. **严禁子系统直接分支判断机型名**：内核、调度器、内存管理、合成器、渲染栈、电源热服务及应用框架仅允许消费 `berry-tierface` 输出的六维能力分级与运行期有效档位，**严禁任何子系统直接读取或匹配 `board.id`、营销机型名、DTB 机型字符串或 SoC 型号名做条件分支或策略魔改**。

---

## 3. 高通骁龙 660+ 驱动与 Android Vendor HAL 兼容桥归属规范

以高通骁龙 660（SDM660）及后续移动平台为代表的商用手机 SoC，其 GPU 用户态编译器、相机 ISP 3A 算法、音频 DSP 路由、调制解调器 QMI 协议栈与传感器中枢长期存在原厂闭源二进制组件。为确保真机可用性同时不破坏微内核纯洁性与系统边界，本标准钉死如下架构归属与隔离红线。

### 3.1 唯一架构归属：硬件槽位设备后端（驱动侧）

- **唯一归属裁决**：复用 Android 厂商闭源或半闭源用户态组件——涵盖 Adreno GPU、Camera ISP、Audio HAL、QMI Modem 与 Sensor Hub——所构建的兼容桥（Vendor HAL Bridge），**唯一归属于对应硬件槽位的设备后端（驱动侧）**，绝不归入应用兼容子系统（不归入[兼容子系统设计](兼容子系统设计-v1.0.md) 定义的 T2 Linux 人格或 T3 Android 应用容器）。
- **设立理由**：硬件驱动桥面向全系统提供基础硬件能力，而非仅服务于运行 APK。原生 BerryOS 合成器、原生相机、原生电话与原生设置应用必须能脱离应用兼容层独立消费硬件能力；将其留在驱动侧可保证未来替换为纯开源原生驱动（如开源 Freedreno / Mesa 移植或自研 Rust 驱动）时，上层系统服务与应用零感知切换。
- **双向接口边界**：
  - **向上暴露标准 BerryOS L1 wire 协议**：兼容桥进程按[产品配置层与槽位合同设计](产品配置层与槽位合同设计-v1.1.md) 履行对应硬件槽位合同，向 `/svc` 命名空间注册标准服务（如显示/渲染后端、音频、相机、蜂窝调制解调器、传感器端点），不泄露任何 Binder、Bionic 或 Android 私有数据结构。
  - **向下以独立受限进程隔离闭源库**：每个兼容桥在独立的 EL0 受限进程（Bridge Cage）内运行，仅装载最小必需的 Bionic 运行时垫片、厂商 Vendor HAL `.so` 与显式授权的设备能力句柄。内核、核心系统服务（`svcmgr`、`devmgr`、`fsmgr` 等）及原生应用进程严禁链接 Bionic 或引入 Android ABI（与[架构决策](架构决策.md) 纯 Rust 核心链边界保持一致）。

### 3.2 隔离与披露红线

任何包含 Android Vendor HAL 兼容桥或原厂闭源驱动组件的交付物，必须同时满足以下四条硬红线：

1. **SMMU 硬件强制隔离**：凡具备 DMA 能力的设备（尤其是 GPU、Camera ISP、视频编解码、Modem 与 WLAN），其兼容桥及底层驱动进程必须绑定独立 SMMU domain，仅放行经 `devmgr` 授权的锁页 DMA VMO 物理区间；驱动崩溃时由内核自动回收句柄并拆除 SMMU domain，立即切断设备 DMA（见[安全与硬件隔离设计](安全与硬件隔离设计-v1.0.md) 与[架构决策](架构决策.md) #22）。
2. **无 SMMU 显式披露（ADR #82 附录 D7）**：若受限于特定板级硬件缺陷或早期 Bring-up 阶段尚未启用 SMMU 隔离，必须严格遵循[架构决策](架构决策.md) 并行线 #82 附录 D7 条款——在板级清单、发布锁清单 `release.lock.toml` 与 BCTS 认证元数据中显式标注无 SMMU 隔离事实，严禁静默降级或宣称达到完整隔离档位。
3. **`[blob]` 五字段强制披露（ADR #82 V6）**：凡携带非源码闭源二进制、微码或固件的驱动桥包、SoC 包或板级包，必须在包清单中完整填写 `[blob]` 节的全部五个必填字段，缺一由 `berry-assemble` 组装门禁硬拒：
   - `license`：许可证标识或原厂分发条款摘要；
   - `origin`：来源厂商、原厂镜像版本或提取出处；
   - `sha256`：闭源件精确 SHA-256 十六进制摘要；
   - `size`：精确字节长度；
   - `usage`：明确用途说明（例如 `adreno-vulkan-hal`、`sdm660-adsp-fw`）。
4. **声明依赖与缺席降级，永不成为全平台启动条件**：所有厂商兼容桥必须在 manifest 中通过 `[hw]` 与 `[slot]` 显式声明硬件匹配条件、固件依赖、所需能力及缺席降级策略（`on_missing_req = "degrade"` 或 `"skip"`）。**任何厂商桥接组件均绝不允许成为全平台、无头形态或基础系统启动的前置条件**；其缺席或运行期崩溃仅导致对应硬件槽位进入可控降级或代号 `DEAD` 重启路径，不得阻塞串口管理、存储、网络或基础桌面就绪。

#### 3.2.1 `bridge.toml` 声明与宿主静态门

桥 crate 仅置于 `soc/<soc>/vendor/` 或 `vendor-bridges/` 下，`Cargo.toml` 声明 `package.metadata.vendor_bridge = true`，同目录一份 `bridge.toml`（[合成示例](../tools/fixtures/vendor-bridge/display.toml)）。以下键除注明可选外均必填，未知键硬拒；字符串非空，列表显式给出且无重复。

- 顶层：`schema = 1`、`id`（唯一，等于 Cargo 包名）、`vendor_component`（主厂商库的包内相对路径）、`boot_required = false`、布尔 `smmu_enforced`；可选 `d7_disclosure`、`release_lock`（仓根相对路径）。
- `[hw]`：`soc`（与所在 SoC 目录一致）、非空 `match`（`dt:` / `pci:` / `acpi:` 匹配键）、`firmware`（依赖的固件路径，可空）、非空 `capabilities`、布尔 `dma_capable`（与 `dma` 能力一致）。
- `[slot]`：仅一个 `id`（`drv-*`）与一个 `l1_wire`；`bcts_case_ids` 按当前平台冻结件核对同槽接口及正负例 ID。`requires` 列出服务依赖（可空），`on_missing_req` 只取 `degrade` / `skip`，`dead_policy` 只取 `degrade` / `restart-on-dead`。
- `[cage]`：独占的 `process` 标识、`el = "EL0"`、`restricted = true`；`smmu_domain` 强制隔离时独立命名，否则为 `none`。DMA 未强制隔离时须有 `d7_disclosure = "ADR-82-D7: 原因"` **且有锁**，与 `[inputs.board].smmu_disclosure` 逐字相符；不豁免板表、BCTS 披露或 L4 隔离要求。
- 每个闭源件一份 `[blob]`（多份用 `[[blob]]`）：`path` 为唯一包内相对路径，另含上列五字段（非零 64 位小写十六进制摘要、正整数字节数）。主库和所列固件均须覆盖。指定锁时先按 §5.2 验锁，再对拍 SoC、SMMU、同槽 `[[blobs]]` 和所依赖的 `[[firmware]]` 的路径与五字段。

`tools/check-vendor-bridge.py` 机检上述声明和 `cargo metadata --offline` 依赖图，禁止 `kernel/`、`sched/`、`mm/`、`arch/` 或非桥 `user/` crate 直接或间接依赖桥。仅宿主静态检查；合成夹具不计入库存，不证明实际装载、运行时协议、进程或 DMA 隔离、降级或真机支持。

### 3.3 多子系统 PIL 固件装载模型

高通骁龙 660 及后续芯片族依赖多协处理器协同工作，本标准规范 `modem`（MPSS）、`adsp`、`cdsp`、`venus`（视频引擎）与 `wlan` 等子系统的外设镜像装载（PIL）契约：

- **固件打包与完整性校验**：子系统固件（含 `.mdt` 元数据头与分段镜像或完整 `.mbn` 载荷）不得裸写进内核，须随对应驱动包 `fw/` 目录或受管固件源分发，并在 `release.lock.toml` 中逐件锁定 SHA-256 摘要。用户态 PIL 装载服务在读取固件前先核对本地摘要，再通过芯片族安全监控器接口（如 PAS / SCM 调用）递交 SoC 安全世界完成原厂数字签名与防回滚计数校验。
- **Carved-out 保留内存能力授权**：各子系统专属 carved-out 物理内存区域源自运行时 DTB `/reserved-memory`（标有 `no-map`）。内核不将该区域纳入常规直映，仅向 `devmgr` 授予受地址范围严格约束的保留内存资源凭据；`devmgr` 在装载窗口内将其专项派生给 PIL 服务用于拷贝固件分段，装载并移交协处理器启动前必须完成缓存刷洗并撤销宿主用户态映射，避免启动后误触触发安全防火墙异常。
- **子系统崩溃隔离（SSR）**：单个子系统发生看门狗超时或致命异常时，PIL 管理服务应将其影响收敛在对应子系统复位域内，先回收关联通信通道（如 QRTR / SMD / GLINK 端点）使下游句柄进入 `DEAD` 态，再视板级策略执行受控子系统重启与重连，严禁单协处理器故障演变为整机内核 panic。

**机器检查（host-only）**：`python3 -B tools/check-pil-firmware.py --self-test`
与默认运行共同接入 `just test-host`。门禁盘点 `soc/<soc>/fw/<subsys>/`、
`tools/boards/<board>/fw/<subsys>/` 与 `vendor-bridges/<bridge>/fw/<subsys>/`
中的 `.mdt`、`.bNN`、`.mbn` 载荷，要求 `.mdt` 与连续分段成对、拒绝 ELF
伪装，并核对包内 `[blob]` 五字段和（若包声明）`release.lock.toml` 的每文件
SHA-256/size。它同时拒绝 `kernel/`、`sched/`、`mm/`、`arch/` 直接编入固件或
硬编码 `reserved-memory` carved-out 地址。该门只证明静态/宿主契约，不声称真实
PIL loader、PAS/SCM 调用、协处理器启动或运行期保留内存授权；无库存时
`inventory=0` 仍由合成夹具执行负例矩阵，R11s 继续 `L1_ASSEMBLABLE`。

### 3.4 EL2 不可得降级条款

大量骁龙 660 等商用消费手机出厂即由高通安全架构（QHEE / Hyp）独占 EL2，Bootloader 仅以 **EL1** 将控制权交接给操作系统内核，且在不破坏原厂签名链前提下无法获取 EL2 权限。本标准对此类机型确立清晰的官方能力边界：

- **官方支持范围**：对于仅以 EL1 交接内核的真机平台，官方承诺支持 **原生 BerryOS（T1）与 T2 Linux CLI 兼容层**（见[兼容子系统设计](兼容子系统设计-v1.0.md)）。
- **明确不承诺范围**：**不承诺 T3 microVM（EL2 硬件虚拟化）能力**，包括依赖 EL2 二段页表与硬件虚拟化的 Linux 桌面虚机及 Android 整机虚机。
- **诚实声明与门禁联动**：板级描述符必须显式声明 `entry_el = "el1"` 或 `"el2"`。当 `entry_el = "el1"` 时，内核在启动期跳过一切 EL2 虚拟化探测，组装器禁止为该板勾选依赖 S4（EL2 虚机化面）的产品能力，BCTS 认证元数据亦明确标注「无 EL2 / 不支持 T3」，杜绝静默失败或虚假宣称。

---

## 4. 分仓拓扑治理

### 4.1 核心治理原则

针对「是否需要一机一仓」的组织边界问题，本标准确立唯一治理原则（对齐[多形态产品与板级组合规范](多形态产品与板级组合规范-v1.0.md)）：

> **一机一描述，不强制一机一仓；先按责任分目录，出现独立维护人、授权与闭源分发隔离需求、或独立发布节奏时再拆仓。**

具体拆仓判据如下（满足任一项即具备拆仓正当性；否则优先留在对应层级的目录树中以降低跨仓同步税）：

1. **独立维护主体**：特定芯片族、主板或产品存在独立的外部团队、社区维护者或 OEM 责任主体；
2. **许可与分发隔离**：需要存放原厂受限许可配置、闭源固件索引或厂商专属资产，必须与 Apache-2.0 洁净源码仓物理隔离；
3. **独立发布节奏**：板级热修、固件升级或产品定制迭代周期独立于核心平台发版窗口；
4. **商业或合规边界**：面向特定客户、区域合规域或专有硬件批次独立交付。

### 4.2 四层多仓终态拓扑

当生态规模扩大并触发拆仓条件时，仓库拓扑按硬件解耦模型演进为四层有向无环结构：

```text
berryos（核心仓：内核、arch/<isa>、L0/L1/L2 协议、通用服务、组装工具、参考仿真板、BCTS 冻结件）
   ▲
   │  声明兼容 platform_level 区间，不 fork 核心仓
berryos-soc-<family>（芯片族仓：如 berryos-soc-qcom-sdm660，芯片族后端、资源服务、PIL、通用 dtsi）
   ▲
   │  引用芯片族驱动与平台包
berryos-ports 或 berryos-board-<codename>（板级仓：单机板描述、DTBO、接线、封装、救砖、实机证据）
   │    └── 原厂大包与闭源提取物：独立固件制品源/二进制仓，仅以摘要与 [blob] 清单引用，严禁混入源码仓
   ▲
   │  四元组装配输入（Core × SoC × Board × Product）
berryos-product-<name>（产品装配仓：product.toml、品牌资产、预装集、槽位替换、release.lock.toml）
```

四层仓库职责划分：

| 仓库层级 | 命名约定 | 承载内容 | 隔离与卫生要求 |
|---|---|---|---|
| 核心仓 | `berryos` | 微内核、`arch/<isa>`、`berry-hal`、L0/L1/L2 契约与 SDK、通用系统服务、`berry-assemble` 组装工具、参考仿真板（`qemu-virt`）、BCTS 冻结件 | 保持纯 Rust 洁净许可；绝不接纳机型私有补丁或原厂二进制大包 |
| 芯片族仓 | `berryos-soc-<family>` | 同芯片族可复用的控制器驱动、Clock/Reset/Regulator/PinCtrl/PowerDomain 服务、PIL 装载器、芯片族级厂商桥框架与通用设备树片段 | 按芯片族而非营销机型组织；通用内核机制须上游化回核心仓 |
| 板级仓 | `berryos-ports`（聚合）或 `berryos-board-<codename>`（独立） | 单机板级描述符、DTBO、屏幕/触控/传感器接线表、镜像封装配置、救砖手册与真机实测证据 | **原厂 ROM 大包、固件提取物与闭源 Vendor HAL 二进制必须与源码隔离**，仅保留提取脚本、校验摘要与 `[blob]` 声明 |
| 产品仓 | `berryos-product-<name>` | `product.toml`、品牌主题与区域化配置、预装 `.bap`、槽位替换声明、整机 `release.lock.toml` 与验收记录 | 通过声明式装配消费下三层制品，不直接修改核心或芯片族源码 |

### 4.3 跨仓版本治理与不 Fork 红线

- **核心仓版本轨**：核心仓严格执行[版本管理标准](版本管理标准v1.0.md) 五轨道模型，维持系统版本 SemVer 与平台 API 级别 `platform_level`（`L-SYS`）同窗同值治理，发版产物必须附带净树提交与可对账摘要。
- **外部仓独立 SemVer 与兼容区间**：外部 `SoC` 仓、`Board` 仓与 `Product` 仓各自维护独立的 SemVer 版本号（`MAJOR.MINOR.PATCH`），不强求与核心仓同步跳号；但每一份外部仓清单**必须显式声明所兼容的核心 `platform_level` 区间**（如 `platform_level = ">=1, <3"`），由 `berry-assemble` 在装配阶段硬性校验。
- **严禁 Fork 核心仓红线**：严格承接[架构决策](架构决策.md) 并行线 #82 与 #83 确立的「组装，不是 fork」宪法。任何芯片族移植、商用手机适配或 OEM 产品化均不得通过 fork `berryos` 核心仓并打机型私有补丁实现。若真机 Bring-up 暴露内核缺失通用能力（如新型中断控制器特性、通用缓存维护或保留内存原语），必须以与机型无关的通用抽象上游化合入核心仓，并同步通过跨板回归测试。

---

## 5. 系统完整性与统一发布锁清单（`release.lock.toml`）

### 5.1 `berry-assemble` 四元组输入模型

在[产品配置层与槽位合同设计](产品配置层与槽位合同设计-v1.1.md) §4 的组装管线基础上，面向真机交付的 `berry-assemble` 输入由早期二元组正式扩展为**四元组**：

```text
整机可复现产物 = berry-assemble( 平台核心 Core × SoC 支撑包 × 板级包 Board × 产品包 Product )
```

四元组进入组装管线时，新增以下强制前置闸门（任一不通过即一行明确理由非零退出）：

1. **架构与版本交集校验**：核对四层声明的 `arch` 完全一致，且 `SoC`、`Board`、`Product` 各自声明的 `platform_level` 兼容区间均包含当前 `Core` 的精确 `platform_level`。
2. **能力提供者完备性校验**：核对产品声明的全部必需槽位与硬件能力均有唯一提供者；存在提供者缺失、依赖成环、版本不匹配或互斥后端同时被选中时，必须完整输出产品名、能力名与依赖链并拒组。
3. **闭源披露与隔离校验**：核对镜像内全部非源码构建产物与固件均具备合法 `[blob]` 五字段声明及可核验 SHA-256 摘要；核对 `entry_el` 与产品所需 T3 能力不冲突；核对无 SMMU 板的 D7 披露标记已显式在位。
4. **确定性产出与锁清单生成**：同四元组输入重复运行必须产出逐字节一致的镜像、分区摘要与 `release.lock.toml`。

### 5.2 `release.lock.toml` 契约格式

每一次可复现构建、整机测试或对外发布都必须产出唯一的 `release.lock.toml` 作为系统完整性总账：

- **Schema 纪律**：顶层强制携带 `schema = 1`（`u32`，add-only 演进）。解析器实行与 `product.toml` 同构的**未知键硬拒**纪律——未知节、未知键、重复键、缺失必填字段、类型错误或非法摘要格式一律拒绝通过。
- **字段与摘要**：`[[firmware]]`、`[[blobs]]` 的 `size` 和分区的 `size_bytes` 均为非负整数字节数。`[verification].claim_level` 必填。`[supply_chain].canonical_sha256` 是去掉该字段自身、按 `tools/release_lock.py` 规范化后的锁内容摘要，不是 TOML 文件的字节摘要或签名。
- **在仓声明与发行输入分开验**：`just test-host` 以 `board_check.py --local-inputs` 对照 R11s 板表和产品配方的原始字节、形态、平台和配对关系。更新这些声明时同时审查 `products/qcom-sdm660-r11s-phone/local-inputs.toml` 中的摘要，禁止在门禁内自动刷新。它只代表本地 L1 声明，不是可启动镜像、四仓锁或恢复记录。
- **独立来源核对**：有发行锁时，运行 `python3 tools/release_lock.py --verify release.lock.toml --l1-machine-check --input-file core=CORE --input-file soc=SOC --input-file board=BOARD --input-file product=PRODUCT`（大写项替换为实际工件文件；产品为原始清单）。逐份比对锁内摘要；拒绝文件别名、占位来源、全零提交和重复的仓库主机与路径。严格模式只收规范 HTTPS / SSH URL，按主机与不含 `.git` 的仓路径归一比较，不以协议和端口区分仓库。此离线检查不证明远端提交存在、仓库控制权独立或签名有效；板表与发行锁还要独立做 `board_check.py --release-lock` 配对。
- **可机验的 L1 示例**：以下仓库、提交、制品及其摘要均为假数据，仅 `canonical_sha256` 由本例实际计算。把代码块原样保存为 `release.lock.toml`，运行 `python3 tools/release_lock.py --verify release.lock.toml`；`--selftest` 也直接校验本节原例。示例不随附本地制品，不代表 R11s 或其他真机的验收记录。

```toml
schema = 1
generated_by = "release_lock 1.0.0"
target_arch = "aarch64"
platform_level = 1
build_type = "userdebug"

[inputs.core]
repo = "https://example.invalid/berryos/berryos.git"
version = "0.2.0"
git_commit = "0123456789abcdef0123456789abcdef01234567"
artifact_sha256 = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"

[inputs.soc]
id = "qcom-sdm660"
repo = "https://example.invalid/berryos/berryos-soc-qcom-sdm660.git"
version = "0.1.0"
platform_level_req = ">=1, <2"
git_commit = "1111111111111111111111111111111111111111"
artifact_sha256 = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"

[inputs.board]
id = "qcom-sdm660-sample-phone"
board_rev = "rev-b"
entry_el = "el1"
smmu_enforced = false
smmu_disclosure = "ADR-82-D7: bringup stage without SMMU domain enforcement"
repo = "https://example.invalid/berryos/berryos-ports.git"
version = "0.1.0"
platform_level_req = ">=1, <2"
git_commit = "2222222222222222222222222222222222222222"
artifact_sha256 = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"

[inputs.product]
id = "berry-phone-rich"
vendor = "berryos"
repo = "https://example.invalid/berryos/berryos-product-phone.git"
version = "0.1.0"
platform_level_req = ">=1, <2"
git_commit = "3333333333333333333333333333333333333333"
manifest_sha256 = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"

[[firmware]]
subsystem = "adsp"
path = "fw/qcom/sdm660/adsp.mdt"
license = "Proprietary-Qualcomm"
origin = "vendor-rom-v1.0"
sha256 = "1010101010101010101010101010101010101010101010101010101010101010"
size = 4194304
usage = "sdm660-adsp-pil-firmware"

[[blobs]]
slot = "drv-gpu-adreno"
path = "drv/adreno-bridge/libvulkan_adreno.so"
license = "Proprietary-Qualcomm"
origin = "vendor-rom-v1.0"
sha256 = "2020202020202020202020202020202020202020202020202020202020202020"
size = 8388608
usage = "adreno-512-vulkan-vendor-hal-bridge"

[supply_chain]
sbom_format = "CycloneDX-1.6"
sbom_path = "out/berry-phone-rich.cdx.json"
sbom_sha256 = "3030303030303030303030303030303030303030303030303030303030303030"
sbom_covers_non_cargo_blobs = true
attestation_format = "in-toto-v1"
attestation_path = "out/berry-phone-rich.intoto.jsonl"
attestation_sha256 = "4040404040404040404040404040404040404040404040404040404040404040"
canonical_sha256 = "60d4f8dee4ae67935b774ce11c4b81893e00b9712dfb3ca70b2986da402b3161"

[[artifacts.partitions]]
name = "boot"
format = "android-bootimg-v2"
size_bytes = 33554432
sha256 = "5050505050505050505050505050505050505050505050505050505050505050"

[[artifacts.partitions]]
name = "rootfs"
format = "berry-cpio-newc"
size_bytes = 67108864
sha256 = "6060606060606060606060606060606060606060606060606060606060606060"

[verification]
claim_level = "L1_ASSEMBLABLE"
form_factor = "phone"
recovery_drill_verified = false
bcts_result = "not-run"
```

- **SBOM 与供应链证明要求**：
  - **整机 CycloneDX SBOM**：必须覆盖整机全部构成，不仅包含 Rust Cargo 工作区依赖，还必须完整纳入非 Cargo 闭源库、Bionic 垫片、Vendor HAL 桥接件、字库/时区等外部数据资产与全部子系统固件。
  - **in-toto 证明**：记录四元组输入摘要、组装器版本、构建参数与产出分区镜像摘要的完整因果链，供第三方复核。schema 1 允许 `attestation_format`、`attestation_path`、`attestation_sha256` 同时缺席；声明时须三项齐全，格式与路径为非空字符串，摘要为非全零的 64 位小写十六进制串。通过结构检查不等于满足交付证明要求。
  - **分区镜像摘要与证据绑定**：输出镜像与所有分区载荷的字节大小与 SHA-256 摘要必须与 `manifest.txt`、BCTS 冻结件回放报告及实机证据记录双向绑定。

**输入制品验收**：审查方选择四份实际输入，分别核对锁中 Core、SoC、Board 的 `artifact_sha256` 和 Product 的 `manifest_sha256`。核对的对象是锁中摘要对应的原始文件字节，不是解包目录、重新导出的 TOML 或网上同版本的任意文件：

```sh
python3 tools/release_lock.py --verify "$LOCK" \
  --input-file "core=$CORE_ARTIFACT" --input-file "soc=$SOC_ARTIFACT" \
  --input-file "board=$BOARD_ARTIFACT" --input-file "product=$PRODUCT_MANIFEST"
```

**校验范围**：

- 单独 `--verify` 只检查锁的结构、声明与 `canonical_sha256`，不读取锁中引用的制品。
- `--verify` 加 `--input-file` 核对上述四份文件，缺项、重复或摘要不一致即失败。可同时指定 `--root`。
- `--verify "$LOCK" --root "$DIR"` 按路径核对固件、闭源件、SBOM、已声明的 attestation 和带 `path` 的分区镜像。文件缺失、SHA-256 不符或已锁定的字节数不符即失败。未声明 attestation 时不要求本地证明文件。
- `--emit` 与 `--verify` 使用 `--root` 时，锁内制品路径必须是根下相对路径，不含 `..`，解析符号链接后仍须在根内。请对静态制品目录执行；这不是并发写入隔离。`--emit` 不用现场摘要覆盖已声明的 attestation 摘要。审查方显式指定的四个 `--input-file` 另行核对，不受锁内路径影响。

文件摘要匹配不验证 SBOM 覆盖范围、in-toto 内容或签名，也不证明仓库提交来源、装配依赖闭环或实机通过。R11s 还须逐阶提交对应板修和固件的证据，通用 EFI、合成夹具和文件摘要不升级其等级。

### 5.3 组合证据失效与不自动继承铁律

- 一次验收记录永远只证明**该精确四元组及固件集合**（即同一 `release.lock.toml` 对应的组合）。
- 升级板级包、更换或升级任意厂商 HAL 桥接件、更新子系统固件、或切换硬件修订号后，**旧组合的 BCTS 与实机验收结果绝不自动继承**（对齐[多形态产品与板级组合规范](多形态产品与板级组合规范-v1.0.md)）。
- 新组合必须重新执行对应产品形态的回归用例与必要的实机复测，并在新生成的 `release.lock.toml` 中绑定新的验证摘要后，方可恢复或更新「该组合已支持」状态。

---

## 6. 新机 Bring-up 六阶验收梯（Stage 0–5）

任何新硬件平台或商用手机移植至 BerryOS，均按 Stage 0 至 Stage 5 逐阶推进与验收。低阶未达标严禁跳级宣告高阶；每一阶的状态报告均须实事求是，不得用模拟器结果替代真机证据，亦不得用静态配置文件替代运行时实测日志。

### 6.1 六阶验收总表

| 阶段 | 名称 | 核心准入与达成目标 | 必交可复核证据 | 对应对外状态边界 |
|---|---|---|---|---|
| Stage 0 | 可恢复刷机与救砖 | 打通可复现刷机通道（Fastboot / EDL / U-Boot / UEFI A/B），验证原厂系统完整恢复 | 硬件修订号、原厂基线固件版本、刷机与救砖手册、实机回滚成功记录 | 仅表示具备可恢复实验条件 |
| Stage 1 | 早期可观测输出与运行时内存图 | 经真机入口启动内核；通过 `EarlyConsole` 或 `ramoops` 输出日志；解析动态多段 DRAM 与 `/reserved-memory`（含 `no-map` 扣减） | 真机冷启动串口或黑匣子日志（含入口 EL、运行时 FDT 物理地址与长度、动态内存段与保留区扣减表） | 仅证明内核早期入口与内存图正确 |
| Stage 2 | 单核定时器 IRQ / GICv3 与无头 Shell | GICv2 / GICv3 初始化与 `EOImode = 1` 就绪；架构通用定时器频率与 IRQ 调度稳定；铸造只读 DTB VMO 交付 `devmgr`；无头 Shell 可交互 | 单核调度与中断自测日志、`devmgr` 读取运行时 DTB VMO 枚举输出、串口 Shell 交互回执 | 证明最小微内核单核闭环在实机存活 |
| Stage 3 | SMP / 存储 / USB / 网络 | 按运行时 DTB `/cpus` 与 `/psci` 拉起多核并过 SGI 往返验证；UFS / eMMC 持久化读写重启校验；USB 与网络连通 | 多核在线与 SGI 往返日志、存储写入-重启-读回校验记录、网络请求响应记录、无头负例诊断 | 满足无头服务器形态实机验收基线 |
| Stage 4 | 显示与触控 | 显示主控与面板点亮并接入合成器；触控中断直通上报真实坐标；支持背光与熄屏停止无谓渲染 | 亮屏与合成帧证据、触控坐标与锁屏恢复记录、熄屏低负载观测 | 满足基础图形交互硬件基线 |
| Stage 5 | 厂商 HAL 桥接逐项立项验收 | 按硬件槽位逐项独立验收 GPU、Camera、Audio、Modem、Sensor Hub 与 PIL 固件；核验隔离、披露、降级与整机 BCTS / 预算 | 逐项槽位测试报告、`[blob]` 五字段清单、SMMU 隔离或 D7 披露记录、完整 `release.lock.toml` 与目标形态 BCTS 报告 | 全项绑定后方可宣告「该组合已支持」 |

### 6.2 分阶段执行硬规约

- **Stage 0（先救砖，后刷机）**：在未完成至少一次实机恢复原厂系统演练之前，禁止向目标主板写入自定义内核或修改分区表。所有操作步骤必须记录主板修订号与原厂 Bootloader 版本，杜绝「口传命令」。
- **Stage 1（运行时事实优先）**：必须实测确认入口特权级（EL2 或 EL1）、真实可用的早期串口 IP（高通平台通常为 UARTDM 或 GENI SE，部分零售机需借助 `ramoops` 或早期帧缓冲兜底）以及 `/reserved-memory` 中全部 `no-map` 区间已从内核直映中精确挖空。
- **Stage 2（拒绝轮询伪造就绪）**：必须验证真实硬件定时器中断与 GIC 分发器路由工作正常，不得以忙等循环伪装调度就绪；`devmgr` 必须从内核铸造的只读 DTB VMO 读取节点列表，禁止编译期内置硬编码设备表替代枚举。
- **Stage 3（无头完整闭环）**：多核上线必须通过 SGI 往返验证后才计入在线核数；持久化存储必须经受真实断电或热重启后的读回对账；若板级面向无头服务器形态交付，本阶段需同步完成[多形态产品与板级组合规范](多形态产品与板级组合规范-v1.0.md) 规定的无头正例与缺管理通道负例验收。
- **Stage 4（真实输入与渲染边界）**：触控与按键必须走真实设备中断链路，禁止注入模拟指针设备掩盖驱动缺失；熄屏状态必须验证停止无谓帧渲染与高频轮询，手表类设备同步接入整机电池侧能耗实测。
- **Stage 5（逐项立项、独立降级）**：骁龙 660+ 平台的 Adreno GPU、Camera ISP、Audio、QMI Modem、Sensor Hub 等厂商桥接件不得打包「一揽子通过」，必须按硬件槽位逐项立项验收。每一项都需单独通过正面功能用例、拔除或崩溃时的隔离降级用例、`[blob]` 五字段门禁、SMMU 隔离核查（或 D7 披露）及最终四元组 `release.lock.toml` 冻结，方计入该组合支持矩阵。

**选定板表的发行声明验收**：用 `python3 tools/board_check.py "$BOARD_TOML" --release-lock "$LOCK"` 联合检查一份板表和一份 schema 1 锁。板号、板修、SoC、架构、入口 EL、SMMU 声明必须一致；实际平台 level 必须落在双方约束内。以选定板表为依据核验时，锁的声明等级不得高于该板表的 `support_level`；允许较低的声明，不继承任何证据。SMMU 披露文本各自执行现有规则，不按字符串等值。

同一命令追加 `--product-manifest "$PRODUCT_TOML"`，核对所选配方的原始 SHA-256、产品名称及厂商，并核对引用板号、架构和构建类型。形态仍由 `product.form` 声明；锁的 `verification.form_factor` 不参与选形。此检查只绑定产品清单与锁的声明，不替代四份输入对账、厂商二进制验证或真机 Bring-up。

实施注：L1 无阶段证据时该入口仅检查声明；带阶段证据时另核对锁旁证据包与所列文件字节（格式见 [工具说明](../tools/README.md)），不替代签名、实机回执真实性及其内容审查。R11s 的现有板表仅声明 L1；联合检查通过不会证明该具体组合已做依赖闭环、冷启动或恢复演练。

**SDM660 / R11s 实施记录（方向 3.6）**：`python3 -B tools/vendor_bringup.py --check` 用[组合锁](../boards/qcom-sdm660-r11s/bringup.lock.toml)联验唯一板表、手机配方、共享 HAL、冻结槽位接口、PIL 摘要与 Stage 0–5 探测项。仓内 `local-declarations` 仅钉住现有声明，非第二份板表或四仓发行锁。外部 `release-bundle` 另验 §5.2 发行锁、四份显式工件和锁内绑定的来源清单；Core 版本与平台代次取本仓单源，外层各自版本独立、区间须覆盖 Core。逐阶只核记录绑定，缺证为 `NOT_PROVEN`，仿真不抵实机。格式与命令见[工具说明](../tools/README.md)。

---

## 7. 关联规范与索引

本标准与下列仓库内现行标准及设计文档共同构成完整约束面：

- [多形态产品与板级组合规范](多形态产品与板级组合规范-v1.0.md)：多形态产品验收、仿真板定位、手表能耗判据与支持状态报告口径。
- [能力分级与弹性伸缩架构规范](能力分级与弹性伸缩架构规范-v1.0.md)：六维正交能力分级、`BoardDesc` / 运行时探测输出 `HardwareCaps` 喂给 `berry-tierface` 的统一契约及运行期单调弹性降档标准。
- [驱动模型设计](驱动模型设计-v1.0.md)：驱动即持证应用、`devmgr` 硬件资源池、MMIO / IRQ / DMA 授权与热换机制。
- [产品配置层与槽位合同设计](产品配置层与槽位合同设计-v1.1.md)：`product.toml` 双键 schema、槽位合同四件套、`berry-assemble` 组装管线与 `svcmgr` `[slot]` 编排。
- [BCTS 兼容性测试套件设计](BCTS兼容性测试套件设计-v1.1.md)：L0 / L1 / L2 承诺面冻结件回放认证与能力基线核验。
- [版本管理标准](版本管理标准v1.0.md)：系统版本、平台 API 级别 `platform_level`、构建标识、安全级与生态包五轨道治理。
- [安全与硬件隔离设计](安全与硬件隔离设计-v1.0.md)：SMMU 设备域、内存安全扩展、度量启动与 `ramoops` 安全边界。
- [兼容子系统设计](兼容子系统设计-v1.0.md)：T1 / T2 / T3 分层边界及 EL2 虚拟化（S4）定位。
- [能力模型设计](能力模型设计-v1.0.md)：VMO、Resource、Handle 权限与迁移机制。
- [更新与 OTA 设计](更新与OTA设计-v1.0.md)：固件随包、A/B 槽回滚与度量链更新规范。
- [API 治理章程](API治理章程-v1.0.md)：L0 至 L4 分级承诺口径与演化纪律。
- [架构决策](架构决策.md)：ADR #12、#22、#24、#41、#46、#110、#113 及并行线 #82 / #83 / #84 / #85 原始立法记录。
- [hal 总体设计](../.agents/plans/hal/design.md)：`berry-hal` 五窄 Trait、GICv2 / GICv3 + ITS、`EOImode = 1` 中断直通与 `ramoops` 底层规格。
