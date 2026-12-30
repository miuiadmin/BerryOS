### 方向 12.9g x86 崩溃驱动 rollback 与租约撤销实证（2026-12-27）

> 现行口径：以[统一标准](../x86桌面运行链与可插拔桌面-v1.0.md)为准；本轮仅保留历史证据，旧计划/缺口不再作为现状引用。

承接 12.9f 的 `berry.x86-desktop.v5`：本片把 x86 launcher 的真实死亡路径接回现有 `process_terminate`，并以三道门限定为非生产诊断夹具。内核只复用 6.8 已有 `opt/berry/debug-gift=1` + `opt/berry/build-type=userdebug|eng` 双门；第三道是 rootfs 恰有 `etc/x86-crash-rollback-debug`，内核才向 `svcmgr` 递送既有环境消息 `BERRY_X86_CRASH_ROLLBACK=1`。marker、fw_cfg selector、env 三者缺一即不点火；普通产品盘仍无 marker。

#### 实现与真实回执

`svcmgr` 在收到真实 `LAUNCH ok` 后经既有 `IPC_TERMINATE` 终止 `berry-launcher`，保留进程/输出句柄让既有 `TERMINATED` 检测、逆序 `reap`、WM DETACH、撤销账本继续执行。`Task::stop` 先清 launcher gifts[5]/[6]，再读取固定 `ServiceFb::VMAR+1/+2` 以确认 guifbd backing 仍在；最后由 cohort 统一 revoke。没有新 syscall、op、tag，也没有生产哨兵。

实跑命令（`CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER=`，OVMF/q35/TCG）：

```sh
# 生产形（无 marker）
just image-product x86-desktop
python3 -B tools/smoke-x86-desktop.py --output out/logs/x86-desktop
python3 -B tools/smoke-x86-desktop.py --verify out/logs/x86-desktop
python3 -B tools/smoke-x86-desktop.py --no-enter --output out/logs/x86-desktop-no-enter
python3 -B tools/smoke-x86-desktop.py --verify out/logs/x86-desktop-no-enter

# 非生产崩溃夹具（产品盘 + marker）
X86_CRASH_ROLLBACK_DEBUG=1 just image-product x86-desktop
python3 -B tools/smoke-x86-desktop.py --crash-debug --output out/logs/x86-desktop-crash
python3 -B tools/smoke-x86-desktop.py --verify out/logs/x86-desktop-crash

# 同一 selector 打到无 marker 的生产盘（负例）
python3 -B tools/smoke-x86-desktop.py --negative-debug --output out/logs/x86-desktop-negative
python3 -B tools/smoke-x86-desktop.py --verify out/logs/x86-desktop-negative
```

`berry.x86-desktop.v6` 崩溃夹具回执为 `tier_wm=PASS`、`frame_present=PASS`、`client_frame=PASS`、`input_bridge=PASS`、`supervisor_rollback=PASS`；串口真实顺序为 `crash trigger armed child=berry-launcher` → `TERMINATED berry-launcher` → `X86 launcher leases revoked gifts[5]=0 gifts[6]=0 backing=retained` → launcher/wmd/inputd/guifbd 逆序 `reap code=-9` → `preload rolled back` → `READY_DIAG state=UNREADY ... target=vblk`。回滚后 bsh 恢复，`shell_ipc`、PS/2 随机回显和两幅 guifbd backing 均已观测。该夹具的 `status=NOT_PROVEN` 只保留 SEMTREE（生产盘无 GUI8 哨兵）、稳态 launcher frame（有界探针必拆活体）边界；`bounded_teardown` 不把 crash leg 冒充正常 live teardown。

负例 `debug_gate_negative=PASS` 且 `supervisor_rollback=NOT_RUN(reason=production-form negative: trigger inert by design)`：`crash_trigger`、触发态 `TERMINATED`、`lease_revoked` 均为 false，`tier_wm/frame_present/client_frame/bounded_teardown` 与生产正常靴保持 PASS。负例允许且仅允许 6.8 selector 原有四条 `DEBUG gate/target/stop/exited` 行；任何新增崩溃专属行都会使负例失败。既有 `reap`/`preload rolled back` 属生产有界开机探针，不计为 crash rollback。

#### 尺寸与边界

生产 kernel ELF `2,093,824 B`，与 12.9f 基线相同，2 MiB EFI 暂存帽 `2,097,152 B`，余 `3,328 B`；生产 `ROOTFS.CPI` `4,100,096 B`。debug 镜像仅在产品 rootfs 追加 marker，`ROOTFS.CPI=4,108,288 B`（帽 `4,194,304 B`，余约 `86 KiB`），内核字节不变。生产盘 sentinel-free；VMware、VirtualBox、真机和长期稳态仍 `NOT_PROVEN/NOT_RUN`。
