#!/usr/bin/env bash
# hosted-ci-setup.sh —— GitHub 托管 runner（ubuntu-24.04 与 macos-15）上的工具链
# 就位件。
#
# 公开面 CI（.github/workflows/public-ci.yml 与 release.yml）各作业共用，也是
# 「CI 的工具链是怎么装的」唯一的一份答案：
#
#   bash tools/hosted-ci-setup.sh               # QEMU >= 10 + just（macOS 另装 bash 5）
#   bash tools/hosted-ci-setup.sh --nextest     # 另装 cargo-nextest（just test-host 用）
#   bash tools/hosted-ci-setup.sh --cargo-deny  # 另装 cargo-deny（依赖策略门用）
#
# 取件 = runner 预装 Homebrew 的 bottle。Linux 托管 runner 的 brew 前缀不在
# PATH：只把按名调用的二进制接进 /usr/local/bin，前缀整体不进后续步骤的 PATH
# （python3、bash、cc 仍取系统件，与 README 的 Quick start 同一张表）；macOS
# 托管 runner 的 brew bin 本就在 PATH，不动。不是 GitHub 托管 runner（找不到那
# 份 Homebrew）即 loud 退出——本件不替别的机器装包。bash 3.2 可跑（macOS 自带）。
set -euo pipefail

FORMULAS=(qemu just)
for arg in "$@"; do
  case "${arg}" in
    --nextest) FORMULAS+=(cargo-nextest) ;;
    --cargo-deny) FORMULAS+=(cargo-deny) ;;
    *) echo "usage: $0 [--nextest] [--cargo-deny]" >&2; exit 2 ;;
  esac
done

if [ -x /home/linuxbrew/.linuxbrew/bin/brew ]; then
  OS=linux
  eval "$(/home/linuxbrew/.linuxbrew/bin/brew shellenv)"
elif command -v brew >/dev/null 2>&1; then
  OS=darwin
  # macOS：脚本族 bash5 优先（justfile 的 BASH 先试 /opt/homebrew/bin/bash）。系统
  # /bin/bash 是 3.2——set -u 下空数组展开报 unbound variable，对拍类自检当场红。
  FORMULAS+=(bash)
else
  echo "hosted-ci-setup: FAIL: 找不到 Homebrew（本件只认 GitHub 托管的 ubuntu-24.04 / macos-15 runner）" >&2
  exit 1
fi
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 HOMEBREW_NO_ENV_HINTS=1
brew install "${FORMULAS[@]}"

has() { case " ${FORMULAS[*]} " in *" $1 "*) return 0 ;; esac; return 1; }
LINKS=(qemu-system-aarch64 qemu-system-x86_64 just)
has cargo-nextest && LINKS+=(cargo-nextest)
has cargo-deny && LINKS+=(cargo-deny)
if [ "${OS}" = linux ]; then
  for b in "${LINKS[@]}"; do
    sudo ln -sfn "$(command -v "${b}")" "/usr/local/bin/${b}"
  done
fi

qemu-system-aarch64 --version | head -1
just --version
if [ "${OS}" = darwin ]; then bash --version | head -1; fi
if has cargo-nextest; then cargo nextest --version; fi
if has cargo-deny; then cargo deny --version; fi
