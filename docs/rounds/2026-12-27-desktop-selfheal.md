### 方向 4.7 桌面服务崩溃自愈（2026-12-27）

四个 GUI CHILD 现在作为一个监督集合运行：svcmgr 在 wait set 轮询到任一
`guifbd`、`gui-inputd`、`gui-wmd` 或 `launcher` 的终止信号后先 reap，使用
4.3 `StartTxn` 账本标记已死亡槽并按逆启动序回收兄弟句柄，再以
`guifbd→gui-inputd→gui-wmd→launcher` 重新装配。重启使用每 boot 三次的指数
退避预算；耗尽时不再形成 crash loop，发出
`READY_DIAG state=DEGRADED reason=DESKTOP_SELFHEAL`。借用源仍由既有账本约束
保留，未增加 ABI、wait-set 槽或 `.bss` 句柄。

`etc/desktop-fault` 在非生产 steady 哨兵下新增 `kill-guifbd`、
`kill-gui-inputd`、`kill-gui-wmd`、`kill-launcher` 一次性选择器；注入只调用
真实 `process_terminate`，随后复用生产监督路径。每腿输出
`berry.desktop-selfheal.v1`（detected / rolled_back / restarted / tree_ok）
回执。`tools/smoke-desktop-selfheal.py --self-test` 覆盖四子和 retry-exhaustion
变异矩阵；EFI/pflash QEMU 逐子靴取证由同一工具的非 self-test 路径执行。生产
形不读取注入选择器，在线装卸和 GUI 像素/真机证据边界保持原状。

最终 EFI/pflash 复核使用 `/opt/homebrew/share/qemu/edk2-aarch64-vars.fd`，四个
真实腿均到达 `LAUNCH v=1`，但在 45 s bounded 等待内没有出现
`berry.desktop-selfheal.v1` 或 `eco: steady: done`。因此四腿和
retry-exhaustion 均记为 `NOT_PROVEN(reason=runtime lacks receipt/steady completion:
TimeoutError)`；`LAUNCH` 不被当作自愈证据。host synthetic 五腿（含 retry exhaustion）
仍 PASS，正式 svcmgr 预算 `bss_headroom=2072B`、pager margin `2048B`、flat
`212992B` PASS。
