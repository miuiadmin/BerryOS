### 方向 3.6 骁龙 660 Vendor HAL / Bring-up 阶梯与多仓锁版机检（2026-12-27）

`tools/vendor_bringup.py` 联验 R11s 唯一板表、产品指纹、共享 HAL、冻结接口和五类 PIL 摘要槽。`boards/qcom-sdm660-r11s/bringup.lock.toml` 只锁本地声明；外部发行分支要求四源文件和绑定来源清单的发行锁，有阶段记录时逐项核对证据摘要。`--check`、`--self-test` 接 `just test-host`。临时合成 3 组正例和 47 个拒例通过，覆盖独立版本、来源重封、错板、重复 HAL、接口与固件错绑、缺件、越级和模拟包冒充；不落仓发行锁或硬件记录。SDM660、DTB、HAL、驱动与 devmgr 宿主库测试 90 项通过。

现有 R11s 仍为 `L1_ASSEMBLABLE`，厂商桥与 PIL 实物均 `inventory=0`、ADSP 仍占位。未提供实际发行输入或 Git 镜像，实物发行与提交核验 `NOT_RUN`；离线工具不连接设备，Stage 0–5、运行期隔离和来源独立性 `NOT_PROVEN`。未改 ARM64 运行时，QEMU `NOT_RUN`，仿真不替代实机。
