### 方向 11/12 发布说明官网渲染：链接 URL 引号转义防属性注入（2027-01-02）

**缺陷（安全）**：`tools/release_notes.py` 的 `_inline` 用 `escape(text, quote=False)` 只转义 `&<>`、不转引号，随后把 Markdown 链接 URL 原样插进 `href="{url}"`，且 URL 正则 `[^)\s]+` 允许引号。构造 `[x](https://a/"onmouseover="document.title=1)` 即突破 href 属性、注入事件处理器；该 payload 无 BANNED 词、`check_text` 放行，经 `build_download_site.notes_html` 原样上官网。宿主复现：`_inline(payload)` 输出含裸 `"onmouseover=`。

**裁决与实现**：面向官网的文本必须全量转义（含引号）。`_inline` 改 `escape(text, quote=True)`，URL 中的双/单引号转成 `&quot;`/`&#x27;`，无法突破属性；链接 scheme 仍仅放行 https/http。合法链接（无引号 URL）渲染不变。

**机验**：`python3 -B tools/release_notes.py --self-test` 35 腿全绿，新增双引号/单引号属性注入回归（`_inline` 输出不得含裸 `"onmouseover=`/`'onmouseover=`，且见 `&quot;`）；既有「转义裸 HTML」「保留粗体/代码/链接」腿不变。`test-download-center.py` 绿。自测接 `just test-host`。

**边界**：本批只修官网渲染转义，不改发布说明内容规范/版本下限；不写标签、不发 Release。整机 `just check` 因磁盘被其他任务占满待回升补记，针对性宿主门已覆盖并由精确头 CI 复跑。