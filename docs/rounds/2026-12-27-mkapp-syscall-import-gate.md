### 方向 9.4 mkapp 打包期 syscall 导入扫描（2026-12-27）

`build-user` 打包前调用 `gui_guard.py --surface <工程目录>`，用 `gui_manifest_surface` 解析 manifest 与 Cargo 的真实直接依赖（含改名、target 和 ui 特性），不按 ID、入口或 `[ui]` 猜测。SDK 面自动传 `mkapp --sdk-surface`，GUI 脚手架同用该入口；独立 staging 没有 Cargo 元数据，须显式传参。legacy 与无头兼容路径不变，APPDEMO 仍是 legacy。未改 manifest v1、`--check`、装载和运行时。

构建 mkapp 时从 `tools/abi.toml` 与 `docs/berry-libc-surface.json` 生成符号集，原始绑定实现来源白名单限 SDK 内部 `berry-sys` / `berry-libc`，没有应用豁免。Rust 打包器在写包、签名前离线解析 ELF64 `SHT_SYMTAB` / `SHT_DYNSYM` 及其关联串表，只查 `SHN_UNDEF`，含弱引用；匹配链接名、版本后缀、带别名路径和 Rust 两代编码。命中列名并提示用 `berry-sdk`，缺表或坏表拒绝；公开 libc API 与静态链接定义不算裸导入。此门不追溯已解析、内联或任意改写后不再可辨的调用路径。运行期拦截 **NOT_PROVEN**，QEMU **NOT_RUN**。

相对 `87eeb9a37`，SDK release 由 `strip = true` 切至 `strip = "debuginfo"`，六包保留 `.symtab` 且无 `.debug*`。BAP 字节：BROWSER 688128→954368，CAMERA 688128→946176，CONTACTS 647168→901120，MMS 708608→970752，PHOTOS 651264→909312，SETTINGS 913408→1200128。每包约 +254–287 KB，合计 4296704→5881856（+1585152 B，+36.89%，约四成）；其余五包逐字节不变。后续可选 `mkapp` 扫描后内置剥离，本片未做。

`cargo nextest run --manifest-path tools/mkapp/Cargo.toml --target <host>` 76/76；`test-mkapp-syscall-gate.py --self-test` 覆盖 94 个生成名、13 个负例符号及真实配方分面；原 admission-path、gui_guard、mkapp oracle、宿主接线、libc 清单均过。`just build-user-server-headless`、`berry_assemble.py --selftest`、`test-product-image-dispatch.py` 13/13 通过；`just image-product` 实产 qemu-virt-watch / headless / rich，均为 96 MiB + 16 MiB keymeta，FAT16 分别余 67.018 / 70.686 / 51.740 MiB。`svcmgr` 四段增量均 0 B，flat 212992 B；正式配方基线与本片 `.bss_end` 均为 `0x33ec8`，距 `0x34000` 余 312 B，既有 2048 B 余量门仍红，未改窗口或阈值。
