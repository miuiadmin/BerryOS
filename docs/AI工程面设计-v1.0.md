# AI 工程面设计（开发期 AI：驱动工坊 + 移植工位）

> 版本：**1.0**（v1.0）｜2026-11-06

> 回答两件事：**AI 开发驱动，系统在哪支撑（§3 驱动工坊）；AI 移植软件，系统在哪支撑（§4 移植工位）**。
> 核心论点：对开发期 AI 的支撑**不是「把 AI 装进系统」，是三样公共底座——机器可读的活儿清单、机器可读的操作说明、确定性考场**。AI 在系统外干活（外部模型 + 工位应用），BerryOS 的结构性优势（驱动 = 用户态应用、能力钉死爆炸半径、QEMU 确定性验收）让「AI 大胆试错」第一次变得安全：写坏死自己、炸不穿内核、考卷零 flaky。**考试不变，考生可以不是人。**
> 挂钩：`架构决策.md` #48（本文索引）+ #38（三不赌——不赌 AI 理解任意语义 / 不作系统支柱 / 不挤占正确性预算；本文原样遵守：AI 是系统外的考生，不是系统组件）+ #46（devmgr = 活儿清单的数据源）+ #44（manifest 机器可读 = AI 友好化的包格式面）；`应用模型设计-v1.0.md` §8（运行时 Agent 面——本文是它的**开发期对偶**，「Agent = 普通应用、零特权 API」纪律两处共用）；`测试策略-v1.0.md`（考场纪律的出处）；`优化议程-v1.0.md` ②③（本文是它们的 AI 消费者面，不新开主线）。

## 0. 两张脸：运行时 Agent 面 vs 开发期工程面

AI 与 BerryOS 的关系是一扇门的两面——用电脑的 AI（运行时）与造软件的 AI（开发期）：

| 维度 | 运行时 Agent 面（`应用模型设计-v1.0.md` §8） | 开发期工程面（本文） |
|---|---|---|
| AI 在哪 | 系统内的普通应用（Agent） | 系统外的模型 + 工位应用（普通应用） |
| 干什么 | 用电脑：操作应用 / 调配资源 / 替人操作 | 造软件：写驱动 / 移植上游程序 |
| 系统给什么 | 语义树 / 输入注入 / 按-app 资源账 | 活儿清单 / SDK 面 / 确定性考场 |
| 共同纪律 | **「只有 AI 能调」的接口不存在**——Agent 与工位都走人类应用同一套机制，同一扇门、同一把能力锁 | |

两面互不越界：§8 不给 Agent 任何特权，本文也不给 AI 任何「快速通道」——它产出的驱动和程序，过与人写的**同一份**验收线。

## 1. 为什么 BerryOS 结构性适合（别人 AI 写驱动是裸奔，我们这里是进考场）

| 面 | Linux 上的 AI 驱动开发 | BerryOS 上的 AI 驱动开发 |
|---|---|---|
| 交付物 | .ko 装进内核（与内核版本锁死） | .bap 应用（#46：驱动 = 持证应用） |
| 写错的代价 | 内核态 panic / oops = 全机死 | 用户态 G1.5 = **只死自己**（每 boot 的现役矩阵实证） |
| 爆炸半径 | 全内存 | manifest 能力表钉死（MMIO 窗 / IRQ / DMA 区间；IOMMU #22 兜 DMA） |
| 反馈回路 | 真机 / kselftest，慢、人读 | QEMU 确定性标记：同输入同输出，秒级、机读、零 flaky |
| 材料 | 散落的文档 / 邮件列表 / 内核源码 | ABI 单源生成 + 协议 crate + manifest 模板 |

现役证据（考场的已建部分）：vblk / vnet = 完整用户态驱动（`VBLK ok` / `NET ok`）；hexyl 0.17.0 = 上游未改动移植（`HEXYL ok`，输出与宿主基准逐字节全等）；40 标记四跑 smoke = 机器可读验收线。**这些本来是给人建的基础设施，恰好也是 AI 需要的全部**——设计总原则 #2/#3（AI 友好化 / AI 测试友好化）的兑现点。

## 2. 三公共底座（「系统天然在哪支撑」的答案）

两个工位共用三样底座——这也是本文唯一的系统面增量主张，且全部「对人同样有用」：

### 2.1 机器可读的活儿清单（devmgr AI 面）

「哪台设备没驱动」必须是一份结构化清单，而不是人的记忆：devmgr 枚举 DTB → 未认领资源池 → 导出**设备任务书**（一台一条：总线 / 地址窗口 / compatible / 中断 / 现役驱动有无）。现状：`kernel/src/dtb.rs` walker 现役；枚举→池→匹配随 devmgr v2（`驱动模型设计-v1.0.md` §2）——本文增量只是池子的**导出格式**（一个既有功能的新消费面，不是新服务）。v1 期间的现实替代：QEMU 板卡清单 + 本文档族（AI 已可开工，vblk 就是样例卷）。

### 2.2 机器可读的操作说明（SDK 面）

AI 最怕的是过时文档——我们的答案是**文档即生成物**：

- **ABI 单源**：`tools/abi.toml` → `gen_abi.py` 三面生成 + `--check` 机器守卫（改 ABI 忘再生成 = FAIL）——编号 / 位 / 码 / 宽度永远与内核同源，AI（和人）不可能读到过时 syscall 表。
- **符号面**：berry-sys raw 绑定 + berry-libc shim 的[三态靶表](berry-libc-surface.json)按目标生成，见 §4.1–§4.2。d-0 的 189 是当时 std rlib 的强未定义上界，不是现行表的行数。
- **协议 crate 家族**：loader / fsproto / blkproto / netproto / virtio / fatfs「解析器即产品」（零分配零 unsafe + host 测试全盖）——AI 消费即得测试面，这是「SDK 不只是头文件」的现役形态。
- **manifest 模板**（#44 TOML）= 工程第 0 块砖：申请什么能力、提供什么服务，声明式可机读。

### 2.3 确定性考场（AI 的反馈回路）

同输入同输出是 AI 迭代回路的地基（噪声反馈 = 学习失效）：

- **确定性标记**：smoke 的整条纪律谱系（「标记不得建立在竞速上」/ 状态谓词 / 回声歧义消除 / 金丝雀三验）就是给机器阅卷立的规——40 标记四跑全绿 = 可机判的对错。
- **崩溃报告**：异常 dump（寄存器 / EC / FAR / SP）+ 遥测环已是机器可读雏形；hexyl 栈溢出破案（下行栈静默扎进映像 RW 页腐化 .bss，死状 casa UNDEFINED 与死因南辕北辙；修法加保护页后栈穿才成干净 D-abort，dump SP/FAR 直指映像上方保护页）就是 AI 读 dump 能干的活的人肉预演——当时 dump 不直指死因、需跨步推理，恰是「AI 读 dump 破案」的有力例证。欠结构化格式（优化议程 2.2 杀手锏）。
- **syscall 踪迹**：UserDebug/Eng + 显式 debug-gift 才注册内核派发钩子；`berryctl trace --syscalls --dump N` 消费 bsh 转交的一次性 Event，记录本线程 N 次探针调用。BSS 独立 64 槽环只取调用号/类、不透明任务与进程键、白名单标量和返回/计时，地址槽固定脱敏、不取用户缓冲；满环覆盖，显式 `dropped`/`seq_gap`。`0x83` op=12 只读导出 `berry.syscall-trace.v1`，宿主 `berry syscall-trace --json RECEIPT` 复用 `berryctl` / `berry-telface` 全帧验证器；生产靴无入口。
- **崩溃报告（receipt v1 已落，host-only）**：`berry crash-receipt --json` 将现有 x86 `EXC dump`、AArch64 `=== EXCEPTION`/exnsite、CBOX.LOG 与 104B DSTP 适配为单行 `berry.crash-receipt.v1`；寄存器、EC/vector、FAR/CR2、SP、原始 SHA-256、提交号与架构均在统一字段。CBOX 每条记录独立出件（不聚成一个 crash），DSTP 保持 `debug-stop` kind；AArch64 mapping 仅记在场 exnsite 快照且 `complete=false`，x86/缺席为 `NOT_COLLECTED`，缺少 ELF 时 `symbols.status=NOT_PROVEN`。这把 hexyl 栈溢出破案的人肉预演变为可离线复核输入，仍不声称完整页表走查或符号化。
- **断点与单步（RSP 调试靶 v1，2026-12-26 QEMU TCG 实证）**：内核 `debug_target.rs` 仅在 fw_cfg `opt/berry/debug-gift`（恰 1 字节 `1`）与 `opt/berry/build-type`∈{eng,userdebug} 双门下注册 EL0 调试异常回调并装配一个调试靶用户任务（入口 attach BRK，内核公布选定的断点地址）；production（无 gift）零入口、零 `DEBUG` 标记。v1 = 软件 BRK（`BRK #0xF000`，经靶自己的 code VMO 直映射落字）+ 单步（PSTATE.SS，`MDSCR_EL1.SS` 跨步前按需开、步到即关，跨步期间帧屏蔽 IRQ 封住调度窗口）；只截获调试靶进程自己的帧（TTBR0、ASID 与 code 区三重身份，RSP 线程号 = 靶进程 ASID 并经 `DEBUG target … asid=` 行公布，其他 EL0 任务的同立即数 BRK 仍走原杀链）；停点/继续/单步走 UART0 既有调试通道上的裸 RSP 帧（ktest 的 debug-stub 服务器不变），停止现场只取活 TrapFrame——104B DSTP 不变、`g` 给全 x0..x30/sp/pc/cpsr、人类行 `DEBUG stop pc/sp/x0..x30`，不伪造。唯一客户端 `berry rsp --unix … --breakpoint … --steps N --json`（回执 `berry.rsp-host-session.v1`）；`tools/smoke-rsp-target.py` 四腿：gift+userdebug 全链（命中 pc/sp/寄存器、N 步 pc 单调、移除后继续启动）、gift+user 拒、gift 无 build-type 拒、无 gift 零标记且 BRK 请求被拒。硬件断点/观察点仅 trapface decode，真板与 VMware/VirtualBox 均 `NOT_PROVEN`；调试靶未钉核、UART0 无 TX 锁（SMP 下他核日志可插入帧内，仅 `-smp 1` 实证），坏校验和/断连恢复只在 host 状态机层实证；调试寄存器被 EL2 陷阱的 hypervisor 上 gift 靴会被拒门。
  - **x86_64（6.8，OVMF/TCG 单核）**：同一 fw_cfg 双门通过后，`arch/x86_64/src/debug_target.rs` 在 bsh 启动前装配专属 CPL3 靶，临时开放 INT3 门。只接管该靶 CR3 与代码范围内的已布点 `#BP` 和已武装 `#DB`，在活 `ExcFrame` 上回退 INT3 的 RIP、还原指令并以 EFLAGS.TF 跨步重臂，步到即清 TF。COM1 复用 `berry-rspproto`，`berry rsp` 按目标描述选单字节 `Z0/z0`，`arch=x86_64` 回执的 148B `g` 只含实际保存的 16 个通用寄存器、RIP、EFLAGS、CS、SS。靶退出即撤映射、恢复门权限；无 gift 零 `DEBUG` 标记，非靶 INT3 仍走原致命异常路径。`tools/smoke-rsp-target-x86.py` 只证明仿真专用靶，不证明硬件断点、观察点或真机。
- **syscall 踪迹**：sys-tag 过滤踪迹（A-2 排障三轮实绩，一次性仪表未入库）≈ strace 等价物思路，常驻面化随可观测性 v2 trace 服务（`可观测性设计-v1.3.md` 已排期全类别含 syscall + 过滤谓词——雏形的自然归宿）。

## 3. 工位一：驱动工坊（AI 开发驱动）

工位本体 = **普通应用**（接 AI API 的工具型应用，自己也要过 manifest 能力门控）。**出网通路现状缺失（诚实对账）**：vnet 仅 ARP/ICMP 瞬态探针、socket 族 ENOSYS、TLS 无议程行——v1/v2 期间 AI 在宿主侧跑（BerryOS 只当考场，§2.1 的 v1 现实替代）；工位本体（v3+）落形前置 = 最小 TCP/IP 栈（P6 议程）就位，或改走宿主中转 / 本地模型形态（不经系统内出网）。流水线五步：

| 步 | 内容 | 备注 |
|---|---|---|
| 1 领活 | 读 devmgr 未认领池设备任务书；**人喂硬件描述进料**（datasheet 寄存器表 / 公开规范） | 进料是人的活——见下方诚实边界 |
| 2 生成骨架 | manifest（`type=driver` + `hw.match` + 能力申请表）+ 消费协议 crate；轮询版先行 | IRQ→channel v2 前不依赖（vblk 同款轮询） |
| 3 考试 | 确定性 QEMU 跑 smoke 式标记；失败喂回 dump / 遥测 / 踪迹，改完重考 | 同输入同输出 ⇒ 重考必可达、无 flaky |
| 4 上岗 | **人按「安装」**（责任锚点）→ appd 装载 .bap → devmgr 认领设备 | 分支键 = 任务书「现役驱动有无」（§2.1）：**有**（替换 / 升级现役）走**影子模式**——候选与现役**离线对拍**（同一输入集先后喂两版、比对输出，非同时挂设备——不碰 `驱动模型设计-v1.0.md` §2「认领即独占」），全等才转正；**无**（首装设备，未认领池主活源）验收即步 3 考场（确定性标记 + 写读回自洽对拍，vblk 模式）+ 真机面留人工确认点 |
| 5 运行兜底 | 崩 = 代号热换重启（优化议程 3.1；#28 / #46 应用链）；unsafe 配额进遥测（优化议程 3.2） | AI 写的驱动与人类写的走同一条监督链 |

**诚实边界（不赌 AI 万能，#38 同款纪律的工程化）**：

- AI 强项 = **模式驱动**的外设（规范公开、参考实现多：virtio 类 / USB 类 / I2C 传感器）；弱项 = errata / 未公开硬件 / 精细时序。设计答案 = 进料 + 影子模式，**不是「等 AI 变强」**。
- boot 关键三件（GIC / timer / 早期 UART，#12 豁免）不是工位对象——AI 写的是外设驱动：数量最大、模式化最强、崩了最不致命的那批，恰好也是微内核最该外提的那批。
- 考试不因考生是 AI 放水：确定性标记、基准对拍、能力门控一样不少——**考不过就退回重学**。

## 4. 工位二：移植工位（AI 移植软件）

G-eco 五步手工流程（hexyl 已走通）的模板化 + AI 化。四块砖：

| 砖 | 现状 | 欠件 |
|---|---|---|
| ① 靶面覆盖表 | [生成表](berry-libc-surface.json)与 `--check` 已接 `just test-host`，按符号和目标区分真实现 / 桩 / 缺失 | 链接成立不等于语义完整。如 `poll` 有 socket 快照路径，但忽略 timeout；调用方仍须验收阻塞行为 |
| ② 构建 + 运行回路 | 已有：`just build-user` → rootfs.cpio → smoke 四跑 | cargo generate 移植模板（优化议程 2.1）= hexyl 知识沉淀：musl target + shim + CRT0_SEED + 栈页参数化 + 基准对拍验收 |
| ③ 崩溃报告 AI 可读 | 雏形：dump 寄存器 / EC / FAR / SP | 结构化格式 + 映射布局快照（优化议程 2.2 杀手锏）——「报错直接喂 AI 可定位」 |
| ④ syscall 踪迹 | host codec + receipt + parser 已落：独立 family/schema，固定 96B 记录只含 syscall/class、稳定 task/pid、标量或 redacted hash、return/errno、vct/duration；receipt 显式 dropped/seq_gap，off 为零事件 | kernel bounded ring、traced 落盘与 QEMU `-icount` 仍待接线；`berryctl trace --syscalls --json RECEIPT` 只解析完整 receipt，坏 record/谓词/尾垃圾整帧拒绝 |
| ③ 崩溃报告 AI 可读 | `berry.crash-receipt.v1` 已落：x86/AArch64/CBOX/DSTP 适配与离线 verifier | `mapping.status=COLLECTED|NOT_COLLECTED` 且永不声称 complete；`symbols.status=resolved|NOT_PROVEN` 只受 `--elf-dir` 真实工件驱动——「报错直接喂 AI 可定位」但边界可机检 |
| ④ syscall 踪迹 | 无留存实物——A-2 排障一次性 sys-tag 仪表（三轮定位，代码未入库） | 常驻面化（strace 等价物）——随可观测性 v2 trace 服务（`可观测性设计-v1.3.md` 已排期，见 §2.3） |

流水线：上游 repo → 覆盖表查缺口（缺什么桩一目了然）→ 交叉编译 → QEMU 跑 → 读标记 / dump / 踪迹 → AI 改（补 shim / 调栈页 / 加桩）→ 迭代到绿 → 入 rootfs / 打 .bap。**上游逐字未动**（hexyl 纪律）——适配全在 shim 与配置侧。

### 4.1 链接与移植靶表

[生成器](../tools/libc_surface.py)汇合 berry-libc 的 C 导出、汇编入口、公开 Rust 函数、[桩宏](../user/berry-libc/src/stubs.rs)、[ABI 号表](../tools/abi.toml)和 [berry-sys 包装](../user/berry-sys/src/lib.rs)。`berry.libc-surface.v1` 以 `(symbol, target)` 为键；`aarch64` 和 `x86_64` 分列，后者按相应 `x86-guest-*` 特性开启时的源码路径判定。Rust 项使用限定路径，不等于裸 C 符号。例如 ARM 的 `berry_sys::berry_clock_read` 有实现，当前同名 C 入口缺 `#[no_mangle]`。

- `real` 只表示导出有实现路径，不保证服务在场、功能完备或符合全部 POSIX 语义。`stub_errno` 标出错误名与返回约定（置 errno、直接返码或负状态），`stub_success` 标出空操作或固定结果（含不置 errno 的 NULL）。`source` 是相对路径，`file_line` 从 1 起，宏取实参所在行。
- `missing` 表示缺少对应的裸符号或目标 ELF 有强未解析引用；ABI 在册不等于存在同名包装。表外名称未盘点。`return_width` 按位记声明宽度（数据项为存储宽度），无返回值和永不返回分记 `void` / `noreturn`，无签名或 Rust 聚合布局未判定记 `null`。`test_refs` 指向宿主表契约测试，不是客机执行证明。

### 4.2 再生成与目标证据

仓库根运行 `python3 -B tools/libc_surface.py --write`，复核差异后随源提交；`--check` 重算并逐字节对拍，符号重复、状态、数量、架构或行号漂移均失败。成功只输出一行 JSON，`rows` 是本次实际行数。`--selftest` 运行[隔离变异测试](../tools/test-libc-surface.py)。

工具只读已有的 `user/cargo-target`、`cargo-target`（另含 `cargo-target/x86-headless`）下 `<架构>-unknown-linux-musl/release/{stdhello,bsh}`，核 ELF 机器号后复用 [shim_audit](../tools/shim_audit.py) 的 `nm` 分类。无件或已剥符号且无可用证据时 `targets` 对应项为 `unknown`；有符号时记入 `measured` 及逐件结果。程序未引用的导出可能被 LTO 裁掉，不据此判缺；弱引用单列，强未解析优先于源桩，`nm` 出错直接失败。带符号的现场与净树证据不同，重产和复核应使用同一组输入；入库基线取净树。此表不是 POSIX 完整性证明。

## 5. 红线：与既有决策的对齐

- **vs #38 三不赌**：①不赌 AI 理解任意语义——工位只接「有确定性考卷的活」（驱动 / 移植都有机器可判的对错）；②AI 不作系统支柱——工位是普通应用，缺了系统照跑，底座对人同样有用（**AI 只是第一消费者**，这是不违 #38 的关键）；③不挤占正确性预算——codec/receipt/parser 是 host-only add-only 底座，kernel ring、traced 与 QEMU 腿仍挂既有可观测性窗口；本片不进入 G0–G5 正确性关卡。
- **vs §8 Agent 面**：零特权 API 纪律两处共用；本文不新增任何「只有 AI 能调」的接口——活儿清单 / 覆盖表 / dump / 踪迹对人类开发者与 CI 同样是资产。
- **考试权威**：AI 产出过与人写的同一份验收线（确定性标记 / 逐字节基准对拍 / 能力门控），**不设快速通道**；人按「安装」= 责任锚点。
- **安全**：AI 生成代码不是特权代码——manifest 能力表照申请、unsafe 配额照计、（v2）签名度量照走。恶意 / 劣质产出的最大攻击面 = 它申请到的那扇窗，圈死在设备地址范围。

## 6. 阶段化目标

| 时点 | 内容 | 验收 |
|---|---|---|
| v1（历史基线） | SDK 与确定性考场资产盘点；一次性踪迹仪表未留存 | 当前语义夹具与可机验入口见 §6.1 |
| v2 | 底座件五件：devmgr 未认领池导出面（随 `DEVMGR ok`）、靶面覆盖表 + `--check`（已落地，见 §4）、**dump 结构化（`berry.crash-receipt.v1` 已落 host-only）**、移植模板（议程 2.1）、syscall trace codec/receipt/parser 与内核环 | receipt 走 `cargo test --test crash_receipt` + `tools/test-crash-receipt.py --self-test`；AArch64 mapping 只记在场 exnsite、x86/缺席 `NOT_COLLECTED`、缺 ELF `NOT_PROVEN`；codec 验收 `cargo test -p berry-telface`、`test-syscall-trace.py --self-test`、`berryctl` host parser；靶表守卫挂 `just test-host`；移植模板挂议程 2.1 原行验收，导出面随 `DEVMGR ok` 顺带产出；内核环走 `tools/smoke-syscall-trace.py`（QEMU `-icount`）；**本文不新立 G0–G5 smoke 标记** |
| v3+ | 工位应用本体（驱动工坊 / 移植工位）——**实验轨道，不进承诺**（落形前置另含最小 TCP/IP 栈或宿主中转 / 本地模型形态，见 §3 出网对账） | kill criteria：确定性考场反复不过且无人进料补强 → 工位永久停「辅助位」（人可用 AI，验收照旧），不立项系统集成 |

### 6.1 可组合的 AI 测试流程

**测试接口可扩展，生产权限不扩张。** 注入端只在明确选定的测试环境工作。生产构建沿用应用验签、调试门控和最小句柄授予，不因测试脚本或 AI 调用者身份而放行。穿戴语义按需读取，超额报错，不添加常驻采集。视图热更只接纯数据：APP_RELOAD 仅由 UserDebug/Eng + debuggable + 显式 debug gift 开启，BUI1 在渲染与语义检查后原子提交。

**原生服务预检与实跑分账**：`berry dev-loop --service A [--service B]` 只验证 ARM64 静态 ELF 并计算候选摘要。不得按次数、文件名或源码目录项数生成行为，预检和宿主模型都没有客机健康证明。`tools/smoke-dev-loop-service.py` 仅在非生产 `warm-count` 测试槽使用两份独立编译、逐字节绑定的候选。预装后由 `svcmgr` 在同一次启动中逐代选取，走原有受控重启：保存、验档、停止、重授最小句柄、恢复、独立探针及服务行为核对。候选文件名、代码和句柄均不得来自请求；禁止进程内换码。

只有两次完整生命周期、不同候选及实际服务输出都吻合，才可报告 `berry.dev-loop-e2e.v1`、`layer=native-service`、`transport=rootfs-reemit`、`iterations=2`。坏 ELF 在提交前拒绝和运行中失败后的恢复分别验收；`tools/smoke-warm-restart.py` 的 ABI、schema、CRC 和超时负例须实收 `cold_reset`，不记为 `Healthy`。不据此宣称可上传任意代码、生产可调试或第三方服务已接入。

| 阶段 | 设计与机检验收 | 当前落点 |
|---|---|---|
| 离线快照 | 保存显式输入与独立金样；同一输入两次输出一致，顺序、动作声明和字段漂移应失败，不输出部分成功 | `berry semantic-snapshot --input … --expect … --json`；见 [CLI 指南](../tools/berry/README.md) |
| 离线语义树 | P0 父子关系确定性森林投影：多根（`parent_id=0`）合法；外部父引用显式保留并列入去重缺失父列表，不伪造父节点；整树模式拒绝外部父；重复 ID、父指针循环两模式皆拒、自父在共享解码层已拒；输出平铺不递归嵌套、投影有界迭代式 | `berry semantic-tree --input … [--whole-tree] [--expect …] --json`；见 [CLI 指南](../tools/berry/README.md) |
| 宿主集成 | 真正的生产解析、投影和仲裁配上可替换存储、时钟与输入；夹具须可独立重现，正例与预期负例分别取证 | 逐模块挂入 `just test-host`；夹具测试不是设备回执 |
| 无头与窗口 E2E | 启动固定构建和干净测试盘，经各自输入路径点击、滑动、输入；以稳定的语义或设备输出判断，不以固定休眠或串口代替窗口输入 | `berry test plan`（§6.2）跑 ARM64 EFI 测试桌面语义点击、画面稳态与真实 bsh；dev-loop 在 x86 headless OVMF 真靴中走 `mkbui → FAT16 data disk → berryctl reload`，以 ARQ/AAK、两代语义稳态和坏/旧包拒绝作断言；原生服务 dev-loop 另走 ARM64 rootfs re-emit + 6.3 controlled warm restart，健康和新行为均须命中；跨应用、滑动、文本和 ARM64 等价性分别验收 |
| 热更与调试闭环 | 比对更新前后语义、句柄范围、失败回滚和退出；开发与生产构建分别验收 | 纯数据 `berry.dev-loop-e2e.v2` 在 ARM64 rootfs 和 x86 FAT16 上逐请求对拍 `ACK → 活动槽摘要 → 稳态`；坏包和陈旧代仅应答拒绝并读回原槽。`reload-assert` 在线与离线证据互斥；`semantic-stable` 不是 P0、像素或权限证明，详见[同次对账](rounds/2026-12-31-reload-active-proof.md)。原生服务保留 `berry.dev-loop-e2e.v1`、6.3 受控重启、健康与行为双断言；坏 ELF 保留旧服务。QEMU 软件 BRK 与单步已实证，硬件 BP/观察点 `NOT_PROVEN` |

**合成测试数据（`berry.fixture.v1`）**：`berry fixture gen --seed N --kind contacts,sms,photos,notes,tree --out work/` 只创建新的宿主目录，拒绝空集、重复、未知种类、超帽与已有目标。`manifest.json` 为 UTF-8 JSON `{schema,seed,files}`，`schema` 固定为 `berry.fixture.v1`，`seed` 为无符号 64 位整数。每种一条 `{kind,app_id,path,count,sha256,fs,admission}`，按下表排序；`sha256` 为原文件字节的小写十六进制摘要，`count` 为记录数（照片为未删除数），`fs` 是随 CLI 编译的应用清单声明或 `null`。各类独立用 SplitMix64，初态 `seed XOR 序号`（从 1 起），首值模 3 加 1 为默认条数；`--count` 统一指定正数但仍消费首值。无时钟、真实用户数据、凭据或设备操作。

| kind | `DATA/` 下的宿主相对名 | 数量上限 | 合成 JSON 语法 |
|---|---|---:|---|
| contacts | `CONTACTS/CONTACTS.JSN` | 10 | `{schema:1,records:[{name,phone,star}]}`，Test 加 4 位十六进制、`555-01xx`、布尔 |
| sms | `MMS/MMS.JSN` | 3 | 同一封套，`{thread,peer,text}`；序号从 1 起，每会话一条，合成号码与 ASCII 短文 |
| photos | `PHOTOS/PHOTOS.JSN` | 12 | 应用原生 `{"schema":1,"del":"…","fav":"…"}`，各 12 位 `0/1`，无空白或尾换行；仅样张删除/收藏位，不生成照片资产 |
| notes | `NOTES/NOTES.JSN` | 16 | 同一 records 封套，`{title,text}`，编号和合成 ASCII 文本；当前无 NOTES 应用 |
| tree | `APPDEMO/TREE.JSN` | 40 | `berry.semantic-fixture.v1` 的 `regions`；根及其直接文本子节点，复用 `semantic-fixture` P0 编码检查，不是设备帧 |

路径为固定大写 8.3 子名。私树准入须清单 ID 匹配且声明 `fs=["$appdata"]`，此时 `fsmgr` 才能把逻辑 `DATA/<APP_ID>` 映至 FAT `SBX/<APP_ID>`。缺清单、无 fs 或公共 `rootfs` 均记 `admission=refused`；生成文件不等于注入授权。CONTACTS/MMS 的私树实读与跨域负例见 [10.7 回执](rounds/2026-12-27-fat-private-tree-boot.md)。PHOTOS 另核实包内 `rootfs` 声明，向一次性公共 FAT 根放 `PHOTOS.JSN`，以两次 QMP 取屏的网格差异验证消费；启动器 `SEMTREE` 只用于定位按钮，绝不当作相册条目。生产镜像不带这些数据。[机检与取证命令](../tools/README.md#确定性测试数据57)。

**离线语义树投影**：BerryUI 的 P0 `parent_id` 直接取保留树父容器 ID，父容器常无语义记录，且父槽失效时归 0——快照因此常含指向输入外的父引用并可有多根（协议面：`parent_id: 0` 为根、不得等于 `node_id`）。`berry semantic-tree --input … --json` 复用 `semantic-snapshot` 的完整 P0 解码（64 KiB 上限、残片/坏记录/自父同门拒绝），把记录投影为 `berry.semantic-tree.v1` 确定性森林：所有输入节点按原序、逐节点 `parent_id` 与按输入顺序的 `children`、根列表与去重缺失父列表、完整标签/动作/状态/几何。默认模式显式保留外部父引用、不伪造父节点；`--whole-tree` 断言无外部父（多根仍合法）。重复 ID 与父循环两模式皆拒（退出 7）；投影有界迭代式，报告平铺无深嵌套。`--expect` 整对象对拍沿用离线快照纪律（文件错误 6、对拍失败 7、不输出部分成功结果）。零设备接触：不抓帧、不注入、不唤醒会话，报告不是客机回执。

**BUI1 源码契约**：`tools/mkbui.py pack` 顶层仅接收 `node` 列表（1–256 项），每项只允许必填 `kind` 和可选字符串 `label`。`semantic_id`、`action`、拼错的字段或嵌套表没有 BUI1 编码，必须报错，节点序号从 1 开始。编译成功后才在输出目录内原子替换文件；失败时不得继续把旧文件当作本次更新。调试消费端仍须重新获取权限并核对预期代数；即使内容相同也不得跳过检查。

机检：`python3 tools/mkbui.py --selftest` 和 `cargo test --locked --offline --target "$(rustc --print host-tuple)" --manifest-path user/berry-svcctl/Cargo.toml --test bui_tool_parity`，覆盖两次编辑、错误不产新件、不覆盖上一代、失权与陈旧代拒绝。

**单文本控件宿主闭环**：在仓库根运行 `cargo test --locked --offline --target "$(rustc --print host-tuple)" --manifest-path tools/berry/Cargo.toml --test bui_semantic_loop`（需 Python 3.11+）。两次编辑同一源码并调用 `mkbui.py pack`；同一双缓冲 `BuiReloadSession` 的应用校验只接受一个 `text`、1–32 字节有效 UTF-8，不截断。提交后从活动快照更新同一 BerryUI 节点，每帧布局、绘制到内存并导出 `dump_a11y_snapshot`，连续两帧交给独立 `berry semantic-stable --json` 进程核对手写金样。验证换文后字形和像素改变、旧金样退出 7、损坏或撤权后代数、内容、像素和语义保持不变。权限上下文是宿主测试输入，帧号是宿主采样序号；不涉及线上授权、输入注入、客机热更或窗口呈现确认，也不验证任意 Unicode 字形覆盖。

**双文本控件宿主闭环**：同一测试目标另用 `mkbui.py pack` 连续编译双 `text` 编辑（含分别只改一项）。两项均通过上述标签校验才提交；同一 BerryUI 列容器及两个保留文本节点逐帧布局、绘制，分行核对字形和像素。每次连续采样两帧完整 P0（容器和两个子节点），用 `berry semantic-stable --tree --whole-tree --json` 对拍独立手写整树金样，旧金样退出 7。第二项损坏或撤权时，首项也不得更新；复核代数、活动字节、两行像素与整树。沿用上述宿主边界，不代表客机回执。

### 6.2 声明式计划与离线回执（`berry.test-plan.v1`）

`berry test plan <file> --console <run-dir>` 只接显式的 Unix 测试会话。测试版 bsh（默认关闭的 `test-plan` 特性）须同时满足非生产形、只读启动卷 `etc/test-plan` 内容逐字为 `berry.test-plan.v1`，并在串口响应本次挑战。窗口另需干净数据盘 `GUI8.SMK`；输入走 RFB，控制端通过 QMP 独立取屏。缺门、缺证据、超时或首个断言失败均停，不以发送当执行。生产无计划入口、无新增能力。

单文档 UTF-8 YAML（≤64 KiB，禁止锚、别名、未知键），根为 `schema: berry.test-plan.v1`、`id`、有序 `steps`（1–64 步）。每步必填 `id`、`kind`、`assert`、`timeout_ms`（1–60000）；计划和步骤 ID 用 1–48 个 ASCII 字母、数字、`_` 或 `-`，步 ID 不重复。断言为非空字面 `contains`、逐行 Rust 正则 `matches`、`stable: true` 或 `exit_code`；壳输出断言可同时要求退出码。无脚本、插值或宿主命令。

| kind | 入参与判据 |
|---|---|
| `tree` | 当前启动器 `SEMTREE` 完整帧界、同帧 `SEMTARGET` 与 click ready；解码 P0、校验森林和 Activate，按导出内容 `contains` / `matches`。GUI8 每靴只导出一次，动作消费后不得重用。 |
| `snapshot` | `target` 为前一步树 ID 时核对语义标签并钉住当前屏，派发前再取屏，画面漂移即停；`stable: true` 则独立采集两次相同的非空 RAMFB RGB，中间至少等 120 ms。步超时必须大于 120 ms，否则连接前拒绝整份计划。重放检查总耗时下限和采样序号；这不能独立证明两张图的采集时刻，也不把重读旧 P0 算成两帧呈现。 |
| `tap` / `swipe` / `input` | `target` 引用尚未消费的树 ID、`target_id` 为树中正整数节点 ID。tap 只接同帧 APPDEMO 按钮，也接受 `target_id: SEMTARGET`，即在本次导出中找到与该回执逐字相同的 P0 节点后绑定其 ID；缺失或漂移即停。swipe 在可见页容器内按 `args: [left]`（或 right/up/down）发物理手势，不授予 Adjust；input 只向已聚焦可编辑节点发送 `text`（1–64 字节可打印 ASCII）。动作须有新设备输出命中 `contains` / `matches` 且前后屏幕改变；无原始坐标或坐标兜底。 |
| `shell` | `target` 为单条 bsh 内建（uname/sysinfo/pwd/uptime/echo/type/free/ps/ls），`args` 至多 8 个 `[A-Za-z0-9._/-]+` 字面参数，空格拼合 ≤96 字节。按本次界标之间的真实输出和 `$?`（默认期望 0）验收，回显不计。 |
| `sleep` | `args: [毫秒数]`，1–5000 且小于步超时；须额外断言 `stable: true`，时间本身不是证据。 |

标准输出为一份 JSON 回执：`schema`、规范化 `plan`、`gate`（挑战、应答与屏幕几何）、`steps`（执行前缀，每项有 `id/kind/status/evidence/reason`，含设备行、取屏序号与 SHA-256、实际目标 ID 或壳退出码）、`status: PASS|FAIL`、`failed_step`、`sha256`（将该字段置为 `""`，按结构声明序对紧凑 JSON 求 SHA-256）。`berry test plan --verify <receipt>` 不连设备，重算摘要和断言，检查证据完整性、顺序与首败截断；仅完整 PASS 退出 0，已核实的 FAIL 仍退 8。摘要检测改动，不认证提供者或未采集帧。夹具见 [desktop-smoke](../tools/fixtures/test-plans/desktop-smoke.v1.yaml) 与 [desktop-fail](../tools/fixtures/test-plans/desktop-fail.v1.yaml)。

### 6.3 节点动作矩阵（5.9，宿主合同）

`berry semantic-action --request request.json --context context.json --frame frame.bin --json` 一次只规划一个动作。请求 `berry.semantic-action.v1` 含正 `seq`、`node_id`（u32）、正 `frame_id`（u64）与下表的 `action`。独立 `berry.semantic-action-context.v1` 夹具绑定同一 `node_id`、整帧小写 `frame_sha256` 与单项 `capability`。只接受 `form=desktop`、`screen_on=true`、`gui8=true` 且 `production=false`；手表、无屏、熄屏、缺能力在读帧前失败。夹具不是设备凭据，不查会话、不轮询。

| `action`（闭集） | 独立能力与当前 P0 节点 | 结果 |
|---|---|---|
| `{"kind":"input","text":"搜索"}` | `text-edit`；Text，Focus + TextEdit，且为帧内唯一焦点 | 复用 TE v1 构造器；搜索格按 P0 回读限 1–32 字节 UTF-8，拒控制字符、行/段分隔符及 `SEMDISPATCH` / `BUISWAP`；仅报字节数和 TE 帧摘要 |
| `{"kind":"swipe","direction":"left"}` | `swipe`；Document 页容器。P0 v1 无 Swipe 位，Adjust、Activate 或页角色均不单独授予滑动权 | 仅 `left` / `right` 单页意图，不接起止坐标、距离或时长，不生成指针序列 |

两份 JSON 各至多 1024 B，拒未知键、重复键、跨动作载荷及尾随对象。帧沿用 `semantic-stable` 的 LE u64 帧号 + P0，按 TREE_QUERY 限 40 × 52 B；先校验完整森林，再按唯一节点号检查可见且未禁用，坏尾、环、超限或漂移均整次失败。`berry.semantic-action-receipt.v1` 的 `dispatch=node-id` 仅指宿主规划，`status=planned`、`sent=false`、`guest_confirmed=false`。帧号与摘要只对拍夹具，不认证来源或跨会话新鲜度。

**证据分层**：GUI8 `SEMDISPATCH <node_id>` 仅在 `smoke && !prod_form` 下执行 Activate；签名搜索格 TextEdit 走互斥的 `prod_form && !smoke` TREE_QUERY，签名 Adjust 是调页而非滑动。§6.2 的 RFB 按键/物理手势不作本命令后备。GUI8 节点输入与滑动分别为 `NOT_PROVEN`，详见[复验命令](../tools/README.md#节点动作矩阵59)。

### 6.4 签名会话的节点 Swipe（5.12）

这是独立于 §6.3 规划器的 **TREE_QUERY** 实验动作 `OP_SEM_SWIPE=0x07`，不是新 syscall 或 P0 位。沿用 `prod_form && !smoke`、专用通道、递增请求号和 Ed25519。`svcmgr` 只向显式 `desktop`、具有 framebuffer 的会话发 `2w` 专域锚；watch、无屏、未声明形态或伴签冲突都没有这项能力。`2`、`2t`、`2s` 和 Activate 不授予 Swipe。

TS v1 固定 60 B，字段按偏移列出，多字节整数小端：`0: TS 01 00`、`4: seq u32`、`8: node_id u32`、`12: frame_id u64`、`20: SHA-256(LE64(frame_id) || 整个 P0)`、`52: 0x07`、`53: 1 左 / 2 右`、`54: 位移 u16（页宽的 550–750‰）`、`56: 采样跨度 u16（48–180 ms）`、`58: 两个零字节`。紧跟 64 B 伴签，覆盖 ASCII `BerrySwipe-v1:`、当前页号 u8 和完整请求。32 B 应答复用 TS 标签、seq、1 B 状态和全零尾部。越界载荷可以被验签并报告 `MotionOutOfRange`，但生成不了可执行的 Motion。

派发前复核最近成功发布且未被新呈现取代的帧、现场全树、前台和 **当前页的真实句柄**。同一节点的按下、两次移动、抬起在独立的 BerryUI 手势判定器内一次校验，只有完整的 `Press → DragStart(X) → DragMove → DragEnd` 交给 `SwipePager::on_msg`。松手速度与位移决定翻页，帧循环推进吸附，落定后才回读。距离与时长是签名会话的采样参数，不是坐标或等待承诺。失败不修改页面；防重放序号照常消耗。[复验与证据边界](../tools/README.md#签名会话的节点-swipe512)。

## 7. 与既有文档的挂钩

- `架构决策.md`：#48 本文索引；#38（红线）/ #46（活儿清单数据源）/ #44（manifest）。
- `驱动模型设计-v1.0.md`：工位一消费 devmgr 授权链；驱动工坊 = 「驱动 = 持证应用」的第一 AI 消费者。
- `应用模型设计-v1.0.md` §8：运行时 Agent 面（对偶）；零特权纪律共用。
- `优化议程-v1.0.md`：②③ 的 AI 消费者面（2.1 / 2.2 / 3.1 / 3.2 显式化），不新开主线。
- `测试策略-v1.0.md`：确定性考场纪律的出处（AI 测试友好化的产品面）。
- `可观测性设计-v1.3.md`：砖④ 的 syscall trace 内核环与 host codec/receipt/parser 已落（`berry.syscall-trace.v1`、独立于调度 ring）；traced 落盘与过滤谓词服务仍归 v2 trace 窗口；§2.3 遥测环 / dump 本就是其资产域。
- `兼容子系统设计-v1.0.md`：T1 原生重编译的规模化形态 ≈ 移植工位的服务化（远期互指，互不依赖）。

## GUI 冒烟：已呈现帧的语义回执

`tools/gui8-smoke.py --only-a --semantic-frames` 在带 `GUI8.SMK` 哨兵的 Boot A 核对 launcher 的页面语义锚。采样只在现有帧回调确认呈现后发生，按需走 BerryUI P0 编码；串口仅发当前页的一条记录，不导出任意应用的树。`--semantic-frames` 控制宿主验收，不控制客机采样。

- **点击前**：收到 `launcher: click ready` 时，检查其前是否恰有四条完整的 `launcher: SEMFRAME <帧号> <104 个小写十六进制字符>`。帧号为 `u64`，从 1 开始严格递增，允许跳号。两次翻页和复位须得到 `0→1→2→0`，前三页节点 ID 互异，末次回到首帧的节点 ID。
- **停机后**：读完 Boot A 串口尾部，按同一规则复核完整日志。就绪前多余、截断或夹杂同名残片均失败；就绪后只要再出现 `SEMFRAME` 就失败，即使缺前缀、格式错误或没有行尾换行。
- **常态隔离**：`--normal-boot` 无哨兵，始终要求全日志零 `SEMFRAME`，不与语义开关组合。带哨兵但未选语义检查的 Boot A 以及 Boot B 不限制回执条数。

`python3 tools/gui8-smoke.py --self-test` 离线覆盖晚到、残片、序号越界及常态泄漏等正负样本。回执不替代像素可见性、全树在线 API、语义动作执行或热重载验收。

### 离线多帧语义稳态断言

BerryUI 与 guiproto 的 P0 动作只有 Focus、Activate、Adjust、TextEdit。Adjust 不是滑动授权；坐标层 RFB swipe 也不赋予节点该权限。`semantic-tap` 仍只消费 Activate。需要判断交互后的语义是否稳定时，使用独立采样而非固定休眠：

```sh
berry semantic-stable --frame first.frame --frame middle.frame --frame last.frame \
  --expect golden.json --json
```

- 按采集顺序传入 2–32 个普通文件。每文件为宿主离线封装：8 字节小端正 `u64` 呈现帧号，紧接该帧完整非空 P0（52 字节记录串，载荷至多 64 KiB）。采集端可写入 `struct.pack("<Q", presented_frame_id) + p0_bytes`；帧号来自同一次运行的呈现回执，而非参数序号或重读计数。此封装不改变 P0、`SEMFRAME` 或 `SEMTARGET`。
- 首帧可为任意正序号，此后逐帧加一。缺帧、同帧重用、别名或拷贝重放、倒序均失败。独立金样（至多 1 MiB）只读一次。默认逐帧按 `semantic-snapshot` 解码并对拍完整 `berry.semantic-snapshot.v1` 对象，包括节点顺序、父子关系、几何、动作、状态和标签；中途漂移后恢复也失败。例如翻页 `0 → 1 → 2 → 0`，提交四帧在第二帧失配；只提交首尾两帧也因缺帧失败。
- `semantic-stable --tree` 逐帧复用离线语义树投影，对拍完整 `berry.semantic-tree.v1` 金样，含 `mode`、有序 `nodes`、`children`、`roots` 和 `missing_parents`。`--tree` 保留外部父（`partial`）；`--tree --whole-tree` 要求每帧所有非零父均可解析（`whole-tree`），多根合法。`--whole-tree` 依赖 `--tree`。两种树模式都拒绝重复 ID、父循环；中间帧损坏或树变化即整批失败，沿用相同帧号、预算及输出约定。
- `--json` 成功仅一行 `berry.semantic-stable.v1`，含 `status: stable`、`frames`、`frame_ids`、`source: offline-file`、`guest_confirmed: false`。文件错误退出 6，协议或对拍失败退出 7，仅输出错误事件。命令不访问设备、不注入、不等待；只断言本批样本，不认证采集来源、不检测被篡改的帧号或跨调用整批重放，也不证明未采样帧、客机动作执行或像素结果。

### GUI 冒烟：语义点击臂（SEMTARGET → `berry semantic-tap`）

`tools/gui8-smoke.py --only-a --semantic-frames --input-path vnc --semantic-tap-cli <berry>`（其他旗标组合显式拒绝）在带 `GUI8.SMK` 哨兵的 Boot A 上把「真实 P0 元素 → `berry semantic-tap` → APPDEMO → 呈现与返回」整条链接通：

- **客机侧（一条回执）**：与上述页锚回执同门同拍——`smoke && selftest && has_input && 非 fg` 的采样点一次 `dump_a11y_snapshot`，Done 态样本（`snap_to(0)` 复位后首帧 = 点击前末帧，与第 4 条 SEMFRAME 同帧）对 **APPDEMO 所在 page0 输入格**发一条独立命名 `launcher: SEMTARGET <帧号> <104 个小写十六进制字符>`。目标经节点关联定位：`slot_is_app` 认格 → 该格 `cell` 节点在 a11y 侧表中的条目序号 → 序号过快照有效条目数守卫、记录标签长度/角色与条目一致——不伪造节点、不定死节点 ID；任一环失配不产记录。与 SEMFRAME 形同而名异（互非子串），#98 四条规则不受扰。常态零采样零打印。
- **宿主验收（就绪时 + 停机后终态各一次）**：恰一条且在 `click ready` 前，晚到/残片一律失败；帧号 == 末条 SEMFRAME 的帧号（点击前末帧）；解码后独立核对 UI cell0 的几何与角色——P0 中心 == `cell0_center`、ROLE_BUTTON、含 Activate 且可见未禁用、矩形界内、标签为 UTF-8。
- **注入执行**：宿主建临时显式 run 目录（`meta.json` 的 `display_mode` + QMP `query-vnc` 查得的本机 `vnc.port`，不猜端口）与有界 52B P0、经独立检查构造的完整期望（`berry.semantic-snapshot.v1` 全对象），以真实 subprocess 调用 CLI（无 `--dry-run` = 真连 RFB 真发指针事件），验证结构化响应（`schema`/`status: sent`/坐标/`screen`/`node_id`/`guest_confirmed: false`）。`sent` 只证宿主已写出两条指针事件——**客机执行仍由 CLICK、`app APPDEMO up`、出窗、返回键与超时等原有标记面断，不以发送当执行**；任何失败立即失败，不回退坐标或 QMP 注入。
- **常态隔离**：`--normal-boot` 仍要求全日志零 `SEMTARGET`；带哨兵但未选语义检查的 Boot A 与 Boot B 不限制回执条数（老 `--semantic-frames` 日志兼容）。
- CLI 自身的离线规划、期望比对与 RFB 门归 `tools/berry` 自测与实靴；`gui8-smoke --self-test` 只覆盖宿主侧反例（晚到、几何/角色漂移、响应漂移、失败不回退、限定门），零 QEMU。
