# BCTS 兼容性测试套件设计 v1.1

> **性质**：BCTS（BerryOS Compatibility Test Suite）——独立于 G0–G5 的兼容性认证套件：
> 定位分级、冻结件回放制、Tier 政策、v0 实施规格与认证元数据的机制设计（立法档）。
> **溯源**：ADR #82 附录二 Q4/Q10 裁定（`docs/架构决策.md:353/:359`，行号为 2026-11-25 核值）＋ 12 号 §2.4/§2.10
> 拍板语句全文 ＋ 07 号 §6 建议清单/§8.1 空集自警 ＋ 04 号 §4；升格自 `research/厂商定制化深研/`。
> **状态**：设计定稿 · 已立法 · ADR #84（2026-11-10 落册，`docs/架构决策.md` 节录）· **更新日期：2026-12-09**
> - **现役载体与 Rust 迁移**：`just bcts` 已换轨至独立 Rust 工作区 `tools/bctsrun/`（覆盖 Tier 1 / Tier 2 冻结件 schema 校验、活树合成、静态协议对账、host 门禁、标准流、`--image` 镜像腿及 `--selftest` 全部路径，并与原脚本 `tools/bcts-run.sh` 通过 `parity_*` 逐字节对拍；`tools/bcts-run.sh` 保留为脚本参照与 oracle）。
> - **现役冻结件**：Tier 1 冻结件已滚动签发 `tools/bcts/frozen/bcts@0.toml` 至 `bcts@6.toml`（条目下限以各冻结件自身 `tier1_floor` 与 `tools/markers.sh` 单源为准，不在正文手抄易变计数）；Tier 2 冻结件已落地 `tools/bcts/frozen/bcts-t2@0.toml` 与 `bcts-t2@1.toml`（覆盖 `svc-fs` 与 `drv-display-backend` 合同 v1，附 `bcts-t2@0-hdi-dynamic-map.md` 与静态 op 对账）。
> - **多形态演进（2026-12-09）**：新增 §七「按形态条件化套件与跨形态回归（对接 ADR #112）」，将 Tier 1 拆为 Core 无头可执行必过集 + 条件化能力包，并补齐 Tier 2 槽位 / HAL 桥 conformance、四级支持状态与 `release.lock.toml` 认证绑定。
> **升版**：v1.1（2026-11-11）＝26 号终裁收口刀——示例口径统一 u32 整数形（21 号 P2-7 ＋
> 26 号 §6-④ 遗留清账）；Tier 1 冻结态全量回放补证（26 号 §6-③）记入修订记录；2026-12-09 刷新单源口径、Rust runner 现状与多形态套件契约。
> **基座**：API治理章程 §一（L0–L2 承诺面唯一口径）· 规则/07 测试纪律（markers.sh 单源）·
> SDK-2 双轨 §四 abi 冻结快照 · #83 槽位合同（前置依赖）· V13 berry-assemble（暂名，门禁迁移宿主）。
> **边界**：不裁商业模式条款、申诉流程与认证运营面（07 号 §8-5 自认缺）；发布节奏本文只给设计值。

## 一、定位与分级（测什么、不测什么）

### 1.1 一句话定位

BCTS = 把「平台对 out-of-tree 组装者的兼容承诺」变成可执行回放执法的认证套件——
**测的是承诺，不是实现质量**。病根直指 01 号缺口 4：冻结面只防「改不动」，不防
「fork 后自行漂移」；没有 CTS/认证，冻结承诺对树外厂商无从谈起（01 号 §3-4，:151）。

### 1.2 与 G0–G5 的关系：独立认证套件，非替代

Q4 裁定原文：「BCTS 立为独立于 G0–G5 的认证套件」（12 号 §2.4，:77；#82 附录二同句）。
两者分工与三条纪律：

| 维度 | G0–G5 关卡 | BCTS |
|---|---|---|
| 主体 | 本仓自身演进的开发关卡（`docs/测试策略-v1.0.md:22-28`） | 面向任意组装者（OEM/ODM/自组装）的承诺执法 |
| 测试形态 | 活树、CI 常驻（`just smoke`/`test-host` 现役轨道） | 冻结件、回放态（§二） |
| 判定语义 | 「本仓实现跑对」 | 「任意组装兑现承诺」 |

- **不替代**：G 关卡不过 ≠ BCTS 免测；BCTS 全绿 ≠ G 关卡免测——各管一段，互不豁免。
- **不重复立法**：断言资产共享——现役 smoke 断言冻结化 = 同一 `tools/markers.sh` 单源
  （规则/07:11）的两套消费语义（活树 CI 判定 vs 冻结回放判定），不另立断言树。
- **执法位不同**：G 关卡挂本仓 CI；BCTS v0 挂现役 just 配方树（§4.2），V13 后挂组装门禁。
  07 号 §7-9（BCTS 与 G 关卡执法位关系）由此在设计层收口，残余随 V13 迁移窗口复核。

### 1.3 承诺面口径：只测 L0/L1/L2（对接 API治理章程）

分级唯一口径 = `docs/API治理章程-v1.0.md` §一（:10-16）：

| 级 | 面 | 承诺 | 进 BCTS |
|---|---|---|---|
| L0 | syscall C-ABI（唯一事实源：`tools/abi.toml` `[meta]` 与编号表，不在此手抄易变号数） | 永久冻结、只加号不回收（ADR #55） | 进 Tier 1 |
| L1 | 服务 wire 协议 | add-only + per-interface version（ADR #54/#59） | 进 Tier 2 |
| L2 | 公开库 API（berry-sys/libc/gfx/ui 及协议 crate 族） | semver + N=3 废弃窗口 | 进 Tier 3 |
| L3/L4 | 系统内部 API / 工具输出 | 零承诺 | **不进**（测零承诺面 = 制造伪契约；Hyrum 纪律同构，04 号 §4.1-1，:194） |

「不测什么」与「测什么」同权：L3/L4 不进 BCTS 是防 CTS 式无限膨胀的正条款，非省略。

### 1.4 认证构成：BCTS 过 + 能力基线核

认证 = 两条腿（04 号 §4.5-1，:240）：**BCTS 过**（承诺面行为兼容）+ **能力基线核**
（没砍面，§6.2）——只过 BCTS 不核基线 = 允许「子集设备」；只核基线不过 BCTS = 允许
「面上齐全、行为漂移」。四门槛收编（04 号 §4.5）：

1. **技术门槛**：已开通 Tier 全绿（§3.4 分阶段口径）+ 能力基线十条断言全过。
2. **身份门槛**：OEM lineage 在册（Q1 星状分配，#77 承接）+ 签名链负样例全拒。
3. **可复现门槛**：同工件同清单重组镜像 hash 一致 + 度量链可由公开工件重建。
4. **跟版门槛**：Q12 N 窗口（N × 上游 minor 发版周期 ≥ OEM 最大迁移周期），超窗由
   账本 cert_status 执法（架构决策.md:361）——数值归治理文档，本稿不重复立法。

## 二、冻结件回放制（机制核心，07 号 §6-1）

### 2.1 冻结与工件形态

- **工件 = 冻结测试件，不是活测试树**（07 号 §6-1，:316；抄 Fuchsia CTF freeze/thaw）：
  每个上游发版时点把当版测试集冻结成带版本号的工件 `bcts@<platform_revision>.toml`
  ＋ 内容 hash。
- **hash 钉在 abi 冻结快照同一快照点**：abi.toml 每次变更出 `abi@<short-sha>.toml` 快照
  （SDK-2 双轨 §四，:47-56）——BCTS 工件记录其锚定的 abi 快照 sha，L0 面版本与测试件
  版本同点冻结（07 号 §6-1 原文「把 BCTS 工件 hash 钉在同一个快照点上」）。
- **分发形态（设计值）**：工件进仓 `tools/bcts/frozen/`——git 仓即分发渠道（开源免费的
  最简形态）；托管位（CIPD 式）v2 再议（§8.2-1）。
- **发布后只读**：冻结件不可改；缺陷修复 = 新 sha 重新签发 + 旧件作废登记（add-only
  台账）——CTF milestone 分支 cherry-pick 重出 CTF 同构（07 号 §1.5-5，:110）。

### 2.2 回放语义

认证某设备 = 用「设备声称兼容的版本」的冻结件在其上回放（07 号 §6-1，:316）：

- **声称位** = 镜像 `manifest.txt` 的 `platform_revision` 列（V9，架构决策.md:326）。
  回放前对账「镜像声称版本 == 冻结件版本」，不符 = 拒起（版本可判定性是测试工件的
  一等要求，RFC-0015 原则 4，07 号 §1.5，:91）。
- **判定式** = 观测标记 ⊇ 冻结清单全集（一条不少）。多打的活树新标记不算 fail
  （新断言属开发轨道，不属承诺面判定）。
- **v0 回放对象** = 组装镜像（QEMU virt 基线跑通，AGENTS.md:10 主验位）；真机回放
  随 P8（闸 D）。真机证据 v1 定位 = 结果包附加材料而非门禁（推断，待窗口）。

### 2.3 freeze/thaw 纪律：活树/冻结双轨

两轨并存（07 号 §6-5，:320），职责严格分置：

| 轨 | 清单来源 | 跑在哪 | 拦什么 |
|---|---|---|---|
| 活树版（立即） | `tools/markers.sh` 单源 | 本仓 CI 常驻 | 新变更的**即时**破坏 |
| 冻结版（随版本滚入） | `bcts@<ver>.toml` 冻结件 | 新平台/认证回放 | 对**旧承诺**的破坏 |

thaw 侧义务：main 最新平台必须能跑通上一版冻结件（软过渡要求，07 号 §1.5-4/:105）——
「精确模拟组件用旧 SDK 构建、以预编译形态跑在新平台上」的场景。**认证永不回放活树**：
活树绿不是兼容证据，只是开发自证。

### 2.4 版本绑定的机器表达

1. 冻结清单文件名带 `platform_revision`（§4.1 schema 同字段冗余自证）。
2. 镜像侧声称位 = V9 `platform_revision` 列（mkimage 侧产物，闸 C 前落）。
3. abi 快照 sha 联锁（§2.1）。
4. Tier 2 起测试包名带版本尾缀（`_api$N` 式，CTF 包名绑定同构，07 号 §1.5-6，:111）
   ——v0 不做（v0 无 harness 包面，测试件即标记清单）。

### 2.5 发布节奏（设计值，ADR 窗口终裁）

Q4 边界明留「发布节奏数值随 #84 立项稿」（12 号 §2.4，:77）——本稿设计值：
**每 minor 一冻，major 全量重发**。依据：Q12 N 公式以 minor 发版周期为基
（架构决策.md:361）；Fuchsia milestone ≈6 周节奏同构（07 号 §1.5-5，:110）。
首个 minor 发版节奏确立前，以「首个带 platform_revision 的发版」为首次冻结点。

## 三、Tier 政策（防空集的正面解）

### 3.1 空集自警与其解法

07 号 §8.1（:348）自警原文：「抄机制容易，抄到同等覆盖率难；BCTS 若只抄 freeze/thaw
结构而无 tier 政策配套，**冻结的可能是空集**」。12 号 §2.4（:72）确认此自警如实传递。
正面解三件，缺一即空集风险回归：

1. **Tier 分级 + 每 Tier 最小件数下限**（机器执法，§4.4 空集守卫）。
2. **「在野回归 = 用例欠账」记账**（RFC-0141 法则二直采，07 号 §1.5，:102）。
3. **覆盖率报表**按 L0/L1/L2 机器可读清单计算（PlaSA manifest 同构，07 号 §6-2，:317）
   ——L0 清单 = abi.toml（现役）；L1/L2 清单 = V14 归档位（#83 拍板时落，架构决策.md:331）。

### 3.2 三 Tier 定义与最小件数下限

| Tier | 承诺面 | 现役与演进形态 | 最小件数下限（机器执法） | 开通条件 |
|---|---|---|---|---|
| 1 | L0 syscall 面 ＋ 装载谓词（演进拆分为 Core 无头必过集 + 条件化能力包，见 §七） | 现役 `tools/bcts/frozen/bcts@0..6.toml` 断言冻结化 ＋ `abi-check` 五面逐字节 | 以各冻结件自带 `tier1_floor` 与 `tools/markers.sh` 单源为准（单源自证，不手抄静态总数） | 本稿开工即通（已落地 `bcts@0..6.toml`） |
| 2 | L1 wire 契约与 HAL 桥 conformance | 槽位合同四件套之④用例集；现役已落 `tools/bcts/frozen/bcts-t2@0..1.toml`（覆盖 `svc-fs` 与 `drv-display-backend` 静态 op 对账，动态 wire 回放随槽位开放转正） | 以各 `bcts-t2@*.toml` 自带 `tier2_floor` 为准；每开放槽位 ≥ 合同④件全集，每对外 L1 接口五类用例各 ≥ 1（注 a） | #83 落册 ＋ 首槽开放（Q8）；v0 静态对账已入轨 |
| 3 | L2 行为面 | berry-sys/libc/gfx/ui 行为 ＋ 三 host 门禁 | N=3 窗口内存续 L2 API 每 API ≥ 1 断言（推断）；门禁恒在（注 b） | Tier 2 后随 V13；全覆盖同刀 |

- 注 a（Tier 2 五类用例）：合法 op 序列/非法 op 拒绝/version 协商/错误域/超时失败隔离
  （04 号 §4.2 L1 行，:205）；槽位合同载体 = 用例 id 进 `tools/slots.toml`（暂名），
  实现进 BCTS L1（08 号 §1 表④，:35）。开放条件全句 = Q8「四件套全绿才开」
  （架构决策.md:357）。
- 注 b（Tier 3 三 host 门禁）：三值版本域执法（mkapp 编译期）＋ 产品清单 schema 校验 ＋
  组装确定性（同输入同 hash）（04 号 §4.2 L2 行，:206）。

**Tier 1 下限 88 的口径与实测**：裸相 32（`MARKERS`）＋ rootfs 相 54（`ROOTFS_MARKERS`）
＋ RX 注入专属 2（`RX_MARKERS`：`SIMBAT ok seq=`/`PWRKEY unowned n=`）= 88——本稿
2026-11-10 对 `tools/markers.sh` 数组长度机器实测。两源交叉：04 号 §4.1（:198）
「smoke 86 基础标记（boot 32 ＋ rootfs 54）」＋ 规则/07 相构成表（:20/:22 同数）——
基础集 86 三源一致；RX 2 = markers.sh 实测 ＋ 规则/07:23 逐段描述。取宽口径 88 的
理由：`just smoke` 八跑是回放执行单元（规则/07:23），冻结件按执行单元整体冻结。
（现值注：bcts@1 起滚新——rootfs 54→56〔命令行体验刀〕、RX 2→3〔刀 C BATT 门〕
＝ 91 件 = 裸相 32 ＋ rootfs 56 ＋ RX 3，冻结件 bcts@6/`TIER1_FLOOR_LIVE` 单源
（bcts@2 → bcts@3 滚新随 4b6e2ff3 TERMINAL 入册刀，计数 91 随持；bcts@3 → bcts@4
滚新随 5673b16c8 债清偿刀——149ff182e 终端完善刀 markers.sh BENCH ok n=6→n=8
活树滚新而冻结件漏随刀，add-only 补 bcts@4（BENCH n=8/frozen_at 锚 dd7e2488b
同树 markers blob 5b98b3dbab2c），计数 91 随持；bcts@4 → bcts@5 滚新随 W3-Q98
e96965320——bench send_recv_pair 入九项基线面（BENCH 通道 n=8→n=9，markers.sh/
smoke-image.sh/smoke.sh 三处活树单源同批滚新），计数面零增减 91 随持
〔frozen_at 锚 d13db8897 同树 markers blob 6034d51568f2〕；bcts@5 → bcts@6 滚新随
W3-Q102——bench svc_roundtrip 入十项基线面（BENCH 通道 n=9→n=10，markers.sh/
smoke-image.sh/smoke.sh 三处活树单源 + bench.py _iter_table 同批滚新），计数面
零增减 91 随持〔frozen_at 锚 f24b2d745 同树 markers blob c3525c71ede3〕；
bcts@3/bcts@4/bcts@5 保留在档
回放旧工件仍可用）。
其中「L0 syscall 面」对应裸相 boot 链标记族（`SYSCALL ok`/`ktest done` 等）＋
abi-check；「装载谓词」对应 appd 装载链（`APP ok n=`/`APPUI ok n=`——
`docs/应用规范-v1.0.md:382` 现役定义：装→起→真退出→reap 真码 0 全槽过）。
EFI 相（smoke-image，32＋39）与 smoke-x86（7）为独立关卡（规则/07:27），v0 不并入
冻结集，列 Tier 1 完全体扩充候选（随首个 OEM 镜像回放需求裁）。

**Tier 轴说明**：Fuchsia tier 轴 = 覆盖政策渐进（RFC-0141）；BerryOS 在册裁定轴 =
承诺面分级（Tier 1/2/3 ↔ L0/L1/L2，与章程 §一对齐）。「Tier 1 先行」（12 号:77）
语义 = v0 只开通 Tier 1——政策面（变更伴随用例/全覆盖计划）作为横切纪律保留（§3.3），
不与面轴混编，防二义。

### 3.3 横切记账纪律（跨 Tier 生效）

1. **在野回归 = 用例欠账**：认证设备在野回归 → 必有一个缺失的 BCTS 用例 → 变更作者
   负责（RFC-0141 法则二直采，07 号 §1.5，:102）。
2. **compat 轨登记联动**：凡 `docs/API行为变更登记表.md` 登记条（双轨 §一）引发的
   语义变更，登记条须带 BCTS 用例号——Tier 2 起挂 CI；v0 先记账不挡合入（推断，待窗口）。
3. **新 L0 号准入**：设计值 = 新 syscall 号入册须附 Tier 1 用例位（smoke 族新增标记即
   天然满足）；词表预算审计以 `tools/abi.toml` `[meta]`（`nr_total` / `implemented` / `nr_ceiling`）为唯一事实源另册跟踪——07 号 §7-4 的收口提案。

### 3.4 开通时点与认证的分级兑现

Tier 1 = 本稿开工；Tier 2 = 随 #83（配置簇）；Tier 3 = 随 V13。认证签发门槛 =
**已开通 Tier 全绿 ＋ 未开面过渡口径**：未被替换的面由官方实现自证（上游过全量
一次），OEM 增量件/已开放槽位替换件全测——基础件/扩展件分离（07 号 §6-11，:326：
总成本 ∝ Σ基础件×1 ＋ ΣOEM×增量，04 号 §8.1-2 契约负担转嫁的结构解）。

## 四、v0 实施规格（现役宿主钉死）

### 4.1 测试清单文件格式（冻结标记集清单）

`tools/bcts/frozen/bcts@<platform_revision>.toml`，TOML 全文示例：

```toml
# BCTS 冻结测试件清单（发布后只读；作废走台账 add-only）
schema = 1                        # add-only；未知键硬拒（berry-manifest 同族纪律）
suite = "bcts"
platform_revision = 0             # u32 域 [0,4294967295]（V9 同源词表、mkimage 同款；PR≡平台 level，示例取首冻件实值 0）
frozen_at = "<上游发版 commit sha>"
abi_snapshot = "abi@<short-sha>.toml"   # hash 钉同一快照点（§2.1）
abi_snapshot_hash = "sha256:…"
tier1_floor = 88                  # 空集守卫下限（§3.2）；条目数 < 此值 = 拒发拒跑

[[marker]]                       # Tier 1：现役 smoke 断言冻结化
id = "bare-01"
expect = "BerryOS boot"          # 元素内不含引号/右括号（markers.sh 单源约束沿袭）
phase = "bare"                   # bare | rootfs | rx
tier = 1
source = "tools/markers.sh@<sha>"

[[host_gate]]                    # host 面执法点（同点冻结）
id = "abi-check"
cmd = "just abi-check"
tier = 1
```

字段纪律：`schema` add-only ＋ 未知键硬拒；`platform_revision` = **u32 整数**（域
[0, 4294967295]，V9 同源词表、PR≡平台 level——`tools/mkimage.py:152-173/:212-217` 与
runner parse_frozen `tools/bcts-run.sh:120-122` 双侧同口径执法；v1.0 示例曾以带点字符串
示意，即 21 号 P2-7 点名的口径差，本版统一整数形）；`tier1_floor` 进工件本身（守卫不依赖
外部常量——单源自证）；marker 条目 = 冻结件的最小单元，删除 = 破冻（须走作废重发）。

### 4.2 runner 与宿主（已完成 Rust 迁移至 `tools/bctsrun`）

现役主执行器为独立 Rust 工作区 `tools/bctsrun/`（`just bcts` 已换轨至先编译后执行 `bctsrun` 二进制；原 bash 脚本 `tools/bcts-run.sh` 保留为脚本参照与 `parity_*` 测试 oracle，覆盖 Tier 1 / Tier 2 冻结件校验、`reconcile_t2` 静态对账、标准流、`--image` 镜像腿与 `--selftest` 全部路径）。算法五步：

1. **解析清单**：`BCTS_FROZEN=<file>` 指定 → 回放态（支持 Tier 1 `bcts@*.toml` 与 `--tier 2` 下的 `bcts-t2@*.toml`，现役已落 `tools/bcts/frozen/bcts-t2@0.toml` 与 `bcts-t2@1.toml`）；缺省 → 活树自检态（清单取 `tools/markers.sh` 单源——freeze/thaw 双轨的活树轨，§2.3）。
2. **空集守卫**：Tier 1 清单条目数 < 工件自带 `tier1_floor`、或 Tier 2 清单用例数 < `tier2_floor`（且每合同逐 op 不足 1 正例 1 负例）→ loud 拒（防假绿）。
3. **host 门禁与复跑**：Tier 1 前置同跑 `[[host_gate]]`（`just abi-check` 等），随后标准流复跑 `tools/smoke.sh` 全相或 `--image` 镜像腿走 UEFI 镜像引导并核对 `manifest.txt` v1 的 `platform_revision` 声称位；Tier 2 v0 执行 `reconcile_t2` 协议 crate 静态 op 对账（动态 wire 回放随槽位开放与 Q8 四件套全绿转正）。
4. **对账**：观测标记 ⊇ 冻结清单全集（镜像腿同步启用 `kernel_panic_check` 见行即红守卫与 `LC_ALL=C` 字节判读）。
5. **产结果包**：结果 ＋ per-boot 日志 ＋ 清单/镜像 hash —— hlkx 式 submission package 雏形（07 号 §6-7），§5.2 认证提交件的本体。

### 4.3 新配方 `just bcts`（已换轨 Rust `tools/bctsrun`）

`justfile` 中 `bcts` 配方已由早期直接调用 `tools/bcts-run.sh` 换轨为构建并执行 `tools/bctsrun` release 二进制（使用独立 `CARGO_TARGET_DIR = tools/bctsrun/cargo-target` 隔离编译）；`just test-host` 同步运行 `tools/bctsrun` 全部单测与 `parity_*` 对拍测试，保证 Rust 实现与参考脚本语义逐字一致。`docs/命令速览.md` 与 `docs/索引.md` 均已同步登记。

### 4.4 空集守卫与覆盖率报表

- **守卫两层**：冻结时（发版侧核条目数 ≥ 下限才准冻结——防「冻结的就是空集」）＋
  回放时（清单条目数 < 下限 = 拒跑）。
- **覆盖率报表**：冻结件按 L0/L1/L2 机器可读清单算「已测/未测」并给测试作者指路
  （PlaSA dashboard 同构，07 号 §1.5，:115）；v0 L0 面直接按 `tools/abi.toml` `[meta]` 与编号表实时逐号对账（不在此手抄易变号数）；L1 面已落地 `bcts-t2@0..1.toml` 协议 op 与五类用例覆盖报表；L2 面报表随 V14。

### 4.5 迁移路径与闸位

v0（现役 just 配方树，`tools/bctsrun` 独立 Rust 执行器）→ v1（V13 berry-assemble 组装管线门禁，08 号 §3.1 步②同位）。
迁移判据 = berry-assemble 可产 OEM 镜像（V13 落地，闸 D 前）；迁移期执法空窗 =
重议触发器 ③（§8.1）。本件闸位 = **三件套硬闸**之一：首个真实 OEM 接触窗开启时
产品配置层/签名链/BCTS 未全绿 → 应急处置（14 号 A3，:19；架构决策.md:377）——
即 BCTS 全绿（至少 Tier 1 ＋ 基线核）必须先于 P8 真机与首 OEM 接触。

## 五、认证：元数据、流程与承诺

### 5.1 认证元数据 schema（含 Q10 披露位）

`berry-cert@<lineage>-<device>.toml`（签发物；schema add-only、未知键硬拒）：

```toml
schema = 1
product = "berry-server-arm64"      # 产品名（与 product.toml 一致）
form_factor = "server-headless"     # 形态标识（server-headless | watch | phone | tablet | desktop）
board_model = "qemu-virt"           # 目标板或参考仿真板型号
board_revision = "virt-9.x"         # 板硬件修订号（真机填硬件 rev，仿真板填模拟器版本与修订）
oem_lineage = "…"                   # Q1 星状分配；信任账本键（#77 承接）
platform_version = "0.2.0+git:…"    # 平台版本与提交指纹
platform_revision = 1               # 声称兼容版本 = 回放冻结件版本（u32 整数，V9 同源词表）
firmware_digest = "sha256:…"        # 引导、SoC 与关键外设固件集合摘要
release_lock_digest = "sha256:…"    # 绑定整机 release.lock.toml 精确摘要（§7.3）
reported_level = "L2_SIM_BOOTED"    # 四级可报告状态（L1_ASSEMBLABLE | L2_SIM_BOOTED | L3_HW_INSTALLED | L4_SUPPORTED）
entry_el = "el2"                    # 入口特权级（el1 时显式标注无 EL2 / 不支持 T3）
smmu_enforced = false               # false 时须填 D7 披露说明，禁静默降级
bcts_artifact = "bcts@6.toml"
bcts_hash = "sha256:…"
tiers_passed = [1]                  # 签发时已开通且全绿的 Tier 集
profiles_passed = ["core-headless"] # 条件化能力包通过集合（§7.1）
[caps_baseline]                     # 能力基线核（§6.2 十条逐条）
items_passed = 10
[closed_parts]                      # Q10 披露位（首批认证即在位，12 号:144）
contains_closed = false             # 「含闭源件」；true 时 items 不得为空
items = []                          # 闭源件五字段披露（与 V6 mkapp [blob] 声明同源）
[repro]                             # 可复现门槛（04 号 §4.5-3）
image_hash = "sha256:…"
measurement_rebuilt = true          # 度量链可由公开工件重建
[submission]                        # 执行留痕（hlkx 同构，07 号 §6-7）
logs_hash = "sha256:…"
signed_by = "oem-integrator"        # OEM integrator 钥（Q3 信封同钥族）
```

归属纪律（一事实一归属）：认证**状态机不在本 schema 立账**——cert_status/last_revision
单源 = 信任账本/签名索引（V4/V5，随 #77）；本 schema 只携结论快照 ＋ 账本指针。
`closed_parts.items` 只汇总不重立账，五字段事实源 = mkapp `[blob]` 声明（V6）。
Q10 披露位是「盖公章」话术滑坡的机器面防线（09 号 §7.2-2 判定，经 12 号:141 转引），
随 #84 落库、首批认证即带——对外话术纪律归治理文档（12 号 Q10 改判原文）。

### 5.2 OEM 自测 ＋ 平台裁决流程形态

Q4 补裁原文（12 号:74）：谁跑 = OEM 自测 ＋ 平台裁决；第三方测评不进 v1 裁定
（认证信用为零期无第三方可托），留重议触发。五步形态：

1. **取件**：OEM 从公开仓取冻结件 ＋ runner（开源免费，§5.3）。
2. **自测**：组装镜像 → `BCTS_FROZEN=<bcts@R.toml> just bcts` 回放 → 结果包
   （结果 ＋ 日志 ＋ 镜像 hash ＋ 度量链重组证明）→ OEM integrator 钥签提交。
3. **平台裁决**：复跑对账（同输入同 hash 重组）＋ 冻结件 hash 核 ＋ 基线核 →
   签发/驳回。裁决时限与申诉流程 = 开放问题（07 号 §8-5 自认缺运营面，§8.2-2）。
4. **结论落账**：认证标记挂 OEM lineage 与信任账本（治理结论，04 号 §4.5-5）。
5. **跟版**：Q12 N 窗口内完成跟版；超窗 cert_status 转 expired（账本执法，#77 承接）。

### 5.3 开源免费承诺

工具与测试集**开源免费可自测**（Q4 裁定，架构决策.md:353；Android CTS 模式——
07 号 §6-12，:327 ＋ 04 号 §4.1，:193 两源）。「BerryOS 兼容」**结论位**由平台签发
并挂 lineage/信任账本——结论位不是商品，商业条款（跟版 SLA/费率/商标）不进技术
立法（Q4 边界）。v1 治理杠杆仅认证标记 ＋ 信任账本两件纯技术件，平台明确不设
官方源独占/商店准入类商业准入（Q5 负面承诺，架构决策.md:306-307）。

### 5.4 信用弱点的诚实陈述

12 号 §5-1 自认最弱一处：「OEM 自测 ＋ 平台裁决」在认证信用为零期**没有外部对拍**
（06 号 §5.3「谁认证过你」）——本稿只能落形态，落不了信用。冻结件 hash 钉快照的
防特调结构性只覆盖「裁决是否可复现」，覆盖不了「裁决者是否可信」。缓解 = 结果包
全留痕 ＋ 复跑对账公开可验；根解 = 重议触发器 ①（第三方测评背书）或生态信用积累。

## 六、防特调与能力基线

### 6.1 防特调条款（结构性而非流程性，07 号 §6-7，:322）

1. **测项清单与测试工件均由上游签发、版本冻结、hash 钉快照**——OEM 无测试编写权，
   「测什么」不由被测者定（抄 CTF freeze/thaw 深层性质 ＋ HLK playlist 官方发布）。
2. **旧冻结件回放新组装**——特调任何当版行为都会被上一版冻结件抓住（时间差是
   结构性防线：OEM 拿到的测试永远滞后于其可动的行为面）。
3. **测试执行留痕**：结果包 = 结果 ＋ 日志 ＋ 度量链重组证明一体签名提交
   （hlkx submission package 同构，HLK step 8）。
4. **裁决复跑对账** = 同输入同 hash（可复现门槛联动）——「为通过测试而特调」的
   路径只剩「真的把行为改对」一条。

### 6.2 能力基线清单（不得砍面；04 号 §4.3 十条，:212-223 收编）

| # | 基线（不得砍/不得改） | 核验位 |
|---|---|---|
| 1 | L0 syscall 全集实现（以 `tools/abi.toml` `[meta]` 在册集合与上限为准，只加不删；禁任意删号的子集设备） | Tier 1 ＋ abi-check |
| 2 | L1 已发布接口全集（替换实现须说全量契约，禁「实现 fsproto 的一半」） | Tier 2 conformance |
| 3 | 最小系统应用集与卸载语义（SETTINGS/FILES/CAMERA 不可卸载、分发渠道不可卸载） | Tier 1 装载谓词族 |
| 4 | 能力词表不裁剪不私扩（G0 词表全网一致；特权只走系统签名＋白名单一条路） | 基线核（认证元数据） |
| 5 | 系统应用义务不可豁免（console=false/遥测近零/能力最小集/不豁免用户可见管控） | 基线核 |
| 6 | GUI 语义 token 闭集与官方 token 名保留（OEM 可改数值、不得删 token/冒用官名） | Tier 3 |
| 7 | 存储语义（零分区＋四棵树＋user/ 永不动＋树即登记簿；盘布局自由、归属语义不变） | Tier 3 ＋ 重组对账 |
| 8 | intent 词汇表冻结（OEM 调档不造词，0x06..0x0F 保留拒绝） | Tier 1 标记族（INTENT ok） |
| 9 | 签名链与度量结构（.sig 信封语义/账本水位/TLV 槽位表 add-only/四态语义不可变造） | 身份门槛 ＋ 可复现门槛 |
| 10 | 不承诺面保持自由（**反向基线**：调度延迟形态/errno 映射次序等 OEM 可调，BCTS 不锁） | 本表自身（防伪契约反向滥用） |

第 10 条与 §1.3 同源：基线防「砍面」，反向基线防「锁面」——两向都是承诺纪律。

## 七、按形态条件化套件与跨形态回归（对接 ADR #112）

面向无头服务器（`server-headless`）、手表（`watch`）、手机（`phone`）、平板（`tablet`）与电脑（`desktop`）五形态产品及真机板级组合，BCTS 在保持 L0 / L1 / L2 承诺分级与冻结件回放制不变的前提下，按产品声明的能力与形态实施**条件化拆分与组合绑定**（对接 ADR #112、[多形态产品与板级组合规范](多形态产品与板级组合规范-v1.0.md) 与 [BSP 与板级平台契约标准](BSP与板级平台契约标准-v1.0.md)）。

### 7.1 Tier 1 拆分：Core 无头必过集 + 条件化能力包

旧版 Tier 1 将图形与输入标记混编在同一套必过清单中，导致无头产品被迫挂载模拟显示与虚拟输入。本节将 Tier 1 正式拆分为一层形态无关核心与三组条件化能力包，并与 Tier 2 槽位 / HAL 桥 conformance 协同执法：

| 套件分层 | 适用条件 | 必过断言与正反用例 | 严格禁令 |
|---|---|---|---|
| **Tier 1 Core（无头可执行必过集）** | **全部五形态强制必过** | L0 syscall 全集（以 `tools/abi.toml` 为单源）、能力门控、IPC、调度/内存与 `abi-check`；无显示、无本地输入冷启动至产品就绪态 `READY`；通过声明的管理通道（`mgmt:serial` 与/或 `mgmt:net` 分离声明）查询状态、持久化存储写入-重启-读回一致、网络请求往返；**负例诊断必过**：撤去声明为 `required` 的串口或网络管理通道、或撤去必需存储设备时，系统须输出结构化 `READY_DIAG` 并将状态置 `UNREADY` | 严禁要求帧缓冲、字库、`gui-inputd` 或模拟指针在席；严禁对 `required` 缺失静默 `eco_skip` 后误报 `READY` |
| **条件化能力包 A：GUI / Session** | 产品声明 `display:primary` 与窗口会话能力（`watch` / `phone` / `tablet` / `desktop`） | 图形呈现链、窗口角色与 `DisplayMetrics` / `WindowMetrics` 四档断点、安全区避让、平板宽窄窗切换保态及 `gui` 型 `.bap` 装载谓词；无头形态自动关闭且校验图形禁带件零残留 | 严禁以手机外壳（`berry-launcher`）作为平板、电脑或手表通过的前提 |
| **条件化能力包 B：多模态输入** | 产品声明本地输入能力（`input:touch` / `input:pointer` / `input:keyboard` / `input:crown`） | 按运行时真实探测的 `input_caps` 分别验证纯触控、纯键鼠（`EV_REL` + 键盘焦点移动与窗口切换）、或触控 + 旋钮/侧键路径；撤去声明为 `required` 的键盘或指针须报错 | **严禁注入虚拟输入设备（如挂 `virtio-tablet` 伪装触控或空桩）伪造通过** |
| **条件化能力包 C：穿戴板级能耗** | `form_factor = "watch"` 或声明电池续航预算的穿戴产品 | 仿真侧校验熄屏零无效唤醒与停帧（`POWER_OFF` 0 Hz / `POWER_AOD` 1 Hz）；真机侧强制核验 `[product.budget]` 电池能量、目标续航、三场景实测平均功率与 `max_wake_latency_ms`（见[手表低功耗与多形态电源管理规范](手表低功耗与多形态电源管理规范-v1.0.md)） | 严禁以镜像体积、内存占用或模拟器空闲读数替代真机整机电池侧能耗实测 |
| **Tier 2 槽位与 HAL 桥 conformance** | 任何替换槽位或启用真机驱动 / 厂商 Vendor HAL 桥的组合 | 覆盖既有 `bcts-t2@0..1.toml`（`svc-fs` / `drv-display-backend`）及后续开放槽位（`drv-input-touch`、`drv-power-thermal`、`drv-gpu-backend`、`drv-modem-ril`）的 L1 wire 全集与五类用例；对厂商 HAL 桥叠加校验：EL0 Bridge Cage 隔离、SMMU 强制隔离（无 SMMU 须 D7 披露）、V6 `[blob]` 五字段门禁、标准 L1 wire 无 Android / Binder 泄露、以及拔除/崩溃独立降级不阻塞基础启动 | 严禁打包一揽子跳过单项验收；严禁将厂商桥作为无头或全平台启动前置 |

### 7.2 跨形态双对照回归门禁

BCTS 平台回归与多形态验证必须持续执行两组对照门禁（承 [多形态产品与板级组合规范](多形态产品与板级组合规范-v1.0.md)）：

1. **同板换产品**：固定同一板级包与硬件/仿真拓扑（如 `qemu-virt`），分别装配 `server-headless` 与图形产品（`phone` / `desktop`）并各自执行对应条件化套件，证明无头系统零图形与本地输入依赖、形态差异完全由产品清单驱动。
2. **同产品换板**：固定同一 `product.toml` 与同一回归用例集，在至少两块不同板级包（如参考仿真板 `qemu-virt` 的 GICv2 / GICv3 拓扑与目标真机板或异板夹具）上复跑，证明公共服务与外壳无模拟板硬编码假设。

### 7.3 组合绑定、四级支持状态与反伪造红线

- **五维精确绑定**：每一份认证元数据（§5.1）与结果提交包必须精确绑定五项标识——**产品（`product`）× 板型号与硬件修订（`board_model` / `board_revision`）× 平台版本（`platform_version` / `platform_revision`）× 固件摘要（`firmware_digest`）× `release.lock.toml` 摘要（`release_lock_digest`）**。升级板级包、更新子系统固件、更换厂商 HAL 桥或切换硬件修订号后，旧组合的 BCTS 结论**绝不自动继承**，必须按新四元组重跑并绑定新摘要。
- **四级可报告支持状态对齐**：认证结论严格映射[多形态产品与板级组合规范](多形态产品与板级组合规范-v1.0.md)定义的四级状态，禁止越级宣称：
  1. `L1_ASSEMBLABLE`（可装配）：四元组依赖求解、禁带件零残留、符号链接闭环与 `release.lock.toml` 校验通过；
  2. `L2_SIM_BOOTED`（已模拟启动）：指定仿真拓扑下完成冷启动、到达 `READY` 并通过对应形态正反用例（含无头撤通道负例）；
  3. `L3_HW_INSTALLED`（已实机安装与恢复）：真机完成 Stage 0 原厂恢复演练与冷启动证据归档；
  4. `L4_SUPPORTED`（该组合已支持）：通过 `L3_HW_INSTALLED`、全量适用 BCTS（Core + 对应条件化能力包 + Tier 2）且 `[product.budget]`（含手表真机电池侧能耗）全部达标。
- **严禁虚拟输入与静态替代伪造通过**：测试夹具与板级包严禁通过注入虚拟指针/键盘、挂载空帧缓冲、硬编码假传感器/电池读数或以静态 `.dts` 替代运行时实测日志来换取通过；对 `entry_el = "el1"` 的消费机（如骁龙 660），认证元数据必须显式标注不支持 T3 microVM，不得静默跳过。

## 八、重议触发器与开放问题

### 8.1 重议触发器（均为可观测事件，非意愿）

在册三条（Q4 裁定，架构决策.md:353）：

1. 首 OEM 要求第三方测评背书。
2. 冻结件维护成本超 CI 预算。
3. 门禁向 berry-assemble 迁移期出现执法空窗。

本稿新增两条（待 ADR 窗口确认）：

4. 首个冻结件发布时覆盖率报表显示 Tier 2 面零覆盖且 #83 未落册 → Tier 政策空转听证
   （12 号 §2.4 压力测试：最早暴露点 = #84 落库后首个冻结件发布，:79）。
5. BCTS harness 面（Tier 2 起）自身遭遇跨版本兼容破坏 → 测试专用 API 面
   （compat_test 档）单独立法提前（07 号 §6-10，:325）。

### 8.2 开放问题（不替拍板）

1. **冻结工件分发形态**：进仓（本稿设计值）vs 独立托管；OEM 自测执行环境（QEMU virt
   基线）由谁定义、真机面何时进门禁（07 号 §7-1 残余）。
2. **认证运营面**：谁审、审多久、申诉流程（07 号 §8-5 自认缺；Windows 五工作日是
   唯一锚点，未经一手核验费率）。
3. **商业模式条款**：商标授权关系与认证运营主体（04 号 §4.5-5；Q4 边界外）。
4. **测试专用 API 面**：BCTS harness 协议（启动被测服务/注入通道/收集断言）自身的
   兼容承诺单独立档（07 号 §6-10）——v0 无此面，Tier 2 起需要。
5. **新 L0 号准入挂钩**：§3.3-3 设计值是否升格为词表预算执法（07 号 §7-4）。
6. **Tier 2/3 数值下限的落数时点**：依赖 #83 槽位合同与 V14 清单（架构决策.md:331）。
7. **跟版 N 值**：首个 minor 发版节奏确立后、首份 OEM 合同签署前必裁（Q12 已裁公式，
   数值归治理文档）。

## 修订记录

- v1.1（2026-12-09 现状刷新与多形态条件化套件增补）：
  - 清理全文手抄的过期 L0 syscall 静态计数，统一改指 `tools/abi.toml` `[meta]` 单源；
  - 刷新 `tools/bctsrun` Rust 迁移换轨现状与 `tools/bcts/frozen/bcts-t2@0..1.toml` Tier 2 冻结件现状，收拢头部超长滚动流水；
  - 新增 §七「按形态条件化套件与跨形态回归（对接 ADR #112）」（Tier 1 拆分为 Core 无头可执行必过集 + 条件化能力包，协同 Tier 2 槽位 / HAL 桥 conformance 与跨形态双对照回归），并同步更新 §5.1 认证元数据 schema，绑定「产品 × 板型号与修订 × 平台版本 × 固件摘要 × `release.lock.toml` 摘要」及四级可报告支持状态，重申严禁虚拟输入伪造通过；原 §七顺延 §八。
- v1.1（2026-11-11）：① 示例口径统一 u32 整数形——§4.1 冻结件示例 `platform_revision`
  "1.0"→0、§5.1 认证元数据示例同改 ＋ `bcts_artifact` 对齐 `bcts@0.toml`、§4.1 字段纪律
  补口径句（V9 同源词表：PR≡平台 level、u32 域 [0,4294967295]——`tools/mkimage.py`
  与 `tools/bcts-run.sh` parse_frozen 双侧同口径；21 号 P2-7 点名、26 号 §6-④ 遗留清账）；
  ② 状态行/§4.3 尾注/文末边界随 v0 载体已落翻实（25 号 P2 级滞后项清）＋ 来源索引
  SDK-2 引用随彼稿升版翻 v1.1；③ 头注关联 26 号终裁收口；④ Tier 1 冻结态全量回放补证
  （26 号 §6-③）：**本机未终证（如实记）**——`BCTS_FROZEN=tools/bcts/frozen/bcts@0.toml
  CARGO_TARGET_DIR=/tmp/target-bcts bash tools/bcts-run.sh` 于 2026-11-11 02:24:56 起跑
  （前置 `just build` 绿），host 门禁 abi-check 先行 PASS、八跑全相复跑进行中至 1800s
  任务上限到点截停（02:55，TCG wall-clock 限——26 号 §6-③「本机 TCG wall-clock 限未终证」
  同判），快机/CI 补证在案。文件名/抬头同步
  升版；`docs/索引.md` 行与 `docs/架构决策.md` 旧名引用由同笔 `d8c539bb8` 同批收口
  （2026-11-25 核，原「待收口」注清）；唯 `tools/bcts/frozen/bcts@0.toml` 头注仍写 v1.0 旧名
  ——该冻结件 `5d02c1ba9` 晚于收口笔入库，属漏网非「同批」，冻结件面归 owner/tools lane。
  ⑤（2026-11-25 轻追记，不升版）`docs/架构决策.md` 行号锚 12 处随迁现值——立稿时锚按 `d90f91701`（#82 落库笔）
  快照写入，其后该件经 #83/#84 落册、`d8c539bb8` 升版、`6e1697170`、GUI 线并入（`9a704c758f` 并集解）与 #77 节
  插入整体下移（ADR #42 行 :51→:55、附录二 Q4 :275→:353），正文 12 锚全部指向异行（如 `:275` 现为 #77
  快道裁定段、`:253` 现为 #70 节论证行）；按语义目标（Q/V/ADR 行号）逐处重核改现值，来源索引保留采集时点
  值并补现值注。
- v1.0（2026-11-10）：首版（ADR #84 落册窗立法稿）。

## 来源索引

### 仓库内（相对路径 + 行号，2026-11-10 采集时点）

- `docs/架构决策.md`——#84 头注预留 :3；附录一登记表 V6/V9/V13/V14 :245/:248/:252/:253；
  附录二 Q4 :275/Q5 :276/Q8 :279/Q10 :281/Q12 :283；五道闸 :297；三件套硬闸 :300。
  （2026-11-25 核：该件经 GUI 线并入与 #77 节插入后整体下移，本行保留采集时点值；现值 = 附录一 V6/V9/V13/V14
  :323/:326/:330/:331、附录二 Q4 :353/Q5 :354/Q8 :357/Q10 :359/Q12 :361、五道闸 :375、三件套硬闸 :378；
  正文引用已随改现值。）
- `research/厂商定制化深研/07-…ABI版本测试认证.md`——§1.5 CTS/CTF :85-115；
  §6 建议清单 12 条 :312-327（6-1 :316/6-2 :317/6-4 :319/6-5 :320/6-7 :322/6-10 :325/
  6-11 :326/6-12 :327）；§7 开放问题 :331-342；§8.1 空集自警 :348。
- `research/厂商定制化深研/12-…十三问终审与拍板语句草案.md`——Q4 证据复核/补裁 :70-79
  （裁定语句 :77）；Q10 改判 :137-146（裁定语句 :144）；§3.3 Q4→Q8 锁死 :199；§5-1 :235。
- `research/厂商定制化深研/04-…架构提案.md`——§4.1 :191-198；§4.2 分级表 :200-208；
  §4.3 能力基线十条 :210-223；§4.5 认证门槛 :238-244。
- `research/厂商定制化深研/11-…对抗审计.md`——五道闸 :171；V13 审计 :139-142。
- `research/厂商定制化深研/14-终裁执行档.md`——A3 三件套硬闸 :19。
- `research/厂商定制化深研/08-…槽位合同与组装工具链机制设计.md`——四件套 §1；
  conformance 进 BCTS L1（§1 表④；:35/:62/:100）。
- `docs/API治理章程-v1.0.md`——§一 L0–L4 分级 :10-16。
- `docs/SDK-2-双轨与演化纪律设计-v1.1.md`——§四 abi 冻结快照（采集时点行号 :47-56，
  v1.1 现锚 §四 :54；经 07 号来源索引采集）。
- `docs/规则/07-测试与冒烟.md`——标记单源 :11；相构成表 :20-24；独立关卡 :27。
- `docs/应用规范-v1.0.md`——装载谓词现役定义 :382。
- `tools/markers.sh`——MARKERS 32 / ROOTFS_MARKERS 54 / RX_MARKERS 2（2026-11-10
  机器实测数组长度）；尾部非空守卫。（现值 32/56/3——bcts@1/@2 两轮滚新，#355。）
- `justfile`（只读）——abi-check :930-931；smoke :935-936；test-host :564；
  smoke-smp :985；smoke-image :994。
- `AGENTS.md`——G0–G5 定位 :14/:24；「BCTS 只测承诺面」:26；维护合同 :64/:71-72。

### 外部一手（经 07/12 号来源索引转引，URL 为彼处采集）

- Fuchsia CTF freeze/thaw：https://fuchsia.googlesource.com/fuchsia/+/refs/heads/main/docs/development/testing/ctf/compatibility_testing.md
- Fuchsia RFC-0015（CTS 设计要求/cts_ 规则）：https://fuchsia.dev/fuchsia-src/contribute/governance/rfcs/0015_cts
- Fuchsia RFC-0141（coverage 定义/Tier 政策/两法则）：https://fuchsia.dev/fuchsia-src/contribute/governance/rfcs/0141_cts_process
- Android CTS（免费自测/工具开源——「谁跑」补裁参照）：https://source.android.com/docs/compatibility/cts
- Windows 硬件提交（认证元数据字段先例——Q10 披露位载体依据）：
  https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/hardware-submission-create
- HLK Step 8 submission package（hlkx/EV 签——留痕同构）：https://learn.microsoft.com/en-us/windows-hardware/test/hlk/getstarted/step-8-create-a-submission-package

> **本稿边界**：只设计 BCTS 机制面；§2.5/§3.3-3/§4.1 分发形态为设计值（标注在文），
> 数值终裁随治理窗口（ADR #84 机制面已立法）。v0 载体已落（2026-11-11：runner ＋
> 首冻件 ＋ just 配方，命令速览登记同窗）。`docs/索引.md` 行与 `docs/架构决策.md`
> 旧名引用原注「归主会话收口同步」，实由同笔 `d8c539bb8`（2026-11-11）一并改指 v1.1
> （2026-11-25 核，与修订记录 v1.1 条同口径）；唯 `tools/bcts/frozen/bcts@N.toml` 头注族
> （N = 0..6，`:2` 行）仍写 v1.0 旧名——冻结件「发布后只读」（§2.1），随下次签发更替，
> 归 owner/tools lane。
