### 方向 10.4 运行期隔离实证（2026-12-26）

新增 `tools/fixtures/berry-iso-a.rs` / `berry-iso-b.rs` 与 `tools/smoke-runtime-isolation.py`。非生产且显式 `etc/runtime-isolation` 哨兵在位时，svcmgr 才向 `$appdata` fixture 追加 UserDebug gift channel；A 注册其私有 VMO 的转移副本，B 只转移自身 Process 句柄。B 对伪造值调用 `berry_vmo_write` 得 `BAD_HANDLE`/fault，A 的 VMO 写入保持，跨域写回执为 `ST_BAD`；这些三项由 `runtime_isolation=PROVEN(sim)` 覆盖。句柄表 metadata 枚举的第二条 TCG receipt 未观察到，故单列 `handle_table_enum=NOT_PROVEN(sim)`，不把它并入 PROVEN。生产形态不建立 debug gift、不输出该回执；真实硬件、侧信道与推测执行仍 `NOT_PROVEN`。

`just test-host` 接入 host self-test；ARM64/QEMU leg 由 `python3 -B tools/smoke-runtime-isolation.py --output out/logs/runtime-isolation` 显式运行。无新增 syscall，desktop/reload/warm 路径未接线。
