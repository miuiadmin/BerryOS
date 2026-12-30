### 方向 发版 0.2.1-beta.20 准备（2026-12-30）

本轮按现行 release-notes 规范准备 `0.2.1-beta.20`，重现 beta.19 的版本源与锁文件同步方式，并新增英文在前、中文在后的双语发布说明。说明覆盖批 #14 的 x86 IPC receive/wait `EFAULT` 修复与签名 SEMTREE 导出、桌面自愈耗尽 `UNREADY` 判定、Watch svcmgr 余量，以及批 #15 的 x86 内核余量回收、x86 桌面受门控热停/热起和桌面形 svcmgr 余量。

正文只把本树已有的 QEMU/TCG 回执写成 `PROVEN(sim)`，把 GUI8 消费端、生产在线装卸、真实硬件、VMware、VirtualBox、功耗与唤醒等边界保留为 `NOT_PROVEN`/`NOT_RUN`。发行格式保持平台通用 raw `.img` 原盘，不增加按虚拟机品牌区分的容器；本轮只准备升版 PR，不合并、不打标签、不发布。
