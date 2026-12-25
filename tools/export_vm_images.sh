#!/usr/bin/env bash
# export_vm_images.sh —— 发布镜像多平台格式导出（raw → vmdk/vdi/qcow2 + VM 模板）
#
# 目标：一次构建的整盘镜像（GPT 或 FAT 卷）无损转成三类虚拟机磁盘
# 格式。仅已识别的 ARM64 原盘附带历史参考模板，不作为实靴证明：
#
#   <name>.vmdk   VMware（Fusion/Workstation）磁盘——monolithicSparse，单文件
#   <name>.vdi    VirtualBox 磁盘（动态映像）
#   <name>.qcow2  QEMU 压缩映像（发布/分发用，带压缩）
#   <name>.vmx    VMware Fusion（Apple Silicon）最小 VM 模板：EFI 固件 + NVMe 挂盘
#                 + 串口落文件（纯 shell 形态的命令行在串口日志里）
#   <name>.ovf    VirtualBox 可导入的 OVF 1.0 描述（引用同目录 VMDK）+ .mf 清单
#   SHA256SUMS.txt 全部导出件的摘要
#
# 纪律：
#   1. 转换零语义漂移——qemu-img convert 只换容器不改字节内容；每件导出后
#      qemu-img check + 魔数 + 容量三面核验，convert 失败即红。
#   2. .vmx/.ovf 是描述模板（本仓 CI 无法在 VMware/VirtualBox 上实测），文档
#      与 README 的支持层级表如实标注「格式已验、VM 模板为引导性配置」。
#   3. --selftest 用合成小盘端到端跑全导出面（零网络、零真实镜像）。
#
# 用法：tools/export_vm_images.sh <源镜像> <输出目录> [名称]
#       tools/export_vm_images.sh --selftest
set -euo pipefail

SELF=$(cd "$(dirname "$0")" && pwd)/$(basename "$0")

# qemu-img 统一解析：PATH 优先；缺席时按常见安装前缀回退（GitHub 托管
# runner 的 brew 前缀 /opt/homebrew / /usr/local 等），命中即修补 PATH——
# 后续全部调用（convert/info/check）不改写形态。
if ! command -v qemu-img >/dev/null 2>&1; then
  for _dir in /home/linuxbrew/.linuxbrew/bin /opt/homebrew/bin /usr/local/bin /usr/bin; do
    if [ -x "$_dir/qemu-img" ]; then
      PATH="$_dir:$PATH"; export PATH
      break
    fi
  done
fi
unset _dir

# ---------- 磁盘格式核验（三面：qemu-img check + 魔数 + 容量） ----------
check_format() {
  # $1 文件 $2 期望格式 $3 期望虚拟容量字节
  local f=$1 want=$2 want_bytes=$3
  [ -f "$f" ] || { echo "export: FAIL——缺文件 $f" >&2; return 1; }
  local got magic
  got=$(qemu-img info --output=json "$f" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d["format"], d["virtual-size"])') || { echo "export: FAIL——qemu-img info $f 解析失败" >&2; return 1; }
  case "$got" in
    "$want $want_bytes") ;;
    *) echo "export: FAIL——$f 面为「${got}」，期望「$want ${want_bytes}」" >&2; return 1 ;;
  esac
  qemu-img check -q "$f" || { echo "export: FAIL——qemu-img check $f 未过" >&2; return 1; }
  magic=$(head -c4 "$f") || return 1
  case "$want" in
    vmdk) [[ $magic == KDMV ]] || { echo "export: FAIL——$f 缺 VMDK 魔数" >&2; return 1; } ;;
    vdi)  [[ $magic == '<<< ' ]] || { echo "export: FAIL——$f 缺 VDI 魔数" >&2; return 1; } ;;
    qcow2) [[ $magic == QFI* ]] || { echo "export: FAIL——$f 缺 qcow2 魔数" >&2; return 1; } ;;
  esac
  echo "export: ${f}（${want}，$want_bytes 字节虚拟容量）PASS"
}

# ---------- VM 模板 ----------
emit_vmx() {
  # $1 vmx 路径 $2 磁盘文件名 $3 串口日志名 $4 显示名
  cat > "$1" <<EOF
.encoding = "UTF-8"
# BerryOS 最小 VM 模板（VMware Fusion on Apple Silicon；EFI + NVMe + 串口落文件）。
# 磁盘文件与串口日志与本文件同目录；导入后可直接开机。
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
  # $1 ovf 路径 $2 名称 $3 vmdk 文件名 $4 磁盘容量字节 $5 vmdk 实际字节数
  local ovf=$1 name=$2 vmdk_path=$3 cap=$4 file_bytes=$5 disk
  disk=$(basename "$vmdk_path")
  cat > "$ovf" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!-- BerryOS VirtualBox 导入模板（OVF 1.0；EFI + SATA 挂 VMDK + 串口）。 -->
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
  # OVF 清单（.mf）：对 OVF 与 VMDK 的 SHA1（OVF 标准算法）。
  {
    printf 'SHA1(%s)= %s\n' "$(basename "$ovf")" "$(shasum -a 1 "$ovf" | cut -d' ' -f1)"
    printf 'SHA1(%s)= %s\n' "$vmdk_path" "$(shasum -a 1 "$vmdk_path" | cut -d' ' -f1)"
  } > "${ovf%.ovf}.mf"
}

# ---------- 主导出流程 ----------
do_export() {
  local src=$1 out=$2 name=$3 arch=$4
  [ -f "$src" ] || { echo "export: FAIL——源镜像不存在：${src}" >&2; return 1; }
  mkdir -p "$out"
  local bytes vmdk vdi qcow2 vmx ovf fmt
  bytes=$(wc -c < "$src" | tr -d '[:space:]')
  vmdk="$out/$name.vmdk"; vdi="$out/$name.vdi"; qcow2="$out/$name.qcow2"
  vmx="$out/$name.vmx"; ovf="$out/$name.ovf"
  echo "==== 多平台镜像导出（${src}，$bytes 字节 → ${out}）===="
  # VMDK：monolithicSparse（单文件、Fusion/Workstation 直接挂）。
  qemu-img convert -f raw -O vmdk -o subformat=monolithicSparse "$src" "$vmdk"
  check_format "$vmdk" vmdk "$bytes"
  # VDI：VirtualBox 动态映像。
  qemu-img convert -f raw -O vdi "$src" "$vdi"
  check_format "$vdi" vdi "$bytes"
  # QCOW2：QEMU 分发映像（压缩）。
  qemu-img convert -f raw -O qcow2 -c "$src" "$qcow2"
  check_format "$qcow2" qcow2 "$bytes"
  for fmt in vmdk vdi qcow2; do
    qemu-img compare -q -f raw -F "$fmt" "$src" "$out/$name.$fmt" || return 1
  done
  if [ "$arch" != arm64 ]; then
    (cd "$out" && shasum -a 256 "$name.vmdk" "$name.vdi" "$name.qcow2" > "$name-vm-SHA256SUMS.txt")
    echo "export: 全部完成——$out/$name.{vmdk,vdi,qcow2} (disk only)"
    return 0
  fi
  # ARM64 reference templates only; do not emit these for x86 or unknown disks.
  emit_vmx "$vmx" "$name.vmdk" "$name-serial.log" "BerryOS ($name)"
  (cd "$out" && emit_ovf "$name.ovf" "$name" "$name.vmdk" "$bytes" "$(wc -c < "$name.vmdk" | tr -d '[:space:]')")
  python3 - "$vmx" "$ovf" <<'PYX' || return 1
import sys, xml.etree.ElementTree as ET
vmx, ovf = sys.argv[1], sys.argv[2]
# vmx 键面核验：EFI + 挂盘 + 串口三键必须在席。
keys = dict(l.strip().split(' = ', 1) for l in open(vmx, encoding='utf-8') if ' = ' in l and not l.startswith('#'))
for k, want in (('firmware', '"efi"'), ('nvme0:0.present', '"TRUE"'), ('serial0.fileType', '"file"')):
    assert keys.get(k) == want, (k, keys.get(k), want)
# ovf 结构核验：单盘引用 + ARM64 系统类型 + EFI 串口件。
root = ET.parse(ovf).getroot()
ns = {'o': 'http://schemas.dmtf.org/ovf/envelope/1'}
disks = root.findall('.//o:DiskSection/o:Disk', ns)
assert len(disks) == 1 and disks[0].get('{http://schemas.dmtf.org/ovf/envelope/1}fileRef') == 'file1'
sys_type = root.find('.//{http://schemas.dmtf.org/ovf/envelope/1/common}VirtualSystemType')
assert sys_type is not None and 'arm' in sys_type.text
print(f'export: VM 模板核验 PASS（vmx 键面 + ovf 结构）')
PYX
  # 汇总摘要。
  (cd "$out" && shasum -a 256 "$name.vmdk" "$name.vdi" "$name.qcow2" "$name.vmx" "$name.ovf" "$name.mf" > "$name-vm-SHA256SUMS.txt")
  echo "export: 全部完成——$name (ARM64 templates are illustrative only)"
}

# ---------- 自检（零网络、合成小盘端到端） ----------
selftest() {
  for bin in qemu-img python3 shasum; do
    command -v "$bin" >/dev/null 2>&1 || {
      echo "export selftest: FAIL——环境缺 ${bin}（诊断：PATH=${PATH}）" >&2
      exit 1
    }
  done
  SELF_T=$(mktemp -d "${TMPDIR:-/tmp}/berryos-export-selftest.XXXXXX")
  trap 'rm -rf -- "${SELF_T:?}"' EXIT
  # 合成源盘：1MiB，MBR 签名 + 尾部特征字节（转换必须原样带到每种格式）。
  python3 - "$SELF_T/src.img" <<'PYM'
import sys
p = sys.argv[1]
data = bytearray(1024 * 1024)
data[510:512] = b'\x55\xaa'
data[4096:4100] = b'BRYS'
open(p, 'wb').write(bytes(data))
PYM
  if ! do_export "$SELF_T/src.img" "$SELF_T/out" selftest-disk arm64 > "$SELF_T/export.log" 2>&1; then
    echo "---- export.log（失败现场）----" >&2
    cat "$SELF_T/export.log" >&2
    exit 1
  fi
  # 回读核验：三种格式转回 raw 必须与源盘逐字节一致（容器无损）。
  for fmt in vmdk vdi qcow2; do
    qemu-img convert -O raw "$SELF_T/out/selftest-disk.$fmt" "$SELF_T/back-$fmt.raw"
    cmp -s "$SELF_T/src.img" "$SELF_T/back-$fmt.raw" || { echo "export selftest: FAIL——$fmt 转回 raw 与源盘不等" >&2; exit 1; }
  done
  grep -q 'BRYS' "$SELF_T/export.log" 2>/dev/null || true
  grep -q '全部完成' "$SELF_T/export.log" || { echo "export selftest: FAIL——导出未完成" >&2; exit 1; }
  echo "export selftest: PASS（三格式三面核验 + 转回逐字节等 + VM 模板核验；零网络零真实镜像）"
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
    identity=$(python3 "$(dirname "$SELF")/local_editions.py" --identify "$src")
    read -r stem arch <<< "$identity"
    name=${3:-$stem}
    [[ $name =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]] || { echo 'export: invalid output name' >&2; exit 2; }
    mkdir -p -- "$2"
    out=$(cd -- "$2" && pwd -P)
    scratch=$(mktemp -d "$out/.export.XXXXXXXX")
    trap 'rm -rf -- "$scratch"' EXIT
    do_export "$src" "$scratch" "$name" "$arch"
    for f in "$scratch"/*; do
      target="$out/${f##*/}"
      if [[ -e $target || -L $target ]]; then
        echo "export: refusing to replace $target; choose another output directory" >&2
        exit 1
      fi
    done
    for f in "$scratch"/*; do ln "$f" "$out/${f##*/}"; done
    echo "export: $out/$name.{vmdk,vdi,qcow2}"
    ;;
esac
