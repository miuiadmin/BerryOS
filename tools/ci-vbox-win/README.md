# VirtualBox 预览包（独立验收分支）

`vbox-win-probe.yml` 只在 `ci/vbox-win-165d780ed` 上触发。分支名称是历史名称，镜像来自 `fixture.SOURCE` 钉住的主线快照，验收代码来自本次运行的 `GITHUB_SHA`。这个流程只上传 Actions 产物，不创建发布或合并请求。

`bundle` 作业在同一轮双次构建、Ubuntu HM、三个 Windows 作业全部成功后运行。请下载 **BerryOS-…-VirtualBox-CI.zip**。它是直接上传的单层 ZIP，作业摘要中有下载链接和 SHA-256。产物保留 30 天，中间数据保留 3–7 天。下载可能要求登录 GitHub。

## 使用同一次运行的原始产物复验

在与运行对应的验收提交、仓库根目录下，使用 Python 3.10+ 和 GitHub CLI。`inputs` 和 `delivery` 请选择未使用的目录。

```sh
run=实际运行编号
rev=$(gh run view "$run" --json headSha --jq .headSha)
test "$(git rev-parse HEAD)" = "$rev" || exit 1
gh run download "$run" --pattern 'vbox-*' --dir inputs
python3 -I -B tools/ci-vbox-win/test_bundle.py inputs
python3 -I -B tools/ci-vbox-win/bundle.py --artifacts inputs --output delivery --run "$run" --revision "$rev"
```

`bundle.py` 只读取五个原始产物、仓库中的验收工具与许可证。它拒收缺少新来源字段的旧报告、不匹配的运行/提交/作业、重复客机、额外文件、缺帧和内容漂移。脚本会解压自己生成的 ZIP、从解压目录执行离线复核、再次打包并逐字节比较。压缩实现版本不同时，复建 ZIP 的 SHA-256 可能不同；传输整包请核对原始 CI 摘要，内容复核请运行包内的 `Verify-Results.py`。校验和用于一致性检查，并非签名。

Windows 不提供某个加速引擎时，仅将已知的启动前硬件错误记为 `UNAVAILABLE`。不会补用历史截图或把 Linux HM 计为 Windows 直连。主机专用的 `Install-Accelerated-*.cmd` 只用于比对，不随包发放；须在使用者的机器上通过 `Check-Hardware.cmd` 实测后生成。
