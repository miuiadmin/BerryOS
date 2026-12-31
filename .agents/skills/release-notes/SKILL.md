---
name: release-notes
description: 撰写与改写 BerryOS 发布说明（中英双语、英文在前）和官网下载中心的「版本特性」区。覆盖取材（提交与 PR 事实）、分点详写、说人话、禁用内部行话、五节必备、机检、打标与 GitHub Release 回写。用户说要写/改 release notes、发版说明、版本特性、官网更新内容、beta 发布说明时使用。
---

# BerryOS 发布说明（release notes）

给 BerryOS 每个 beta/正式版写**人能看懂、分点、写详细**的发布说明，并同步到三个地方：
GitHub Release、仓库内 `releases/notes/v<版本>.md`、官网下载中心（`tools/download-center.html` 经 `tools/download_center.py` 渲染）。

## 什么时候用

- 发新版本（升版 PR 要带上 `releases/notes/v<版本>.md`，否则 `tools/tag_beta.py` 拒绝打标）。
- 用户说「版本特性看不懂」「官网版本特性要优化」「把以前的发布说明改好」。
- 需要回写 GitHub 上已发布的 Release 正文。

## 核心原则

1. **英文在前，中文在后**：同一个文件里先英文完整一块，`---` 之后是中文完整一块；**不要**中英混排，也不要先中文——这是本项目对用户的明确要求。
2. **分点、每条一个变化**：一条 `- ` 只讲一件事；用粗体短语领起（`- **短语** — 细节`），和 new-api 的分组粗体条、Fedora/Debian 的 changelog 条同一个思路。
3. **说人话，写可验证的事实**：写清「以前什么现象、现在什么现象」「怎么触发/看到」「命令或文件名是什么」；不照抄提交标题，不写「修复了若干问题」「优化了体验」这种空话。
4. **重复内容不凑数**：没有性能变化就写「本版无面向用户的性能优化或稳定性专项」 / "No user-visible performance optimizations …"；兼容性限制要直说。
5. **内部工作不进用户正文**：方向编号、train、门禁/台账/切片/轮次、PR 号、提交哈希等，只写在文件末尾 `<details>` 的内部工程折叠块里（官网渲染会去掉它）。
6. **事实来自仓库与 GitHub**：写之前先看 `git log` 与 PR 正文，不确定的不写；数字（附件数、字符上限、字节数、版本号）要能在提交里对上。

## 参考样例（2026-12-26 调研）

| 来源 | 结构/做法 | 我们取什么 |
|---|---|---|
| new-api（`Calcium-Ion/new-api` / `QuantumNous/new-api` 的 GitHub Releases） | `## 中文` 与 `## English` 两个完整语言块；`* **插件**：…`、`* **渠道与计费**：…` 以粗体主题领起；每条把新行为与修复写在同一条里，带具体开关名/环境变量/错误码 | 双语完整块（本项目要求英文在前）、粗体主题领起、每条写具体行为 |
| Ubuntu release notes（`documentation.ubuntu.com/release-notes/`） | 按受众与升级路径分节（Summary for LTS users、Changes since 25.10、Point releases、Support lifespan、Requirements and compatibility） | 兼容性与限制独立成节；只写用户能感知的变化 |
| Debian 13 release notes（`debian.org/releases/stable/release-notes/`） | What's new in the distribution、Installation System、Upgrades、Issues to be aware of、Sources | `Highlights` + `New features` + `Fixes` + `Compatibility and known limitations` 的分工；已知问题放兼容节 |
| Fedora release notes | 按主题分类的变更/新功能/已知问题；每个条目一句话讲清变化 | 分类粗体领起、不堆内部编号 |
| Arch Linux news（`archlinux.org/news/`） | 单条短通知：先说影响、再说怎么做 | 修复条目先写「以前怎样、现在怎样」 |

## 我们的文件格式（强制，`tools/release_notes.py --check-all` 机检）

文件：`releases/notes/v<版本>.md`（例：`releases/notes/v0.2.1-beta.17.md`）。

```markdown
# BerryOS <版本> release notes

One or two plain-language sentences covering what changed for users in this release.

## Highlights

- **…** — …

## New features

- **…** — …

## Fixes

- **…** — Before: … Now: …

## Performance and stability

- No user-visible performance optimizations or stability-specific changes are included in this release.

## Compatibility and known limitations

- …

---

# BerryOS <版本> 发布说明

用一两句人话说清本版给用户带来了什么变化。

## 版本亮点

- **…** — ……

## 新功能

- **…** — ……

## 修复

- **…** — 以前：…… 现在：……

## 性能与稳定性

- 本版无面向用户的性能优化或稳定性专项。

## 兼容性与已知限制

- ……

## Downloads / 下载

- [ARM64 Desktop](https://github.com/miuiadmin/BerryOS/releases/download/v<版本>/berryos-<版本>-desktop-arm64.img) · [SHA256](…sha256)
- …（按 `tools/release_assets.py` 的版别表写全，beta.18 起五版别 23 件：desktop-arm64、core-arm64、core-x86_64、core-preview-x86_64、diagnostics-x86_64）

<details>
<summary>Internal engineering changes / 内部工程变更</summary>

- 版本号提交、PR 号、方向号、门禁/台账/切片等内部项只写在这里。

</details>
```

规则要点：

- 英文标题行 `# BerryOS <版本> release notes` 必须是首行；中文标题 `# BerryOS <版本> 发布说明` 必须在英文块之后（`---` 分隔）。
- 中英各五节，顺序固定、每节至少一条 `- ` 条目：
  - EN: `## Highlights`、`## New features`、`## Fixes`、`## Performance and stability`、`## Compatibility and known limitations`
  - CN: `## 版本亮点`、`## 新功能`、`## 修复`、`## 性能与稳定性`、`## 兼容性与已知限制`
- `## Downloads / 下载` 可选，放在中文块之后、内部折叠块之前，至少一条 `- `。
- 内部折叠块 `<details><summary>Internal engineering changes / 内部工程变更</summary>…</details>` 可选；只在这里写内部行话。
- 面向用户正文（中英）禁用：方向编号（`方向 8.2`、`Direction 8.2`）、`train`、门禁/gate、台账/ledger、切片/slice、轮次/round、`PR` 号、`#编号`、提交哈希（12+ 位 hex）。
- 支持的行内格式（官网渲染器实现子集）：`**粗体**`、`` `代码` ``、`[文字](https://…)`、`- ` 与缩进两格的子条目、`### ` 小标题。不要写表格、图片、裸 HTML（会被转义）；`<details>` 只用于内部折叠块。

## 怎么写好每一条

**差（照抄提交）**
- `feat(x86): RAM files for the product shell (>, >>, cat, rm, ls) and capture-only spawning`

**好（用户能照着用）**
- `- **RAM files and directories** — The x86_64 Core shell can now create and use temporary files in RAM with \`>\`, \`>>\`, \`cat\`, \`rm\`, and \`ls\`, plus directories with \`mkdir\`, \`cd\`, and relative paths. Deleting a non-empty directory with \`rm\` is refused; RAM contents are lost on shutdown.`

**修复条要写前后**
- `- **svcmgr rejects invalid \`etc/trust-pk\` sizes.** Before: the load-time signature check read the public key without checking its length. Now: the file must be exactly 32 bytes; shorter or longer files are refused when an app is loaded.`

**性能条要诚实**
- 有就写场景与数字（哪个操作、前/后、环境）；没有就写「本版无面向用户的性能优化或稳定性专项」/ "No user-visible performance optimizations …"。

## 写作流程

1. **取材**（只读）：
   ```sh
   git fetch origin --tags --prune
   git log --oneline --no-merges v<上一版>..v<本版>        # 或 origin/main
   git show <commit> --stat                              # 看改动面
   gh pr view <编号> --repo miuiadmin/BerryOS --json title,body   # 看动机与验收
   ```
   把每个提交分成：用户可感知的新功能 / 修复 / 性能 / 兼容限制 / 纯内部工程。拿不准的是否用户可见，就归内部。
2. **起草**：`python3 -B tools/release_notes.py --template <版本> > releases/notes/v<版本>.md`，然后按上面格式逐条写英文、再写中文（不是逐句互译，各自都要通顺、具体）。
3. **机检**：
   ```sh
   python3 -B tools/release_notes.py --check-all
   python3 -B tools/release_notes.py --self-test
   python3 -B tools/test-download-center.py
   ```
   要求全绿；没有性能项/没有内部项也要保留必填节或用固定句式。
4. **进仓库与打标**：说明文件随升版提交一起进 `main`，合并和主线镜像构建均不等于发布。`tools/tag_beta.py` 核对说明和同一提交上的主线四作业后仅创建本地标签；推标与公开各由维护者执行。只读核对使用 `python3 -B tools/beta_status.py --revision <合入提交>`；公开后加 `--require-public`，磁盘内容和官网部署另验。
5. **发到 GitHub Release**：
   ```sh
   gh release create <tag> --repo miuiadmin/BerryOS --draft --prerelease --verify-tag \
     --title "BerryOS <版本>" --notes-file releases/notes/v<版本>.md
   # 等 attach 挂齐附件并核对后公开
   gh release edit <tag> --repo miuiadmin/BerryOS --draft=false
   # 改写已发布说明：
   gh release edit <tag> --repo miuiadmin/BerryOS --notes-file releases/notes/v<版本>.md
   ```
6. **官网同步**：官网下载中心（`tools/build_download_site.py` → `tools/download_center.py`）自动读取最新标签的 `releases/notes/<tag>.md`，用 `tools/release_notes.py: render_site_html` 渲染到页面 `#notes` 区：**英文在前、中文在后**，只渲染面向用户部分（去掉内部折叠块与 `## Downloads / 下载`），全部文本转义、只放行 http(s) 链接。最新标签缺说明或不过检时，官网构建直接失败。改完跑：
   ```sh
   python3 -B tools/test-download-center.py
   python3 tools/test-release-assets.py
   ```
   发布动作由 GitHub 的 Download center 工作流完成；本机只做构建与测试。
7. **改历史版本说明**：直接用 `gh release edit <tag> --notes-file releases/notes/<tag>.md` 回写；若只改措辞不改意，保持下载链接与版别数与该标签一致（beta.15 四版别 16 件，beta.16–17 五版别 21 件，beta.18 起五版别 23 件，新增 x86_64 Core 数据盘及束清单）。

## 自查清单

- [ ] 英文块在前、中文块在后，各自五节齐全有序，每条至少一条 `- `；标题版本与文件名一致。
- [ ] 每条是用户能懂的现象/命令/前后对比，数字和命令能在提交里对上。
- [ ] 性能节明说有或无；兼容与已知限制写清（不夸大到真机/ABI 未验证的范围）。
- [ ] 面向用户正文没有方向号、train、门禁、台账、切片、轮次、PR 号、`#` 编号、提交哈希（中英文都查）。
- [ ] 内部工作只在 `<details><summary>Internal engineering changes / 内部工程变更</summary>` 里。
- [ ] `release_notes.py --check-all`、`--self-test`、`test-download-center.py` 全过。
- [ ] GitHub Release 与官网（Download center 工作流）都看到新说明；官网英文在前中文在后且没有内部折叠。

## 常见错误

- 只写中文或把中英混在一起；把英文放后面。
- 把 `train(...)`、`方向 12`、`#[0-9]` 或 commit hash 抄进面向用户正文（机检会红）。
- 只写「修复若干问题」「性能优化」不给现象和数字。
- 把内部工程项当版本亮点，用户读完不知道能做什么。
- 改说明文件不跑 `--check-all` / `test-download-center.py`；忘记把说明文件带进升版 PR，导致打标被 `tag_beta.py` 拒绝。
- 在官网版本特性区泄露内部折叠块或下载链接（渲染器会去掉，改渲染器时要保留这一点）。
