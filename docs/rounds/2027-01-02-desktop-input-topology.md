### 方向 1/4/12 桌面输入拓扑：desktop UNREADY→DEGRADED 根因修复（2027-01-02）

**缺陷**：五形态矩阵中 desktop（qemu-virt-rich）恒 `UNREADY MISSING_REQUIRED_DEV target=pointer`。根因（只读定位 + 实验靴证实）：`input:pointer` 的 ACK 位**只认相对鼠标**——`gui-inputd` boot-ACK `bit2 = cal.is_none() && pointer.is_some()`（drivers/bins/gui-inputd/src/main.rs:378-380，明注「Never count the same virtio-tablet as an external mouse」），且 `plan_inputs` 平板优先（lib.rs:637-639）。virtio-tablet 是 ABS（cal=Some）只置 bit0=input:touch，**永不置 bit2**。而 `qemu-virt-rich/product.toml:61` 把 input:keyboard+input:pointer 列 **required**（phone/tablet 列 optional、required=input:touch，故不阻）。矩阵 `_arm_session` 沿用 gui8-smoke 只挂 virtio-tablet，bit20 恒缺→UNREADY。补键盘只验 bit19，故 target keyboard→pointer 仍 UNREADY；icount shift 无差。`drv-block/svc-fs` 「缺席」是 UNREADY 下游表象（仅 READY/DEGRADED 才全量计 observed，串口真身 vblk/fsmgr 正常拉起）。

**硬裁决**：不改已定稿的 gui-inputd ACK 语义与产品契约（tablet=touch、mouse=pointer、平板优先）；改**桌面夹具拓扑**提供相对鼠标+键盘。tablet+mouse 同挂时平板优先 cal=Some、bit2 仍 0，故必须**替换**而非追加。

**实现**：`smoke-form-ready-matrix.py` `_arm_session` desktop 分支置 `holder.keyboard=True` 并把 `virtio-tablet-device,id=tab0` **替换**为 `virtio-mouse-device,id=mouse0`；补桌面口径注记与自测桌面腿（required keyboard+pointer 验证、input:touch 可选缺席→DEGRADED(target=touch)、required 全计；越 optional 契约拒面）。

**机验**：desktop 实靴 `UNREADY→DEGRADED`（target=touch），required_services_observed 全量（含 drv-block/svc-fs）。全 8 形态当前头重生成：server-headless/watch/phone/tablet/desktop=DEGRADED、r11s=NOT_RUN、x86-headless=NOT_PROVEN、x86-desktop=UNREADY。`--self-test` PASS、`docs-audit --check` 73/73。矩阵文档块同步重生成。

**边界**：真机、GUI 验收、物理输入仍 NOT_PROVEN。**x86-desktop 仍 UNREADY（target=vblk storage:block 缺席）属 x86 harness 存储拓扑另案**，本批只修 ARM 桌面输入拓扑。