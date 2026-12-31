### 方向 4.18a / 5 / 12 无头 Shell 的只读桌面层状态（2026-12-31）

决策：在支持已签名桌面层的 x86 无头产品上，先把磁盘状态、写入授权、运行状态分开。`desktop status [--json]` 不要求调试礼物，不授予写入权，不启动图形服务。`clean` 只来自完整的基线盘；`staged` 只来自已验签的收件箱；`installed` 还须核对已发布命名空间和匹配的安装账本。混合、残缺、签名错误、脏空闲区与读错误都返回非零，不能推断未安装。每次查询重新读取，不缓存上次成功。

统一 `desktop install [BUNDLE.BAP]`、`desktop uninstall` 与既有短横线形式，复用同一事务与内核启动授权；命令按解析后的字段精确匹配。显示写门状态不等于桌面服务运行，层文件存在也不等于获准启动。只读状态不消费生产启动授权；`start/stop`、动态装载、掉电恢复仍须独立验收。

#### 包来源与动作授权分离

旧 `.SIG` 只有 `berry-pkgtx` 固定模型声明。该声明可用于解析合同，但不证明包来源。x86 分离式层继续三件交付；`.SIG` 改为原声明、一个 LF、64 字节 Ed25519 签名。签发对象为 `BerryOS/x86-headless/desktop-env/manifest/v1` 加一个 NUL 和精确规范清单（含末尾 LF）。清单绑定整包与六件内容。校验器只从独立信任入口读取公钥，不从收件箱或包获取。旧裸声明不再当作有效签名，装配期 ARM64 模型另计。

默认调试镜像每次生成独立临时钥对，发布物只含公钥；复用既有测试签发体系时，显式提供成对的签发文件和信任公钥。二者身份必须相符，缺一直接终止。此模式不改变默认无头产品、写入准入或桌面运行授权；没有证明固件信任链或防版本回退。

#### 实机检验范围：模拟器客机，不是物理电脑

`7dacf6f426f8`，`X86_DESKTOP_LAYER=signed just image-product x86-headless`、`just verify-product-image x86-headless`、`just smoke-x86-desktop-layer /opt/homebrew/share/qemu/edk2-x86_64-code.fd /opt/homebrew/share/qemu/edk2-i386-vars.fd <新目录>`。QEMU q35/TCG + OVMF 无 VGA 共 15 靴，签名及旧对照实跑，原始系统盘和收件箱均保持原摘要。临时钥对每次不同，以下为这一次的摘要，不能当作另一构建的常量。

| 实测对象 | SHA-256 |
|---|---|
| 113 MiB 系统 raw IMG | `a523bc274afdcb510051be04da9be57d907a7fc17fb272cab63ea50a8305e0ef` |
| 独立公钥 | `15ee6fa2ca91c2209061237bd2b2cf5426f10e7fd60f6c87c7c7f9706445e98f` |
| 六件桌面包 | `965c69f5b03b15f119239b2631e154f29063ac1a0b80d80aba45c2721f69ccfd` |
| 初始收件箱 | `1b60305ca74f943088094bd70ef202bdf8577f66c447a0c8bad6c239a9b37312` |
| 客机安装后和关写门冷靴后 | `99cb0ec9ca864701b2193616cff9613f58da6685eeced3e63f05d883742af4ae` |
| 客机卸载后、再次冷靴后与干净基线 | `d3d9e90dbbfd55b6515145103c83814dcabd923a4df7b74e6cd614bb0d60eaa4` |

同一可写副本走 `staged`（关门拒写）→ `installed` → `installed`（关门只读）→ `clean` → `clean`（关门冷靴）。另七靴分别拒绝损坏包、缺清单、错声明、旧版裸声明、另一签发者、包与清单双改、损坏账本；每次 `status` 返回 `unknown`，写入退出 1，整盘不变。独立尾扇区残留在目录仅含 `HOSTPAT.TXT` 时仍拒报干净。最后两靴复验独立宿主对照和错误包，已验签但无客机安装账本的旧对照不冒充客机 `installed`。15 靴均核真实 bsh 挑战响应、完整串口对话和无 GUI 标记。`b817d1299` 的 12 靴是接入真实签名前的状态机证据，不计入此组。
