### 方向 1/12 五形态 READY 矩阵：当前头全形态实靴重生成（2027-01-02）

**背景**：`docs/虚拟机镜像与验收矩阵.md` 的生成块陈旧——仅 phone/tablet/r11s 三行、`sysinfo` 停在 beta.17，缺 watch/desktop/server-headless/x86 两臂。批 #35 已加防覆盖门；本批在**最终主线头 `7f21bce3`** 用 `smoke-form-ready-matrix.py` 全 8 形态实靴重生成，淘汰陈旧块。

**机验（QEMU/TCG 仿真证据，非真机）**：`python3 -B tools/smoke-form-ready-matrix.py --output out/logs/form-ready-matrix --build-timeout 2400 --timeout 360` 全 8 形态逐产物构建 + 实靴，回执 `berry.form-ready-matrix.v1` 校验通过后 `write_doc` 落块（marker 唯一、8 键齐）。状态：
- server-headless / watch / phone / tablet = **DEGRADED**（必需服务全观察；可选 mgmt-net/crown/keyboard 缺提供者，按合同 OPTIONAL_DEGRADED）。
- desktop = **UNREADY**（`MISSING_REQUIRED_DEV` target=keyboard：桌面合同把键盘列为必需设备，QEMU 拓扑未接，drv-block/svc-fs 未观察）。
- x86-headless = **NOT_PROVEN**（纯 bsh 无 svcmgr READY_DIAG 生产者，仅 bsh 观察）。
- x86-desktop = **UNREADY**（`MISSING_REQUIRED_DEV` target=vblk：storage:block 必需设备缺席；有 READY_DIAG 生产者，按真实合同记录，不冒充 GUI READY）。
- r11s-phone = **NOT_RUN**（L1 声明，无真机/厂商固件）。

**边界与已知限制**：真机、R11s 厂商 HAL、真实桌面输入、GUI 验收均 `NOT_PROVEN`。另观察到**同镜像源码多次重建 image_sha256 不一致**（mkcpio/mkfat/mkimage 均定值确定性，非确定性来自 Rust 内核/用户件构建）——状态可复现、镜像哈希为当次构建证据；可复现构建加固另立切片。本批只重生成矩阵块，不改形态合同/装配/内核。