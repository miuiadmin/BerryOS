#!/usr/bin/env bash
# export_vm_images.sh —— 原盘本地格式转换（raw → vmdk/vdi/qcow2）
#
# 所有原盘（含 x86_64 和架构未知的盘）均导出三种容器：
#   <name>.vmdk   单文件 monolithicSparse
#   <name>.vdi    动态映像
#   <name>.qcow2  压缩映像
# 仅已识别的 ARM64 原盘附加以下参考件：
#   <name>.vmx       EFI + NVMe + 串口配置，引用原 <name>.vmdk
#   <name>-ovf.vmdk  单独从 raw 转出的 streamOptimized 伴随盘
#   <name>.ovf       OVF 1.0 模板，只引用同目录的伴随盘
#   <name>.mf        OVF 与伴随盘的 SHA1 清单
# 每组另写 <name>-vm-SHA256SUMS.txt，覆盖该组所有导出件。
#
# 逐盘核验格式、容量、VMDK 子类型及与 raw 的内容一致性；模板仅核声明。
# 本地导出件不是发行附件。VMware/VirtualBox 导入、启动与交互均 NOT_PROVEN。
# --selftest 仅用合成小盘，零网络、零真实镜像。
#
# 用法：tools/export_vm_images.sh <源镜像> <输出目录> [名称]
#       tools/export_vm_images.sh --selftest
set -euo pipefail

SELF=$(cd "$(dirname "$0")" && pwd)/$(basename "$0")

# qemu-img 统一解析：PATH 优先；缺席时按常见安装前缀回退（GitHub 托管
# runner 的 brew 前缀 /opt/homebrew / /usr/local 等），命中即修补 PATH——
# 后续全部调用（convert/info/check/compare）不改写形态。
if ! command -v qemu-img >/dev/null 2>&1; then
  for _dir in /home/linuxbrew/.linuxbrew/bin /opt/homebrew/bin /usr/local/bin /usr/bin; do
    if [ -x "$_dir/qemu-img" ]; then
      PATH="$_dir:$PATH"; export PATH
      break
    fi
  done
fi
unset _dir

# ---------- 磁盘格式与内容核验 ----------
check_format() {
  local src=$1 f=$2 want=$3 want_bytes=$4 subtype=${5:-} magic
  [ -f "$f" ] || { echo "export: FAIL——缺文件 $f" >&2; return 1; }
  qemu-img info --output=json "$f" | python3 -c '
import json, sys
path, fmt, size, subtype = sys.argv[1:]
info = json.load(sys.stdin)
if (info["format"], info["virtual-size"]) != (fmt, int(size)):
    sys.exit(f"export: FAIL——{path} 格式或虚拟容量不符，期望 {fmt} {size}")
if fmt == "vmdk":
    actual = info.get("format-specific", {}).get("data", {}).get("create-type")
    if actual != subtype:
        sys.exit(f"export: FAIL——{path} create-type={actual}，期望 {subtype}")
' "$f" "$want" "$want_bytes" "$subtype" || return 1
  qemu-img check -q "$f" || { echo "export: FAIL——qemu-img check $f 未过" >&2; return 1; }
  magic=$(head -c4 "$f") || return 1
  case "$want" in
    vmdk) [[ $magic == KDMV ]] || { echo "export: FAIL——$f 缺 VMDK 魔数" >&2; return 1; } ;;
    vdi)  [[ $magic == '<<< ' ]] || { echo "export: FAIL——$f 缺 VDI 魔数" >&2; return 1; } ;;
    qcow2) [[ $magic == QFI* ]] || { echo "export: FAIL——$f 缺 qcow2 魔数" >&2; return 1; } ;;
  esac
  qemu-img compare -q -f raw -F "$want" "$src" "$f" || { echo "export: FAIL——$f 与原盘比较未过" >&2; return 1; }
  echo "export: ${f}（${want}${subtype:+/$subtype}，$want_bytes 字节虚拟容量）PASS"
}

# ---------- VM 模板 ----------
emit_vmx() {
  # $1 vmx 路径 $2 磁盘文件名 $3 串口日志名 $4 显示名
  cat > "$1" <<EOF
.encoding = "UTF-8"
# BerryOS ARM64 参考模板（EFI + NVMe + 串口落文件）。
# 磁盘文件和串口日志路径相对本目录；VMware 导入与启动 NOT_PROVEN。
displayName = "$4"
firmware = "efi"
guestOS = "arm-other-64"
memsize = "256"
numvcpus = "1"
nvme0.present = "TRUE"
nvme0:0.present = "TRUE"
nvme0:0.fileName = "$2"
serial0.present = "TRUE"
serial0.fileType = "file"
serial0.fileName = "$3"
serial0.tryNoRxLoss = "FALSE"
usb.present = "TRUE"
EOF
}

emit_ovf() {
  # ovf:size 是伴随盘文件长度，ovf:capacity 是原盘虚拟容量，单位均为字节。
  local ovf=$1 name=$2 vmdk_path=$3 cap=$4 file_bytes disk
  disk=${vmdk_path##*/}
  file_bytes=$(wc -c < "$vmdk_path" | tr -d '[:space:]')
  cat > "$ovf" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!-- BerryOS ARM64 OVF 1.0 参考模板；VirtualBox 导入与启动 NOT_PROVEN。 -->
<Envelope xmlns="http://schemas.dmtf.org/ovf/envelope/1" xmlns:ovf="http://schemas.dmtf.org/ovf/envelope/1" xmlns:vssd="http://schemas.dmtf.org/ovf/envelope/1/common" xmlns:rasd="http://schemas.dmtf.org/ovf/envelope/1/resource">
  <References>
    <File ovf:href="$disk" ovf:id="file1" ovf:size="$file_bytes"/>
  </References>
  <DiskSection>
    <Info>Virtual disk information</Info>
    <Disk ovf:diskId="vmdisk1" ovf:capacity="$cap" ovf:fileRef="file1" ovf:format="http://www.vmware.com/interfaces/specifications/vmdk.html#streamOptimized"/>
  </DiskSection>
  <VirtualSystem ovf:id="$name">
    <Info>A BerryOS virtual system</Info>
    <Product>BerryOS</Product>
    <OperatingSystemSection ovf:id="101">
      <Info>The operating system installed in the virtual machine (ARM64, EFI)</Info>
      <Description>BerryOS ARM64</Description>
    </OperatingSystemSection>
    <VirtualHardwareSection>
      <Info>Virtual hardware requirements (EFI firmware, one virtual CPU, 256 MiB memory, serial port)</Info>
      <System>
        <vssd:ElementName>Virtual Hardware Family</vssd:ElementName>
        <vssd:InstanceID>0</vssd:InstanceID>
        <vssd:VirtualSystemType>vmx-21:arm</vssd:VirtualSystemType>
      </System>
      <Item>
        <rasd:ElementName>Virtual Machine</rasd:ElementName>
        <rasd:InstanceID>1</rasd:InstanceID>
        <rasd:ResourceType>1</rasd:ResourceType>
        <rasd:VirtualQuantity>1</rasd:VirtualQuantity>
      </Item>
      <Item>
        <rasd:ElementName>Memory</rasd:ElementName>
        <rasd:InstanceID>2</rasd:InstanceID>
        <rasd:ResourceType>4</rasd:ResourceType>
        <rasd:AllocationUnits>byte * 2^20</rasd:AllocationUnits>
        <rasd:VirtualQuantity>256</rasd:VirtualQuantity>
      </Item>
      <Item>
        <rasd:ElementName>SATA Controller</rasd:ElementName>
        <rasd:InstanceID>3</rasd:InstanceID>
        <rasd:ResourceType>21</rasd:ResourceType>
        <rasd:Address>0</rasd:Address>
      </Item>
      <Item>
        <rasd:ElementName>Disk</rasd:ElementName>
        <rasd:InstanceID>4</rasd:InstanceID>
        <rasd:ResourceType>17</rasd:ResourceType>
        <rasd:HostResource>ovf:/disk/vmdisk1</rasd:HostResource>
        <rasd:Parent>3</rasd:Parent>
      </Item>
      <Item>
        <rasd:ElementName>Serial Port</rasd:ElementName>
        <rasd:InstanceID>5</rasd:InstanceID>
        <rasd:ResourceType>2</rasd:ResourceType>
      </Item>
    </VirtualHardwareSection>
  </VirtualSystem>
</Envelope>
EOF
  # OVF 1.0 清单仅列同目录的描述文件和伴随盘，不写入暂存路径。
  {
    printf 'SHA1(%s)= %s\n' "${ovf##*/}" "$(shasum -a 1 < "$ovf" | cut -d' ' -f1)"
    printf 'SHA1(%s)= %s\n' "$disk" "$(shasum -a 1 < "$vmdk_path" | cut -d' ' -f1)"
  } > "${ovf%.ovf}.mf"
}

check_templates() {
  python3 - "$1" "$2" "$3" <<'PYX'
import hashlib, sys, xml.etree.ElementTree as ET
from pathlib import Path

out, name, capacity = sys.argv[1:]
out = Path(out)
vmx, ovf, disk = (out / (name + suffix) for suffix in ('.vmx', '.ovf', '-ovf.vmdk'))

def require(ok, what):
    if not ok:
        sys.exit(f'export: FAIL——{what} 不符')

keys = dict(line.split(' = ', 1) for line in vmx.read_text(encoding='utf-8').splitlines()
            if ' = ' in line and not line.startswith('#'))
for key, want in [('firmware', 'efi'), ('nvme0:0.present', 'TRUE'),
                  ('nvme0:0.fileName', name + '.vmdk'), ('serial0.fileType', 'file')]:
    require(keys.get(key) == f'"{want}"', 'VMX ' + key)

root = ET.parse(ovf).getroot()
ns = {'o': 'http://schemas.dmtf.org/ovf/envelope/1'}
ns.update(r=ns['o'] + '/resource', v=ns['o'] + '/common')
attr = '{' + ns['o'] + '}'
files = root.findall('o:References/o:File', ns)
disks = root.findall('o:DiskSection/o:Disk', ns)
require(len(files) == len(disks) == 1, 'OVF File/Disk')
ref, desc = files[0], disks[0]
require(ref.get(attr + 'href') == disk.name, 'OVF href')
require(ref.get(attr + 'size') == str(disk.stat().st_size), 'OVF size')
require(ref.get(attr + 'id') == desc.get(attr + 'fileRef') == 'file1', 'OVF fileRef')
require(desc.get(attr + 'capacity') == capacity and
        desc.get(attr + 'capacityAllocationUnits', 'byte') == 'byte', 'OVF capacity')
require(desc.get(attr + 'format') == 'http://www.vmware.com/interfaces/specifications/vmdk.html#streamOptimized', 'OVF format')
hosts = root.findall('o:VirtualSystem/o:VirtualHardwareSection/o:Item/r:HostResource', ns)
require(desc.get(attr + 'diskId') == 'vmdisk1' and
        [h.text for h in hosts] == ['ovf:/disk/vmdisk1'], 'OVF HostResource')
require(root.findtext('.//v:VirtualSystemType', namespaces=ns) == 'vmx-21:arm', 'OVF ARM64')

def sha1(path):
    digest = hashlib.sha1()
    with path.open('rb') as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b''):
            digest.update(chunk)
    return digest.hexdigest()

manifest = ''.join(f'SHA1({p.name})= {sha1(p)}\n' for p in (ovf, disk))
require(ovf.with_suffix('.mf').read_bytes() == manifest.encode('ascii'), 'OVF .mf')
PYX
}

emit_templates() {
  local out=$1 name=$2 bytes=$3
  emit_vmx "$out/$name.vmx" "$name.vmdk" "$name-serial.log" "BerryOS ($name)"
  emit_ovf "$out/$name.ovf" "$name" "$out/$name-ovf.vmdk" "$bytes"
  check_templates "$out" "$name" "$bytes"
}

# ---------- 主导出流程 ----------
do_export() {
  local src=$1 out=$2 name=$3 arch=$4
  [ -f "$src" ] || { echo "export: FAIL——源镜像不存在：${src}" >&2; return 1; }
  mkdir -p "$out"
  local bytes vmdk vdi qcow2 ovf_disk
  local -a files=("$name.vmdk" "$name.vdi" "$name.qcow2")
  bytes=$(wc -c < "$src" | tr -d '[:space:]')
  vmdk="$out/$name.vmdk"; vdi="$out/$name.vdi"; qcow2="$out/$name.qcow2"
  echo "==== 多平台镜像导出（${src}，$bytes 字节 → ${out}）===="
  qemu-img convert -f raw -O vmdk -o subformat=monolithicSparse "$src" "$vmdk"
  check_format "$src" "$vmdk" vmdk "$bytes" monolithicSparse
  qemu-img convert -f raw -O vdi "$src" "$vdi"
  check_format "$src" "$vdi" vdi "$bytes"
  qemu-img convert -f raw -O qcow2 -c "$src" "$qcow2"
  check_format "$src" "$qcow2" qcow2 "$bytes"
  if [ "$arch" = arm64 ]; then
    # OVF 声明 streamOptimized，VMX 继续引用原 monolithicSparse 盘。
    ovf_disk="$out/$name-ovf.vmdk"
    qemu-img convert -f raw -O vmdk -o subformat=streamOptimized "$src" "$ovf_disk"
    check_format "$src" "$ovf_disk" vmdk "$bytes" streamOptimized
    emit_templates "$out" "$name" "$bytes"
    files+=("$name-ovf.vmdk" "$name.vmx" "$name.ovf" "$name.mf")
    echo 'export: ARM64 VMX/OVF 声明与清单 PASS；VMware/VirtualBox 导入及启动 NOT_PROVEN'
  fi
  (cd "$out" && shasum -a 256 "${files[@]}" > "$name-vm-SHA256SUMS.txt")
}

# 先检查整组目标名，再逐件硬链接；已有伴随盘时也不得发布半套文件。
publish_export() {
  local scratch=$1 out=$2 f target
  for f in "$scratch"/*; do
    target="$out/${f##*/}"
    if [[ -e $target || -L $target ]]; then
      echo "export: refusing to replace $target; choose another output directory" >&2
      return 1
    fi
  done
  for f in "$scratch"/*; do ln "$f" "$out/${f##*/}" || return 1; done
}

# ---------- 自检（零网络、合成小盘端到端） ----------
expect_failure() {
  local reason=$1 msg
  shift
  if msg=$("$@" 2>&1) || [[ $msg != *"$reason"* ]]; then
    echo "export selftest: FAIL——期望因 $reason 失败，实得：$msg" >&2
    exit 1
  fi
}

selftest() {
  local bin arch disk bytes=$((1024 * 1024))
  for bin in python3 shasum; do
    command -v "$bin" >/dev/null 2>&1 || {
      echo "export selftest: FAIL——环境缺 ${bin}（诊断：PATH=${PATH}）" >&2
      exit 1
    }
  done
  SELF_T=$(mktemp -d "${TMPDIR:-/tmp}/berryos-export-selftest.XXXXXX")
  trap 'rm -rf -- "${SELF_T:?}"' EXIT
  local src="$SELF_T/src.img" arm="$SELF_T/arm64" dest="$SELF_T/existing"
  if command -v qemu-img >/dev/null 2>&1; then
    # 复用一张 1 MiB 合成盘，显式传入架构以测试识别后的导出分支。
    python3 - "$src" "$bytes" <<'PYM'
import sys
data = bytearray(int(sys.argv[2]))
data[510:512] = b'\x55\xaa'
data[4096:4100] = b'BRYS'
data[-4:] = b'END!'
with open(sys.argv[1], 'wb') as f:
    f.write(data)
PYM
    for arch in arm64 x86_64 unknown; do
      do_export "$src" "$SELF_T/$arch" disk "$arch"
    done
    # 四盘逐件转回同一临时文件，避免堆积 raw 副本。
    for disk in disk.vmdk disk.vdi disk.qcow2 disk-ovf.vmdk; do
      qemu-img convert -O raw "$arm/$disk" "$SELF_T/back.raw"
      cmp "$src" "$SELF_T/back.raw"
    done
    expect_failure 'create-type' check_format "$src" "$arm/disk.vmdk" vmdk "$bytes" streamOptimized
    python3 - "$SELF_T" <<'PYM'
import hashlib, sys
from pathlib import Path

root = Path(sys.argv[1])
for arch in ('arm64', 'x86_64', 'unknown'):
    out = root / arch
    names = {'disk.vmdk', 'disk.vdi', 'disk.qcow2'}
    if arch == 'arm64':
        names.update(('disk-ovf.vmdk', 'disk.vmx', 'disk.ovf', 'disk.mf'))
    sums = out / 'disk-vm-SHA256SUMS.txt'
    if {p.name for p in out.iterdir()} != names | {sums.name}:
        sys.exit(f'export selftest: FAIL——{arch} 导出件集合不符')
    expected = [f'{hashlib.sha256((out / n).read_bytes()).hexdigest()}  {n}' for n in names]
    if sorted(sums.read_text(encoding='ascii').splitlines()) != sorted(expected):
        sys.exit(f'export selftest: FAIL——{arch} SHA256 清单不符')
    print(f'export selftest: {arch} 导出集合及摘要 PASS')
PYM
  else
    echo 'export selftest: SKIP——缺 qemu-img，跳过 ARM64/x86_64/unknown 转换、格式与内容断言；仅测模板和防覆盖' >&2
    mkdir "$arm"
    printf 'VMX stub' > "$arm/disk.vmdk"
    printf 'OVF stub' > "$arm/disk-ovf.vmdk"
    emit_templates "$arm" disk "$bytes"
  fi
  mkdir "$dest"
  printf 'keep' > "$dest/disk-ovf.vmdk"
  expect_failure "refusing to replace $dest/disk-ovf.vmdk" publish_export "$arm" "$dest"
  expect_failure 'OVF capacity' check_templates "$arm" disk "$((bytes + 512))"
  printf 'extra\n' >> "$arm/disk.mf"
  expect_failure 'OVF .mf' check_templates "$arm" disk "$bytes"
  # 用 VMX 盘重发 XML 和匹配的 .mf，确保错引由 href 校验抓住。
  emit_ovf "$arm/disk.ovf" disk "$arm/disk.vmdk" "$bytes"
  expect_failure 'OVF href' check_templates "$arm" disk "$bytes"
  python3 - "$SELF_T" "$dest" <<'PYM'
import sys
from pathlib import Path
root, dest = map(Path, sys.argv[1:])
original = dest / 'disk-ovf.vmdk'
if list(dest.iterdir()) != [original] or original.read_bytes() != b'keep':
    sys.exit('export selftest: FAIL——覆盖已有伴随盘或留下部分导出件')
size = sum(p.stat().st_size for p in root.rglob('*') if p.is_file())
if size >= 20 * 1024 * 1024:
    sys.exit(f'export selftest: FAIL——夹具超限 {size} B')
print(f'export selftest: PASS（错误引用、容量不符、坏 .mf、拒绝覆盖；夹具共 {size} B < 20 MiB）')
PYM
}

case "${1:-}" in
  --selftest) selftest ;;
  *)
    [ $# -ge 2 ] && [ $# -le 3 ] || { echo "用法: $0 <源镜像> <输出目录> [名称]（或 --selftest）" >&2; exit 2; }
    case "$1" in
      desktop) src=out/gpt/berryos.img ;;
      core) src=out/gpt/berryos-shell.img ;;
      core-preview) src=out/berryos-x86_64-shell-preview.img ;;
      core-x86_64) src=out/products/x86-headless/berryos-x86-headless.img ;;
      diagnostics) src=out/berrydump-x86_64.img ;;
      *) src=$1 ;;
    esac
    case "$src" in -*) src="./$src" ;; esac
    identity=$(python3 -B "$(dirname "$SELF")/local_editions.py" --identify "$src")
    read -r stem arch <<< "$identity"
    name=${3:-$stem}
    [[ $name =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]] || { echo 'export: invalid output name' >&2; exit 2; }
    mkdir -p -- "$2"
    out=$(cd -- "$2" && pwd -P)
    scratch=$(mktemp -d "$out/.export.XXXXXXXX")
    trap 'rm -rf -- "$scratch"' EXIT
    do_export "$src" "$scratch" "$name" "$arch"
    publish_export "$scratch" "$out"
    echo "export: 全部完成——$out/$name-vm-SHA256SUMS.txt"
    ;;
esac
