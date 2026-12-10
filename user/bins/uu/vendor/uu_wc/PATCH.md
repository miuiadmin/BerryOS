# 本地补丁（BerryOS）

上游：`uu_wc` 0.12.0（crates.io，MIT；清单与源码逐字取自发布包，`Cargo.toml` 是 cargo 规范化后的那一份，
原始清单留作 `Cargo.toml.upstream-orig`）。经 `user/bins/uu/Cargo.toml` 的 `[patch.crates-io]` 接入。

## 补丁一：`src/count_fast.rs`——`wc -c` 在页整倍尺寸的规则文件上少计

`count_bytes_fast` 对规则文件走快径：`fstat` 取尺寸；尺寸是页尺寸整倍时（防 `/proc`、`/sys`
一类伪文件系统的虚报）先 `seek` 到「尺寸减去对 `st_blksize + 1` 取余」，记下这个偏移作为已计
字节数，再读余量。在 Linux 目标上它接着试 `splice`：`count_bytes_using_splice` 的 `Err(n)` 语义是
「`splice` 自己搬了 `n` 字节后失败」，`Ok` 臂用的是加（`byte_count + n`），`Err` 臂却写成了赋值
（`byte_count = n`）。本机没有 `/dev/null`，`splice` 路一进门就失败并带 0 回来，把 `seek` 记下的
偏移清掉，随后的读循环只数到余量：

- 4096 字节的文件报 505（`4096 − 4096 % 513` = 3591 被清零，只剩 505）；
- 614400 字节的文件报 339、1048576 字节的文件报 4（2026-12-03 大文件刀实测）。

修法：`Err(n) => byte_count += n`（与 `Ok` 臂同一口径）。`wc -l` / `wc -w` 一类不走快径的计数一直是对的。

升级上游时先看这一处是否已改：已改就删掉本目录与 `[patch.crates-io]`；没改就把这段补丁带过去。
