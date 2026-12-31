### 方向 4.17c 与 12.9p 撤销次序复验（2026-12-31）

实际停机时 launcher 租约先撤，launcher 退出后 WM DETACH，依次回收 wmd、inputd，最后停 guifbd 才释放帧。旧 `_stop_receipt` 只查释放晚于 launcher，保留 17/17 与四次有序 reap、把帧释放移到 DETACH 之前也能过。现在两代热停、常驻和指针共用严格次序；重复 DETACH 或夹带失败行均不成立。离线指针复核另拒 JSON 重键、布尔与整数互换；带 `--image` 时复用真实磁盘检查，不把自填匹配摘要当成常驻产品盘。未改变来宾、协议和生产授权。

复现：`python3 -B tools/smoke-x86-desktop.py --self-test` 和 `python3 -B tools/smoke-x86-pointer.py --self-test`。负例包含早释后重算串口摘要仍报错的完整回执，不能只靠摘要拦下变异。
