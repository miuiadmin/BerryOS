### 方向 1/11/12 五形态 READY 矩阵完整性与 x86 口径（2027-01-02）

**问题**：`tools/smoke-form-ready-matrix.py` 的 `write_doc` 用本次选中行整块替换 `docs/虚拟机镜像与验收矩阵.md` 的生成块，单形态或 `--no-boot`/`--no-build` 配 `--write-doc` 会抹掉其他形态的实靴证据、甚至以 `NOT_RUN` 覆盖 READY。另 x86 注记一刀切称「x86 产品无 svcmgr READY_DIAG 生产者」，与现役代码不符：`x86-headless` 纯 bsh 确无生产者（justfile 无头 rootfs 不注入 svcmgr），而 `x86-desktop` 经 `arch/x86_64/src/bsh_supervisor.rs` 按 `etc/product-form` 拉起 svcmgr、确有 `READY_DIAG` 生产链。

**裁决与实现**：矩阵块是机器生成证据，写入必须防覆盖。新增 `_doc_row_keys` 解析既有块键集、`_guard_doc_write` 在 `run_matrix` 写文档前执法：拒绝 `--no-build`/`--no-boot`（NOT_RUN 非实靴证据），且不得丢弃已记录形态——须跑全形态或恰好刷新同键集。x86 注记按臂区分：headless 无生产者、desktop 有生产者且状态按真实合同记录（回收后常 `UNREADY`），均不冒充 GUI READY。

**机验**：`python3 -B tools/smoke-form-ready-matrix.py --self-test` 在既有解析/触碰负例之外新增防覆盖负例——全形态块记录全部 canonical 键；单形态写入、`--no-build`、`--no-boot` 写文档均被拒；全量与同键集刷新放行。对真实文档干跑确认部分/NOT_RUN 写入被拒。

**边界**：本批只加防覆盖门与口径修正，不重生成矩阵块内容；现块仍为历史 3 行（beta.17），全形态当前头实靴重生成另立一轮（需 7 靴，资源允许时）。真机、R11s、桌面输入仍 `NOT_PROVEN`。