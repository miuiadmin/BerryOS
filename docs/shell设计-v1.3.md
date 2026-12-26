# Shell 设计（bsh 与命令行生态）（v1.5）

Type: standard
Status: current
Updated: 2026-12-15
Version: 1.5.0

> 回答三件事：**用什么 shell、配哪些命令、管道怎么实现**。
> 本标准规定现行生效的 `bsh` 命令行、内建命令与管道契约；终端优先（CLI-First）全栈闭环演进目标（用户态伪终端 `ptyd / consoled / berry-vt / bmux`、`ProcessArgs v2` 全双工流式继承与 `/svc` 服务发现、`bsh` 3.0 词法/AST 脚本与 `Job + SuspendToken` 作业控制、`sandbox` 能力裁剪及 `bed / less / btop / lscap / btrace / bdbg` 完整工具链）分别见 [pty 总体设计](../.agents/plans/pty/design.md)、[bsh 总体设计](../.agents/plans/bsh/design.md) 与 [cli-suite 总体设计](../.agents/plans/cli-suite/design.md)。
> **v1.5.0 修订（2026-12-15）**：扩展 §2.3.1 文件条件，原来双字段未支持的 `-e/-f/-d/-s` 现在按既有文件能力求值；未获得能力仍返回 2。
> **v1.4.0 修订（2026-12-15）**：§2.3 新增 `test` 和 `[` 条件内建，补录已有 `boot-events`；按 §4 属 MINOR。原文件路径保留供既有引用。
> **v1.3.1 修订（2026-12-09）**：增补 §2.5「无头服务器管理终端契约」，明确 `server-headless` 下串口管理通道（`mgmt:serial`）与网络管理通道（`mgmt:net`）分离声明、`berryctl` 与 `ps` 迁向 `/svc` 服务发现与 `--json` 机读输出，以及不以 GUI 或 `berry-launcher` 存在为前提的跨形态边界。
> **v1.0.1 修订（2026-11-18）**：升格 Curia `Type: standard`；补齐第 21 内建 `export` 与 `processargs v1.1` 环境变量传递现状，明确 v1/v2 外部命令缓冲执行与 `gift` 传递的适用边界，并将 3.0 全栈终端演进统一锚定至对应模块总体设计。
> **v1.1.0 修订（2026-11-19）**：作业控制 v2 过渡面入册——行尾 `&` 后台单段外部命令与第 22、23 内建 `jobs`/`kill`；`$!`、退出收杀与 Ctrl-C 的范围见 §2.2，过渡面边界见 §5。
> **v1.2.0 修订（2026-11-20）**：遥测读口刀补第 24 内建 `free`（内核 `0x84` op=1 单源），§2.3 名单与 §3 系统与网络行随滚。
> **v1.3.0 修订（2026-11-24）**：并入 v1.2.0 之后四把刀的文档欠账（引号与统一分词器、脚本执行与分号注释、`ps` 内建化、`berry-term` 监督语义），并随[全栈遗漏清偿刀](../.agents/plans/2026-11-24-bsh全栈遗漏清偿刀实施设计.md) 滚版；内建名单由 24 件补齐为 27 件，§2 至 §5 同批补齐。按 §4 属 MINOR：被改的输入原先落在错误退出码与缺陷态上，本刀把它们拉回契约集之内并扩展语法能力，不计破坏（§4 MINOR 条：把缺陷态输入拉回契约集的修复不计破坏，逐条登记在修订行）。其中原先能跑、本刀起改报 usage 2 的误用输入逐条列此、不藏在通则之后：无参内建带参（`clear x`、`dmesg -w`，原忽略参数照跑）；管道段名命中内建（如 `echo a | hexyl`，原改派 `bin/` 同名外部件、码 0）；`kill "" %1`（原按 `%1` 杀 1 号作业、码 0）；空字段与引号两端空白作实参（`cat "" f`、`sleep "" 1`、`mkdir "" d`、`rm "" f`、`cat " f "`、`source " f "`、`. " f "`、`run "" x`、`run " x"`，原裁掉首尾空白后执行）。另有退出码不是 2 的两族：`type "" echo` 一族（空字段或引号两端空白作 `type` 的名字）由命中码 0 变 ` not found` 码 1；`A=1 $E B=2`（E 未设）由整段落表码 0 变 127、A 不落表。其余结果会变的既有输入按面如下，逐条清单见该刀谱「行为变化汇总」。
> - 路径面：`cat /etc/mtab`、`ls /etc`、`cd /`、`bsh /x.sh`、`source /x.sh`、`> /x` 由 usage 2 变真执行；`cat /`、`echo hi > /` 由 usage 2 变 `bad path` 码 1；裸 `ls` 在 cwd 非根时改列 cwd；`cd .`、`cd ..`、`cat ./x`、`ls .`、`ls ..` 由 127 变真结果；`mkdir /`、`mkdir /..`、`rm /` 由 usage 2、`rm .`、`rm ..`、`rm a/.`、`rm a/..` 由 127 变 `bad path` 码 1，`mkdir .`、`mkdir ..`、`mkdir a/..` 由点段当普通名下发（建成点段名目录、码 0，或由服务端报错）变 `bad path` 码 1；`echo hi > .`、`echo hi >> ..` 由建成点段名文件变 `bad path` 码 1；过预检的超长路径由 `fs unreachable` 变 `bad path`（码仍 1）。
> - 语法与派发：引号三件、`;` 顺序链、词首 `#` 注释、`$0`、`source` 与句点、`bsh <file>` 脚本执行入册；`run ls -l`、`run bsh T.SH` 由 usage 2 变真执行；`X=1 cmd` 由整行落表变执行命令且 X 只进该命令环境，`X=1 Y=2` 由 X 得 `1 Y=2` 变逐词落表；`echo " a "` 得 ` a `、`echo a  b` 得 `a b`、`echo -n a` 不换行，`echo "-n" a` 由输出 `-n a` 变不换行输出 `a`（引号包住的 `-n` 同样算旗标）；未引号的 `2>`、`&>`、`<` 由静默成字面变 usage 2；管道段名命中内建由改派同名外部件变 usage 2，段首 `run` 是逃生口；`a & # c` 由前台变后台（注释内的 `&` 仍不剥）；`$X 1 &`（X 的值是内建）由 127 变「内建不可后台」码 1。
> - 余文口径：内建身份与带参判据取展开后的字段——`cd<TAB>x`、`export  -p` 由 127 变内建；行首展开为空的词不占位（E 未设或为空时 `$E pwd` 由外部件变内建，`$E exit 5` 由 127 变带码退出）；展开为空的参数不算带参（`uname $E` 由 usage 2 变执行，`export $E` 由 usage 2 变列显，`export $E K=V` 由 usage 2 变落表，`export $K`（K 的值是合法名）由 usage 2 变幂等确认；连排消失词之后只剩 `-p` 或一个合法名的（`export -p $E $E`、`export $E name`）同由 usage 2 变列显或幂等确认；展开后无字段的词不再使 export 落 Mixed 或多带空格）；无参内建带参一律 usage 2（`clear x`、`dmesg -w` 原为照跑，`N="uname -a"` 后 `$N` 原为 usage 2、结果不变）；余文是字段以单空格拼接——`type a  b` 的诊断名变 `a b`，`kill "" %1`、`cat "" f`、`sleep "" 1`、`mkdir "" d`、`rm "" f`、`cat " f "`、`source " f "`、`. " f "` 由执行变 usage 2（`cd "" /etc`、`ls "" /etc`、`cd " /etc "` 在 v1.2.0 已因前导斜杠落 usage 2，结果不变、拒因换成空字段或引号两端空白），`C="cd /etc"`、`L="ls /etc"` 后的 `$C`、`$L` 由 usage 2 变执行（派发机制不变，路径面前导斜杠放行），`EX="export K=V"` 后的 `$EX` 由 127 变执行；`exit [n]` 由 not found 127 且不退出变带码退出，`exit 300`、`exit x` 变 usage 行后退 2，裸 `exit` 由恒 0 变当前 `$?`；`help` 由四行变六行，`help > F` 由建空文件且文案打屏变文案落盘。
> - 生命周期：交互态前台等待由 10 秒活动帽变两期各 30 秒（静默 10 至 60 秒的慢命令不再打假警告），两期帽尽或回收等待帽尽即 `terminate(129)` 加有界收割、码 1、打 `reap failed (killed)` 行，不再留孤儿；Ctrl-C 在等待期三个窗口可达（stdin 队首消息本端排不动的那次等待除外）；管道中段拉起失败即收杀已起前段；脚本与 source 内取号前先回收已退作业（第 9 条 `cmd &` 不再 `too many jobs`）；无 stdin 通道端拒进交互循环（一行诊断、退 1）；采集通道建不出按 126 降级；空提示符 Ctrl-D 由静默忽略变回显 `exit` 并按当前 `$?` 退出（宿主 `berry console` 把 0x04 当自己的断开键、不转发客机，此语义只在裸串口与 GUI 终端可达）；内建自验段 `cli_selftest` 新增十步（⑰ 至 ㉖），其末行自 v1.2.0 定版时点的 `CLI ok n=13` 变 `CLI ok n=26`（刀基点已是 n=16）。
> - 行编辑、诊断与 libc：UTF-8 字符边界退格（回擦格数等于被弹字节数）、行帽余量放不下一个多字节字符时整字符拒收；超 16KiB 的读面由 `no space` 变 `file too large (max 16KiB)`；BSHRC.CFG 键不合法的行不入表；超长路径的读面诊断归 `bad path`；外部程序经 libc 写控制台遇非 BUSY 错误由永久自旋变返错（对端已死为 EPIPE 并发 SIGPIPE）。
> - 缺陷修复（清偿期补录 F219，按 §4 MINOR 条不计破坏）：以 `&` 起的后台作业继承壳的 stdout 端，而 libc 的 exit 族会在退出前往 stdout 端补发一条零长 EOF——在祖壳采集前台子壳（`bsh 脚本`）与 berry-term 采集其子 bsh 的两处，共享这条通道的后台作业一自退，读者就把它的 EOF 当成本命令输出的终了。修前（本刀期二之后的树上）：前台子壳里后台作业自退之后子壳其后的输出全丢，子壳未在回收前置等待帽（30 秒）内退完即被收杀，打 `[bsh: run bsh: reap failed (killed)]`、码 1；berry-term 下的交互壳里后台作业一自退即被误判为 `bsh exited`、杀壳重拉。修复后带 `&` 起的后台作业的环境多一项 `BERRY_NO_STDOUT_EOF=1`（同时兼容回退识别历史别名 `BERRYOS_NO_STDOUT_EOF`；非 bsh 的后台程序 `getenv` 可见），libc 的 exit 族据此不再补发 stdout EOF；该键是保留名，变量表里的同名项不进任何子进程的环境；串口控制台下的交互壳行为逐字节不变（那里的零长消息本无人当 EOF 读）。环境满帽时不置该项、打一行诊断。边界见 §2.2「`&` 后台作业」条。

## 0. 分层：bash/zsh 到底站在哪

```text
┌─ shell 程序（bash / zsh / 我们的 bsh）   ← 只是应用程序
├─ 命令（ls / grep / cat …）                ← 也是应用程序
├─ POSIX 兼容库（libc 层）                   ← 把 open/write 翻译成 berry_*（经 channel 走 /svc/fs 等）
└─ 内核 ABI（berry_* syscall）                ← 与 UNIX 无关
```

**UNIX 对我们是中间一层的源码兼容**：程序用 POSIX API 写，对着我们的 libc 编译就能跑——不是搬 bash 进来，更不跑现成 Linux/macOS 二进制（架构决策既定：自有 ABI + POSIX 兼容库）。

## 1. 为什么不搬 bash/zsh（三个硬理由）

1. **协议不洁**：bash 是 GPLv3，「GPL 只看思路」铁律直接否决（zsh 协议宽松，但见下条）。
2. **语义不兼容**：bash 每执行一条外部命令都要 `fork()`——**v1 无 fork**（[系统调用 ABI 设计](系统调用ABI设计-v1.0.md) §6：`posix_spawn` → `process_create` + handle 传递），bash 在我们这连第一条命令都跑不起来；zsh 还叠加全套信号 / 作业控制 / 终端 termios 依赖。
3. **过重**：bash 十几万行；自研轻量化结构更契合微内核能力模型。

**方案：自研 `bsh`（Rust）**——学 POSIX sh 的**肌肉记忆**（管道、重定向、`&&`、环境变量；`$()` 与 glob 未落，见 §5），不搬实现。操作习惯保持顺手，底层是纯能力 / channel 语义。参考对照：Redox 的 **ion shell**（Rust 先例，MIT；已过 [架构综合纲领](架构综合纲领.md) 排除 8 问——用户态程序、不碰内核中心、无 GPL）。

## 2. bsh 现行契约

### 2.1 起子进程与路径面：无 fork 的等价物

```text
bsh> run hello
     └─ process_create("hello")          ← ABI §6，posix_spawn 的等价物
        bootstrap handle = stdio channel 端点 + 必要能力
        process_start(...)
        等进程结束并 reap 回收
```

外部程序从 `bootstrap` 通道拿到自己的 stdio（channel 端点）、`argv`、`env`（`processargs v1.1` 第二消息）与初始能力，**不需要 fork 继承任何东西**——能力显式授予，血缘不隐式传递。单命令 `run_output` 采用私有输出通道收集至进程退出后回写（子进程 `stdin` 为空 EOF）；全双工实时 `PtySlave` 继承与 `ProcessArgs v2` 类型化能力表见 [bsh 总体设计](../.agents/plans/bsh/design.md)。

- **派发**：`run <name> [args]` 与裸命令名同语义——名字查 `rootfs` 的 `bin/<name>`，其余字段作 `argv[1..]`；未命中打 `not found`、码 127，拉起失败打 `spawn failed`、码 126，状态码取子进程真退出码。`run` 的名字为空、含空格或含 `/` 是 usage 2；裸名含 `/` 不派发、码 127。
- **路径面**：内建 `cat`、`ls`、`cd`、`mkdir`、`rm`、`source` 与句点、`bsh <file>` 的脚本入参与 `>` 与 `>>` 的目标共用一套规则——接受绝对路径与相对路径（相对路径自当前目录解析），`/` 单独即根。段字符集 `[A-Za-z0-9._-]`；中段空段（`a//b`）与尾斜杠在 usage 预检拒（码 2）；段数、段长与总长帽见 §5。内建路径面过预检的形仍可能在 libc 被拒，显示为 `bad path`、码 1（libc 的总长与段数把分隔符和当前目录的段也计入、不计点段）。`bsh <file>` 的脚本入参在子 bsh 内走同一套预检与 libc 解析，相对路径的基点是子 bsh 自己的 cwd（初值是根，见 §5），其后的 fs 面与文件面诊断同由子 bsh 自报。外部命令与管道段的参数不过这层预检，由 libc 按同一套段规则解析——相对路径的基点是子进程自己的 cwd 而非本壳的当前目录（见 §5），诊断与退出码由该程序自报。
- **点段归一**：`.` 跳过、`..` 弹一段、到根即止（`/..` 与根下的 `..` 都是根）；只有整段恰为 `.` 或 `..` 才是点段，`...`、`.hid`、`a..b` 是普通名。归一是词法的，不核对被弹掉的段是否存在（`nope/../x` 等于 `x`）。
- **三个内建小面**：裸 `ls` 列当前目录（随 `cd` 变化）；裸 `cd` 报 usage；`mkdir` 与 `rm` 的目标是根、或末段是 `.` 与 `..` 时打 `bad path`、码 1（守卫在 usage 预检与 fs 在位预检之后）。目标归一成目录的读写面同落 `bad path`、码 1（`cat /`、`echo hi > /`、`echo hi > .`）。Tab 补全产出的绝对路径命令行可直接执行。

### 2.2 语法、作业与管道：channel 即 pipe

Unix 的 `ls | grep` 靠 `fork + pipe + dup2`。BerryOS 没有 `fork`，也**不需要内核 pipe 对象**：

```text
bsh> cat a.txt | grep boot
     └─ shell: channel_create() → c0/c1
        process_create("cat",  bootstrap = c1 写端)   ← 当 stdout
        process_create("grep", bootstrap = c0 读端)   ← 当 stdin
        等全部管道段结束并取末段真退出码
```

**x86 产品盘的顺序换窗档（2026-12-25，内核 `bsh-pipe`）**：x86 客机没有并发进程，spawn 是换窗阻塞
的，故 `A | B` 按**段顺序**执行：每段 stdout 由内核捕获进 64KiB 缓冲（`PROCESS_SPAWN_CAPTURE`，
A 段输出不出控制台），shell 以 `PROCESS_CAPTURE_READ`（≤256B 分片；cap 0 = 超帽丢弃字节数）排空后
`PROCESS_STDIN_LOAD`（≤64KiB）预灌下一段，下一段子进程在 bootstrap 第二句柄（IN=3）上读到它——
零长消息 = EOF，粘滞；末段输出作为管道数据返回调用方（打印/定向与 ARM 档同路）；退出码取末段；
`dropped` 面板与 ARM 2048B 链帽同形不同值（64KiB）。段名查内核清单（`type`/Tab 同源），拼错名
= 零 spawn。边界：无并发、无 `Ctrl-C` 杀链、stdin 来源只有前段捕获（或 `first_feed`）。
**产品 shell 只经捕获桩 spawn**（2026-12-25 起直接桩退出产品链接，实验盘保留）：裸命令的输出也先入
内核缓冲、由 shell 打印——`seq 1 3 > f` 与 `seq 1 3` 走同一条路。

**x86 产品盘的 RAM 文件（2026-12-25，内核 `bsh-ramfs`）**：无 fs 句柄时 `>`/`>>`/`cat`/`rm`/`ls`
落到内核的 RAM 暂存面（`RAMFS_WRITE = TAG|0x5D` 整件 ≤64KiB 替换/追加、`RAMFS_READ = TAG|0x5C`
≤256B 分片、`RAMFS_LIST = TAG|0x5B`、`RAMFS_REMOVE = TAG|0x5E`）：条目 ≤32、路径 ≤32B（`/` 分段，段非空、
非 `.`/`..`；**尾斜杠条目 = 目录**，无数据）、池 512KiB 凸分配不压缩（表空即回收）；名遮蔽归档条目拒写
（`read-only archive`，目录名遮蔽归档前缀同拒），`cat` RAM 先于归档，`ls` 归档名 + RAM 子项合并去重排序。
**目录语义（2026-12-25，POSIX 形）**：`mkdir d` = 写 `d/` 条目（父目录须存在，缺席 → `not found`；已存在 →
`read-only archive`/EEXIST）；`> d/f` 父目录须存在；`rm d` = 删目录条目，非空 → `directory not empty`
（ENOTEMPTY），bsh 的 `rm` 兼删空目录（无单独 `rmdir`）；`cd` 进 RAM 目录或归档目录（存在 = RAM 目录条目
或归档条目前缀，否则 `not found`），cwd 由 bsh 自管（`x86ramfs::cwd/set_cwd`——libc 在此无 fs 可 chdir），
`pwd` 打印之，相对路径（`ls`/`cat`/`>`/`>>`/`rm`/`mkdir`/`source`）一律按 cwd 解析（`x86ramfs::resolve`
折叠 `.`/`..`，根下 `..` 留根）。**关机即失**，与 fsmgr 的 RAM 树 + FAT 不是一回事：这是 x86 无 fs
服务档的暂存面，不是持久文件系统。

**x86 产品盘的数据盘（2026-12-26，内核 `bsh-blk` + 用户态 FAT16 驱动）**：第二张盘按 Linux/KVM 标准半虚拟块设备
接入（QEMU `-device virtio-blk-pci,disable-legacy=on`，PCI `1af4:1042`），内核在首次调用时懒启动：bus 0 扫描
（配置机构 #1——q35 MCH 下地址变更后的首个数据访问答的是上一地址，每次访问做两遍取第二答），按 PCI 厂商能力块
（common/notify/ISR/device cfg，BAR4 64 位——q35 放在 12 TiB，`map_mmio_2m` 以静态页表池把 2 MiB 页恒等映射进活动
页树）定位寄存器面，协商 virtio 1.0（仅 `VIRTIO_F_VERSION_1`），一条分离虚拟队列（256 项，环与请求头/状态字节在内核
.bss，数据缓冲 = 父 shell 窗口页），每次调用一个 512 B 扇区、轮询 used 环、无中断、无并发。ABI：`BLK_INFO = TAG|0x62`
（扇区数 u64 → rdi 所指）、`BLK_RW = TAG|0x63`（buf → rdi，lba → rsi，op 0 读/1 写 → rdx；11B 桩，tail = `[rsi, rdx,
r10, r8]`）。bsh 内建：`blkinfo` → `vda: N sectors x 512 B`；`blkrd <lba>` → 前 32 B 的 `hexdump -C` 两行；`blkwr <lba>
<text>` → ASCII 可见 1..=64 B 零填充整扇区写。**FAT16 文件面由 bsh 用户态驱动提供三个 add-only 内建**：`fatls` 列根目录
8.3 文件，`fatread <8.3>` 走 FAT16 簇链读文件，`fatwrite <8.3> <text>` 分配/回收簇链、镜像两份 FAT 并更新根目录项。
数据盘布局保留 LBA 0..15 的裸扇区前缀（旧 `blkrd`/`blkwr` 证据不变），FAT16 卷从 LBA 16 开始；`HOSTPAT.TXT` 在造盘时
确定性播种。错误：`out of range`、usage（参数形，退出 2）、`bad 8.3 name`、`not found`、`no space`、`corrupt FAT16 volume`、
`device error`；`blk*` 仍按原始单扇区语义。宿主在 QEMU 退出后同时核对前缀扇区与 FAT16 `GUEST.TXT` 文件字节。AHCI 路线已试过并放弃——OVMF 交接后
QEMU 11.2 的 MMIO 重入守卫把内核对 ICH9 AHCI 的写全部丢弃（读正常），不可作为验收面。

**x86 产品盘启动档（2026-12-25，方向 5 无头 e2e 原语）**：归档内两条只读条目 `etc/motd`（横幅，提示符前
原样打印）与 `etc/profile.bsh`（启动档，每会话恰执行一次，与提示符同一行文法——`bsh <file>` 同款逐行）。
产品默认档只 `export SHELL=/bin/bsh`、`export FORM=server-headless`（会话里 `echo $SHELL` 可见即证执行）。
无头 e2e 契约：镜像构建者以 `X86_PROFILE=<档>` 换入用例档（`just e2e-x86-headless` 用 `profile.e2e.bsh`），
用例在归档内跑完、以标记行收场（`echo E2E-DONE`），宿主 `tools/x86-headless-e2e.sh` 零按键等标记即停机——
串口是唯一输出通道，标记是确定性终点。边界：`exit` 只结束当前会话（内核 bsh-session 开新会话并再跑
启动档，不构成收场）；内建不进管道；内核归档闭集放行且只放行这两条 `etc/` 条目（各 ≤4KiB）。

**x86 串口输入软环与会话内脚本（2026-12-25）**：`bsh_rx_irq` 把 16550 硬 FIFO 排空进内核 256B 软环
（`RX_RING`，HEAD/TAIL 回绕字节索引、`RX_COUNT` 计数；满环丢字节如旧硬 FIFO），`read`/`wait` 先看环再看硬
FIFO——宿主一次性写入的整行命令不再因 shell 处理慢于到达而丢字节，命令行帽自 15 字符（硬 FIFO 16B）升到
`LINE_CAP = 120`（冒烟契约；编辑器行帽 256B 不变）。`source`/`.` 在 x86 RAM 文件档读内核 RAM 暂存面
（`fs_h()==0 && ramfs_view()`），与 fs 档共用逐行执行体 `source_lines`（深度帽、零命令返 0、剥 CRLF）：
会话内 `echo '…' > /s` 逐行编排脚本、`source /s` 同进程执行——AI/测试在会话内自造测试数据与用例的面。
边界：`bsh <file>` 在 x86 不可用（bsh 非清单程序，不可 spawn）；source 的脚本行同样受管道/内建规则。

**x86 `date`（2026-12-25，内核 `bsh-clock` 的 `CLOCK_DATE = TAG|0x60`）**：内核读 CMOS RTC（MC146818，端口 0x70/0x71；
UIP 前后双读、BCD/二进制与 12/24 小时制取自状态寄存器 B、世纪寄存器 0x32 缺省 20xx）得 UTC 民用时，打包为
`year<<40 | month<<32 | day<<24 | hour<<16 | minute<<8 | second` 写入父窗；bsh 内建 `date` 格式化：GNU 缺省形
`Thu Dec 25 16:00:02 UTC 2025`（星期由民用日期算出）、`-I`/`-Iseconds`（`2025-12-25T16:00:02Z`）、`-Idate`、
`+FORMAT`（`%Y %m %d %H %M %S %F %T %s %%`），`-u` 等价（无时区、无 locale，只知 UTC）。带空格的格式须引号
（`date "+%Y/%m/%d %H:%M:%S"`，与 sh 同律）。冒烟以正则捕获三读数并与宿主 UTC 窗口对拍（QEMU RTC = 宿主 UTC）。

**x86 环境消息（2026-12-25，内核 `bsh-env`，processargs v1.1 消息二）**：shell 的导出集（`export` + 启动档 +
`X=1 cmd` 临时导出）按 ARM64 spawn 产侧同律编码（`K=V\0` 项、≤16 项、≤192B、整项截尾，`x86env::blob`），
经 `PROCESS_ENV_LOAD = TAG|0x5F` 预灌给下一次 spawn（单发：子进程退出即清；管道每段各预灌）；内核把
bootstrap 授权改为两消息（`PENDING|ENV → DELIVERED|ENV`），子进程 libc 在同一 bootstrap 句柄上的二收拿到
环境块并装进 `environ`（缺省仍 AGAIN → 空环境，零漂移）。清单命令 `printenv`（GNU 形，无操作数打印 `K=V`
行）是子进程侧的环境视图；bsh 自身的 `env` 内建列的是 shell 变量（两者语义不同、互不遮蔽）。

- **词法单源**：一行命令先由 `berry-lex` 单遍扫成词、操作符与空白；操作符 `&&`、`||`、`|`、`>`、`>>`、`;` 只在未引号区成 token，识别在变量展开之前的源文本上完成——展开结果只是数据，不当语法重解析（变量值里的 `|`、`;`、`#`、`>` 不切管道、不断链、不起注释、不重定向）。未闭合引号整行拒：打 `bsh: unclosed quote`、状态码 2、不执行。
- **引号三件**：单引号内一切字节字面（含 `$` 与操作符字节）；双引号保留空白并展开 `$NAME`、`$?`、`$!`、`$0`（展开不分词），只认 `\$`、`\"`、`\\` 三个转义；未引号的 `\` 是字面字节。引号词是一个字段——`hexyl "a b"` 是单参，`""` 是空字段，`"echo" hi` 执行内建 `echo`。
- **变量展开与注释**：`$NAME`、`$?`（上条状态码）、`$!`（最近后台作业号，未设为空）、`$0`（shell 名——交互与自验路是 `bsh`，脚本路是脚本名）；未设变量展开为空串；无引号展开按空白分词。词首 `#`（行首、未引号空白后、操作符后）起注释至行尾，词中与闭引号续词的 `#` 是字面；整行注释是无操作。
- **链**：`&&` 与 `||` 左结合短路（`&&` 需上条状态为 0、`||` 需非 0；跳过段不求值、不改 `$?`），`;` 无条件顺序执行、终态取最后一条命令，`|` 优先级高于三者——先切链、各段再分派管道；每段执行时才展开变量（`A=1 && echo $A` 输出 1）。
- **重定向**：`>` 覆写、`>>` 追加（读旧、拼接、整写回；目标缺席即新建）。重定向族操作符恰一个且其后恰一词作目标，否则 usage 2；空命令带重定向（`> f`）不建也不碰目标；诊断与 usage 打屏不进文件；命令失败仍落已产出的部分数据。未引号的 `N>`（如 `2>`）、`N>>`、`&>`、`&>>`、`<` 不支持，报 usage 2 加一行诊断。管道内不识别重定向（`a | b > c` 的 `>` 与 `c` 是段 `b` 的参数）。
- **管道**：`A | B` 的各段按空白分词带参，只派发 `bin/` 外部程序；空段与名含 `/`、`|` 的段是 usage 2；段名命中内建表即打 `内建不可进管道`、usage 2，不顶替同名外部件；逃生口是段首词 `run`（`run echo a | hexyl` 直接派外部同名件；其后的名字为空、含空格或含 `/` 时 `usage: run <name>`、usage 2）。未命中打 `bsh: pipe: <名>: not found`、码 127。fs 通道礼物只挂首段，首段 `stdin` 恒 EOF；状态码取末段真退出码。中段拉起失败时已起的前段逐个 `terminate(129)` 加有界收割，整体打 `spawn failed`、码 126；采集通道建不出同报 126，不杀 shell。
- **`&` 后台作业（v2 过渡实现）**：行尾 `&` 由引号与注释感知的剥离识别（`a & # c` 可后台，引号内与注释内的 `&` 不剥），整行走 `exec_bg`——只接受单段外部命令形：赋值、`&&`/`||`/`;` 链、管道、重定向与内建（`run` 除外）各拒一行诊断、码 1，内建拒形的首词取展开后的命令名；`2>`、`&>`、`<` 同前台报 usage 2。无控制台输出端拒码 1；`run &` 与后台目标名为空、含空格或含 `/` 是 usage 2；后台路的 `not found` 127 与 `spawn failed` 126 文案带 `bsh: run:` 前缀。后台作业继承壳的 stdout 端（与壳同一个端——裸串口下即 console，berry-term 下是它的采集对）、`stdin` 恒 EOF、不带 fs 通道；后台作业退出不补发 stdout EOF（其环境带 `BERRY_NO_STDOUT_EOF=1`，libc 侧同步兼容历史别名 `BERRYOS_NO_STDOUT_EOF`，据此不发零长消息——零长消息分不出写者，而前台子壳 `bsh 脚本` 的后台作业与子壳共用祖壳的采集通道、berry-term 把零长消息当子壳退出；后台子壳的 `env` 不列显该项、也不再往下传）；环境满帽（16 项或 256 字节）时不置该项、打一行诊断 `[bsh: &: 环境满帽，后台作业未带 EOF 静默标记——其自退可能截断本命令的输出]` 后照常拉起，此时后台作业退出仍补发 EOF；登记自持 job 表（`JOBS_MAX=8`、最低空位编号）并回显 `[n] cmd`、置 `$!` 为作业号，表满打 `too many jobs`、码 1。取号前先回收已退作业（交互态照打 Done 行）。`jobs` 先扫荡后列示，下条命令前自动通报 `[n]+ Done(码)`；`kill %n` 是 `process_terminate(143)` 加 1 秒有界收割、通报 `[n]+ Terminated(码)`，`%n` 不在作业表码 1、杂形 usage 2；`exit` 时活作业收杀 `terminate(129)`（本系统孤儿不可寻不可杀，放任等于永生占进程帽）。整链异步与 `fg`/`bg`/`wait`/`Ctrl-Z` 挂起随 [bsh 总体设计](../.agents/plans/bsh/design.md) 的 `Job` 树（届时本条由其取代）。
- **赋值与变量表**：shell 只有一张变量表，赋值即导出（无局部与导出二分），子进程环境是全表去重后的导出集加该命令的临时导出集（保留名 `BERRY_NO_STDOUT_EOF` 与历史兼容名 `BERRYOS_NO_STDOUT_EOF` 例外：变量表里的同名项只列显、不进任何子进程的环境）。`A=1` 落表，`A=1 B=2` 逐词落表、后词见前词；`A=1 cmd` 的赋值只进该命令的环境、不落表（命令词的展开读原表），`export`、`unset`、`source`、`.`、`exit` 之前的赋值持久；赋值词后紧跟操作符保持旧值域——`A=1 > f`、`P=a|b` 整段余文作值，不落重定向或管道；管道形 `X=1 a | b` 的前缀赋值进全段环境。`env`、`export` 与 `export -p` 同一渲染列显全表；`export K=V`（可多词，全是赋值词）落表，展开后无字段的词不参与分类、不进值（E 未设时 `export A=1 $E B=2` 与 `export A=1 B=2` 同，A 得 1、B 得 2；同形 Mixed 的值里不再留双空格，`export K=V $E name` 得 `V name`）；含管道或重定向族操作符的 Op 形同取有效项组（`export K=V $E > f` 得 `V > f`，与不带 `$E` 同值）；Op 形的取值门槛是命令词之后的原项组以赋值词起头，消失词置前的形（`export $E K=V > f`、`export $E K=V 2> f`、`export $E K=V | f`）出臂落后续检测；Op 形整段吃值是登记在册的旧值域，不落重定向与管道；`export K=V name`（赋值词起头、其后混有非赋值词）把整段余文并进首赋值的值、码 0（K 得 `V name`）；`export K`（恰一个合法名）是幂等确认，展开后无字段的 `export $E`（E 未设或为空）同列显、`export $K`（K 的值是合法名）同幂等确认；引号包住的赋值串（`export "K=V"`）、展开出赋值串的变量（`export $X`，X 得 `A=1`）与其余杂形 usage 2；`unset <name>…` 逐名删（名字按字面取、不展开），未定义名静默，裸 `unset` 无操作，命令词自身展开出的名字不进名字域（`UN="unset A"` 后 `$UN` 返 0 且 A 仍在）。
- **脚本与 source**：`bsh <file>` 跳过自验链执行脚本——变量自进程环境播种、不读 BSHRC.CFG，逐行执行，`$0` 是脚本名，退出码取末行状态；`exit [n]` 可带码退出。`source <file>` 与 `. <file>` 在当前上下文逐行装载——变量、`$?` 与后台作业都落本壳，`$0` 不变，返回末行状态（空文件或纯注释返 0），嵌套深度帽见 §5；装载的内容里 `exit` 退出整壳。脚本路不武装 Ctrl-C（非交互路的 10 秒活动帽加盲回收）；交互提示符下的 `source` 沿用交互态，其内外部命令同样受两期帽与 Ctrl-C 杀链约束，被杀后装载从下一行继续。未闭合引号行两路都打诊断、状态码 2、续跑。
- **内建身份与余文**：命令名与实参取变量展开后的字段。行首展开为空的词不占位（`$E pwd` 在 E 未设时执行内建 `pwd`）；命令词自身展开出多个字段时按字段执行（`C="cd /etc"` 后 `$C` 执行 `cd /etc`，`X="exit 3"` 后 `$X` 以 3 退出）；余文是其余字段以单空格拼接（多空格与 tab 归一为单空格，空引号字段占一位，引号两端的空白属于字段、不剥——`cat " f "`、`cd " /etc "`、`source " f "` 的实参带空白，过不了路径预检，落 usage 2）；无参内建带参一律 usage 2，展开为空的参数不算带参。
- **`exit` 与 Ctrl-D**：`exit [n]` 的 n 取 0 到 255，带码退出；非法实参打 usage 行后以 2 退出；裸 `exit` 以当前 `$?` 退出。退出前收杀全部后台作业。空提示符下的 Ctrl-D 与裸 `exit` 等义（见 §2.4）。
- **前台等待与收杀**：交互态前台命令分两期等待——收集期活动帽与续等期绝对帽各 30 秒，任何事件刷新活动帽、续等期不刷新；两期帽尽子进程仍活、或回收前置等待帽尽，即 `terminate(129)` 加 1 秒有界收割（孤儿与整组句柄不再留表），状态码 1 并打 `reap failed (killed)` 行；收割仍失败是句柄留存的有界泄漏（`reap failed (leak)` 行）。非交互路（启动自验与脚本）是 10 秒活动帽加盲回收，收杀同形。
- **Ctrl-C 杀链**：交互态前台等待期全程盯 `stdin`——收到 `0x03` 即回显 `^C` 并对持有的子进程句柄直调 `process_terminate(130)`（`128 + SIGINT` 惯例码），`$?` 为 130，管道是全段同杀（`$?` 取末段退出码——末段被 Ctrl-C 所杀时为 130，末段已自退、只剩早段被杀时仍是末段自退码）。前台期其余按键进入 `TYPEAHEAD` 缓冲不丢键；后台作业不进前台 kill 集。提示符下的 Ctrl-C 只作废当前行（回显 `^C`、重显提示符、草稿不入历史），不改 `$?`。四个边界例外见 §5。

### 2.3 内建命令（30 个入口，含别名）

改 shell 自身进程状态的命令必须是内建；名单由 `const BUILTINS` 单源维护（`type` 身份查询、`HELP_LINES` 互钉自检、后台与管道段的内建拒形、`Tab` 补全候选同表消费），现役共 30 个入口：`help`、`exit`、`env`、`export`、`echo`、`run`、`cat`、`ls`、`mkdir`、`rm`、`cd`、`pwd`、`inputpoll`、`clear`、`uname`、`uptime`、`sleep`、`type`、`history`、`dmesg`、`unset`、`jobs`、`kill`、`free`、`ps`、`boot-events`、`source`、`.`、`test`、`[`。非内建裸命令名自动按 `bin/<name>` 查 `rootfs` 派发并透传参数与导出环境变量集，含 `/` 的词不派发。

无参族 `help`、`env`、`pwd`、`inputpoll`、`clear`、`uname`、`uptime`、`dmesg`、`ps`、`free`、`history`、`jobs` 带参一律 usage 2；单参族 `cat`、`ls`、`mkdir`、`rm`、`cd`、`sleep`、`type`、`kill` 取命令名之后的余文；`echo [-n] <text>`（首字段恰为 `-n` 时不换行，引号包住的 `-n` 同样算——字段不携引号出处）、`run <name> [args]` 与 `exit [n]` 见 §2.1 与 §2.2。`help` 的文案走数据面（同 `env`、`history`、`jobs`）：`help > F` 把七行文案落盘，usage 与诊断打屏不进文件。`ps` 是内建，直读内核进程账（`0x84` op=4 单源人读面）；外部 `bin/ps` 的 RPC 拉起账本由 `berryctl ps` 承接，两账本互补。`help` 的七行文案单源是 `HELP_LINES`（行体帽 191 字节，自验与 `BUILTINS` 双向互钉），各命令的用法以它为准。

#### 2.3.1 跨形态脚本断言

`test EXPR` 与 `[ EXPR ]` 在当前壳执行，后者的 `]` 必须是独立末字段。复用 `berry-lex` 展开后的实参数组，不拼接、不二次求值、不拉起进程，也不申请文件、窗口或设备能力。真返回 0，假返回 1，两者输出为空；参数或运算符错误只报 usage，返回 2，前置 `!` 不反转错误。结果可由 `$?`、裸 `exit`、`&&`、`||` 直接消费。

- 空表达式为假；单字段按非空判真（包括单独的 `!`）。`-n S`、`-z S` 检查非空与空；`A = B`、`A != B` 按完整字符串比较。三字段中间是二元运算符时优先解析二元式，允许 `!` 等字面操作数。
- `-eq -ne -lt -le -gt -ge` 比较有符号 64 位十进制整数，允许正负号、前导零；空、空白、溢出或其他进制报 2。可在完整表达式前加一层 `!`。复合判断用既有 `&&`、`||`，不引入 `-a`、`-o`、括号或算术求值。
- 示例：`test -n "$NAME" && [ "$NAME" != reserved ]`；`test -2 -lt 01`。单字段 `test -e` 只检查字面非空，不查文件。`test` 与 `[` 和其他普通内建一样，禁止隐式进入后台或外部管道。

- `-e PATH` 判断存在，`-d` 判断目录，`-f` 判断普通文件，`-s` 判断非空普通文件。目录的大小是子项数，不作文件字节数。路径按 §2.1 的预检和当前工作目录解析；使用已授予的 fs 句柄，最多一次 `stat`，不读文件内容。字符串、整数和语法错误不发文件请求。
- 已有句柄且明确收到 `ENOENT` 才算路径缺失（假）；无句柄、查询错误或无效元数据均返回 2，诊断与 usage 分开，`!` 不反转错误。`||` 对 1 和 2 都会执行；要求确认缺失时应使用 `test ! -e PATH && ...`，避免把服务失联当作缺失。此检查不授予后续操作权限，也不保证路径在检查后保持不变。

### 2.4 行编辑与哑终端管道契约

- **行编辑归属在用户态 `bsh`**：内核 `console` 仅作字节缓冲透传；回显、退格、上下键历史召回（历史环 8 条、每条至多 256 字节）、`Ctrl-U` 清行与 `Tab` 补全（候选是内建表与 `rootfs` `bin/`、目录视图的并集，纯算法位于 `user/berry-complete`）均在 `bsh` `editor.rs` 内完成。退格按 UTF-8 字符边界整组弹（残缺序列成组弹、野续字节逐个弹），回擦格数等于被弹字节数、不按显示列宽——串口真终端上退格一个宽字符（UTF-8 三字节、显示两格）会多擦一格，屏幕与行缓冲错位（行缓冲本身正确），列宽归 3.0；行帽按字节计，余量放不下一个多字节字符时整字符拒收。空提示符下 Ctrl-D 回显 `exit`、收杀后台作业并按当前 `$?` 退出，非空行的 Ctrl-D 忽略。二维自由光标、`4096` 条持久历史与 `Ctrl-R` 搜索演进见 [bsh 总体设计](../.agents/plans/bsh/design.md)。
- **哑终端同源驱动**：`bsh` 交互循环仅依赖 `fd 0` 逐字节读与 `fd 1` 字节流写；宿主 `berry console`（见 [Berry 设备平台 CLI-first 设计](Berry设备平台-CLI-first设计-v1.9.md)）与客机 `berry-term`（纯解释核 `user/berry-termio`）均以纯字节透传方式驱动子 `bsh`，物理消除双份行缓冲失步。宿主 `berry console` 把 0x04 当自己的断开键、不转发客机，空提示符 Ctrl-D 退出只在裸串口与 GUI 终端可达。拉起子 `bsh` 必须给 stdin 通道端：缺席即拒进交互循环（打一行 `bsh: no stdin; interactive needs a console input channel`、退 1），句柄在位而 EOF 是合法形（恒驻不退）。伪终端 `ptyd` 与 `berry-vt` 全屏协议栈演进见 [pty 总体设计](../.agents/plans/pty/design.md)。
- **`berry-term` 的监督语义**：`exit` 与 Ctrl-D 在串口控制台下是终态；在 `berry-term` 下子 `bsh` 退出 2 秒后自动重拉新 `bsh`（变量、历史与作业随之丢失；子进程存活不足 2 秒记一击，三击熔断后停自动重拉、按 Enter 手动重启）。键路满队不是死信号（按键转本地保序缓冲，溢出丢新键并计数）；子 `bsh` 的死判以 stdout 零长 EOF 与进程 TERMINATED 为权威信号。
- **外部程序写控制台通道（libc 写侧）**：`console_write_status` 是真身，`console_write` 是保名的薄包装、丢弃结果（abort、assert 与 SIGABRT 默认终止档的诊断行和 simbattery 的标记行经它写，没有错误处置面）。真身把数据按不超过 192 字节分片经 `channel_send` 入队，分片是原子单位；`-EBUSY`（队满）睡等可写事件后重试，单次等待帽 10 秒；其余错误一律放弃本次写并回报 errno——对端已关（`-EBADSTATE`）映 `EPIPE` 并发 `SIGPIPE`，调用方缓冲不可访问（`-EFAULT`）映 `EFAULT`，其余（含控制台句柄缺席）映 `EIO`。出错分片整片不入队，其前已入队分片不回滚。四个入口的返回值：`write` 与 `writev`（fd 0 至 2，含经 `fcntl` 克隆的别名）全部入队时返回请求的字节数与各段字节数之和，已有字节入队而出错时返回已入队字节数、不置 errno（错误留待下一次写报告），一个字节都没入队才返 -1 并置 errno；`fwrite`（FILE 持 fd 0 至 2）全部入队返回 `nmemb`，出错返回已入队的整项数、零整项才置 errno；`fprintf` 不看 FILE、控制台是唯一后端，全部入队返回格式化后的字节数，出错返 -1 并置 errno。置 errno 处，`EPIPE` 另发 `SIGPIPE`。现行内核不做对端关闭检测（[channel.rs](../kernel/src/channel.rs) 头注：对死端 `send` 表现如常、不报 `-EBADSTATE`），`EPIPE` 一臂在现行树上只有代码面、不可达；读端已关而队满时写者仍走队满睡等。
- **启动自验链与末行**：零参拉起的 `bsh` 先跑启动自验链（`main` 里的整条自验序）再进交互循环；其中内建自验段 `cli_selftest` 全过打该段末行 `CLI ok n=<顶层步数>`（现值 26，随刀滚、以 bsh 产物为准），其后还有 TERM、FAT 等段，rootfs 相的整条链以 `M3DEMO ok n=5` 收尾。fs 通道缺席且控制台端在位的靴到不了这一行——启动链在 `fs_selftest` 即带原因行 park（`bsh: fs selftest:` 开头的诊断行，走 stderr），`FS ok` 与其后的标记都不打；`cli_selftest` 内以 fs 通道在位为门的断言块是防御面，现役拓扑下恒开（断言 `CLI ok n=` 的两张标记表都同时断言 `FS ok n=`）。`bsh <file>` 与 `--no-selftest` 跳过整条链、不打该行。smoke 对该行只断言 `CLI ok n=` 前缀，步数单源在 bsh。

### 2.5 无头服务器管理终端契约

面向 `server-headless` 无头服务器产品（完整装配与验收契约见 [多形态产品与板级组合规范](多形态产品与板级组合规范-v1.0.md)），命令行管理终端遵循以下三条硬契约：

1. **串口管理通道与网络管理通道分离声明**：无头产品清单必须将串口管理通道（`mgmt:serial`）与网络管理通道（`mgmt:net`）作为独立能力键分别声明，严禁合并为单一模糊的 `mgmt` 开关。任一声明为 `required` 的管理通道在启动探测缺席或运行期超重启预算失效时，严禁静默跳过，必须发射结构化 `READY_DIAG` 记录并将产品就绪态置为 `UNREADY`。
2. **`berryctl` 与 `ps` 迁向 `/svc` 服务发现与 `--json` 机读输出**：现役 `berryctl` 与外部 `bin/ps` 在启动期依赖 `svcmgr` 静态 `gift` 句柄属过渡形态；面向无头管理与自动化运维，两者统一迁向通过 `/svc` 命名空间动态发现系统服务与管理端点（不依赖启动期硬编码 `gift` 槽位），并提供 `--json` 纯净标准输出（诊断与告警一律走 `stderr`，JSON Schema 遵循 add-only 演进），支持无头环境下对产品就绪态、服务监督状态、重启计数与进程账本的脚本化巡检。
3. **不以 GUI 或 `berry-launcher` 存在为前提**：终端不属于 GUI。无头服务器镜像严禁装配 `guifbd`、`vgpud`、`gui-wmd`、`gui-inputd`、`berry-launcher`、`berry-term` 或任何字体与 `gui` 型 `.bap`；`bsh`、`berryctl` 与 `ps` 在裸串口管理通道或网络管理会话下必须零图形依赖独立就绪并闭环服务查询、文件读写与网络运维（现役 `inputpoll` 等图形输入探针在无头拓扑下缺席即显式报 `input: absent`，不阻塞主壳与管理路径）。

## 3. 命令三梯队与演进锚点

| 梯队 | 命令 | 来源与状态 | 说明 |
|------|------|------------|------|
| **基础文件与文本** | `cd/ls/cat/echo/pwd/env/mkdir/rm/cp/mv/rmdir/touch/head/tail/cut/tr/sort/uniq/wc/date/df/du/true/false` + `grep/find/which/hexyl` | `bsh` 内建 + `uutils` 裁剪集 + 自研（已在册 [rootfs-manifest.toml](../tools/rootfs-manifest.toml)） | 满足日常文件管理与流过滤；全屏编辑器 `bed` 与分页器 `less` 见 [cli-suite 总体设计](../.agents/plans/cli-suite/design.md) |
| **系统与网络** | `ps / free / run / berryctl / dmesg`（现役；`ps` 与 `free` 是 `bsh` 内建——分读内核 `0x84` op=4 与 op=1 单源）；`free [-h\|--json] / btop / vmstat / ip / ping / dig / nc / curl / bscp / bsshd`（演进） | 自研 | 现役 `berryctl` 与外部 `bin/ps` 依赖启动期 `gift`；迁入 `/svc` 服务发现与网络套件规格见 [cli-suite 总体设计](../.agents/plans/cli-suite/design.md) |
| **微内核独有诊断** | `sandbox / lscap / btrace / bdbg / cboxctl` | 自研（架构差异化核心） | 能力沙箱裁剪、句柄与 Channel 拓扑透视、实时 syscall/IPC 追踪与在机交互断点调试，规格见 [bsh 总体设计](../.agents/plans/bsh/design.md) 与 [cli-suite 总体设计](../.agents/plans/cli-suite/design.md) |

**AI 与自动化友好铁律**：系统查询与诊断类 CLI（`berryctl / ps / free / lscap / btrace / cboxctl / ip`）面向演进统一提供 `--json` 纯净标准输出（诊断告警走 `stderr`），Schema 遵守 add-only 兼容策略。

## 4. 版本与兼容

- **MAJOR**：破坏既有内建命令退出码契约（`0 / 1 / 2 / 126 / 127 / 130`）或移除既有 `--json` 字段。码 0 成功；码 1 是内建通用错误码（fs 面服务错误与路径守卫、内建内核面失败、后台拒形、`type` 未寻、回收失败与收杀）；码 2 是 usage；码 126 是拉起失败；码 127 是命令不存在，兼作文件面的不存在码（`cat`、`ls`、`cd`、`mkdir`、`rm`、`source`、`bsh <file>` 与重定向写面的 ENOENT），脚本不能据 127 单判命令不存在；码 130 是 Ctrl-C 杀链后子进程的退出码。
- **MINOR**：新增内建命令、扩展语法能力（引号、控制流、作业控制）、新增 CLI 工具与 `--json` 字段；把缺陷态输入拉回契约集的修复不计破坏，逐条登记在修订行。
- **PATCH**：错误文案澄清、边界说明与跨文档链接同步。
- **旧版本处置**：原地演进、历史在 git；文件名随主次版本滚，全仓入链与 `docs/索引.md` 登记同批改指。

## 5. 适用边界

- **源码级兼容而非二进制兼容**：标准 Rust / POSIX C 单体工具针对 BerryOS `libc` 交叉编译即可运行；**永久不直接运行现成 Linux / macOS 二进制**（不背异构内核 ABI 包袱）。
- **演进欠账**：外部命令尚无交互式 `stdin`，内建不进管道（只有 `run` 逃生口），`berryctl` 与外部 `bin/ps` 在交互终端尚未接通 `/svc` 自动寻址——在 [pty 总体设计](../.agents/plans/pty/design.md)、[bsh 总体设计](../.agents/plans/bsh/design.md) 与 [cli-suite 总体设计](../.agents/plans/cli-suite/design.md) 按 [终端与命令行全栈闭环五波十八刀实施计划](../.agents/plans/2026-11-18-终端与命令行全栈闭环五波十八刀实施计划.md) 落码前维持现状。作业控制为 v2 用户态过渡面：`&` 仅单段外部命令形、`kill` 仅 `%n` 单形直杀（无信号旗标族）、`$!` 载作业号非真 pid、`fg`/`bg`/`wait`/`Ctrl-Z` 未落——终态见 [bsh 总体设计](../.agents/plans/bsh/design.md) `Job` 树。
- **未落的语法面**：位置参数 `$1..$n` 与 `$#`、shift、glob、`${}`、`$()` 与反引号、`$(( ))`、控制流、函数与 shebang 委托都未落——带这些形的输入不展开、不执行（`for`、`if` 一类按普通命令名落 127），演进见 [bsh 总体设计](../.agents/plans/bsh/design.md)。
- **非 UTF-8 字节的处置**：命令行、`bsh <file>` 脚本、`source` 装载内容与 BSHRC.CFG 行里的非 UTF-8 字节在进词法或变量表之前被替换字符（U+FFFD）取代；`cat` 读出与经 `>` 落盘的文件字节原样透传，不经转换。
- **子进程的 cwd 恒为根**：`process_create` 不传 cwd，libc 的 cwd 是进程级状态、初值是根，`cd` 只改本壳——`bsh <file>` 的脚本入参、`run` 与裸名外部命令的相对路径参数、管道段的相对路径参数都自根解析，交互壳 `cd` 之后要写绝对路径（内建 `cat`、`ls` 与 `source`、`.` 在本壳解析，不受此限）；Tab 补全在这些参数位仍按当前目录补全。
- **资源帽清单**（数字以代码常量为准，超出即截断或拒）：输出收集 32KiB（超出记 dropped 警告）与非交互路 10 秒活动帽、交互态两期各 30 秒、逐子退出等待 30 秒、收杀后 1 秒有界收割；文件 16KiB（读面超帽打 `file too large (max 16KiB)`）；argv 192B 整参或零参；env 256B 整项或零项（`env` 内建显示全表，子进程只收帽内的整项）；路径每段 48 字节、8 段、总长 128 字节；`sleep` 0 到 60 整秒；`source` 嵌套深度 8；行编辑行帽 256 字节、历史环 8 条；后台作业表 8 项；BSHRC.CFG 总量 8KiB、64 行、行长 128 字节、键 32 字节。
- **文件名大小写决定持久性**：只有 8.3 大写名（`[A-Z0-9]`、基名至多 8 字节、扩展名至多 3 字节）落 FAT 卷持久，其余名字（小写、多段）落 RAM 树、重启即失；`ls` 把两层名混列。
- **外部命令的 stderr 与 stdout 同通道**：`> f` 或管道下外部命令的 stderr 随 stdout 入文件或下游；内建诊断不随 `>` 进文件。
- **拦截臂先于管道与重定向检测**：赋值、`unset`、`export K=V`、`source` 的检测在管道与重定向之前，会吞掉操作符——`unset A > f` 删 A 但不建文件，`export K=V > f` 把 `> f` 吃进值，`source f > g` 落 usage 2。未引号的 `2>`、`&>`、`<` 三形在赋值词起头的 `export` 臂里被吞进值（`export K=V 2> f` 落 `V 2> f`）、在 `unset` 臂里被吞进名字域，都不报 usage（F187 守卫排在三拦截臂之后）；`export` 臂首词不是赋值词时，带重定向操作符的 `2>`、`&>` 两形照常出臂、仍由 F187 守卫报 usage 2，`<` 形落 export 臂的杂形 usage、码同 2；`unset` 带重定向或管道时，重定向目标名与管道段名也按字面进名字域（`unset A > f` 在 `f` 是变量名时也删它，`unset A | X` 连 `X` 也删）。
- **赋值前缀后命令名展开致空且带重定向时赋值被丢弃**：`A=1 $E > f`（E 未设）里重定向操作符融进的字段被当成命令名，赋值落临时导出集后进重定向臂，空命令不建文件、码 0，A 不落表；同一意图的 `A=1 $E` 按纯赋值落表，`A=1 > f` 保持旧值域（A 得 `1 > f`）。
- **`export` 命令词自身多产出的赋值串不再展开**：`EX='export A=1 B=$A'` 后 `$EX` 的 B 得字面 `$A`（按已展开字符串直取；双引号形里 `$A` 在给 EX 赋值那一刻已展开一次，B 得的是展开后的值）；尾组赋值词经展开——`EX2="export A=1"` 后 `$EX2 B=$A` 的 B 得 1。
- **`exit` 的实参仍做首尾空白裁剪**：`exit " 5"`、`exit 5 ""`、`exit "" 5` 以 5 退出，与单参族「引号两端空白属于字段、空引号字段占一位」的口径不同。
- **`inputpoll` 是输入探针**：smoke 注入对拍用，不是通用命令；交互态无事件时阻塞到服务端 30 秒帽、再打 `inputpoll: no events` 返 0，期间不可打断；inputd 缺席打 `input: absent` 返 1。
- **Ctrl-C 的四个边界例外**：脚本路（`bsh <file>`，含脚本内嵌套的 `source`）不武装；内建阻塞期（`sleep`、`inputpoll`）不可打断；提示符的 Ctrl-C 不改上条状态码；stdin 队首消息本端排不动（载荷超过 256 字节或带句柄）时，该次等待把 stdin 摘出等待集、Ctrl-C 在该次调用内不达。
- **管道回收前置等待窗内的 Ctrl-C**：末段已自退、回收环停在早段的退出等待时按 Ctrl-C，早段被杀而 `$?` 仍取末段退出码——只有末段被 Ctrl-C 所杀时才是 130。
- **静默超过两期帽的前台命令会被收杀**：约 60 秒无任何输出且未退出的交互态前台命令被 `terminate(129)`，状态码 1、打 `reap failed (killed)` 行。
