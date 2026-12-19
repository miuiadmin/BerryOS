#!/usr/bin/env bash
# Only for this branch's ephemeral, separate GitHub-hosted Ubuntu job.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${BERRY_RUNNER_TYPE:-} == github-hosted ]]
[[ ${GITHUB_REPOSITORY:-} == miuiadmin/BerryOS && ${GITHUB_REF:-} == refs/heads/ci/vbox-win-165d780ed ]]
[[ $(uname -m) == x86_64 && $(lsb_release -rs) == 24.04 ]]
cd "$(dirname "$0")"
export LC_ALL=C
uname -srml
lscpu | awk '/^(Architecture|Virtualization|Hypervisor vendor|Vendor ID):/ {print}'
file=$(python3 -B -c 'import direct; print(direct.PACKAGE)')
sha=$(python3 -B -c 'import direct; print(direct.SHA256)')
deb="${RUNNER_TEMP:?}/$file"
curl -fsSL --retry 2 --max-time 180 "https://download.virtualbox.org/virtualbox/7.2.24/$file" -o "$deb"
printf '%s  %s\n' "$sha" "$deb" | sha256sum -c -
packages=(build-essential perl)
if [[ ! -d /lib/modules/$(uname -r)/build ]]; then
  packages+=("linux-headers-$(uname -r)")
fi
sudo apt-get update -qq
sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "${packages[@]}"
sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "$deb"
if [[ ! -c /dev/vboxdrv ]]; then
  sudo /sbin/vboxconfig
fi
test -c /dev/vboxdrv
test -x /usr/lib/virtualbox/VBoxManage
/usr/lib/virtualbox/VBoxManage --version
