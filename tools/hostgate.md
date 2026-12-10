# hostgate——宿主预检、监控与 Edge 专属自动处置（宿主门）

起因：2026-12-05 凌晨，一个 Edge 实例名下 203 个渲染进程把宿主压到一分钟载荷五百上下、交换区 49 GiB，
六十四级的合龙门链四道红在墙钟帽上。owner 同日授权「预检 + 告警 + 自动杀，三管齐下」，并批准装成 launchd 用户件常驻。
执行口径的家是 [规则 16 §7](../docs/规则/16-工程纪律.md)，因果与取舍见[决策笔记](../.agents/notes/implemented/2026-12-05-宿主门hostgate预检监控与Edge专属自动处置.md)。

## 源与常驻件

- **源在仓里**：`tools/hostgate.py`（子命令与量）、`tools/hostgate_core.py`（纯逻辑与落盘）、`tools/hostgate_edge.py`（认 Edge、处置、审计、上报）、
  `tools/hostgate_selftest.py`（自检）、本说明。
- **常驻件在仓外**：`~/.berryos-audit-keep/20261205-hostgate/`。仓里跑 `python3 tools/hostgate.py deploy` 把这一份逐件原子换入并对拍；
  launchd 用户件 `com.berryos.hostgate` 指着部署目录里的那一份。仓里的那一份与部署的那一份共用同一份状态
  （`~/.berryos-audit-keep/20261205-hostgate/state/`，环境变量 `HOSTGATE_STATE` 可改），仓的工作树里不落任何运行时文件。
- **从仓里跑的不许 `install`**：仓里的件是源，不当常驻件（会随分支切换变）。先 `deploy`，再从部署目录 `install`。
- **改它**：在暂存目录写好、测过，再逐件换入（12-05 把半成品直接盖在正式件上，四个会话二十分钟里调到的都是坏的）。

## 三档策略

| 档 | 触发（任一） | 做什么 |
|---|---|---|
| 让场 | 一分钟载荷 > 100 | 所有重活的硬线：`wait` 起跑前不放行；`guard` 守着的一采就让。调用方把载荷门限调多宽也越不过 |
| 告警 | 载荷 > 200，或交换区已用 ≥ 24 GiB，或 Edge 渲染进程 > 120 | 记审计、发系统通知、上报到会话（见下） |
| 处置 | 载荷 > 400，或交换区已用占比 ≥ 90% 且总量 ≥ 24 GiB，或 Edge 渲染进程 > 150 | 只对 **Edge 稳定版（`com.microsoft.edgemac`）的渲染进程** 发终止信号；同样记审计与上报 |

处置的做法（每一条都是边界）：

- **对象**：可执行文件在 `/Applications/Microsoft Edge.app` 里、包身份经 `Info.plist` 核过是 `com.microsoft.edgemac` 的渲染进程
  （macOS 上的真实落法是 `…/Helpers/Microsoft Edge Helper (Renderer).app/Contents/MacOS/Microsoft Edge Helper (Renderer)`）；
  父进程得是 Edge 主进程；不是扩展进程（`--extension-process`）、不是内嵌（`--embedded`、`--webview`）；起跑满一分钟。
  发之前逐个再看一遍那个 pid 现在的命令行。
- **不碰**：Edge 主进程、图形与工具等其他辅助进程、金丝雀版等别的包、网页视图、别的一切应用。
- **次序与批量**：最老的先；每批至多 20 个；批间隔 5 秒；一轮至多 10 批；降到 100 个就停（那一批不越过停线）；两轮至少隔 10 分钟；
  连着 2 采都在处置档才动手。
- **只发 SIGTERM**，不发 SIGKILL。5 秒内没退的记进审计，不追杀。
- **不动手的时候**：Edge 在最前，或最近 60 秒里到过最前（人在用），或最前应用量不到；载荷或交换区触发的处置而 Edge 渲染进程
  合计没吃到四个核（真凶另有其人——这时只告警，让会话去点名）。
- 「交换区占比 ≥ 90%」要连同「总量 ≥ 24 GiB」才算：本机常态就是 8 到 10 GiB 的交换区用到八到十成，单看占比常态就触发。

门限都能改：环境变量 `HOSTGATE_POLICY_<名>`（如 `HOSTGATE_POLICY_DISPOSE_BATCH=10`）或 `start|install --policy 名=值`（可重复）；
`hostgate.py policy` 印现值与监控的处置模式。全部缺省值在 `hostgate_core.POLICY_DEFAULTS`。

## 用法

`HG` 指常驻件 `~/.berryos-audit-keep/20261205-hostgate/hostgate.py`；仓里的 `python3 tools/hostgate.py` 是同一套子命令。

```bash
HG=~/.berryos-audit-keep/20261205-hostgate/hostgate.py

# —— 重活入口（各会话共用）——
python3 $HG wait --max 900 --label 第二段          # 起跑前等场静：连续两次过线才放行；等到帽退出码 1，让场不硬跑
python3 $HG wait --max 900 -- just build           # 过线之后才执行，命令的退出码原样透传
python3 $HG guard --label 全相冒烟 -- bash tools/smoke.sh > 冒烟.log 2>&1; r=$?
#   守一步：起跑前同 wait；起跑后每 20 秒量一次，连着 3 采不过线（载荷过 100 则一采就让）以退出码 75 让场，
#   这一步还在跑——让场行里有「pid N、进程组 N」，停不停由驱动定：
#   if [ "$r" -eq 75 ]; then pg=$(sed -n 's/.*进程组 \([0-9]*\).*/\1/p' 冒烟.log | tail -1); kill -TERM -- "-$pg"; 让场收摊; fi

# —— 源与常驻件 ——
python3 tools/hostgate.py deploy                   # 仓里 → 部署目录（逐件原子换入并对拍；在跑的监控不换代码）
python3 tools/hostgate.py deploy --restart         # 同上，并让 launchd 重起监控（装着 launchd 件的话）
python3 $HG install --dispose live --session <会话 id>   # 装成或重装 launchd 用户件（只在部署目录里跑；重写 plist）
python3 $HG uninstall             # 卸：launchd 件删掉、监控停掉

# —— 常驻（launchd 用户件 com.berryos.hostgate）——
python3 $HG status                # 监控、传令兵在不在跑；日志与审计一行；有没有「未上报」
python3 $HG stop                  # 停监控：正常退出，launchd 不重起；到下次登录或 start 才再起
python3 $HG start                 # 再起：装着 launchd 件时走 launchd（重写件、再起）；没装就放到后台
launchctl kickstart gui/$(id -u)/com.berryos.hostgate

# —— 上报链路 ——
python3 $HG arm                   # 在带 hub 令牌的会话里起**本会话的**传令兵（各会话各自一份；重启机器后谁先起谁补）
python3 $HG disarm                # 停本会话那一份；--all 停全部（给主人清场用）
python3 $HG ack                   # 向主人报过一句之后，销掉「未上报」的记号

# —— 量与看 ——
python3 $HG check            # 量一次：退出码 0 过线、1 不过线（那一行点名占场的进程组）、2 量不到
python3 $HG policy           # 三档门限与监控的处置模式
python3 $HG edge             # 只读：Edge 稳定版的主进程、渲染进程、可以对其动手的几个、最前应用

# —— 汇报 ——
python3 $HG report --line    # 最近六小时一行；有异常就点名，带自动处置的批数与 pid 数
python3 $HG actions --since 60m    # 审计（缺省最近一小时）：每一批的时间、载荷、交换区、渲染进程数、发了信号的 pid、没退的、最前应用

# —— 手动演练（验证用）——
python3 $HG dispose --mode dry-run --force --only-edge-pid <某个 Edge 主进程 pid>
#   联锁：实发加强制必须点名实例（--only-edge-pid），不许对着没点名的实例真发

python3 tools/hostgate.py --selftest   # 132 条：纯逻辑夹具 + 实机腿（实机腿只在 darwin；不发任何信号、不真装 launchd；
                                            # 预检类的 wait、guard 腿走假采样——真宿主忙不忙都判得准）
```

预检的五项（`wait`、`check`，环境变量 `HOSTGATE_<名>` 或命令行覆盖）：载荷 ≤ 15（时序敏感的门的实测线，再与策略让场线取小）、
运行态线程 ≤ 逻辑核数、交换区已用 ≤ 16 GiB、空闲内存 ≥ 20%、盘余 ≥ 8 GiB。`guard` 中途：运行态只数本步进程组之外的、载荷 ≤ 24（同样与让场线取小）、其余同预检。
场情（BerryOS 虚机、冒烟脚本、软件模拟锁、让场门、硬件加速槽）只报不拦——预检多半在自己的链里调。

## 上报怎么走到人面前

1. **审计**永远写（`state/actions.log`）。
2. **系统通知**永远发（通知中心）。
3. **到会话的到点提示**要 hub 令牌：从会话里 `start` 的监控自带；launchd 登录起的那份环境里没有令牌（令牌不落盘、不进 plist）。
   它送不到时记一笔「未上报」（`state/wake-missed`）——之后谁调 `wait`、`check`、`guard`、`status`，输出末尾都会带一行
   「未上报：…——跑 hostgate.py actions --since 60m，向主人报一句后 hostgate.py ack」。
4. **传令兵**补这条路（owner 2026-12-05 拍板各会话各自 arm）：每个会话在自己会话里 `arm` 一份后台小进程，令牌只在自己的内存里，
   每 15 秒看一眼「未上报」，一出现就向**自己的**会话排到点提示。几份之间靠「已叫醒」的戳（`state/wake-notified`）让行：
   同一笔记号十分钟内只叫醒一次；那个会话没处理，过了冷却期下一份接手。重启机器后要各会话再 `arm`。
   `--session` 给了就得与本会话一致——令牌是哪个会话的就叫醒哪个会话。

## 量的口径

- 处理器占用是两次进程表之间一秒窗内的增量，按命令名聚合取前三名；生存期均值对跑了十几小时的进程没有意义。
- 第一名的祖先链一并记下，回答「是谁起的」；异常进沿时只给浏览器类进程记「安全的旗标」（`--headless`、`--remote-debugging-port` 这类）。
- **整条命令行绝不落盘**——云桌面虚机的命令行带着口令。审计里只有 pid、父 pid、已跑秒数与包号。

## 落盘（都在 `state/`）

- `hostgate.log`：一采一行（监控每 5 分钟一采，进了让场档及以上 20 秒一采；其余子命令的每一采也进来）；表头变了或超 8 MiB 整份转存 `.1`。
- `anomalies.log`：异常进出的沿口（进沿带前三名、祖先链、浏览器安全旗标）。
- `actions.log`：告警、处置干跑、每一批实发、没动手的原因——每次动作一条 JSON。
- `yield.log`：`guard` 每次让场的记录；`wake-missed`：未上报的记号；`wake-notified`：已叫醒的戳；`wake-session`：launchd 那份监控该叫醒的会话。
- `watch.lock`、`reporter-<会话>.lock`：监控锁与各会话传令兵的锁；`watch.out`、`reporter-<会话>.out`：它们自己的输出。

## 会发信号的只有四处

1. `stop`：停监控（只对锁文件里记着、且核实过命令行是本件 `watch` 的那个 pid）。
2. `disarm`：停传令兵（缺省只停本会话那一份；同理，只对本件的 `reporter`）。
3. `guard`：把驱动发给它的终止信号原样转给它替驱动起的那一步（那是驱动在停自己的一步）。
4. 处置（见上）：只对核实过身份的 Edge 稳定版渲染进程发 SIGTERM；干跑模式一个信号也不发。

## 验证记录（2026-12-05）

- 自检 132 条全过（纯逻辑面 94 条全平台跑，实机腿 38 条只在 darwin；12-05 晚加两条——监控环写的审计记录样本字段摊在顶层，读行时取得到、不再印成 0）。预检类的 `wait`、`guard` 腿走假采样壳（自检现写现用的一个小脚本：导入 hostgate、把量宿主的 `sample()` 换成读一份 JSON），环境门限不掺进测试门限——宿主忙时（2026-12-05 轻道实抓：交换区已用 16.1 GiB 过了 16 的线）自检照样判得准；真宿主只由 `check`、`watch --once`、`report` 那几条实机腿看一眼，结论两种都算过。
- 对真机上的 Edge 干跑（不发信号）：31 个渲染进程里 6 个扩展不动、25 个可动手，名单最老的在前；模拟事故（处置线 20、停线 15）下
  计划一批 16 个（31 − 15，不越过停线）。干跑抓出一处识别错：macOS 上辅助进程打成 `.app`，按裸二进制写的规则认不出真渲染进程。
- 私有 Edge 实例上实发（`hostgate_edge_live_test.sh` 加判读件 `hostgate_edge_live_check.py`，审计包 `20261204-h2-sched-omit`）：
  25 个可动手，干跑名单 20 个全是它的；实发一批 10 个、5 秒内全退；联锁拒掉「实发不点名」；主人的 Edge 主进程与 31 个渲染进程一字没变。
- launchd 常驻：强杀监控进程后约 1 秒被 launchd 重起；`stop` 之后等 40 秒没被拉起（退出码 0）；`start` 经 launchd 回来；
  `bootout` 再 `bootstrap`（登录走的那条路）能起。**真重启机器没做**（机上还有别人的门链与会话在跑），等下一次真重启或重新登录再核。
- 上报链路：记一笔试跑用的「未上报」，传令兵 16 秒内把到点提示排进会话；系统通知在极简环境（launchd 那种）里发得出去。

## 还没做的

- 真重启机器后的常驻复核。
- 各会话把 `arm` 写进自己的开场例程（现在靠知会与记忆件）。
