### 方向 7/8 工作区归属与退役路径核对（2026-12-31）

在 `e4707704a` 复现 `berry.naming.v2` 的两条已登记漂移。两份清单都未声明为最近工作区的成员，旧注记所称的独立构建没有依据。本轮在各自的 `[workspace].exclude` 精确声明去向，不增成员、不改锁：

- `drivers/Cargo.toml` 排除 `bins/vgpud`。旧显示驱动仍保留源码，但 `build-user` 和 `drivers/Cargo.lock` 均未列它；`drivers/berry-virtio/tests/vgpud.rs` 是同名宿主测试，不是该守护进程的构建证据。现役传输见[后端核对记录](2026-12-27-gfx-backend-honesty.md)。
- `user/bins/uu/Cargo.toml` 排除 `vendor/uu_wc`。这是 `uubox` 经 `[patch.crates-io]` 使用的上游补丁依赖，不是测试夹具，也不是独立成员。静态核对 `box/Cargo.toml`、补丁清单与家族锁的 `uu_wc` 版本均为 `0.12.0`，成员仍为 `box`、`dispatch`。

`tools/check-berry-naming.py` 撤掉两条漂移豁免，按最近工作区、相对目录和包名反查真实排除项。移除排除、换成通配符、删包、同路径换包或转为成员而未撤销约束均报错。新增漂移不论名称是否合规都失败，同一清单的 package/bin 只报一次。`tools/gui_guard.py` 复用退役依赖表检查无应用引用的残留目录；`user/berry-room` 仍退役，现役落点为 `user/berry-appwin` 和 `user/berry-sdk`。

宿主 `python3 -B tools/check-berry-naming.py --self-test` 通过 69 项；实扫 247 个包、21 个显式 bin，历史例外 18/13、路径白名单 56/1 均未变，漂移 2→0，陈旧例外与违规均为 0。另用内存夹具模拟 drivers、uu/vendor、user 新增清单，各返回 1。GUI 守卫自测、实扫与 `--edge` 通过。`cargo metadata --offline --locked --no-deps --format-version 1` 分别验证驱动区 5、uu 区 2 个成员，两个保留目录均非成员；95 个工作区的 `check-workspace-locks.py --offline` 通过。该变化不提升 SDK 稳定级别。
