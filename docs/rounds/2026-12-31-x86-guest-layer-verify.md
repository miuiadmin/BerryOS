### 方向 4.15 x86 客机内签名桌面层验签（2026-12-31）

#### 已实现

- `berry-verify` 增加 x86 musl 适配模块：FAT16 单扇区 `BLK_RW` 读取、共享
  `DESKTOP.SIG` proof 常量、`berry-crypto` SHA-256、`berry-loader` CPIO 六资产顺序/类型
  校验、`DESKMAN.JSN.package_sha256` 比对。成功输出固定形态：
  `berry-verify: desktop layer PASS id=desktop-env assets=6 sha256=<64hex>`；proof、CPIO、manifest
  或摘要任一失败输出 `REJECTED`。
- 同一实现作为 signed x86 bsh 的 `berry-verify <DESKTOP.BAP>` 内建命令运行，数据盘读取
  保持既有父 bsh BLK_RW endpoint；没有新增 syscall、tag、wire、密钥或 layer 格式。
- `X86_DESKTOP_LAYER=signed` 额外构建完整 x86 musl `bin/berry-verify` 并登记 `etc/x86-exec.manifest` 第 7 行；`bsh-verify-child` 只在 signed kernel 编译时启用 `CHILD_CAP=7` 与扩展 child page-table。
- `layer=none` 路径保留原 6-child/11-entry 归档；signed 路径对最终 `ROOTFS.CPI` 增加
  `<= 4,194,304B` 硬门。
- OVMF smoke 新增 signed 包客机 PASS 和 `TAMPER.BAP` 客机 REJECTED 负例；tamper 副本
  盘在 guest verify 前后字节恒等，host install/uninstall/no-partial 证据继续保留。

#### 本地观察到的 PASS

- `cargo check --offline --manifest-path user/bins/berry-verify/Cargo.toml --target x86_64-unknown-linux-musl --features x86-guest`
- `cargo check --offline` bsh x86 产品特性（含 `x86-guest-verify`）
- x86 kernel default six-child check
- x86 kernel signed `bsh-verify-child` seven-child check
- `python3 -B tools/berry-x86-desktop-layer.py --self-test`
- `python3 -B tools/smoke-x86-desktop-layer.py --self-test`
- signed `X86_DESKTOP_LAYER=signed just image-product x86-headless`
- `just verify-product-image x86-headless`
- signed rootfs observed at 3,162,112B, below 4MiB cap; generated manifest has seven rows including
  `berry-verify 360168 38137e0 ...`.
- `python3 tools/x86-exec-manifest.py --check ...` for all seven rows.
- real OVMF `just smoke-x86-desktop-layer` (`evidence-layer3`): guest signed PASS, guest tampered
  REJECTED, challenge response, unchanged tamper disk, host install/uninstall/no-partial PASS.
- Python syntax compilation for modified smoke scripts.

#### NOT_RUN / NOT_PROVEN

- Default headless repeated-build hashes match each other; a pre-change baseline artifact comparison remains NOT_RUN.
- Full common gate matrix (docs audit, static gate suite, writable globals, product dispatch, wire ledger,
  workspace locks, and host nextest) remains NOT_RUN.
- Runtime GUI start/stop, dynamic layer install/uninstall inside guest, and real hardware/VMware/VirtualBox
  remain NOT_PROVEN.
