### 方向 4.9 桌面自愈 runtime receipt（2026-12-27）

本轮把四子完整集合监督接到真实 runtime receipt：仅在真实 `SIGNAL_TERMINATED`、`reap`、StartTxn/undo stop 事务和重启成功后发出 `berry.desktop-selfheal.v1`；字段 `detected=1`、`reaped=1`、`rolled_back=1`、`restarted=1`（耗尽形为 `restarted=0`）来自这些转换，`tree_ready=NOT_PROVEN` 始终独立于进程恢复。故障选择器只在现有 steady 非生产哨兵门内消费，生产路径不读入；无新 ABI、窗口或常驻大缓冲。

验收命令（`CARGO_TARGET_DIR=cargo-target`，正式 svcmgr 产物）：

```sh
python3 -B tools/smoke-desktop-selfheal.py --self-test
python3 -B tools/test-desktop-rollback.py --self-test
python3 -B tools/check-svcmgr-budget.py --self-test
python3 -B tools/check-svcmgr-budget.py --check \
  --elf user/cargo-target/aarch64-unknown-none/release/svcmgr \
  --flat kernel/src/userbins/svcmgr.bin
python3 -B tools/docs-audit.py --check
python3 -B tools/selftest_guard.py --check
python3 -B tools/gui_guard.py --self-test
python3 -B tools/testhost_wiring_guard.py --check
python3 -B tools/check-berry-naming.py
python3 -B tools/writable_globals.py --check
python3 -B tools/test-product-image-dispatch.py
python3 -B tools/libc_surface.py --check
python3 -B tools/test-libc-surface.py
python3 -B tools/check-workspace-locks.py
python3 -B tools/gen_abi.py --check
bash -n tools/smoke-lockdep.sh tools/smoke.sh tools/smoke-x86.sh
just --dry-run build-user
```

门禁结果：上述 host/common gates PASS；正式预算 `rw_end=210936 (0x337f8)`、`bss_headroom=2056B`、`flat_size=212992B/flat_max=212992B` PASS（冻结 margin=2048B）。origin/main 同配方基线为 `rw_end=210040 (0x33478)`、`bss_headroom=2952B`。

EFI/pflash bounded 取证：`desktop-selfheal-guifbd.log` 已观察真实 receipt：
`berry.desktop-selfheal.v1 child=guifbd detected=1 reaped=1 rolled_back=1 restarted=1 tree_ready=NOT_PROVEN`；真实 `tx gen=1 stop mask=0x00`、`tx gen=2 ok mask=0x0f` 与二代 `LAUNCH v=`/`WMSUB ok` 同在，逐日志 verifier PASS。其余 `gui-inputd`、`gui-wmd`、`launcher` 与 retry exhaustion 因本轮 bounded runner 在第二腿期间收口，记为 `NOT_PROVEN`（未把部分日志当四腿全绿）；语义树、真机、非 QEMU 运行态仍 `NOT_PROVEN`。

边界：receipt recovery 只证明监督进程转换和零实槽 stop mask，不把进程在位推导为 GUI semantic tree；`tree_ready`/semantic tree 保持 `NOT_PROVEN`，未发明额外运行期 ABI 或永久 receipt 队列。
