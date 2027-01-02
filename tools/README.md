# BerryOS 工具说明

### ARM64 本地 QEMU 加速策略（方向 6.11）

ARM64 桌面、服务重载及产品就绪探针共用 `tools/arm64_accel.py`：Darwin arm64 的
`--accel auto` 首选 HVF，Linux arm64 有 `/dev/kvm` 时首选 KVM，其他主机回落
TCG。未指定后端的 CI 默认 TCG，`--accel` 在 `BERRY_ACCEL` / `ACCEL` 之前解析。
`--accel hvf` 单后端严格执行；需要 `-icount` 的产品探针直接使用 TCG。
auto 的 HVF 只有在后端不可用或未见来宾判定的启动窗口到期时才重试一次 TCG，
保留首次日志，成功回执含 `accel_attempts`、`accel_fallback_reason` 与各次 `wall_seconds`。
已见 panic、启动后的命令超时、sysinfo 或契约偏差均按失败处理。`smoke-frame-link.py`
另有确定性时钟要求，默认固定 TCG，不自动改用硬件加速。

```sh
python3 -B tools/arm64_accel.py --self-test
python3 -B tools/arm64_accel.py --resolve auto

# 三条验收腿（默认 auto；CI 调用显式 --accel tcg 或 CI=true）
python3 -B tools/smoke-desktop-rt.py --output out/logs/desktop-rt --accel auto
python3 -B tools/smoke-desktop-steady.py --output out/logs/desktop-steady --accel auto
just build-product-ready    # 通用 release 内核 + Watch 专用 release 内核、flat 及三份 rootfs
python3 -B tools/smoke-product-ready.py --output out/logs/product-ready --accel auto

# 强制 TCG 对照；每条腿的 receipt.json/JSON 需与 HVF 的 verdict 相同
python3 -B tools/smoke-desktop-rt.py --output out/logs/desktop-rt-tcg --accel tcg
python3 -B tools/smoke-desktop-steady.py --output out/logs/desktop-steady-tcg --accel tcg
python3 -B tools/smoke-product-ready.py --output out/logs/product-ready-tcg --accel tcg
```

`smoke-product-ready.py --product qemu-virt-watch --output OUT --accel hvf` 可单独诊断一款产品。
不带 `--product` 才是三产品矩阵。快照检查 `PASS` 表示启动诊断、版本、身份和两条真实
命令回执吻合；产品状态以 `legs[产品].fields.state` 为准，不能用探针通过替代服务就绪。
Watch 内核逐字包含专属 svcmgr flat，来宾内存为 192 MiB，独立于 1 MiB 的穿戴壳堆预算。

固定探针不接表冠、远程管理服务或桌面触控板，分别要求 `DEGRADED crown`、`DEGRADED mgmt-net`、
`DEGRADED touch`。无头的网络栈仍为必需，须见 TCP 回显与监听回执；桌面须有键鼠输入订阅、
首帧及与预装项数相同的目录回执。探针仅在输入回显间接受完整的已知诊断行，命令回复按字节对拍。

硬件加速腿统一注入既有 `-fw_cfg name=opt/berry/accel,string=hvf`（或 `kvm`）键；
TCG 有意不注该键，以保留来宾完整 FPSR 断言。回执的 `accel`、`accel_attempts`
和 `accel_wall_seconds` 是判读加速器与回退的唯一来源；HVF/TCG 只比较现有 PASS/FAIL
序列，不放宽任何来宾 verdict。`just run`、`just run-smp`、`just run-rootfs` 与
`just run-release` 通过同一 helper 解析 `ACCEL`；`just smoke` 及 CI 的确定性 smoke
仍固定 TCG。

### Native service dev-loop（方向 6.6）

`berry dev-loop --service <child-ELF> --arch aarch64` 是宿主驱动的原生服务
开发内环：每代把新 `RustStaticElf` 作为 rootfs 工件重发，再经 console 发出
6.3 的受控温重启请求；服务进程从不原地换码。健康回执必须同时有恢复 ACK、
独立探针和新行为断言，结构化回执固定为
`berry.dev-loop-e2e.v1`、`layer=native-service`、`transport=rootfs-reemit`。
坏 ELF 在宿主准入与客机 `svcmgr` 两侧均响亮拒绝，旧服务保持运行。

```sh
python3 -B tools/smoke-dev-loop-service.py --self-test
python3 -B tools/smoke-dev-loop-service.py --output out/logs/dev-loop-service
```

本片只在非生产哨兵镜像中验证 6.3 的 `warm-count` 静态服务；真实设备与任意
第三方服务仍记 `NOT_PROVEN`。

### svcmgr release 镜像预算（固定 pager 钉位）

```sh
python3 -B tools/check-svcmgr-budget.py --self-test
python3 -B tools/check-svcmgr-budget.py --check \
  --elf cargo-target/aarch64-unknown-none/release/svcmgr \
  --flat kernel/src/userbins/svcmgr.bin
```

`user/bins/svcmgr/link-user.ld` 的 `pager_entry` 起点 `0x34000`
（212992B flat image）是固定设计常量，不能移动或抬高 `--max`。预算门直接
解析 release ELF 的 `.data`/`.bss` section，要求 RW 末端 `<= 0x34000 -
2048`，并要求 flat 文件 `<= 212992`；缺 ELF、缺 flat、section 缺席或任一
超限均 fail closed。`--self-test` 覆盖 `.bss` 越过 2KiB margin、flat 超帽和
缺 ELF 三类突变。该门只证明 host 侧尺寸预算，不替代 host/QEMU 行为验收。

### 三版本源一致性（方向 11）

```sh
python3 -B tools/check-version-sources.py --self-test
python3 -B tools/check-version-sources.py
```

`check-version-sources.py` 严格对拍根 `Cargo.toml`、独立用户工作区 `user/Cargo.toml` 与打包 uname 快照 `user/berry-libc/uname-release.txt`。三者必须是同一严格 SemVer（包括 `0.x.y-beta.N`）；缺文件、非法版本、注释伪造或任一漂移均拒绝。回执 schema=`berry.version-sources.v1`，`match=true`；image、x86-image 与 tag attach 均直接复跑该门并把 JSON 写入 runner 临时目录/step summary；`image_runtime=NOT_PROVEN` 固定保留——本门只证明源文件一致，不证明已构建镜像或运行态版本。

### x86 EFI GOP 只读帧缓冲（方向 12.7）

```sh
python3 -B tools/smoke-x86-fb.py --self-test
just image-product x86-headless
python3 -B tools/smoke-x86-fb.py --output out/logs/x86-fb
```

指定新输出目录；固件可用 `OVMF_CODE`/`OVMF_VARS` 指定。工具复用普通 x86 产品盘、
既有 q35/TCG 启动器和 QMP 输入路径。无显卡靴两命令均须报 `-6`；有 GOP 靴以
`fbinfo` 获取分辨率、每行像素数、RGBX/BGRX、字节容量，并查验只读 NX 页表。
`fbtest` 仅请求内核固定绘制右下 16×16 `#20c878`，CPL3 只读回；对拍 `before.ppm`、
`after.ppm` 与邻边，退出重开会话查验撤映。`receipt.json`（`berry.x86-fb.v1`）
记录双靴日志及截图摘要；仅仿真证据，x86 桌面形、输入与 GUI 服务、实机仍 `NOT_PROVEN`。

### x86 Parallels Desktop 无头启动实证（方向 12.6）

```sh
python3 -B tools/parallels-boot.py --self-test
python3 -B tools/parallels-boot.py \
  --image out/products/x86-headless/berryos-x86-headless.img \
  --output out/logs/parallels-boot
```

工具发现 `prlctl`/`prlsrvctl`，用 `prl_disk_tool create --hdd --alloc-policy prealloc`
把同一份 x86 raw `.img` 复制到临时 Parallels HDD（没有该工具时回退
`qemu-img convert -f raw -O parallels`），创建单次 VM，关闭 `net0`，将串口写到
`serial.log`，以 `smoke-x86-headless-product.py`/`smoke-bsh-input.py:body` 的 v16
标记集检查 EFI、`bsh>`、x86 `uname`/`sysinfo` 身份；`uname`/`sysinfo`/`exit 7`
在输出型串口上不可见时列入回执 `optional_missing`，不另造 marker。回执 schema
为 `berry.parallels-boot.v1`，顶层 `hypervisor=parallels`，并记录镜像摘要、Parallels
版本、标记与清理结果。VM 和转换盘在 `finally` 中停止、删除并复核 `prlctl list -a`；
`--reuse` 是显式例外并在回执标注遗留 VM/挂载盘，默认已有同名 VM 直接报红，`--recreate`
先清掉旧 VM。宿主若 `prlctl start` 报 GUI/login session 限制，回执为
`status=NOT_RUN` 并保留精确 `reason`；Apple Silicon 上若 VM 信息显示 `BIOS type: efi-arm64`，工具会在启动前写 `reason=Parallels VM is ARM64, x86_64 image cannot boot (...)`，不把串口空文件超时当作启动失败；该结果不替代 VMware/VirtualBox 实靴，二者仍
`NOT_PROVEN`。

### x86 desktop OVMF/GOP/PS2 与 USB 键盘证据（方向 12.8、12.9、4.13、4.17）

```sh
just image-product x86-desktop
just verify-product-image x86-desktop
python3 -B tools/smoke-x86-desktop.py --self-test
python3 -B tools/smoke-x86-desktop.py --output out/logs/x86-desktop
python3 -B tools/smoke-x86-desktop.py --verify out/logs/x86-desktop
# 12.9m：同盘，单独的 pc / USB HID + UserDebug 腿
python3 -B tools/smoke-x86-desktop.py --usb-keyboard --output out/logs/x86-desktop-usb
python3 -B tools/smoke-x86-desktop.py --usb-keyboard --verify out/logs/x86-desktop-usb
# 4.13 非生产热停/热起夹具（marker 盘 + UserDebug fw_cfg 对）与其负例
X86_DESKTOP_HOTPLUG_DEBUG=1 just image-product x86-desktop
python3 -B tools/smoke-x86-desktop.py --hotplug-debug --output out/logs/x86-desktop-hotplug
python3 -B tools/smoke-x86-desktop.py --verify out/logs/x86-desktop-hotplug
python3 -B tools/smoke-x86-desktop.py --hotplug-negative --output out/logs/x86-desktop-hotplug-negative
python3 -B tools/smoke-x86-desktop.py --verify out/logs/x86-desktop-hotplug-negative
# 4.17 显式常驻会话变体（marker 盘 + UserDebug fw_cfg 对；COM1 socket 承载 desktop-stop）
X86_DESKTOP_SESSION=persistent just image-product x86-desktop
just verify-product-image x86-desktop
python3 -B tools/smoke-x86-desktop.py --persistent --output out/logs/x86-desktop-persistent
python3 -B tools/smoke-x86-desktop.py --persistent --verify out/logs/x86-desktop-persistent
# 4.17 关门负例：同一变体盘不带 fw_cfg 对，desktop-stop 无控制效力
python3 -B tools/smoke-x86-desktop.py --persistent-negative --output out/logs/x86-desktop-persistent-negative
python3 -B tools/smoke-x86-desktop.py --persistent-negative --verify out/logs/x86-desktop-persistent-negative
```

`berry.x86-desktop.v9` 先校验 GPT、BOOTX64.EFI 和 KERNEL.ELF 的 x86_64 身份，再从 `ROOTFS.CPI` 读取 P1 和 ELF 清单（桌面六窗
第七列均为各自的 IPC 桩，只有 `svcmgr` 可启动与回收）。`--verify` 按原盘、串口与
PPM 重算；指定其他盘时两次均传 `--image PATH`。OVMF/q35/TCG 的 `tier_wm=PASS`
要求三个同值分级回执、真实 `WM_ROLE_SHELL` 挂接、launcher GETINFO、三次建窗、
窗口表订阅和 60 Hz 软面板。`supervisor_rollback=PASS` 还要求输入和帧失败证据、
两路关闭、四件逆序回收含 WM DETACH、撤权、P1 `UNREADY`、bsh VMO/channel 与 PS/2
随机回显。12.9f 起 launcher 以内核登记的帧租约借用 guifbd 两幅帧（bootstrap 仍
`gifts=5`；`frame_lease` 记 PANEL ok 后无 `vmo create`）：`client_frame=PASS` 要求
guifbd 的 `sid=ffff` 帧轨迹先于 `LAUNCH ok` 且 `launch.ppm` 非空，`bounded_teardown=PASS`
记有界开机探针对活体四件的逆序拆除（closed=0），该腿不是失败回滚也不是稳态。
4.17 `--persistent` 腿要求 `svcmgr: desktop READY keyboard=launcher` 在 `LAUNCH ok` 与客户端帧之后、
任何 reap 之前，READY 之后 HMP 五键的 HID 解码与四次 `input verified bytes=5` 全部落在停止之前，
宿主经串口 socket 写 `desktop-stop` 后 `X86 desktop stop requested` → `desktop stop accepted` →
租约撤销/逆序 reap/DETACH/帧释放 → `desktop stop residue=0 stale=17/17` 按序，随后 bsh 经 usb-kbd 的 HMP 回显（逐键确认、漏键重发）；
`persistent_session`、`input_bridge`、`desktop_stop`、`stop_control`、`console_restored` 任一落
`NOT_PROVEN` 即失败（无 `--no-enter`，不与其他夹具同腿）。`--persistent-negative` 用同一变体盘不带
fw_cfg 对启动：`persistent_gate_negative=PASS` 要求零 `svcmgr: desktop`/锁存/DEBUG 行、零租约撤销/帧释放，
普通有界探针正常拆除，且 `stop_offset` 位于 `LAUNCH ok` 与回滚之间，COM1 写入的
`desktop-stop` 已记录为 `stop_sent` 而无任何效力（`desktop_stop_ignored=PASS`）。
`frame_nonblank` 只检查 QMP P6 像素有变化；控制台非空不是 `launcher_frame`。
`status=NOT_PROVEN` 表示整条桌面链未证；脚本退出 0 表示采集或复核成功，不是桌面通过。

默认盘的 PS/2 AUX 单独用 `python3 -B tools/smoke-x86-pointer.py --output OUT`，
再用 `python3 -B tools/smoke-x86-pointer.py --verify OUT --image IMG` 对拍原盘和串口。
`pointer_bridge=PASS` 只证明双轴位移送至 inputd；注入前或拆除后出现的动作不计，
UI 按放/打开另看 `ui_action`。`--verify` 返回 0 只表示证据一致。

在 4.17 变体上另跑 `python3 -B tools/smoke-x86-pointer.py --persistent --image IMG --output OUT`，
再用 `--persistent --image IMG --verify OUT` 复核。此腿单独验 `pointer_frame`：真实 inputd
位移与按放包、launcher 同点按放帧、控制页撤销和 bsh 随机回显；不宣称点击结果。

`--usb-keyboard` 与 `--no-enter`、其他调试腿互斥。它用 `-machine pc -device piix3-usb-uhci -device usb-kbd`，在 `LAUNCH ok` 后经 QMP `human-monitor-command` 逐键 `sendkey`（按住 40 ms，间隔 125 ms），不用 `input-send-event`，回收后也不向 bsh 打字。USB 与 UserDebug 双门只控制 2 s 查询延后和签名快照焦点记录，真实键盘编辑不依赖调试门。该腿采集和 `--verify` 均要求 `input_bridge=PASS`，缺证退出非零：五组 HID 按下/释放、四次 `input verified`、错误签名拒绝、`5→5` 读回与同一焦点节点的 `SEMTREE` 标签 `berry` 必须吻合。`bounded_teardown` 的 PS/2 回显仍由默认腿验证；此处不宣称常驻桌面或 GUI8 全树。见[12.9m](../docs/rounds/2026-12-31-x86-usb-hid-launcher.md)。

4.13 热停/热起夹具：盘上 `etc/x86-desktop-hotplug-debug` 与 12.9g 的 UserDebug
fw_cfg 双门同时成立时，内核才向 `svcmgr` 递送 `BERRY_X86_DESKTOP_HOTPLUG=1`；同一
init 下两代桌面组合各在自己的段内按生产形判据（spawn/gifts/tier/gfx/PS2/WM/三窗/
表订阅/PANEL/两幅帧映射/flip/呈现/`guifbd: F sid=ffff`/`LAUNCH ok`）取证。
`hot_stop=PASS` 要求 gen 1 的热停回执按序齐全——`X86 launcher leases revoked …
backing=retained` → launcher reap → `WM shell detached` → wmd/inputd reap →
`X86 guifbd frames released created=0` → guifbd reap → `svcmgr: hotplug gen=1 stop
residue=0 stale=15/15`（init 表零活名，内核对 4 个进程名 + 11 个通道/端点名全部回
`-EBADF`）——且两代之间零子进程输出；`hot_restart=PASS` 要求 gen 2 再次 live（第二套
同形判据，QMP `boot2.ppm`/`launch2.ppm`）且 gen 1 的 4 个进程名在 gen 2 存活期间仍
全部 `-EBADF`（`process-names-dead rejected=4/4`），随后 gen 2 逆序停并 `preload rolled
back`。该腿 `supervisor_rollback=NOT_RUN`（崩溃路径不在夹具）、`semtree=NOT_PROVEN`
（夹具不带 TREE_QUERY 导出器）、`status=NOT_PROVEN`。`--hotplug-negative` 以同一
marker 盘不带 fw_cfg 对启动：`hot_gate_negative=PASS` 要求零 `svcmgr: hotplug ` 行、
零 `frames released`/`leases revoked` 行且普通探针 `tier_wm=PASS`。生产盘无 marker；
夹具与 12.9g 崩溃 marker 互斥（`just image-product` 拒双开）。

### x86 运行期原语（方向 12.9a）

```sh
python3 -B tools/test-x86-static-gate.py --self-test
python3 -B tools/writable_globals.py --check
python3 -B tools/test-product-image-dispatch.py
# 真实 x86 bsh 配方的桩审计（image-product 内也会调用）
$AUDIT/check-x86 $BSH_ELF $BSH_MAP $LLVM_OBJDUMP --guest-ipc
```

x86 `berry-sys` 的 `x86-guest-ipc` 使用唯一私有 `TAG|0x65` 单指针请求块
`X86IpcRequest`；op 1..8 分别是 VMO create/map/read/write、channel
create/send/recv、wait-one。`bsh` 内建 `vmotest` 与 `ipctest` 覆盖用户可写
VMO、页表空洞映射、读写往返和自连 channel；`products/x86-desktop/profile.bsh`
会在 OVMF/q35/TCG 启动时各执行一次。实靴串口应含恰两类证据行：
`VMO ok create/map/read/write` 与 `IPC ok create/send/recv/wait`。

12.9b/c：首窗 `svcmgr` 复用 IPC、P1、`gui_preload_allowed` 与 `StartTxn`，
从 GOP 几何 VMO 读取字节 stride，异步启动四个原有 ELF，从各自输出通道收件。
12.9d：`x86-guest-gui` 经同一 IPC 桩提供只读 `0x83` op=10，原 `0x52/0x53`
承载逐窗授权的双向通道。`guifbd` 私有 GOP 映射不改变 bsh 只读别名。
12.9e/f：guifbd 独占两幅 4 MiB RW/NX 帧（借用其它已 stage 窗口的尾部）并以
`X86_FRAME_LEASE` 交给 init，launcher 以内核登记的两帧租约映射（无 `vmo create`）；
PS/2 控制台输入桥只在 launcher 死亡后的回退面可见。12.9h：生产盘以
`etc/tree-query=1` 走签名 TREE_QUERY 三轮读出与错签名 TextEdit 拒绝；GUI8
SEMTREE 哨兵仍不注入。4.13：同一 init 下热停/热起两代（上节夹具）。

### SDK 组件版本单源一致性（方向 11）

```sh
python3 -B tools/check-sdk-current.py --self-test
python3 -B tools/check-sdk-current.py
```

`berry-manifest` 是 `SDK_CURRENT` 与 `ABI_REVISION_V1` 的唯一事实源；`tools/mkapp.py` 与 Rust `tools/mkapp/src/lib.rs` 只允许镜像同值。回执 schema=`berry.sdk-current.v1`，当前 `SDK_CURRENT=0.1.0`、`ABI_REVISION_V1=1`；本门只证明源码常量与镜像一致，不证明构建镜像或运行态版本。


```sh
python3 -B tools/test-x86-static-gate.py --self-test
python3 -B tools/test-x86-static-gate.py
```

`x86_static_gate.py` 是不依赖 QEMU、字体、`runpy` 或子进程的纯字节门：严格核对 `BOOTX64.EFI`/`KERNEL.ELF`/`ROOTFS.CPI` 的 x86_64 机型、newc CPIO 的 NUL/尾零/TRAILER/重名、`.berryver` 与 `etc/version`，以及 `bin/mini`/`bin/echo`/`bin/upper` 的可执行 ELF。可选 manifest 固定对拍三组件、整盘与 build-record 的大小/sha256；`verify-x86-mini.py --manifest-only` 走同一静态适配器，默认 QEMU/像素证据路径不变。release.yml 在 x86-image 的 QEMU 前、tag attach 的 public-assets staging 后各直接执行 `--manifest-only`，只写 runner 临时目录和 step summary，不增加 16 件 public assets。回执 schema=`berry.x86-static-gate.v1`，固定 `runtime_boot=NOT_PROVEN`、`qemu_input=NOT_RUN`、`persistence=NOT_PROVEN`；该门只证明静态发布内容，不替代启动、输入或持久化实证。


### Wire metadata/source equality（方向 7）

```sh
python3 -B tools/wire_ledger.py --selftest
python3 -B tools/wire_ledger.py --check
```

`wire_ledger.py` 现在严格要求 `tools/wire_api.toml` 的 `[meta].protos` 是字符串数组，并按 `PROTO_SOURCES` 的声明顺序与集合逐字相等。当前为 7 项：`berry-guiproto`、`berry-fsproto`、`berry-appproto`、`berry-netdproto`、`berry-blkproto`、`berry-semproto`、`berry-svcctl`。`berry-semproto` 是 `user/berry-guiproto/src/tree_query.rs` 的逻辑协议源，不是新增 Cargo crate。缺失、空数组、重复、额外协议、错类型或乱序均拒绝；`--sync` 与 `--check` 共用该门。回执仍只证明 wire 台账与源码映射一致，不扩大为运行期协议行为证据。

### 句柄权限 duplicate/SAME 合同（方向 10）

```sh
python3 -B tools/test-handle-rights-contract.py --self-test
python3 -B tools/test-handle-rights-contract.py
```

`test-handle-rights-contract.py` 限定检查 `kernel/src/handle.rs` 的 `HandleTable::duplicate` 函数体：源码顺序必须是取原 rights、SAME 展开、零/严格子集拒绝、分槽、retain、写回 `new_rights`；内部表 API 不增加 syscall `RIGHT_DUPLICATE` 门。纯函数矩阵覆盖 SAME、只读子集、DUP 随持有集合保留、零/超集/MAP/EXECUTE/TRANSFER/INSPECT/MANAGE/SET_POLICY/bit63 新增拒绝及二次增权。回执 schema=`berry.handle-rights.v1`，`scope=host-static-contract`、`runtime_isolation=NOT_PROVEN`；16 个源码变异全拒。本门只证明静态合同与 host 纯函数，不证明运行期 capability 隔离。

### Manifest capability grant wiring ledger（方向 9.3）

```sh
python3 -B tools/test-capability-grants.py --self-test
python3 -B tools/test-capability-grants.py
```

`test-capability-grants.py` 只读取当前 `rootfs-manifest.toml` 引用的应用清单，逐项盘点 `[capabilities]` 的 `console`/`fs`/`net` 与 `[ui]` 元数据，再沿唯一运行期授能路径对账：`app_read_guards` 的 `FsGrant`/`net unserved`、`app_syscall_mask`、`app_launch` 的 rootfs/appdata 句柄与私有 WM/input 通道，以及 `berry-exec` 的 all-or-nothing syscall mask。`fs = ["rootfs"]` 与 `fs = ["$appdata"]` 的 rights 逐项列出；`net = ["client"]` 保持 `net unserved`，不产生回退端点；`[ui]` 只在 WMD/input 服务在席时交付私有端点，永不把 raw/shared 通道当礼物。自检的 11 个变异在内存副本中执行（缺失/多重/未声明授能、WMD 条件、net 回退、mask 重试等），不修改源码。回执 schema=`berry.capability-grants.v1`，`runtime_guest=NOT_PROVEN` 与 `hardware=NOT_PROVEN` 分列；静态 GUI 资产检查不视为运行期授权，也不证明客机或硬件行为。

### Supervisor sandbox lease release（方向 10.2）

```sh
python3 -B tools/smoke-sandbox-lease.py --self-test
python3 -B tools/smoke-sandbox-lease.py --output out/logs/sandbox-lease
```

`OP_FORK_SANDBOX`（0x0B）保持原帧与 `FS_CONTROL` 专属授能；内部 experimental
`OP_RELEASE_SANDBOX`（0x0C）使用 `[op][request_txid][fork_txid]`，请求号只作
应答定位，只有原始 `fork_txid` 精确匹配才撤回端点。fsmgr 在 ack 前先让端点失效，
重复/错代回 `ST_NOENT` 且不触碰其他槽；12 个私端点加公共与控制端恰为
`12+2≤16`，第 13 个拒绝，退出一槽后再准入。svcmgr 的 `AppSpawnTail`、spawn
Fresh/Migrated 失败和丢 ACK 均走有界幂等补偿，不增加内核信号、控制柄或轮询。
`--self-test` 回执 schema=`berry.sandbox-lease.v1`；ARM64 命令同时跑
`smoke-private-gifts.py` 作为真实 FS_CONTROL/FORK 基线，租约 guest 生命周期若
未在串口中观察则明确写 `runtime_guest=NOT_PROVEN`。

### 密钥与敏感权限隔离（方向 10）

```sh
python3 -B tools/check-secrets-isolation.py --self-test
python3 -B tools/check-secrets-isolation.py
```

`check-secrets-isolation.py` 扫描跟踪文件和被忽略的敏感候选路径：拒绝 PEM/OpenSSH/Putty 私钥头、私钥扩展名、私钥/seed 固定字面量；`etc/trust-pk` 只接受 32B raw 公钥；`.sig` 只允许 `tools/*fixtures/`、`tests/fixtures/` 和证据目录。RFC 8032 公开向量只在三份标准向量源文件中豁免，夹具复制同值仍拒绝。回执 schema=`berry.secrets-isolation.v1`，`private_material=absent`；`runtime_memory=NOT_PROVEN` 固定保留。该静态门不证明运行期内存、寄存器、HSM 或进程权限隔离。

### 非特权载荷拒载顺序（方向 9）

```sh
python3 -B tools/smoke-nonpriv-signed-app.py --self-test
python3 -B tools/smoke-nonpriv-signed-app.py
```

`smoke-nonpriv-signed-app.py` 读取现行 `PRELOADS`、rootfs manifest、svcmgr boot/app-spawn 顺序以及既有 `smoke-signed-app.py` 策略面，随后用确定性日志矩阵对拍：特权 `APPDEMO` 的载荷改动必须先得 `content denied`；非特权 `APPQUIET` 必须绕过 content gate 进入 P3，dev 为 `sig bad → app up`，`product-locked` 为 `sig bad → sig-refused` 且零 app 装载；MMS APP_SPAWN 的 dev/locked 顺序也有合成合同。回执 `berry.admission-nonpriv.v1` 固定 `hardware=NOT_PROVEN`、`runtime_efi=NOT_RUN`，因此不冒充实机证据。真实 APP_SPAWN 靴腿仍需设备级回执。

### Unified admission-path static gate（方向 9.1）

```sh
python3 -B tools/test-admission-path.py --self-test
python3 -B tools/test-admission-path.py
```

`test-admission-path.py` 只读 `user/bins/svcmgr/src/main.rs`（并在场时读取 `lib.rs`），以源码/AST 顺序盘点 rootfs 应用拉起入口并固定三枚基线函数：boot batch=`run_rootfs_child`、APP_SPAWN=`app_serve_spawn`、实际 rootfs spawn=`app_launch`。门禁钉死：boot batch 必须是 **content gate → `p3_sig_guard`（五参，末参为 1-page `step`）→ `product_locked` refusal → `app_launch`**；APP_SPAWN 必须先 `app_read_guards` 再碰 slot recycle，随后 P3、product policy refusal，最后才进入 `app_launch`；`app_launch` 内既有重复 `app_read_guards` 保持兼容，不视作旁路。任何直接 `spawn_rootfs_elf*` 应用路径、新的未登记入口、注释伪锚、P3 后移或锁定拒载分支缺席均失败。`dev`/`product-open` 保持容忍，`product-locked` 统一发 `sig-refused` 并跳过 spawn。回执 schema=`berry.admission-path.v1`，`runtime_efi=NOT_PROVEN`；本静态门不伪造 EFI 或靴级证据。

`just build-watch-bsh` 只构建手表版 `bsh`，`just build-user-watch` 打包时只把 `bin/bsh` 换成 `user/cargo-target/watch/aarch64-unknown-linux-musl/release/bsh`。普通版默认转发 `berry-libc/heap-4m`（4 MiB）；手表版须同时传 `--no-default-features --features watch-small`（1 MiB）。空 feature 本身不抵消默认特性。

`python3 -B tools/test-watch-shell.py --strict`（默认同样严格）从 TOML、分配器、构建参数与派生清单核对两档，回执 `berry.watch-shell-contract.v2` 要求 `heap_budget_gap=false`。`--self-test` 覆盖装配、壳入口、电源及堆档漂移。`smoke-forms.py` 另对拍两份 cpio 内壳与对应 ELF 摘要，并以 `--self-test` 检验 WATCHENTER/WATCHEXIT 唯一性、完整行与顺序。穿戴档通过 `dynamic-heap-off` 关闭动态扩堆；`berry.forms.v2` 分层记录 `packaged=PASS_STATIC`、`cli_measured=PASS_HEAP_MARKERS_ONLY`、`cli_scope=heap_markers_only`、`gui_ready=NOT_PROVEN`、`off_wakeups=NOT_MEASURED`；无镜像 self-test 回执 `packaged=NOT_RUN`。GUI shell/GUI ready 与整机 POWER_OFF 60s telemetry 仍未测。OFF 0 Hz 只描述软件 vblank，不证明整机停轮询或续航。

### Watch 语义树低预算合同（方向 2.7）

```sh
python3 -B tools/test-watch-semantic-budget.py --self-test
python3 -B tools/test-watch-semantic-budget.py
```

`test-watch-semantic-budget.py` 复用现有 `berry.semantic-tree.v1` / TREE_QUERY v1
记录面，回执 `berry.watch-semantic-budget.v1`。手表投影最多 4 条 P0 记录（每条
52B），caller scratch 与 wire 输出的单次预算为 512B；调用方能力未授、`screen_off`
或任一容量/预算越界均整次拒绝，输出缓冲保持原值，不截断、不建立常驻采集器。静态
自检还核对 `watch-small`/`dynamic-heap-off`、1MiB 壳堆、launcher/手机应用/回落字库
禁入和 TREE_QUERY 现有 ABI 锚，并以 host mutation 覆盖 under/at/over、短缓冲、熄屏、
能力拒绝与桌面 40 条大缓冲复用负例。回执固定 `host_contract=PROVEN`、`runtime_guest=NOT_PROVEN`、
`hardware=NOT_PROVEN`；不把宿主合同或模拟器结果写成手表真机功耗证据。

### Watch 显示与 PM 的客机等待（方向 1/2/5）

```sh
just image-product qemu-virt-watch
just verify-product-image qemu-virt-watch
python3 -B tools/smoke-watch-power.py --self-test
python3 -B tools/smoke-watch-power.py --accel auto
```

`AAVMF_CODE`、`AAVMF_VARS` 可指定现有固件。三个 `--leg` 依次为 `base`（原盘和三次按需语义读取）、`off`（仅在临时 INITRD 增加 `etc/watch-screen-off`，实际触发显示关屏后拒绝查询）、`cycle`（另换成同源 `watch-cycle-probe` 测试表壳，定时一次复明，再查语义）。原盘始终为快照输入。显示与 PM 两份客机观测的重合区间须达到 60 秒：显示等待无超时，PM 撤票成功、采样计数不变、只经历一次无时限等待，期间没有采样心跳和新帧。测试表壳不进入产品，语义查询不是唤醒源。`--self-test` 只验解析器，`smoke-forms.py` 仍只计自身的堆证据。

### Watch CPIO 包体合同（方向 1/4）

```sh
python3 -B tools/test-watch-cpio-package.py --self-test
```

`watch_cpio_package.py` 复用实际 CPIO catalog，对 Watch 包体做精确 name/type 合同：`bin/devmgr`、`bin/fsmgr`、`bin/vblk`、`bin/berry-verify`、`bin/berry-power`、`bin/berry-thermal`、`bin/bsh`、`bin/berryctl`、`bin/ps`、`bin/uubox` 必须是 regular 文件；`bin/berry-launcher`、三份 Noto fallback、任何 `app/*.bap` 及其前缀伪造名必须缺席；非核心命令 alias symlink 不能满足核心锚。回执 schema=`berry.watch-cpio.v1`，`scope=package-static`、`gui_ready=NOT_PROVEN`、`off_wakeups=NOT_MEASURED`。本门只证明实际包体成员名/类型，不证明 GUI ready、独立图形表壳、功耗或真机行为。

`smoke-forms.py` 在真实 `rootfs-watch.cpio` catalog 读取后调用同一函数；无镜像 self-test 保持 `packaged=NOT_RUN`。`bsh` 仍是 CLI 入口，GUI/POWER 证据继续由独立分层门负责。

### 参考产品 READY 启动快照（方向 1.6）

```sh
export CARGO_TARGET_DIR=cargo-target
python3 -B tools/smoke-form-ready-matrix.py --self-test
# 快速抽查（只产回执，不写文档）：
python3 -B tools/smoke-form-ready-matrix.py --forms phone tablet r11s-phone --output out/logs/form-ready-matrix
# 写文档须跑全形态（或恰好刷新既有块的同键集）：
python3 -B tools/smoke-form-ready-matrix.py --output out/logs/form-ready-matrix --write-doc
just verify-product-image qemu-virt-phone
just verify-product-image qemu-virt-tablet
```

`phone`/`tablet` 分别调用 `just image-product qemu-virt-phone` / `qemu-virt-tablet`，正选两份 rootfs、独立编译 `phone-shell` / `tablet-shell`。`r11s-phone` 只读 L1 计划，始终 `NOT_RUN`。可用 `AAVMF_CODE`、`AAVMF_VARS` 指定固件。两靴用 QEMU/TCG `-icount shift=0,sleep=off`，共享互斥网络夹具（本机 18080/18081），每次使用新 pflash 变量盘和数据盘；不并行启动其它占用该夹具的冒烟。

`berry.form-ready-matrix.v1` 对拍唯一 `READY_DIAG`、`sysinfo` 身份与 `berryctl ready` 原样应答，并核对完整 vnet 自检、ABS 校准、窗口订阅、输入轮询、形态壳与 APP_LIST 数量、首帧 ACK。两条实靴缺上述证据或出现 `UNREADY` 时退出非零并保留回执；`--no-build`/`--no-boot` 只记录 `NOT_RUN`。当前触控拓扑未接外部键鼠，首个可选缺项为 `input:keyboard`。`--write-doc` 有防覆盖门：拒绝 `--no-build`/`--no-boot`（NOT_RUN 不得覆盖实靴证据），且不得丢弃文档块中已记录的形态——须跑全形态，或恰好刷新既有块的同键集；去掉 `--forms` 即跑全表。x86 两臂口径不同：`x86-headless` 纯 bsh 无 `READY_DIAG` 生产者，`x86-desktop` 有生产者、其状态按真实合同记录（回收后常为 `UNREADY`），均不冒充 GUI READY。时间含 TCP/LSN 自检，启动时限、真机触摸和完整 GUI 验收均 `NOT_PROVEN`。

### Cross-form projection smoke（方向 5.4）

```sh
# 先用同一 kernel+user build 产出无头基座（不在 smoke 内重复构建）
just build-boot build-user-server-headless
python3 -B tools/smoke-form-projection.py --self-test
python3 -B tools/smoke-form-projection.py --output out/logs/form-projection
```

`smoke-form-projection.py` 从 `tools/rootfs-manifest.toml` 经
`rootfs_variant.py` 派生 `server-headless` 与 `server-with-desktop` 两份 CPIO，
两靴共用同一 kernel+user build，并用现有 EFI/pflash QEMU 拓扑启动。回执
`berry.form-projection.v1` 固定 `plan.form=server-headless`：无头靴要求
`eco: fb absent`、零 GUI preload/slot；桌面层靴要求五项 GUI preload 标记
（`FBW ok`/`FBSERVE ok`/`gui-inputd: up`/`gui-wmd: up`/`LAUNCH ok`）以及
`WMSUB ok` 与终态标记。`READY_DIAG` 与 `sysinfo form=...` 属方向 1.2，回执
明确记为 `ready_diag=NOT_PROVEN`/`runtime sysinfo form=NOT_PROVEN`，不伪造
客机形态证据。host `--self-test` 还核对两份服务集合的差集恰为
`DESKTOP_ENV_LAYER`，不把 per-service 列表写回 plan。QEMU 产物只落
`out/logs/form-projection`，跑完可删除；真实 watch/phone/tablet 与
VMware/VirtualBox 仍为 `NOT_PROVEN`。

### 桌面装卸证据边界（#202）

`smoke-desktop-plug.py` 的 `berry.desktop-plug.v1` 使用实际 `rootfs-server-headless.cpio`，先按 `rootfs_variant.py` 的 server-headless 正选表核对 CPIO，再临时注入 `gui=false` 与 `etc/desktop-plug`。串口为共享控制台，验收用正则从整份日志**原子抽取完整回执 token 序列**（噪声可在回执之间或同行拼接，但不得插入 token 内部）：序列恰 10 项且顺序 = `status0>install>status1>uninstall>status0>install>status1>uninstall refused st=6>uninstall>status0`；未装基线恰 3、install ok 恰 2、uninstall ok 恰 2、refused st=6 恰 1；宿主退出条件 = 第二次 uninstall ok 后等到第三个未装态 status 才收场（卸载 ACK 不是终态）。回执含 `chain`、`terminal_status`、kernel/CPIO/raw-log 摘要。`assets=3` 只计协议模型，`runtime_chain=false`，不证明 guest 四链、rootfs 在线变更或真实资源回收。

轮 07 运行期首片：`python3 -B tools/smoke-desktop-rt.py --output out/desktop-rt`（先 `just build build-boot`，按脚本头注编译 `mkimage`）。`berry.desktop-rt.v1` 的 `runtime_chain=true` **仅限 `etc/desktop-rt` 非生产 EFI 自检窗**。TCG 实测：一次模型 install，初始四个 CHILD 在席且模型未置运行位时卸载被拒（`st=6`）；两轮停 launcher→wmd→inputd→guifbd、逆序重启，TERM 各 4 条。status 是模型与 CHILD 并集，停后 `assets=3` 保留；另验四进程未终止、服务启动输出、WM 订阅、FRAME_SOURCE 复用与监督帽未消耗。该相不代表稳态控制通道、首帧可用、在线换装或失败回退。


稳态真接线：仅非生产、图形 boot form、匹配 `etc/desktop-steady` 哨兵且拥有专用 query endpoint 时，svcmgr 建持久 svcctl 通道（服务端入 static、稳态 wait_many 排 READABLE 位、每圈 `desktop_steady_serve` 消费一帧——复用 #230 自检窗四链启停动作体）；普通启动零新 desktop 控制端点，`desktop-rt` 不得叠放。berryctl `desktop-steady` 以真实 status 握手后发送 `status→stop→status→start→status`，start 的 1B 回执只表示 accepted，最终 status 才观察四 CHILD 状态；服务端排 stdout 到 EOF 后再收口。`tools/smoke-desktop-steady.py` 为 `berry.desktop-steady.v3`，专用拓扑使用相对鼠标/键盘并记录 kernel/CPIO/firmware/raw-log 摘要；`steady_state: true` 仅限 sentinel gate。判序只用 svcmgr 服务端在 6B status 回复之后打的 `eco: steady: status mask=0xNN` 标记：初代 `LAUNCH v=1` → `eco: steady: armed` → `mask=0x0f` → 停窗四 TERM → `mask=0x00` → `eco: rt accepted` → 新代 LAUNCH → `mask=0x0f`；子进程 stdout 的 status/stop/start 行只核内容不判序（转发可晚于直写 eco）。常态（无哨兵）零新行零漂移；`test-desktop-steady-boundary.py` v4 覆盖真实客户端、相位、错序与句柄附带负例。

轮 08 受控重启（2026-12-19）：`python3 -B tools/smoke-svcctl-reload.py --output out/svcctl-reload`（EFI 靴同 desktop-steady 形；本机 TCG 阻断即回执记 env_blocked、CI 为判）。`etc/svcctl-reload` 哨兵门内 svcmgr 建持久 svcctl 通道 + 稳态 wait 位，每圈 `svcctl_reload_serve` 消费一帧 `Restart{slot:"gui-wmd"}`：受控停（不烧监督死亡帽、非死亡面行）→ `wmd_respawn`（监督装配体）→ RestartState 状态机接真值（观测构造 ReadyDiag）→ Healthy 回 ST_OK。`berry.svcctl-reload.v1` 记事务链（stop→respawn→stranded→ok 按序，TCG 实靴 PASS）与事务后缺陷（活 GUI app 于 stranded wm 通道 D-abort——自愈证伪，客户端迁移后续片）。诚实边界：既有镜像的重启，非 RustStaticElf 换码本体、非 BUI 视图换代。`#233 稳态双 recv 丢首帧缺陷本片修正`（desktop_steady_serve 直喂分派面）。

轮 08 BUI 装载换代首片（2026-12-19）：数据盘根 `BUI.HOT`（BUI1 严格 TLV，恰一个纯文本节点）经 berry-svcctl `parse_bui_clock_override` 单源解析，launcher 在 `desktop::build` 前覆盖状态栏时钟建树输入——恰一行 `launcher: BUISWAP gen=1 ok`；坏帧（截断/尾随/坏魔数/禁用标签/多文本/空文本）一律保旧树零输出。`tools/test-bui-load-swap.py` 六变异契约锁（键摘除/单源绕过/标记摘除/标记重复/标记移进帧循环/解析器隐藏）。诚实边界：装载换代非运行期热替换；仅覆盖状态栏时钟文本一个节点面。

轮 08 域收口（2026-12-19，#234 D-abort 缺陷修复路线 A）：受控 wmd 重启事务扩为 **wmd 域重启**——`reload: domain` 分界后先有序停 wm 客户端域（活 app 全 park + DETACH、launcher 停 + DETACH——wmd 存活时发），再 wmd 停启（`wmd_respawn(stranded=false)`——域内零孤儿端点）+ `launcher_respawn`（新端点重连）。稳定性窗（--stability 秒，默认 12s TCG）事务后零 `=== EXCEPTION`/零 `wmd died` = #234 缺陷关闭的验收面；`wmd stranded cli` 行必须缺席。TCG 实靴 PASS（事务链 domain→stop→respawn→ok、launcher 重装新端点、窗内零缺陷；本轮靴事务时 app 表空——park 腿结构性在位但未被活件行使，如实记回执 apps_note）。活 app 不自动恢复（桌面重装非无缝）；活客户端**迁移**（不杀换端点）= 路线 B 后续片。


部分启动失败回滚（切片 4.3，2026-12-26）：`for f in after-inputd before-launcher; do python3 -B tools/smoke-desktop-steady.py --accel tcg --vars "$(just --evaluate AAVMF_VARS)" --fault "$f" --output "out/d4-$f" || exit 1; done`（`berry.desktop-steady.v4`，G-D4-UNDO）。CPIO 临时注入只读一次性选择器 `etc/desktop-fault`（正文恰为故障点名）；svcmgr 只在非生产 steady 专用端点读入，第一次 start 事务在指定段让 wmd / launcher 的 spawn 真实失败（ELF 头前置检）一次即清——同靴重试不再命中。start/stop 由 `svcmgr::desktop_tx::StartTxn` 账本驱动：失败回到事务前的已停止态（实槽归零、模型 installed 保留——不是伪报卸载；uninstall 继续拒收），逆序撤销本代子进程（launcher 先在仍活的 wmd 上 DETACH，terminate/reap/ps_exit，通道源 swap-close；FRAME_SOURCE 与 cache 所有的 FONT_VMO 只借不关——launcher 失败不再关共享字库源），Fresh/Migrated 礼物分治，监督死亡帽零触碰。判序证据 = `eco: steady: tx gen=N stop|fault stage=<tag> mask=0xNN|undo <tag>|rc <name>|undone mask=0xNN|ok mask=0xNN`（仅诊断靴打印，普通稳态靴逐字不变）：历史位序 0x05 / 0x07 的故障实槽、逆序 reap 2 / 3 个本代子进程、armed 后 TERM = 4 + 撤销数、每源一枚 `rc`（重复 = 双关即红）、`installed=1 refs=0 assets=3` 回执、同代数连续的 retry 到 0x0f 且重试代的 `WMSUB ok` + 新 `LAUNCH v=`（before-launcher 故障代 guifbd 的 WMSUB 锁存与回滚竞态，2/3 皆真）、稳定性窗零 died / cap exhausted / tx already dead；`eco: launcher wmdet` 是 launcher 先停后 DETACH 时 wmd 自己的通道死亡对账抢先摘槽（ST_BAD = 已不在表）——每个随后拆 wmd 的代至多一枚、良性，`eco: launcher wm` 挂载失败仍红。诊断靴 bsh 以 `--no-selftest` 直进交互循环、stdin 仍是原 H_BSH_STDIN：宿主经串口发两枚随机挑战，同一个 bsh 在回滚后与重试后各应答恰一行。注入缺席 / 清理缺席 / 提前成功 / 双关 / 重试失败一律红。`test-desktop-rollback.py`（`berry.desktop-rollback.v1`）锁源码契约与回执变异矩阵（`runtime_guest=NOT_PROVEN`——客机证据只认上面的实靴）。普通靴与 `etc/desktop-rt` 不带故障行。仍未证：生产在线装卸、活应用迁移、四个水位归零、GUI 像素/输入。

在线桌面层事务（切片 4.4）：仅 matching non-production steady endpoint 读取独立在线哨兵 `etc/desktop-online`；4.3 的 `etc/desktop-fault` 选择器保持原合同不变。`etc/desktop-package` 必须恰为 signed/verified 的 `desktop-env` layer（6 项精确成员），先由 `berry-pkgtx` proof gate，再 stage，复用 4.3 `StartTxn` 逆序启动，回执 `installed=1 mask=0x0f`。卸载先停止新引用、对旧引用做 bounded drain，逆序停四个 CHILD，再移除 layer files/mounts/font-cache；成功必须输出 `DESKTOP-UNINSTALL residue=0`，同靴重新安装可用。在线 active-client 故障使用独立 `etc/desktop-online-fault=in-use` 哨兵，直接返回 `ST_IN_USE` 且状态不变；验签、stage、start 或清理失败恢复 pre-transaction。宿主门：

```sh
python3 -B tools/smoke-desktop-online.py --self-test
python3 -B tools/check-desktop-residue.py --self-test
```

`smoke-desktop-online.py --scenario online-install|online-uninstall` 的 ARM64/TCG 实靴只认上述 steady fixture；`berry.desktop-online.v1` 与 `berry.desktop-residue.v1` 回执固定 `production_online=NOT_CLAIMED`、`runtime_guest=NOT_PROVEN`。生产在线装卸、用户窗口、产品 READY、活应用迁移、四水位、GUI 像素/输入仍留后续证据。

稳态边界证据：`python3 -B tools/test-desktop-steady-boundary.py` 机器钉死「仅 matching sentinel 的专用 endpoint 可达、普通 `supervise()` wait_many 集零 desktop 端点」，并核对真实 berryctl 五步事务、相位与错序。`--self-test` 覆盖哨兵门摘除/wait 位摘除/每圈消费摘除/短路摘除/arm 调用摘除/附带句柄/相位错序等变异全拒；`test-desktop-boundary.py` 的 `reject_claims` 继续拒收未带哨兵限定的稳态宣称。

### 文档审计三面（docs-audit）

`python3 -B tools/docs-audit.py --check` 只读核对定稿基准、索引覆盖、取代链，输出 `berry.docs-audit.v1`。定稿基准全量钉板 **73/73**：总纲 §4.1 摘要 49 项按 `CORE_SETTLED` 展开 62 件；核心以外，排除总纲自身和非现行件，按索引首标签「定稿」取 8 件，另取索引为现行且头块同时有 `Type: standard`、`Status: current` 的 3 件，与 `EXPLICIT_SETTLED` 的 11 个文件名逐一对账。仅标「现行」不算定稿。增删或取代基准时须同步总纲声明、脚本映射与显式枚举、索引和头块，更新自检的来源计数；等量替换也会核对成员。

索引首列按完整相对路径登记，漏录和幽灵登记均报错；头块已归档或被取代，索引须同步。索引归档但头块无标记时，仅放行 §4.2 淘汰账内文件（共 56 件）。`python3 -B tools/docs-audit.py --self-test` 在真实基线上运行 14 个内存变异，覆盖原有五项及显式表缺件、幽灵件、重复与等量替换、标签/头块变化、总纲件数和族声明漂移；不构建、不复制 `docs/`。

### berry- 命名 inventory（check-berry-naming）

`python3 -B tools/check-berry-naming.py --self-test && python3 -B tools/check-berry-naming.py` 只读扫描全部 git tracked 的 `Cargo.toml`（schema `berry.naming.v2`；scope = tools / user / drivers / bootloader / root），分别盘点 `[package].name` 与 `[[bin]].name`，不把 Rust `[lib].name` 当包名。package 默认必须 `berry-`；规范白名单按路径规则落地（`user/bins/<d>/`、`drivers/bins/<d>/` 包名 = 目录名；`user/bins/uu/**`；BerryBoot/BerryDump 组件专名走精确例外），并报 workspace membership（drift 须登记 `MEMBERSHIP_NOTES`）。tools 侧当前 10 个历史独立工具包（elf2flat/elf2pe/mkcpio/mkimage/berryassemble/gensourceindex/mkapp/bctsrun/berry/mkfat）与 10 个历史 bin 以结构化 legacy exception 记录，**例外按精确 `(Cargo.toml 路径, 名称)` 绑定**：旧名出现在未登记路径、例外没有对应的 observed 行（陈旧）、新增非 `berry-` 包/命令均直接失败。`BIN_ALLOW` 是 user/drivers 的名称策略预留，不绑定 tools 路径，命中 0 不算陈旧；回执列 `configured/hits/misses`。回执为 `berry.naming.v1`（packages/bins 逐行 status、`legacy_exceptions` 逐条 observed/stale、`stale_exceptions`、counts），命名 inventory 不进行 rename、不证明运行时行为。


`python3 -B tools/sdk_ledger.py --sync` 只重对齐 `berry_ui::sdk::*` 门面，保留全部 `berry_sdk::*` L4 条目；每个 UI/L4 条目都与源声明 `kind` 对拍，struct/enum/trait/fn/const 漂移直接报错，不能靠重写账本绕过。随后依次运行 `--check`、`sdk_facade_ledger.py --check` 与 `api1_manifest.py --check`。

`python3 -B tools/sdk_facade_ledger.py --check` 把 `tools/sdk_api.toml` 的
`berry_sdk::*` 条目与 `user/berry-sdk/src/lib.rs` 根级再导出做双向 100%
对账（缺席=missing、多出=stale、模块/kind 漂移=红）：此前 L4 门面零台账（171
项全是 `berry_ui::sdk::*`），而应用真依赖面就是 berry-sdk（mkapp 脚手架
与 SDK 白名单所指）。L4 面两档：无头 core（app/storage）首批 5 项与 time 第二批 4 项 `stable`
（切片 7.3/7.4，只动源码 API 级——不声称 L0/L1 ABI 冻结、不等同 crates.io 发布；
time 仅包装既有 berry-libc clock 族，不增加 syscall/wire），
GUI runtime 与 lifecycle 在账本 `[retention]` 显式保留 experimental；owner=berry-sdk、
spec 钉 `user/berry-sdk/README.md`——与 berry-ui 面共用账本、各按各的词表执法
（`sdk_ledger.py --check` 同时校验双面防串面错账）。`--check` 同时跑升档门：
`stable` 须 spec + `[item.evidence]`（host_test / aarch64 musl `--no-default-features`
目标编译 / qemu_receipt）四件齐全且只落无头 core，breaking 项须 successor +
migration；`--promotion-check` 单跑该门（只检查，不升档；`api1_manifest.py
--promotion-check` 复用同一规则源）。`--selftest` 9 腿
（提取形三形+pub mod 不计/恰等对账/模块与 kind 漂移/拒面族：owner/稳定性/模块/kind/重复/
零条目/生命周期 cfg 与符号变异/升档门变异与 `--sync` 不翻级）。

### api1 稳定性分布（api1_manifest）

`docs/api1-manifest.json` summary 带 `sdk_stable/sdk_experimental/
sdk_frozen/sdk_deprecated` 四计数——「冻结面为空」「实验面多少」从 grep 事实
变成对账输出，任一条目改档位即 `--check` 红。条目带 `spec` 链接；`stable`
条目另带账本登记的 `evidence` 三件，L4 保留 experimental 的模块声明随
`sdk_retention` 导出。selftest 第 7 腿断言分布重算与真仓分布自洽
（四档之和 == sdk_items、frozen==0）。`--promotion-check` 是升档前置门
（只检查，不升档）：语义会话 wire 面保持 experimental + L4 `berry_sdk::*`
stable 批过 `sdk_facade_ledger` 升档门（规则单源）；多个模式同给时按
selftest → promotion-check → write → check 顺序逐个执行，任一失败退出 1。

### 工具退役词零残留（gui_guard 新腿）

`tools/` 在役面（.py/.sh/.toml，豁免 gui_guard.py 与 docs-audit.py 两个
治理件自身）不得出现 berrydemo/uitest/berry-room/berry-nshfont——
product-e2e.py / desktop-calib.py / make_desktop_disk.py 曾整族漏改
（等待已物理删除件的标记，永不绿）：make_desktop_disk 布局夹具 app 名
改 APPDEMO（对齐 layout_io canonical emit——真 bug 修复），两个 e2e 工具
的现行发射点照实改（`app APPDEMO up` / `appdemo: first frame`），富控件
导航族标记（page/switch/badge）现行客机无发射者，保测量点结构并头注声明
待后继件。自检注入退役词必红。

### 四层来源拓扑（BSP §4、§5.1–5.2，仅离线）

```sh
python3 -B tools/check-source-topology.py --self-test
python3 -B tools/check-source-topology.py tools/fixtures/source-topology.toml
# 实际发行输入；只指定有本地镜像的层（重复 --mirror，不访问远端）
python3 -B tools/check-source-topology.py bundle/sources.toml --release-lock bundle/release.lock.toml \
  --mirror core=/path/to/core.git --mirror board=/path/to/board.git
```

`tools/fixtures/source-topology.toml` 是四仓合成样例。`schema="berry.source-topology.v1"`，`[sources.core]`、`[sources.soc]`、`[sources.board]`、`[sources.product]` 各含 `repo`、非零 40 位小写 `git_commit`、独立 `version`（三段无前导零，开发期可用 `0.x.y-beta.N`，N 从 1 开始）、一致的 `arch` 和 `platform_level`。Core 为精确正 u32，三外层均为含 Core 的整数区间（逗号取交，`>=`、`<=`、`==`、`>`、`<`）。在 BSP §5.1 的选定级别交集要求之上，来源拓扑门另要求 SoC 区间包含于 Board；Product 可进一步收窄。原锁的普通区间检查不添加此嵌套要求。

- 远程 `repo` 用 HTTPS 或 SSH URL，SSH 可带用户名，禁口令、查询、片段和转义。按主机和仓路径归一，协议、端口、大小写、尾斜杠和 `.git` 不构成不同来源。可选 `subdir` 声明仓内目录。
- 在树内时 `repo` 直接填写**相对清单目录**的实存目录，不加 `subdir`。各段以 ASCII 字母、数字或下划线开头，可再含 `.`、`-`，禁止点段、符号链接和嵌套 Git 仓。所有树内层同属一仓。
- 无共享仓时顶层 `exceptions = []`。同仓须在表头前按完整层集合逐仓声明例外，例如 `exceptions = [{ layers = ["soc", "board"], reason = "同一维护方按目录隔离" }]`。例外要求同一提交、互不重叠的目录；远程同仓每层都须给 `subdir`。不接受重复、遗漏、过期例外或同目录异版本。例外不放宽 `release_lock.py --l1-machine-check` 的四份实物、四个不同 URL 身份要求。
- `--mirror 层=DIR` 由操作者指明可信本地 Git 裸仓或工作树，同仓共享检查。URL 镜像核唯一的本地 `remote.origin.url`；在树内的镜像须指定清单根。检查对象类型为 commit、本地分支/标签或 `origin` 跟踪引用可达，以及指定目录在该提交中为 tree。明确指定却缺失、错仓或无提交即失败。未指定的仓不扫描磁盘，逐层 `commits=NOT_RUN`，远端目录也只核声明。静态结果固定 `source_independence=NOT_PROVEN`；本地引用可人为设置，不证明远端可达、维护方独立、未 fork、提交签名或真机支持。

`--release-lock` 先验锁，再逐层按原文对拍 `repo`、`version`、`git_commit`、`arch`（锁顶层 `target_arch`）、平台（锁顶层 `platform_level` / 外层 `platform_level_req`）。旧锁未绑定时仅对账这些字段（`release_lock=PASS`、`manifest_digest=NOT_RUN`）。要锁住目录与例外等完整清单，在 `[supply_chain]` 成对写入 `source_manifest_path` 和 `source_manifest_sha256`（原始字节 SHA-256；相对包根的普通文件，逐段禁符号链接，限 1 MiB）。`release_lock.py --emit` 须指定 `--root`，不自动重算此摘要；`--verify` 与 `board_check.py --release-lock` 默认锁旁实算清单及包内工件，`check-source-topology.py --release-lock` 另核给定清单路径。无绑定的旧 L1 纯声明仍可单独校验。

### 厂商 HAL 桥接槽位（`board_check.py`，仅静态）

运行 `python3 -B tools/board_check.py --selftest` 和 `python3 -B tools/board_check.py --all`。`vendor_bridge=true` 表示交付驱动桥，而非预留硬件位置。R11s 的 `drv-gpu-adreno` 只有预留槽，ADSP 固件不是 GPU 桥，核心仓当前也没有冻结的 Adreno 合同；R11s 与 QEMU 均输出 `vendor_contract=NOT_RUN declared=0 hardware=NOT_PROVEN`。这不同于跳过板表校验。启用桥的可解析 TOML 片段见 `tools/fixtures/vendor-display.toml`，自检将其拼到仿真板副本，临时写入 15 字节合成制品，刻意换成等长内容并重算锁以验证拒绝路径。

`[[peripherals]]` 的 `slot` 是唯一 `drv-*` 标识；`required=false`、`absent_policy="disable-feature"`。启用时附 `[peripherals.vendor_contract]`，以下 11 个键全部必填，未知键拒绝：

| 约束 | 字段及核验 |
|---|---|
| 本槽制品 | `blob_slot` 等于 `slot`；`blob_path` 为不越界的包内相对路径，`blob_sha256` 为非零小写摘要，`blob_usage` 逐字对照本槽披露。只接受一份内嵌 `[peripherals.blob]` 或顶层 `[blob]` / `[[blob]]` / `[[blobs]]` 同槽披露，含 path、license、origin、usage、正 size、sha256。顶层须显式标 slot。 |
| 进程与协议 | `el0_cage="required"`；`l1_wire` 对照 `tools/abi.toml` 当前平台代次 `bcts-t2@N.toml` 中同槽的 `interface`。 |
| 隔离 | 板级强制 SMMU 时 `smmu_domain` 独立命名且 `d7_disclosure=""`；未启用时须 `smmu_domain="none"` 并逐槽说明 `d7_disclosure="ADR-82-D7: 原因"`。D7 不替代 L4 硬件隔离要求。 |
| 降级 | `missing_policy` 为 `disable-feature`、`degrade` 或 `skip`；`dead_policy` 为 `disable-feature`、`degrade` 或 `restart-on-dead`，不得阻塞启动。 |
| 冻结用例 | `bcts_case_ids` 从同槽 `[[contract.case]]` 取已冻结 ID，须覆盖正、负例且无重复；引用不等于执行，Stage 5 仍要独立提交功能、降级、披露和隔离报告。 |

带 `--release-lock LOCK` 时按槽对照路径及五字段，不接收同名换件或重复项；取证阶段还会拒绝未在板表启用的 `drv-*` 锁项。静态 `PASS` 只证明声明匹配；无锁时不读取厂商二进制，阶段 1–5 联合检查才按锁实算文件。检查不证明厂商库运行、DMA 实际隔离或真机支持。

### 厂商桥 crate 隔离门（`check-vendor-bridge.py`，仅宿主静态检查）

```sh
python3 -B tools/check-vendor-bridge.py --self-test
python3 -B tools/check-vendor-bridge.py
# 有实际桥和配套发行锁时：
python3 -B tools/check-vendor-bridge.py --release-lock bundle/release.lock.toml
```

前两条接入 `just test-host`。按 [BSP §3.2.1](../docs/BSP与板级平台契约标准-v1.0.md) 扫描 Git 在册及未忽略的新文件：`soc/<soc>/vendor/`、`vendor-bridges/` 中每个桥包的 `package.metadata.vendor_bridge = true` 与同目录 `bridge.toml` 须成对，移到目录外也报错。根、核心、用户及桥所在的独立工作区均跑 `cargo metadata --offline --locked --all-features`，按包 ID 和实际路径排除核心与用户 crate 到桥的直接或传递依赖；需已缓存依赖，解析失败不跳过。

清单可用 `release_lock` 指向仓根相对路径；CLI 指定锁时对全部桥生效，两者并用须同一文件。DMA 无 SMMU 时只有明示 D7 且与锁一致才通过。`release_lock.py` 先验锁，再按 SoC、SMMU、同槽库和依赖固件对账；纯 L1 声明不实算包外厂商二进制。此门不替代上面的板表合同或 Stage 5 取证。

默认也在临时工作区运行[合成显示桥](fixtures/vendor-bridge/display.toml)正例；`inventory=0` 表示仓内没有真实桥。自检另含逐字段缺失、共用进程、私有 wire、启动阻塞、D7 与锁错配、换名可选依赖及跨工作区间接依赖等变异。R11s 仍为 `L1_ASSEMBLABLE`；`runtime_cage=NOT_PROVEN hardware=NOT_PROVEN`。

### PIL 固件契约静态门（方向 3.5）

```sh
python3 -B tools/check-pil-firmware.py --self-test
python3 -B tools/check-pil-firmware.py
```

`check-pil-firmware.py` 是 host-only 门禁，对 `soc/<soc>/fw/<subsys>/`、
`tools/boards/<board>/fw/<subsys>/` 与 `vendor-bridges/<bridge>/fw/<subsys>/`
做固件清单盘点。每个 `.mdt` 必须有连续的同名 `.bNN` 分段；完整 `.mbn`
可单独存在；孤儿/缺段、fw 目录越界和 ELF magic 伪装均拒绝。每个载荷须有
`[blob]` 的五字段 `license`、`origin`、`sha256`、`size`、`usage`，若包命名
`release.lock.toml` 则进一步复用 `tools/release_lock.py` 的 `[[firmware]]` /
`[[blobs]]` 每文件锁格式并实算摘要/大小。`kernel/`、`sched/`、`mm/`、`arch/`
中的 `include_bytes!`/`include_str!` 固件路径及带 `reserved-memory` 标签的
`0x8...` carved-out 常量均为拒绝项。门禁只证明静态/宿主契约，不实现或声称
真实 PIL loader、PAS/SCM、安全签名、防回滚、协处理器启动或运行期 DTB 保留内存
授权；当前仓内库存可为 0，合成夹具仍会运行正例和全部负例矩阵。

### 板级 Bring-up 证据包（离线，不连接设备）

```sh
python3 -B tools/check-board-evidence.py --self-test
python3 -B tools/check-board-evidence.py bundle/bringup-evidence.toml --release-lock bundle/release.lock.toml
python3 -B tools/release_lock.py --verify bundle/release.lock.toml
```

BSP §6.1–6.2 规定逐阶证据，BCTS §四级状态与产品组合规范规定声明含义，**未规定等级与阶段数字等价**。本轮沿用 `release_lock._sample_spec` 的 0/2/3/5 样例，收紧发行策略：L1=0/1，L2=2（仅 sim），L3=3/4（hw），L4=5（hw）。L1 省略阶段按 0，只表示装配、未验恢复；仅该档可留固件占位。L1 阶段 1 需 hw 包但不升级等级。L2 的模拟演练不抵扣实机阶段。R11s 保持 L1。合成自检即使模拟 `source=hw` 分支也不是硬件记录。

阶段 1–5 的 `[verification]` 必填 `bringup_stage`、`boot_fw`、`evidence_path`（相对 `--root`，验证默认锁旁；生成时显式给 `--root`）。L2 `sim_evidence_sha256`、其余 `device_evidence_sha256` 绑定清单原始字节。L3/L4 `recovery_evidence_sha256` 绑定恢复 JSON；L4 `bcts_report_sha256`、手表 `power_budget_report_sha256` 绑定相应 JSON。联合 `board_check.py BOARD --release-lock LOCK` 另验板表固件与厂商槽位；实际交付需将引用的固件、blob、SBOM 与分区文件放在包内。

`bringup-evidence.toml`：`schema="berry.bringup.v1"`，`stage` 为 0..5 整数，`slots` 为字符串数组。身份六字段 `board_id/board_rev/boot_fw/entry_el(el1 或 el2)/source(sim 或 hw)/inputs_sha256` 逐件复核；末项为 `json.dumps(lock["inputs"], sort_keys=True, separators=(",", ":"), ensure_ascii=True)` 的 UTF-8 SHA-256，绑定四仓提交、制品及产品，不引入锁摘要自引用。`[[stages]]` 按 0 到 stage 恰各一项，字段 `stage`、`[[stages.artifacts]]`；每件有 `kind/path/sha256/markers`（相对清单目录的 JSON，禁符号链接，清单和单件各限 1 MiB；非空标记数组须逐个出现在 `log`）。

| 阶段 | 必交 kind（每项独立 JSON） |
|---|---|
| 0 | runbook、recovery |
| 1 | cold_boot、fdt、dram、reserved_no_map |
| 2 | irq、devmgr_dtb、shell、ready、unready |
| 3 | smp_sgi、storage_reboot、network、headless_negative |
| 4 | compositor、touch_resume、screen_off |
| 5 | bcts、budget，及每个 `slot:<槽名>`（锁中 blobs.slot 与 firmware.subsystem 的并集） |

JSON 精确字段：`schema="berry.bringup-record.v1"`、上述六个身份字段、`stage/kind/log`；L2 的 ready 加 `topology` 对拍 `sim_topology`，L4 的 bcts 加 `frozen_version` 对拍 `bcts_frozen_version`。逐槽件另有 `conformance` 对象，`positive/degraded/disclosure/isolation` 须各为 `"pass"`，不抵消锁本身的 SMMU 要求。参考合成器 `board_evidence_fixture.py`。省略 `--release-lock` 仅检查包内一致性。每阶 PASS/NOT_RUN 只描述静态对拍；`hardware=NOT_PROVEN` 始终保留，不证明日志来源、实机启动或厂商件运行效果。

### SDM660 / R11s 组合锁与逐阶探测（方向 3.6，离线）

```sh
# 两条均接 just test-host。默认只核本仓声明；自检在临时目录用合成件走发行分支。
python3 -B tools/vendor_bringup.py --check
python3 -B tools/vendor_bringup.py --self-test

# 有实际交付包后，独立提供经审阅的组合锁、发行锁和四份原始输入：
python3 -B tools/vendor_bringup.py --check bundle/bringup.lock.toml \
  --release-lock bundle/release.lock.toml --input-file core="$CORE" --input-file soc="$SOC" \
  --input-file board="$BOARD" --input-file product="$PRODUCT"
```

[`berry.vendor-bringup.v1` 本地清单](../boards/qcom-sdm660-r11s/bringup.lock.toml)是复核用的摘要和探测项清单，**不是**第二份板表、发行锁或实机报告。校验器不写回摘要。字段按以下闭集解析；重复、漏项、越级、未知字段或不匹配均非零退出。清单和结构化记录各限 1 MiB，包内证据路径禁越界与符号链接。

- `[target]` 对照唯一的 `tools/boards/qcom-sdm660-r11s.toml`、板修、`qcom-sdm660`、`aarch64`、手机产品和 `tools/abi.toml` 的整数 `platform_level`。R11s 走 EL1、x0 运行时 FDT 和严格 no-map。`[bindings]` 共同锁 `soc/qcom-sdm660/src/lib.rs`、`user/berry-hal/src/lib.rs`、`user/berry-driver/src/hal_cap.rs`、当前代 `bcts-t2@N.toml` 的原始字节 SHA-256，依次为 `soc_sha256`、`hal_sha256`、`hal_cap_sha256`、`bcts_sha256`。共享 HAL 在核心仓，板包不得另建同名 crate。
- `scope="local-declarations"`：另锁 `local_inputs_sha256`，即 `products/qcom-sdm660-r11s-phone/local-inputs.toml` 的原始摘要，沿用其中的板表和产品双指纹。L1 只有声明，`release_lock=NOT_RUN`；更新声明须人工复核后逐层重钉。
- `scope="release-bundle"`：用 `board_sha256`（板表原始字节）、`release_lock_sha256`（发行锁文件字节，非 canonical 摘要）、`source_manifest_sha256`（发行锁 `[supply_chain]` 必须绑定的 `berry.source-topology.v1` 清单）替代 `local_inputs_sha256`。复用 `board_check` 联合口、四份显式输入和四个独立 URL 身份门，实算锁旁制品。Core 版本须等于根 `Cargo.toml` 工作区版本；SoC / Board / Product 可各自发版，但 `platform_level` 区间须含 Core，板层区间须等价于板表约束。来源拓扑的同仓例外不豁免四源发行准入；本工具不查 Git 镜像。
- `[bridge_api.<slot>]` 恰覆盖板表有 `slot` 的外设；`l1_wire` 与 `ops`（名称 → 号）逐项对拍同槽冻结合同。无合同用 `"NOT_PROVEN"` 与空表。未交付时 `bridge="NOT_PROVEN"`；启用时用 `bridge = { path = "vendor-bridges/<name>/bridge.toml", sha256 = "<sha256>" }`（仓根相对路径与原始摘要），另核 crate 声明、硬件匹配、L1 正负例、同槽库、隔离及缺席/崩溃策略。仍须单跑上面的桥依赖图和 PIL 布局检查。
- `[firmware]` 固定 `modem/adsp/cdsp/venus/wlan`。缺席填 `"NOT_PROVEN"`（板表可选的零摘要、零长度也属缺席），实件填路径到摘要的表，如 `adsp = { "fw/adsp.mbn" = "<sha256>" }`。逐文件对照板表与发行锁的子系统、路径和披露五字段，禁止重复路径或默带未登记件。
- `[[stages]]` 必须顺序列出整数 `stage=0..5`。`probes` 的键恰为上表该阶所有 kind；阶段 5 还须列出每个已交付桥和实件固件子系统的 `slot:<名>`。无记录时值为 `"NOT_PROVEN"`，有记录时为已验 `berry.bringup.v1` 包内该 JSON 的 SHA-256。仅核连续 `source="hw"` 记录，L2 模拟包不抵实机；声明锁中的 0 不代表恢复演练通过。

JSON 回执 `berry.vendor-bringup-result.v1` 中 `static=PASS` 只表示离线一致。`stages` 按 0–5 排列，仅有 `RECORDS_BOUND` / `NOT_PROVEN`；Stage 5 之前不采信 BCTS 通过声明。`hardware`、`runtime_cage`、`runtime_pil`、`source_independence` 恒为 `NOT_PROVEN`。本仓 R11s 已绑定桥数 `inventory=0`，Adreno 仅预留，ADSP 仍为占位，六阶皆缺证，保持 `L1_ASSEMBLABLE`。

### BUI update owner 原子事务


### APP_RELOAD host-only ACK 夹具

`cargo nextest run --locked --manifest-path user/berry-svcctl/Cargo.toml --target "$(rustc --print host-tuple)" --test app_reload_mock` 执行 `AppReloadRequest{expected_generation,candidate,context}` → `AppReloadAck` 的本地控制模型。夹具直接复用 `BuiReloadSession::apply`：成功映射 `generation/changed` ACK；坏 BUI1、撤权、User build、应用拒绝和旧代映射失败 ACK，并断言 active bytes 与 generation 保持。另跑 `bui_tool_parity` 对拍实际 `mkbui.py` 产物。

该回执是 host 缓冲/门控事务证据，`app_reload_wire=NOT_IMPLEMENTED`、`guest_confirmed=false`、`spawn_or_window=NOT_PROVEN`；不宣称已接入 svcmgr、真实 guest 进程重载或新呈现帧。

### ARM64 桌面 `berry run` 产品会话（方向 6.x-b）

```sh
export CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER=
df -h .
just build
just image-product qemu-virt-rich
just verify-product-image qemu-virt-rich

# 显式 UserDebug APP_RELOAD fixture；命令复用 desktop smoke 的
# EFI/pflash/serial chardev 形并保持会话运行。
"cargo-target/$(rustc --print host-tuple)/debug/berry" run \
  --product qemu-virt-rich --reload-debug --keep

# 另一个终端：生产者输出的 run 目录含 serial.sock、serial.log、
# reload-fixture.bui、rootfs-reload-debug.cpio 与 serial.sha256。
"cargo-target/$(rustc --print host-tuple)/debug/berry" dev reload-assert APPDEMO \
  --source "$RUN_DIR/reload-fixture.bui" --assert status=applied --run "$RUN_DIR"
"cargo-target/$(rustc --print host-tuple)/debug/berry" dev reload-assert APPDEMO \
  --assert generation=999 --run "$RUN_DIR"   # FAIL，rc=8，旧 ACK/代数保持
```

`berry run --product qemu-virt-rich --reload-debug` 先以本树 `just build` 产出
内核，再按现有 `image-product` 配方确认签名产品基线，临时用
`cpio_filter.py` 注入既有 `etc/dev-loop-debug`/`etc/dev-loop-profile` 门和
`/etc/APPDEMO.BUI` fixture，最后用 Rust `mkimage --gpt` 生成本次 run 的派生
EFI 盘。它不新增 wire type、syscall 或生产 sentinel；就绪只认串口中的
`bsh> ` 与 `dev-loop: profile armed transport=rootfs-reemit`。`reload-assert`
仅在显式 `--source` 与本次 run 的 BUI1 fixture 和实际 INITRD 内唯一常规文件逐字节一致时发送；
`--run` 单独使用只读已有回执。显式发送只认本次新增的 `APP_RELOAD ACK … status=applied`、
`dev-loop: active` 和 `dev-loop: semantic-stable` 三条顺序匹配的回执。客机从已提交槽采样；
`reload.active_snapshot.sha256` 必须等于 `reload.source_binding.packed_sha256`，同时核对请求、代、
帧、BUI 记录数和长度。`--run --source` 写入前检查**整组**断言：只认 `generation`、`frame`、
`status` 及既有别名；一项需要 P0 记录（如 `label`、`focused`、`entries`）即返回 7，零等待预算
返回 2，均不构建、不连接串口。只读观察保留原有断言回执。无活动槽证据或错配返回 7，
已执行但断言不成立返回 8；二者都不重发，也不意味着客机已回滚。`--run` 与离线三类
证据互斥，旧树或别的应用截图不能代替本次提交。`bui_nodes` 不等于 P0 可访问性记录数。

同一 ARM64 调试会话还可预装两份不同的纯数据候选。`A`、`B` 是已有的 `.bui.toml`、
应用目录或 `.bui` 文件；每份编译产物 ≤64 KiB。默认槽不变，第二槽必须显式指定。

```sh
berry run --product qemu-virt-rich --reload-debug --reload-source "$A" --reload-source "$B" --keep
# 在另一终端指定上述会话的 RUN_DIR，复用同一来宾：
berry dev reload-assert APPDEMO --run "$RUN_DIR" --source "$A" --assert generation=1 --assert frame=1
berry dev reload-assert APPDEMO --run "$RUN_DIR" --source "$B" --from /etc/APPNEXT.BUI --assert generation=2 --assert frame=2
berry dev reload-assert APPDEMO --run "$RUN_DIR" --source "$B" --from /etc/APPNEXT.BUI --assert generation=2 --assert frame=2
berry dev reload-assert APPDEMO --run "$RUN_DIR" --source "$A" --assert generation=3 --assert frame=3
```

不带 `--reload-debug`、超过两槽、两份编译后相同均在构建镜像前终止。启动后改成未经装配的
第三份源码会在发命令前失败，不会把已装入数据的 ACK 归给新源码。见[双候选实证](../docs/rounds/2026-12-31-reload-pair.md)。

### 声明式测试计划（5.5）

`berry test plan <file> --console <run-dir>` 读取 [berry.test-plan.v1 YAML](../docs/AI工程面设计-v1.0.md) 并向 stdout 写一份 JSON。`run-dir` 是显式 Unix 会话目录：`serial.sock` / `serial.log` 为 QEMU duplex chardev，窗口步骤另需 `meta.json`（`display_mode`）、`qmp.sock` 和 `vnc.port` 或 `vnc.sock`。只在一次性测试靴运行；默认 bsh 不含测试探针。示例与验收：

```sh
export CARGO_TARGET_DIR=cargo-target
python3 -B tools/test-test-plan.py --self-test
just build build-boot build-user-server-headless
CARGO_TARGET_DIR="$PWD/tools/mkimage/cargo-target" cargo build --locked --release \
  --target "$(rustc --print host-tuple)" --manifest-path tools/mkimage/Cargo.toml
python3 -B tools/smoke-test-plan.py --output out/logs/test-plan
"cargo-target/$(rustc --print host-tuple)/debug/berry" test plan --verify out/logs/test-plan/desktop-smoke.json
```

smoke 复用 `server-with-desktop` 投影，仅在临时副本替换测试 bsh、追加 `etc/test-plan` 和 APPDEMO.bap，另造 `GUI8.SMK` FAT12 数据盘。`desktop-smoke.v1.yaml` 依次核对 P0、首页、语义目标与新点击及窗口回执、独立 QMP 像素变化及稳态、`uname` 和 `uptime`；`desktop-fail.v1.yaml` 故意期望 x86_64，在 `wrong-architecture` 停止。`--verify` 不需要原会话：PASS 退 0、真实 FAIL 退 8、缺件或损坏退非零。证据限该次虚拟机软件显示输出；不代表真机、GPU 或生产授权。

### 确定性测试数据（5.7）

`berry fixture gen` 在新目录写合成的 `DATA/<APP_ID>/*.JSN` 与 [berry.fixture.v1 清单](../docs/AI工程面设计-v1.0.md#61-可组合的-ai-测试流程)。种类可逗号组合；`--json` 输出清单，`--count` 覆盖默认条数。私树准入只认应用自身 `$appdata` 声明，`refused` 数据留在宿主，不把目录、清单或测试盘当成生产权限。

```sh
export CARGO_TARGET_DIR="$PWD/cargo-target" PYTHONDONTWRITEBYTECODE=1
H=$(rustc --print host-tuple)
cargo nextest run --locked --offline --target "$H" --manifest-path tools/berry/Cargo.toml
python3 -B tools/test-fixture-gen.py --self-test
"$CARGO_TARGET_DIR/$H/debug/berry" fixture gen --seed 7 --kind contacts,sms,photos,notes,tree --out work/ --json
just image
python3 -B tools/smoke-fixture-gen.py --output out/logs/fixture-gen
```

smoke 复核原包 fs；`cpio_filter --add` 只在临时完整 GUI 卷加种子 7 的 `PHOTOS.JSN`。同一 EFI 镜像双靴，变化量是两张一次性公共 FAT12 盘根的 `PHOTOS.JSN`（种子 7 / 8）。`fs=["rootfs"]` 的 PHOTOS 读公共盘，CPIO 不是私树。用 GUI8 `SEMTREE` 的 Photos 按钮真实点击，核对新启动标记与 QMP 稳态截图中的样张数、色板顺序；清单、串口、PPM 和 `evidence.json` 留在输出目录。CONTACTS/MMS 的 `$appdata` 实读与跨域负例另跑 `smoke-app-private-data.py`（[10.7 记录](../docs/rounds/2026-12-27-fat-private-tree-boot.md)）。APPDEMO 回归另跑上节 `smoke-test-plan.py`。

### 节点动作矩阵（5.9）

`berry semantic-action --request request.json --context context.json --frame frame.bin --json` 只规划一个节点动作，既不连接会话也不发坐标。以下为两份独立的宿主 JSON 示例，把摘要换成 `frame.bin`（LE u64 帧号 + 最多 40 条 P0）的 SHA-256。完整字段与拒绝条件见 [AI 工程面 §6.3](../docs/AI工程面设计-v1.0.md#63-节点动作矩阵59宿主合同)。

```json
{"schema":"berry.semantic-action.v1","seq":4,"frame_id":41,"node_id":17,"action":{"kind":"input","text":"搜索"}}
```

```json
{"schema":"berry.semantic-action-context.v1","form":"desktop","screen_on":true,"production":false,"gui8":true,"node_id":17,"capability":"text-edit","frame_sha256":"<64 lowercase hex>"}
```

滑动时两边都选当前页节点，换 `action` 为 `{"kind":"swipe","direction":"left"}` 或 `right`，并提供该节点的 `swipe` 能力。缺授权、坏帧或载荷违规退 7，文件错误退 6；成功仅为 `planned`。下列第一组执行真实 CLI 变异矩阵和宿主 BerryUI 输入框/分页器测试；第二组沿用上节 5.5 的构建前提，三条客机命令**相互独立**。

```sh
export CARGO_TARGET_DIR=cargo-target
python3 -B tools/test-semantic-actions.py --self-test
cargo nextest run --locked --offline --manifest-path tools/berry/Cargo.toml --target "$(rustc --print host-tuple)" -E 'test(semantic_action::)'

python3 -B tools/smoke-test-plan.py --output out/logs/test-plan
export AAVMF_VARS=/opt/homebrew/share/qemu/edk2-aarch64-vars.fd
python3 -B tools/smoke-treeq-wire.py --text-edit --search-node 0 --output out/logs/treeq-search
python3 -B tools/smoke-treeq-wire.py --adjust --output out/logs/treeq-adjust
```

GUI8 对照只验原始语义点击及取屏。后两条是**无 `GUI8.SMK`** 的签名诊断双靴，分别验证搜索输入格和调页的错签拒绝及正签 P0 回读。`SEMDISPATCH` 未接 TextEdit/Swipe，Adjust 和 RFB 手势都不替代 Swipe，故 GUI8 新动作 `NOT_PROVEN`。

### 签名会话的节点 Swipe（5.12）

`--swipe` 独立验收生产形桌面 TREE_QUERY，不启动 GUI8。要求 ARM64 QEMU/TCG、pflash 固件、支持 Ed25519 的 OpenSSL 和 `just image` 工具链。`AAVMF_CODE`、`AAVMF_VARS` 按本机安装位置设置。构建期间保持同一源码和 HEAD，`eco: VER mix` 会使本组失败。

```sh
export CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER=
export AAVMF_CODE=/opt/homebrew/share/qemu/edk2-aarch64-code.fd
export AAVMF_VARS=/opt/homebrew/share/qemu/edk2-aarch64-vars.fd
df -h .
just image
python3 -B tools/test-treeq-wire.py
python3 -B tools/smoke-treeq-wire.py --swipe --accel tcg --output out/logs/treeq-swipe
for wire in out/logs/treeq-swipe/*.ts; do
  base=${wire%.ts}
  "cargo-target/$(rustc --print host-tuple)/debug/berry" semantic-swipe-proof \
    --log "$base.log" --signed "$wire" --key "$base.pk" --json || exit 1
done
```

七靴共用同一套内核、启动器和基础 rootfs；临时 GPT 只加诊断文件，`noktest=1`、`demo-face=off`、固定 RTC，数据盘无 `GUI8.SMK`。先以过期请求发现真实节点与帧，再验正确签名、签名翻位、旧帧号、摘要翻位、超限距离和错节点。`etc/tree-query=1`、`etc/tree-activate=2`、`etc/product-form=desktop`、`etc/trust-pk` 和 124 B `etc/tree-swipe` 是显式装配条件。私钥只在宿主签名时使用；`berryctl` 仅持只读请求副本。协议见 [AI 工程面 §6.4](../docs/AI工程面设计-v1.0.md#64-签名会话的节点-swipe512)。

`treeq-wire.json` 汇总逐靴 `.receipt.json`、串口 `.log`、动作 `.ts`、公钥 `.pk` 与前后 `.ppm` 的证据。`berry.semantic-swipe-proof.v1` 对照公钥、签名原帧、launcher 的实际命中和 berryctl 回读；日志本身不是远程证明。拒绝也必须有更新的呈现帧号，故比对的是**不含帧号的整份 P0** 和 QMP 取得的完整 RGB，二者都应逐字节不变。通过时还须节点、页号、P0 和 RGB 全部改变。离线命令不读屏，截图核对由启动脚本完成。宿主 `semantic-action` 与 `semantic-action-consume` 的合同不变。

### x86 dev-loop E2E（6.4）

`tools/berry dev-loop --self-test` 运行 host 侧 ARQ/AAK golden 与拒绝矩阵；`tools/berry dev-loop --source DIR` 可把目录中的 `*.toml` 编辑快照映射为显式迭代；`tools/test-dev-loop.py --self-test` 另验坏 BUI 不发送、陈旧代拒绝、ACK 缺失保旧树并停环、语义漂移变红及生产形无 debug gift/marker。真靴命令为：

```sh
X86_PROFILE=products/x86-headless/profile.dev-loop.bsh X86_DEV_LOOP=1 \
  just image-product x86-headless
python3 -B tools/smoke-dev-loop.py --output out/logs/dev-loop
```

smoke 在临时 FAT16 数据盘写入两代 `.BUI` 与一个坏包，x86 headless OVMF 通过 `berryctl reload --app APPDEMO --from <8.3>` 走现有 ARQ/AAK 字节形并收 `generation/committed_frame` 与 `semantic-stable`；输出 `dev-loop: PASS iterations=2`。普通产品盘没有 `etc/dev-loop-debug`，因此无 reload 入口或 marker。NOT_PROVEN：ARM64 来宾、任意第三方应用、Rust 原生代码替换。

### ARM64 dev-loop E2E（6.5）

```sh
python3 -B tools/test-dev-loop.py --arch aarch64 --self-test
python3 -B tools/smoke-dev-loop.py --arch aarch64 --output out/logs/dev-loop-arm64
```

`tools/berry dev-loop --arch aarch64` 的 host 回执固定 `transport=rootfs-reemit`。ARM64
开发档由 `cpio_filter` 逐代重发 rootfs，EFI/pflash 真靴中的 `bsh` 仅在显式
`etc/dev-loop-debug` 下执行 `etc/dev-loop-profile`；`berryctl reload --app APPDEMO
--from /etc/<GEN>.BUI` 读取 rootfs 文件并复用 6.1 ARQ1/AAK1 wire、UserDebug /
debuggable /debug gift 三门。两代成功须得到 generation/frame `1/1 → 2/2`、两条
`semantic-stable`，坏包与陈旧代拒绝且保持旧树，终行 `dev-loop: PASS iterations=2`。
ARM64 无 FAT16 依赖；真实设备、任意第三方应用与 Rust 原生代码替换仍 `NOT_PROVEN`。

### x86_64 软件断点与单步（6.8）

```sh
python3 -B tools/smoke-rsp-target-x86.py --self-test
python3 -B tools/smoke-rsp-target-x86.py --output out/logs/rsp-target-x86
```

默认重建 `x86-headless` 产品盘和宿主 `berry`；刚构建过可用 `--no-build`。固件路径可设 `OVMF_CODE`、`OVMF_VARS`。单核 OVMF/TCG 通过 COM1 公布地址后，脚本用透明 Unix socket 转发原始串口字节，驱动 `berry rsp --unix SOCKET --breakpoint ADDR --steps 4 --json`（1–32 步）。`userdebug.host.json` 为 `berry.rsp-host-session.v1`，`receipt.json` 为 `berry.rsp-target-x86.v1`；同时保留双向日志，对拍 `#BP`/`#DB`、线程号、每步 RIP/RAX 和 148B `g`。不使用 QEMU gdbstub。

`opt/berry/debug-gift` 恰一字节 `1` 且 `opt/berry/build-type` 为 `userdebug` 或 `eng` 才装配专用靶。验收含 userdebug 命中、移除后继续到 `bsh>`，user 与缺 build 两种拒绝、无 gift 零标记，另用独立临时盘上 `bin/true` 入口 INT3 验证非靶仍触发原 `#GP → EXC panic`。仅仿真；硬件断点、观察点、真机 `NOT_PROVEN`。

### Desktop-env receipt 摘要链

回执中的 `base/before/after_manifest_sha256` 是对应最终写盘 manifest 文件的原始字节 SHA-256（不是另一份 canonical render）；因此 install 的 `after` 必须等于后续 uninstall 的 `before`。重复安装允许且必须生成 `added=[]/removed=[]` 空 delta。`--receipt` 仅接受 `server-headless`/`server-with-desktop` 的 current manifest 事务；仍固定 `runtime_chain=false`、`assets_semantics=manifest-only`、`rollback=not-runtime`。


执行：

```sh
python3 -B tools/test-bui-transaction.py --self-test
cargo nextest run --locked --manifest-path tools/berry/Cargo.toml \
  --target "$(rustc --print host-tuple)" --test bui_semantic_loop
```

回执 `berry.bui-transaction.v1` 的 `scope=host-candidate-transaction+update-owner` 覆盖 17 项编译变异和 8 项断言完整性；`update_reject_preserved=true`、`update_idempotent=true`。证据限同步 host candidate/owner 事务，`runtime_rollback=NOT_PROVEN`、`guest_confirmed=false`。

从仓根执行 `python3 -B tools/sdk_gui_lease_contract.py --check`，按 [SDK 使用约定](../user/berry-sdk/README.md#sharedpixels-帧租约) 核对：owner 是独占 `&'static mut [u32]`＋非 `Send/Sync` 标记，无 `AtomicPtr`、无 unsafe `Send/Sync`；`regen(&mut self, ..)` 与 `get(&self)` 的借用互斥由 Rust 类型表达。`render/record` → `ImageSrc` → `CommandEncoder` → `DisplayList` 借用链不变；软件 `Queue::submit` 同步返回、列表 drop 后租约结束。相机改为每帧借用 `CamSource`，经 `Ui::render_text_frame_with_icons` 传入；动画、闪光和翻转写点仍在录制前。

`python3 -B tools/sdk_gui_lease_contract.py --selftest` 在内存中变异源码、文档、事件轨迹和参数，逐项核对失败原因（59 项）。回执 `berry.sdk-gui-lease.v1` 的 `scope=source-order+lease-model`、`owner=single-frame-thread` 只表示源码合同与模型约束；`runtime_race=NOT_MEASURED`、`guest_confirmed=false`、`async_backend=NOT_PROVEN`。

### SDK 帧令牌与归还

`python3 -B tools/test-sdk-present-release.py --check` 检查 guifbd 与 vgpud 的非零令牌序列，以及 musl 会话中发送、接收、回调、启动清账和逐帧归还的接线。`--selftest` 对词元锚逐个变异，另测检查后置、重复关闭和多余撤销，核对具体错误。`berry.sdk-present-release.v1` 的 `scope=source-wiring` 只表示源码接线；`guest_confirmed=false`，`runtime_race=NOT_MEASURED`。

执行 `cargo nextest run --manifest-path user/berry-sdk/Cargo.toml --target "$(rustc --print host-tuple)"`，用真实协议字节及模拟关闭函数检验 [SDK 送帧规则](../user/berry-sdk/README.md#送帧与归还)。已发送但未确认时保留在途状态，不等价于提交被拒。`RETURN-ALL` 核对实际句柄数，不用跨客户端可重复的 buffer 编号认证身份。相机顺序仍归上一节；旧应用直连路径不在本门内。


### WMD present 清场回执

`cargo nextest run --manifest-path user/bins/gui-wmd/Cargo.toml --target "$(rustc --print host-tuple)"` 覆盖 `presarb::drain_orphans` 的合法 `RETURN-ALL`（含 0/0、2/2）以及短帧、`ST_BUSY`、数量失配、随行关闭失败和出参越界负例。清场只有 `parse_release_rep` 成功且 `count == nh` 才完成；异常逐柄关收并保留 `stale_release`，由既有降级/清淤路径接管。该门是 host 逻辑和 wire 解析证据，不证明客机故障复现或跨客户端运行期 race。


### Shell raw bundle CLI 闭环门

`python3 -B tools/verify-image-bundle.py BUNDLE --variant shell ...` 在既有四文件 checksum、build-record、架构与变体检查之后，要求同一次启动日志按序出现：`bsh> `、`guifbd not found`、`bsh is /bin/bsh`、`cli-efi-ok`、严格形态的 `mem: total=…K reserved=…K alloc=…K free=…K committed=…K`，并在结果后再次出现 `bsh> `。缺少 Shell 本体身份、内存结果、返回提示符、错序或跨启动拼接均拒绝。`tools/test-verify-image-bundle.py` 以 18 个离线 fixture 覆盖正负面；仅证明 release bundle 的串口证据闭环，不证明 VMware/VirtualBox 前台冷启动或窗口键盘操作。

### x86 无头客机的桌面层验签、状态与装卸（方向 4.18a）

```sh
export CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER=
X86_DESKTOP_LAYER=signed just image-product x86-headless
just verify-product-image x86-headless
python3 -B tools/berry-x86-desktop-layer.py --self-test
python3 -B tools/smoke-x86-desktop-layer.py --self-test
just smoke-x86-desktop-layer \
  /opt/homebrew/share/qemu/edk2-x86_64-code.fd \
  /opt/homebrew/share/qemu/edk2-i386-vars.fd
e=out/products/x86-headless/evidence-layer
python3 -B tools/berry-x86-desktop-layer.py inspect --state guest --disk "$e/guest-installed.img" \
  --trusted-key out/products/x86-headless/desktop-env.pk
python3 -B tools/mkfat.py --check-data-disk "$e/guest.img"
```

默认只为这次 `signed` 开发构建临时签发，构建结束即删除私钥。若需在多次构建间延续信任，
同时设置 `BERRY_X86_LAYER_SIGN_KEY`、`BERRY_X86_LAYER_TRUSTED_KEY` 为现有 `berry-sign`
格式的两个独立文件路径；只将公钥编入客机。外部验收时从可信构建端取得 `--trusted-key`，
不得把待验数据盘上的文件当作信任来源。`stage` 只向干净 FAT16 盘投放 `BUNDLE.BAP`、`BUNDLE.SIG`、`BMAN.JSN`；
`desktop-layer-stage.json` 不是安装回执。`inspect --state inbox` 复核投放态。
仅 signed + `opt/berry/debug-gift=1` 和 `opt/berry/build-type=userdebug|eng` 可提交；
手工运行时挂载**数据盘副本**，在父 bsh 中依次执行：

```text
desktop status --json
berry-verify BUNDLE.BAP
desktop install BUNDLE.BAP
desktop status --json
fatread INSTALL.JSN
berry-verify DESKTOP.BAP
desktop uninstall
desktop status --json
fatls
```

两条写命令保留 `desktop-install` / `desktop-uninstall` 旧入口，均独立复验。查询只读，
不要求开启写门；`berry.x86-desktop-status.v1` 给出 `staged` → `installed` → `clean`，
损坏或残留返回 `unknown` 和退出码 1；`tx_gate` 不代表运行许可。pkgtx 固定声明之外还须
由 `berry-crypto` 核验清单 Ed25519 签名，再核 `berry-loader` CPIO 与整包、逐件 SHA-256。
未启动桌面，`files=3` 不含 `INSTALL.JSN`。冒烟用原
`BLK_RW` 在同一盘副本提交，冷靴读回收据、卸载后再次冷靴，宿主逐字节核对两态。
篡改包、缺清单、错 proof、旧声明、异钥签名、包和清单双改、坏收据及无 UserDebug 门的写入须拒绝且盘字节恒等。
`receipt.json` 的 `guest_transaction` 与旧 4.14 宿主对照和 4.15 `TAMPER.BAP` 对照分账。
默认 `layer=none` 保持 6-child/11-entry，不含完整验签器及装卸命令。
见[现行设计 §6](../docs/x86桌面运行链与可插拔桌面-v1.0.md)。
