### 方向 1/10 装配禁带闭包：变体查表按归一形态（别名 server 不误拒）（2027-01-02）

**缺陷**：`tools/berry_assemble.py` 的禁带闭包变体投影 `variant = {"server-headless":…,"watch":…}.get(prod.form)` 用**裸** `prod.form`。`FORMS` 词表合法收录历史别名 `server`/`pc`，载入时 `prod.form` 存原值（归一在各消费点按需做），故声明 `form="server"` 的无头产品在此查表得 `None`、跳过无头变体投影，禁带闭包按**全基座**判，把基座里未被正选的 GUI 件当残留而误拒。宿主复现：`{"server-headless":1,"watch":1}.get("server")` 为 `None`，而 `normalize_form("server")=="server-headless"`。现役产品均用正典形态，属潜伏但经合法别名可达。

**裁决与实现**：禁带闭包变体查表必须先归一。抽出 `_closure_variant(form)`（内部 `normalize_form`），`resolve_entries` 改用之；别名 `server` 的无头产品按 server-headless 变体投影判闭包，不再按全基座误拒。触控变体路径（`_reference_touch`）不受 `pc`/`server` 别名影响，无需改。

**机验**：`python3 -B tools/berry_assemble.py --selftest` 全谱绿，新增腿钉 `_closure_variant`：server-headless/server→server-headless、watch→watch、phone/desktop/pc→None。真实产品装配基线不变。自测接 `just test-host`（justfile:2162）。

**边界**：本批只修装配变体查表归一，不改形态词表/别名兼容面/禁带规则；整机 `just check` 因磁盘被其他任务占满待回升补记，针对性宿主门已覆盖并由精确头 CI 复跑。