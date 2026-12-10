# tools/hetero：异构核的仿真件——按核限速的插件与空转画像

多核基建与异构核（大小核、多档核、变形核）那条战线的验收量具。QEMU 的 `virt` 机型给不出快慢不同的核——所有虚拟核同一个型号，设备树里没有容量与功耗属性；异构的放置决策此前只能靠注入容量表来验，验不了「任务落在小核上真的跑得慢」。这个目录补上那一腿。调研与读数见[多核与异构核调研](../../.agents/research/2026-12-05-多核与异构核调研.md)。

## 件

- `hetero-throttle.c`：QEMU 的 TCG 插件。按虚拟核给执行时间的份额（`cap/1024`，与内核算力尺度同口径）；不带 `cap` 时是一枚按核的指令数、实跑时间、停驻时间的计数器；`profile=<核号>` 记「别的核被限速睡着时这颗核在哪空转」。
- `hetero_math.h`：让出多少、怎么解析参数的纯数学面（无 QEMU 依赖），插件与自检共用同一份。
- `symbols.py`：把画像里的地址翻成内核 ELF 里的符号（`nm -n` 定位，Rust v0 修饰名做启发式解名，仅供人读）。
- `build.sh`、`selftest.sh`、`hetero_math_test.c`。

## 编与自检

```bash
bash tools/hetero/build.sh out/hetero/hetero-throttle.dylib   # 头文件随 Homebrew 的 qemu 包（接口第 6 版）
bash tools/hetero/selftest.sh            # 符号翻译的纯逻辑、算术与解析的边界、插件编得出来且导出入口
bash tools/hetero/selftest.sh --plugin   # 头文件不在也算红
```

头文件在别处时用 `QEMU_PLUGIN_INC` 指到放 `qemu-plugin.h` 的目录；glib 的包含目录用 `GLIB_INC`、`GLIB_LIB_INC`。

## 用法

```bash
qemu-system-aarch64 -machine virt -cpu cortex-a72 -m 128M -smp 2 -kernel <内核> \
  -accel tcg,thread=multi -display none \
  -plugin file=out/hetero/hetero-throttle.dylib,cap=1:256,profile=0 -d plugin -D plugin.log \
  …（其余照旧）
```

- `cap=<核号>:<0..1024>`：可重复；没列出的核不限速。
- `chunk=<块数>`：每多少个翻译块结一次账，缺省 20000（约 0.1 到 1 毫秒的执行时间）。
- `profile=<核号>`：被限速的核睡着的那段时间里，这颗核每执行两千个翻译块采一次地址，退出时打最多的二十四个。
- 输出必须带 `-d plugin -D <文件>`，不带就丢。退出要走监视器口（`-monitor unix:…` 再发 `quit`），插件的收尾统计靠它。

退出时逐核一行：

```
vcpu-throttle: vcpu=<核号> cap=<份额> tb=<翻译块数> insn=<指令数> pauses=<限速次数> ran_ms=<实跑毫秒> slept_ms=<让出毫秒> exec_permil=<实得执行时间占比> insns_per_s=<实跑期间每秒指令数>
hetero-spin: vcpu=<核号> pc=0x<地址> samples=<采样数>        （带 profile 时）
```

```bash
python3 tools/hetero/symbols.py <内核 ELF> plugin.log      # 画像的地址翻成符号
```

## 读数（2026-12-05，内核取六十五级暂存件，双核软件模拟）

| 情形 | 限速 | 实得执行时间占比 | 同一堵墙钟里的指令数 |
|---|---|---|---|
| 生产形 20 秒，核一小段一小段地跑 | 0 号核 512 | 千分之五百（实跑 192 毫秒、让出 191 毫秒） | — |
| 自检加跨核乒乓探针，两核一直在跑 | 不限速 | 千分之一千 | 1 号核 59 亿条，`PP ok` 6.1 秒 |
| 同上 | 1 号核 256 | 千分之二百五十 | 1 号核 11 亿条，`PP ok` 7.7 秒 |
| 生产形加 soakload 40 秒 | 不限速 | 千分之一千 | 两核各约 5 亿条 |
| 同上 | 1 号核 256 | 千分之二百五十（实跑 7.9 秒、让出 23.8 秒） | 1 号核 0.9 亿条 |

限多少实得多少；被限速核每秒执行时间的指令数不变（约 7 到 8 亿条），少的是执行时间——与「核慢」同效。

## 空转画像（2026-12-05）

`profile=0` 加 `cap=1:256`：1 号核被限速睡着的那段时间里，0 号核在什么地方执行。

| 靴 | 用户态（EL0） | 内核态 | 内核态里最多的几处 |
|---|---|---|---|
| 自检加跨核乒乓探针 | 93.9% | 6.1% | `berry_sched::sched::svc_window` 3.25%、`sched::rq_lock` 0.89%、`berry_hal_aarch64::tlbshoot::wait_pending` 0.66%、`berry_kernel::task_waker` 0.56%、`kernel::user::watchdog` 0.52% |
| 生产形加 soakload | 99.9% | 0.1% | 零星 |
| 自检加 soakload | 99.3% | 0.7% | `kernel::task_waker` 0.33%、`kernel::user::watchdog` 0.25% |

快核陪慢核空转的大头在探针自己的用户态忙等（乒乓的对端与 soakload 的舰队），不在内核的跨核等待里；内核那边 `svc_window` 第一，`rq_lock` 与 `tlbshoot::wait_pending` 各不到百分之一。

## 边界

- 只在软件模拟（TCG）下成立；多线程模式下每个虚拟核是一根宿主线程，睡的只是这一根。
- 给的是执行时间的份额，不是指令级的慢：结账粒度是一个 chunk 的翻译块，限速核在两次结账之间可以多跑这一小段。停在 wfi 里的空闲时间不算执行时间。
- 自检形内核里有一批开机断言对「核变慢」敏感（与对宿主载荷敏感的是同一批，PP-4 是其一）：异构仿真形下要么走 `noktest`，要么给这批断言另立判据。
- 插件把慢核做出来了，内核怎么反应是内核的事——现行双核内核默认两核一样快，慢核上开机验收链走不完的那一类正是要用它量出来的东西。
- 画像的地址是翻译块的起始地址；落在内核符号表之外的（EL0）标 `user`。
- 画像记的是「别的核被限速睡着」的那一段窗口里的采样，不是全时段的剖面；采样粒度两千个翻译块，占比看个大概，别当精算。

## 沿革

第一版把两次回调之间的墙钟都当实跑，停在 wfi 里的空闲时间也算进去（限 256 实得千分之三）；第二版挂空闲与恢复回调，但只算「上一次恢复到这一次回调」，核一小段一小段地跑时漏账（限 512 实得千分之六百三十三）；第三版把上一次结账以来的实跑时间累起来、跨停驻结清。三版的读数都在调研件的证据节。
