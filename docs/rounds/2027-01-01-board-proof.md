### 方向 3（2027-01-01）

## R11s PIL 工件路径证据修补

### 缺口

`tools/check-pil-firmware.py` 原先只把载荷文件本身的符号链接判为错误，`fw/` 根目录或
`fw/<subsystem>/` 下级目录的符号链接可能让盘点漏掉已声明的文件。修前一次性夹具把
`fw/adsp/` 换成指向包外目录的链接，并保留 `venus` 载荷时，`audit()` 返回
`errors=[]`、`count=1`；因此一份带 adsp 声明但实际 adsp 路径脱离包根/锁定盘点的包可被
静态门放行。这个反例只涉及宿主文件布局，不代表任何 R11s 实物或 PIL 运行结果。

### 修补

- 盘点前拒绝 `fw` 根及其任一下级目录的符号链接，并让文件遍历不跟随目录链接。
- 对每个候选载荷逐段检查路径组件，拒绝穿过符号链接的实际路径。
- 在现有 PIL 自测中加入“锁内遗漏 adsp、包内以 symlink 隐藏 adsp”变异；不改发行锁、板表或
  R11s 支持等级。

### 宿主复验

以下均为 `python3 -B` 轻量测试，夹具位于脚本创建的一次性目录并在退出时清理：

```text
pil-firmware: self-test PASS（11 legs; synthetic positive + mutations）
vendor-bringup: static=PASS synthetic=3 mutations_rejected=49 hardware=NOT_PROVEN
board-evidence: PASS（合成夹具，55 变异全拒，hardware=NOT_PROVEN）
```

另以独立一次性夹具分别替换 `fw/` 根目录和 `fw/adsp/` 目录为包外 symlink；两者均返回
符号链接错误，且不会收录外部文件。未运行 `cargo`、下载、QEMU、真机、厂商库或镜像构建。

### 证据边界

本记录只证明宿主静态路径门和合成变异；不证明固件来源真实性、签名、防回滚、PAS/SCM、
协处理器启动、DMA/SMMU 隔离、R11s 冷启动或任何 Stage 0–5 实机能力。`hardware` 仍为
`NOT_PROVEN`，R11s 仍保持 `L1_ASSEMBLABLE`。
