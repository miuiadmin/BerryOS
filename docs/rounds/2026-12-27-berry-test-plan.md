### 方向 5.5 声明式桌面测试计划与离线回执（2026-12-27）

`berry test plan` 在接触会话前校验 `berry.test-plan.v1` YAML，按步限时、首败停机；`--verify` 无设备重放同一判据，拒缺行、错序、伪目标、陈旧帧和状态篡改。`test-host` 新接真实 CLI 的 Unix 串口自测。测试 bsh 限默认关闭的 `test-plan` 特性、非生产形和精确 `etc/test-plan` 哨兵；挑战走注释行，命令仍走 bsh 交互入口。改前改后同路径默认 bsh 逐字节相等（SHA-256 `6ac6eb79a2ac3b6931bf68ff08431672d3204d1eeb64b62dad135421dbc55fc5`）。额外 `noktest` 生产形即使挂测试 bsh 与哨兵，`uname` 可用而探针无应答，CLI 在连接前退 7。

ARM64 EFI/pflash 用 `server-with-desktop` 临时副本替换 bsh、追加 APPDEMO 与哨兵，数据盘带 `GUI8.SMK`。仅关闭演示字符流（`demo-face=off`），ktest 仍在。独立核对单应用投影 11 节点与同帧 Gallery，保留完整桌面 GUI8 原门。语义目标经 RFB 正常输入点击，客机 CLICK、APPDEMO、建窗与首帧均为新行；画面看 QMP RAMFB 的真实取样，非重读 P0 帧。

`python3 -B tools/smoke-test-plan.py --output out/logs/test-plan` 最终真靴：`desktop-smoke` 6/6 PASS，节点 31，点击前两次 RGB 摘要 `77a7d485ca15`，点击后及稳态双样本均为 `fd0ebec3bc0a`；`uname` 回 `BerryOS aarch64 0.2.1-beta.17`，`uptime` 回 `up 15s`。`desktop-fail` 在 `wrong-architecture` 按预期 FAIL，第二步未执行。停机后回执离线重验分别退 0/8；两份文件及串口 SHA-256 前缀 `28e4060c4cda` / `5bc97f61c71c` / `17459c0cab05`。曾一次因 TCG `SLACK-SMP` 超差在开机自检早停，原命令重跑一次通过。

宿主 `tools/berry` nextest 463/463，bsh `--lib` 90/90，`test-test-plan.py --self-test`、GUI8 自测与原装 `smoke-tier-consume.py` EFI 双靴通过。另跑原装 `smoke-desktop-steady.py`，本树和未改父版 `be6af4af3` 同机以 `mkvars.py` 的 64 MiB 变量盘、完整卷均在 `kernel/src/ktest.rs:13926` 的 DTB initrd 断言早停（串口 SHA-256 前缀本树 `c439ef3b29ab`、父版 `2208630c7413`），稳态段 `NOT_RUN(env)`。未改内核、svcmgr 或产品清单；真机、GPU 帧、跨应用与滑动/文本的实靴效果 `NOT_PROVEN`。
