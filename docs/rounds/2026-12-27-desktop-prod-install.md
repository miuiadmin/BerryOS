### 方向 4.5 生产形桌面层装配期验签（2026-12-27）

`product.toml` 新增 `[product.desktop].layer_install = "signed" | "none"` add-only 策略，由 `berry_assemble` 严格校验（缺失按兼容默认 `none`，未知值/键硬拒）并写入 `resolved-plan.json` 的 `product.desktop.layer_install` 与 `etc/desktop-layer-install` 产件；仓内 `qemu-virt-rich` 采用 `signed`，其余产品显式 `none`。

**落地形态（Option B，经 lead 裁定）**：`signed` 把桌面层映射为产品合同的 required service（`guifbd`/`gui-inputd`/`gui-wmd`/`berry-launcher` 必须在 `product.services.required`，缺则装配拒），`etc/desktop-package` 只经**同一** `berry-pkgtx` 校验器在装配期放行——新增 `tools/berry-pkgtx-verify` CLI 直链 `user/berry-pkgtx`，判定即 `verify_desktop_layer_package`，不另写简化校验；unsigned/篡改/坏信封 = `berry-assemble` 硬失败且不发布 initrd，`none` 产品携包即拒，signed 无包按原样装配（桌面层由基座承载，不伪造包）。

**信任链**：包字节在 rootfs 内，由 release lock 的 cpio/镜像摘要覆盖——启动期完整性 = 镜像锁，签名 = 装配期；svcmgr **启动期不验签、零新代码**（`main.rs` 基线字节，pager 预算不变），桌面层缺席由既有 required-service-missing 逻辑给出 `READY_DIAG state=UNREADY reason=MISSING_REQUIRED_*`。生产形不暴露 steady/online/debug 端点；运行期 online install 仍 `NOT_CLAIMED`，真机仍 `NOT_PROVEN`。

**为何不走启动期事务（Option A 实测）**：生产 gate + 验签 + 回执的最小形在正式代码生成（`RUSTFLAGS=""`，NEON）下净增 784B，而 svcmgr pager 钉余量只允许 312B（`.bss_end ≤ 0x33800`），差 472B；删掉回执与 refusal 字串仍 ≥350B，故按 lead 指示转入装配期。

**验收**：`python3 -B tools/berry_assemble.py --selftest`（装配期正例/负例/合同映射）、`cargo nextest run --manifest-path tools/berry-pkgtx-verify/Cargo.toml`（信封→pkgtx 证明位对拍）、`tools/smoke-desktop-prod-install.py --self-test`（真实 `inject_product` 决策表 + CLI 退出码 + 源码钩子证明启动期零事务）、`--output` 三靴（signed+包 / signed 无包 / none：策略成员在启动期惰性，桌面四 CHILD 走既有 required 路径）。
