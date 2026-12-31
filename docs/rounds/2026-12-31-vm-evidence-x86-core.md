### 方向 11/12 · x86 Core 原盘与双平台窗口材料对账（2026-12-31）

原 `--image` 只读 ARM 的 `INITRD.BIN`。须先独立核实发行束，从构建记录、校验表取提交和原盘摘要。对同一 `*-core-x86_64.img` 运行 `python3 -B tools/core-window.py prepare --arch x86_64 --image "$IMG" --sha256 "$SHA" --commit "$COMMIT" --output "$DIR"`；回收后仅把 `prepare` 换为 `verify`。两次均核 GPT、EFI、内核、`ROOTFS.CPI` 的程序、清单、启动档及 `.berryver`。仅生成宿主 `plan.json` 及两份 `receipt.json` 模板；VMDK/VDI 转接可选，不进发行束、不算实靴。

VMware、VirtualBox 各填版本号、宿主架构、控制器、固件并确认全新 UEFI 冷启与窗口键盘，逐步填 `lines` 和原生 P6 全屏摘要：首个 `bsh> `、`sysinfo`、`type guifbd`、内建 `echo` 各自挑战、`cat .berryver`（末尾紧接提示符）。按 GOP 字形逐帧对拍。`python3 -B tools/test-core-window.py WindowTest X86WindowTest` 只验宿主夹具；即使一致也只到 `review-required`，启动和按键来源仍须人工签认；两家前台、数据盘和实机均 `NOT_PROVEN`。

#### 校准判定器，不充当外部 VM 凭证

`eca1e331e90cb45a88de30180c45d42708aecd00`：`just image-product x86-headless`、`just verify-product-image x86-headless` 通过。以原盘 `c2525cbf0449eb62e0265be1c84eade2bf8163f4064b1f53a73c908aed2bcc21` 冷启 OVMF/q35/TCG，SATA 临时写层、全新固件变量副本、QMP 键盘，无串口输入。1280×800 五屏逐像素与完整对话均吻合；首屏、身份、无 GUI、随机挑战、版本戳各帧 SHA-256 前缀依次为 `1609d52afd3b8e14`、`59df238ef1dfa1fe`、`1b9ee5c462686e81`、`aed4fe5a44e063a5`、`a7b9623600e62eba`，串口 `4d9dadffbe727bb1…`。同盘 `prepare` 只产待采模板；空模板与模拟器报告分别交 `verify` 均拒收。宿主 `test-core-window.py` 13/13。

```sh
python3 -B tools/core-window.py calibrate --arch x86_64 --image "$IMG" --commit "$COMMIT" \
  --sha256 "$SHA" --ovmf-code "$OVMF_CODE" --ovmf-vars "$OVMF_VARS" --output "$SIM_DIR"
```

仅向新目录写 `calibration.json`，`berry.core-gop-calibration.v1` 固定 `external_foreground=NOT_PROVEN`。临时截屏、写层、串口、变量副本随仿真退出清理，复验前后原盘摘要必须不变。
