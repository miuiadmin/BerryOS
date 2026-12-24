#!/usr/bin/env bash
# image-fresh.sh —— 镜像新鲜度门（工程纪律刀阶段 2；规则/16 §2 判据单源
# 与新鲜度）。out/manifest.txt 是 `just image` 的侧产物账本（mkimage v1
# 冻结格式，每次造盘整账重写），其中引导链四件（/EFI/BOOT/BOOTAA64.EFI、
# /HELLO.TXT、/KERNEL.ELF、/INITRD.BIN）条目的 sha256 必须等于现场重算值
# ——对不上 = 改了二进制还在跑旧镜像（gui8 预烘镜像陷阱的机器根治，规则/16
# 立法「陈旧镜像得出的验证结论作废」）。另有内容面：账本不带镜像自身的
# 哈希，只说「现场四件新鲜」——同目录别的烤盘重写账本、或烤制在镜像落全
# 之前中断，陈旧镜像会连过账本对拍；读镜像里四件的实际字节对账本才说明
# 这份镜像是新的（读盘对账单源 = tools/imgledger.py，截尾盘在它那一面判红）。
# 用法：
#   bash tools/image-fresh.sh            # 对拍：不符 exit 1（附 just image 提示）
#   bash tools/image-fresh.sh --ensure   # 陈旧/缺件即 just image 重建后再对拍
#   bash tools/image-fresh.sh --selftest # 合成夹具：对拍四腿 + 内容面 + 经 run_check 的接线腿
# 缺席语义：镜像或 manifest 缺席 = 「未烘」不算陈旧（check 模式放行附注，
# --ensure 模式触发重建）——只有「在场但哈希对不上」才是陈旧红。
set -u
SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
cd "$SCRIPT_DIR/.."

sha256_of() { # 便携哈希：Linux sha256sum / macOS shasum
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1" | awk '{print $1}'
  else echo "image-fresh: 无 sha256 工具（sha256sum/shasum 均缺席）" >&2; return 3; fi
}

# manifest_sha <manifest> <条目>：0 并打印 sha256 / 1 文法合法但无该条目 /
# 3 账本缺席、不可读或文法坏。单源 = imgledger entry-sha：整份按 mkimage v1
# 冻结文法严格解析后才取条目（2026-12-24 前是 awk 按行扫首个 sha256——重复
# path 首条胜出、计数与列宽无人核，坏账本照样当「记了」）。
manifest_sha() {
  python3 "$SCRIPT_DIR/imgledger.py" entry-sha "$1" "$2"
}

# check_pair <manifest> <entry> <file> <label>：0 新鲜 / 1 陈旧 / 2 缺件 / 3 对账工具出错
check_pair() {
  local manifest=$1 ent=$2 file=$3 label=$4 want have
  [ -f "$manifest" ] || { echo "image-fresh: manifest 缺席（${manifest}）" >&2; return 2; }
  want=$(manifest_sha "$manifest" "$ent" 2>&1); rc=$?
  if [ "$rc" -ne 0 ]; then
    printf '%s\n' "$want" >&2
    [ "$rc" -eq 1 ] && { echo "image-fresh: manifest 无条目 $ent" >&2; return 2; }
    echo "image-fresh: 账本读不出/对账工具出错（imgledger entry-sha 退出码 ${rc}）——不背书" >&2
    return 3
  fi
  [ -f "$file" ] || { echo "image-fresh: $label 源文件缺席（${file}）" >&2; return 2; }
  have=$(sha256_of "$file") || return 2
  if [ "$want" = "$have" ]; then return 0; fi
  echo "image-fresh: $label 陈旧——manifest $ent 与现场不符" >&2
  echo "  manifest: $want" >&2
  echo "  现场    : $have" >&2
  return 1
}

# check_content <manifest> <image>：镜像内容对账本——0 全符 / 1 不符或读不出 /
# 2 缺件 / 3 对账工具自身出错（imgledger 的退出码不在 0/1 内：python3 缺席、
# 被信号杀——工具跑不起来不等于缺件，不得归缺件放行）
check_content() {
  local manifest=$1 image=$2 rc out
  [ -f "$manifest" ] || return 2
  [ -f "$image" ] || { echo "image-fresh: 镜像缺席（${image}）" >&2; return 2; }
  out=$(python3 tools/imgledger.py verify "$image" "$manifest" 2>&1); rc=$?
  [ "$rc" -eq 0 ] && return 0
  printf '%s\n' "$out" >&2
  [ "$rc" -eq 1 ] && { echo "image-fresh: 镜像内容与账本不符——镜像陈旧（账本被别的烤盘重写，或镜像未落全）" >&2; return 1; }
  echo "image-fresh: 镜像内容对账工具出错（imgledger 退出码 ${rc}）——不背书" >&2
  return 3
}

# run_check：0 全新鲜 / 1 有陈旧 / 2 缺件（无陈旧）/ 3 对账工具出错。三面全查
# 完才定返回值，对账工具出错优先于其余各面，陈旧优先于缺件（--ensure 据返
# 回值触发重建，check 据它定放行与否）。任何一面判完即提前返回，都会吞掉其
# 后各面的判定：源侧判陈后即返回时，镜像内容对账本从不参与返回值——账本被
# 别的烤盘重写而镜像没动的现场会报陈旧、打 PASS、退出 0（--selftest 的接线
# 腿钉这一面）。源侧四件的现场路径与 justfile `image` 配方同一组。
run_check() {
  local stale=0 missing=0 r kernel
  kernel=$(bash "$SCRIPT_DIR/paths.sh" kernel) || return 2
  r=0; check_pair out/manifest.txt /EFI/BOOT/BOOTAA64.EFI bootloader/berryboot/out/BERRYBOOT.EFI "引导件 BERRYBOOT.EFI" || r=$?
  [ "$r" -eq 3 ] && return 3
  [ "$r" -eq 1 ] && stale=1; [ "$r" -eq 2 ] && missing=1
  r=0; check_pair out/manifest.txt /HELLO.TXT bootloader/berryboot/hello.txt "引导件 hello.txt" || r=$?
  [ "$r" -eq 3 ] && return 3
  [ "$r" -eq 1 ] && stale=1; [ "$r" -eq 2 ] && missing=1
  r=0; check_pair out/manifest.txt /KERNEL.ELF "$kernel" "内核 ELF" || r=$?
  [ "$r" -eq 3 ] && return 3
  [ "$r" -eq 1 ] && stale=1; [ "$r" -eq 2 ] && missing=1
  r=0; check_pair out/manifest.txt /INITRD.BIN rootfs.cpio "rootfs.cpio" || r=$?
  [ "$r" -eq 3 ] && return 3
  [ "$r" -eq 1 ] && stale=1; [ "$r" -eq 2 ] && missing=1
  r=0; check_content out/manifest.txt out/berryos.img || r=$?
  [ "$r" -eq 3 ] && return 3
  [ "$r" -eq 1 ] && stale=1; [ "$r" -eq 2 ] && missing=1
  [ "$stale" -eq 1 ] && return 1
  [ "$missing" -eq 1 ] && return 2
  return 0
}

PASS_NOTE="image-fresh: PASS（引导链四件与 manifest 一致；镜像内容与 manifest 一致）"

case "${1:-check}" in
  --selftest)
    T=$(mktemp -d) || exit 2
    trap 'rm -rf "$T"' EXIT
    echo aaaa > "$T/k.elf"
    H=$(sha256_of "$T/k.elf") || exit 2
    # 源侧夹具 = 真 mkimage 编码器产出的合法 v1 账本（文法单源，不手拼列宽）。
    v1_of() { # $1=源文件 $2=条目路径 $3=输出账本
      python3 - "$1" "$2" "$3" <<'PYV1' || { echo "自检 FAIL: 造源侧账本失败" >&2; exit 1; }
import sys; sys.path.insert(0, "tools")
from mkimage import build_manifest
open(sys.argv[3], "wb").write(build_manifest([(sys.argv[2], open(sys.argv[1], "rb").read())], platform_revision=1))
PYV1
    }
    v1_of "$T/k.elf" /KERNEL.ELF "$T/m1"
    check_pair "$T/m1" /KERNEL.ELF "$T/k.elf" 夹具 || { echo "自检 FAIL: 正例未过" >&2; exit 1; }
    sed 's/sha256=[0-9a-f]\{64\}/sha256=0000000000000000000000000000000000000000000000000000000000000000/' "$T/m1" > "$T/m2"
    check_pair "$T/m2" /KERNEL.ELF "$T/k.elf" 夹具 2>/dev/null; [ "$?" -eq 1 ] || { echo "自检 FAIL: 篡改哈希未判陈旧" >&2; exit 1; }
    check_pair "$T/m3" /KERNEL.ELF "$T/k.elf" 夹具 2>/dev/null; [ "$?" -eq 2 ] || { echo "自检 FAIL: 缺 manifest 未判缺件" >&2; exit 1; }
    sed 's/entries=01/entries=02/' "$T/m1" > "$T/m_bad"
    check_pair "$T/m_bad" /KERNEL.ELF "$T/k.elf" 夹具 2>"$T/bad.err"; [ "$?" -eq 3 ] && command grep -q "账本读不出" "$T/bad.err" \
      || { echo "自检 FAIL: 账本文法坏（计数不符）须判对账工具出错 3，不得归缺件 2 放行" >&2; exit 1; }
    v1_of "$T/k.elf" /INITRD.BIN "$T/m_noentry"
    check_pair "$T/m_noentry" /KERNEL.ELF "$T/k.elf" 夹具 2>/dev/null; [ "$?" -eq 2 ] || { echo "自检 FAIL: 文法合法无条目须判缺件 2" >&2; exit 1; }
    mkdir -p "$T/shim0"; printf '#!/bin/sh\nexit 127\n' > "$T/shim0/python3"; chmod +x "$T/shim0/python3"
    ( export PATH="$T/shim0:$PATH"; check_pair "$T/m1" /KERNEL.ELF "$T/k.elf" 夹具 2>/dev/null ); [ "$?" -eq 3 ] || { echo "自检 FAIL: 源侧对账工具出错须判 3" >&2; exit 1; }
    echo cccc >> "$T/k.elf"
    check_pair "$T/m1" /KERNEL.ELF "$T/k.elf" 夹具 2>/dev/null && { echo "自检 FAIL: 源变更未红" >&2; exit 1; }
    # 内容面：真 FAT16 盘形（Python 版 mkimage 的模块面出口，零 cargo）。
    python3 tools/mkimage.py "$T/berryos.img" --efi "$T/k.elf" --hello "$T/k.elf" \
      --kernel "$T/k.elf" --initrd "$T/k.elf" --size-mib 10 --manifest-name m.txt >/dev/null \
      || { echo "自检 FAIL: 造夹具镜像失败" >&2; exit 1; }
    check_content "$T/m.txt" "$T/berryos.img" || { echo "自检 FAIL: 内容对账正例未过" >&2; exit 1; }
    # 账本被重写而镜像没动：把 KERNEL 条目换成别的字节的哈希——内容面须恰回 1
    # （陈旧），不是「非零即可」：回 2 会被 run_check 归进缺件，check 模式放行。
    awk -v h="$(echo zzzz > "$T/z.elf"; sha256_of "$T/z.elf")" \
      '{ if ($1=="item" && $2=="path=/KERNEL.ELF") sub(/sha256=[0-9a-f]+/, "sha256=" h); print }' \
      "$T/m.txt" > "$T/m.rewritten"
    check_content "$T/m.rewritten" "$T/berryos.img" >/dev/null 2>&1; rc=$?
    [ "$rc" -eq 1 ] || { echo "自检 FAIL: 账本被重写未红（rc=${rc}，须恰为 1）" >&2; exit 1; }
    check_content "$T/m.txt" "$T/absent.img" >/dev/null 2>&1; [ $? -eq 2 ] || { echo "自检 FAIL: 镜像缺席未判缺件" >&2; exit 1; }
    check_content "$T/m.txt" "$T/berryos.img" | grep -q . && { echo "自检 FAIL: 内容对账正例不得有输出" >&2; exit 1; }
    # 对账工具出错：PATH 前置一枚恒退 127 的 python3 垫片——须回 3（工具出错），
    # 不得折成缺件（2）或陈旧（1）。
    mkdir -p "$T/shim"; printf '#!/bin/sh\nexit 127\n' > "$T/shim/python3"; chmod +x "$T/shim/python3"
    ( export PATH="$T/shim:$PATH"; check_content "$T/m.txt" "$T/berryos.img" >/dev/null 2>&1 ); rc=$?
    [ "$rc" -eq 3 ] || { echo "自检 FAIL: 对账工具出错未判 3（rc=${rc}）" >&2; exit 1; }

    # 生产盘形（与 justfile `image` 配方同尺寸 96MiB：卷扇区数越 0x10000 走
    # BPB total16=0 加 total32；KERNEL.ELF 5000 字节跨三个 2048 字节簇，簇号
    # 奇偶都占）。每条坏样本只差一面，须恰回 1（不符），不是读不出以外的值。
    mkdir -p "$T/prod"; head -c 5000 /dev/zero | tr '\0' 'k' > "$T/big.elf"
    python3 tools/mkimage.py "$T/prod/good.img" --efi "$T/k.elf" --hello "$T/k.elf" \
      --kernel "$T/big.elf" --initrd "$T/k.elf" --size-mib 96 --manifest-name manifest.txt >/dev/null \
      || { echo "自检 FAIL: 造生产盘形夹具失败" >&2; exit 1; }
    P="$T/prod/berryos.img"
    cp "$T/prod/good.img" "$P"
    check_content "$T/prod/manifest.txt" "$P" || { echo "自检 FAIL: 生产盘形内容对账正例未过" >&2; exit 1; }
    vol=$(( $(od -An -tu4 -j454 -N4 "$P") * 512 )); total32=$(od -An -tu4 -j $((vol + 32)) -N4 "$P")
    vol_end=$(( vol + total32 * 512 )); size=$(wc -c < "$P" | tr -d ' ')
    [ "$total32" -ge 65536 ] && [ "$vol_end" -lt "$size" ] || { echo "自检 FAIL: 生产盘形夹具不是 total32 盘形（total32=$total32 vol_end=$vol_end size=${size}）" >&2; exit 1; }
    bad_produces_1() { # $1=腿名：坏样本须恰回 1
      check_content "$T/prod/manifest.txt" "$P" >/dev/null 2>&1; rc=$?
      [ "$rc" -eq 1 ] || { echo "自检 FAIL: $1未红（rc=${rc}，须为 1）" >&2; exit 1; }
      cp "$T/prod/good.img" "$P"
    }
    head -c $((size - 4096)) "$T/prod/good.img" > "$P"; bad_produces_1 "截尾镜像（密钥材料区缺尾）"
    head -c $((vol_end - 4096)) "$T/prod/good.img" > "$P"; bad_produces_1 "截尾镜像（卷尾缺）"
    printf '\x07' | dd of="$P" bs=1 seek=450 conv=notrunc 2>/dev/null; bad_produces_1 "分区类型错"
    printf '\x00\x00' | dd of="$P" bs=1 seek=$((vol + 510)) conv=notrunc 2>/dev/null; bad_produces_1 "卷签名缺"

    # 接线腿（经子进程整跑 run_check 的两条入口——check 与 --ensure）：合成
    # 一棵最小树，只放本件、imgledger.py 的符号链接、回固定内核路径的 paths.sh
    # 垫片与记账的 just 桩；引导件两件按 justfile `image` 配方的现场路径放，
    # out/ 放镜像与账本，根下 rootfs.cpio。前面的腿直调判定函数，测不到
    # run_check 把哪一面的判定漏出返回值。
    W=$T/tree; mkdir -p "$W/tools" "$W/out" "$W/bin" "$W/bootloader/berryboot/out" "$T/bakeA" "$T/bakeB"
    cp "$SCRIPT_DIR/image-fresh.sh" "$W/tools/image-fresh.sh"
    ln -sf "$SCRIPT_DIR/imgledger.py" "$W/tools/imgledger.py"
    echo hello > "$W/bootloader/berryboot/hello.txt"; cp "$T/k.elf" "$W/bootloader/berryboot/out/BERRYBOOT.EFI"
    cp "$T/k.elf" "$T/initrd.bin"; cp "$T/initrd.bin" "$W/rootfs.cpio"
    wire_kernel() { printf '#!/usr/bin/env bash\necho "%s/%s"\n' "$T" "$1" > "$W/tools/paths.sh"; }
    wire_kernel k.elf
    printf '#!/usr/bin/env bash\necho just >> "%s/just.calls"\n' "$T" > "$W/bin/just"
    chmod +x "$W/bin/just"
    bake() { # $1=输出目录 $2=内核件：四件全真的 10MiB 盘与账本
      python3 tools/mkimage.py "$1/berryos.img" --efi "$W/bootloader/berryboot/out/BERRYBOOT.EFI" \
        --hello "$W/bootloader/berryboot/hello.txt" --kernel "$2" --initrd "$T/initrd.bin" \
        --size-mib 10 --manifest-name manifest.txt >/dev/null || { echo "自检 FAIL: 造接线夹具镜像失败" >&2; exit 1; }
    }
    bake "$T/bakeA" "$T/k.elf"
    cp "$T/bakeA/berryos.img" "$W/out/berryos.img"; cp "$T/bakeA/manifest.txt" "$W/out/manifest.txt"
    out=$(bash "$W/tools/image-fresh.sh" 2>/dev/null); rc=$?
    [ "$rc" -eq 0 ] && case "$out" in *PASS*) ;; *) rc=9 ;; esac
    [ "$rc" -eq 0 ] || { echo "自检 FAIL: 接线正例未过（rc=$rc out=${out}）" >&2; exit 1; }
    # 账本被同目录别的烤盘重写而镜像没动：账本对现场四件全符，只有内容面陈旧
    # ——check 须退出 1 且不得打 PASS；--ensure 须调用重建（桩只记账不重建，
    # 故复查仍不符、退出 1）。
    echo zzzz > "$T/z.elf"; bake "$T/bakeB" "$T/z.elf"
    cp "$T/bakeB/manifest.txt" "$W/out/manifest.txt"; wire_kernel z.elf
    out=$(bash "$W/tools/image-fresh.sh" 2>/dev/null); rc=$?
    [ "$rc" -eq 1 ] || { echo "自检 FAIL: 接线上账本被重写未红（rc=$rc out=${out}）" >&2; exit 1; }
    case "$out" in *PASS*) echo "自检 FAIL: 接线上账本被重写仍打 PASS" >&2; exit 1 ;; esac
    : > "$T/just.calls"
    PATH="$W/bin:$PATH" bash "$W/tools/image-fresh.sh" --ensure >/dev/null 2>&1; rc=$?
    [ "$rc" -eq 1 ] && [ -s "$T/just.calls" ] || { echo "自检 FAIL: --ensure 未因内容面陈旧触发重建（rc=${rc}）" >&2; exit 1; }
    # 账本对现场陈旧（现场内核回到 A 件、账本说的是 B 件）经接线仍红。
    wire_kernel k.elf
    out=$(bash "$W/tools/image-fresh.sh" 2>/dev/null); rc=$?
    [ "$rc" -eq 1 ] || { echo "自检 FAIL: 接线上源变更未红（rc=$rc out=${out}）" >&2; exit 1; }
    # 引导件源变更（账本与镜像都是 A 件，只把现场 BERRYBOOT.EFI 换成别的字节）
    # ：四件里少对拍任何一件，这一面就放行。
    cp "$T/bakeA/manifest.txt" "$W/out/manifest.txt"; cp "$T/bakeA/berryos.img" "$W/out/berryos.img"
    echo zzzz > "$W/bootloader/berryboot/out/BERRYBOOT.EFI"
    out=$(bash "$W/tools/image-fresh.sh" 2>/dev/null); rc=$?
    [ "$rc" -eq 1 ] || { echo "自检 FAIL: 接线上引导件源变更未红（rc=$rc out=${out}）" >&2; exit 1; }
    cp "$T/k.elf" "$W/bootloader/berryboot/out/BERRYBOOT.EFI"
    # 对账工具出错经接线：check 须退出 1、不得打 PASS，且不得报成缺件放行。
    ( export PATH="$T/shim:$PATH"; out=$(bash "$W/tools/image-fresh.sh" 2>"$T/tool.err"); rc=$?
      [ "$rc" -eq 1 ] && case "$out" in *PASS*|*缺件*) ;; *) command grep -q "对账工具出错" "$T/tool.err" && exit 0 ;; esac
      echo "自检 FAIL: 接线上对账工具出错未红（rc=$rc out=${out}）" >&2; exit 1 ) || exit 1
    # 镜像缺席（账本对现场四件全符）：check 放行报缺件（退出 0）；--ensure 触发重建。
    mv "$W/out/berryos.img" "$T/away.img"
    out=$(bash "$W/tools/image-fresh.sh" 2>/dev/null); rc=$?
    [ "$rc" -eq 0 ] || { echo "自检 FAIL: 接线上镜像缺席未放行（rc=$rc out=${out}）" >&2; exit 1; }
    case "$out" in *缺件*) ;; *) echo "自检 FAIL: 接线上镜像缺席未报缺件（out=${out}）" >&2; exit 1 ;; esac
    : > "$T/just.calls"
    PATH="$W/bin:$PATH" bash "$W/tools/image-fresh.sh" --ensure >/dev/null 2>&1; rc=$?
    [ "$rc" -eq 1 ] && [ -s "$T/just.calls" ] || { echo "自检 FAIL: --ensure 未因镜像缺席触发重建（rc=${rc}）" >&2; exit 1; }
    echo "image-fresh 自检：PASS（对拍正例 / 篡改哈希 / 缺 manifest / 账本文法坏→工具错 / 无条目→缺件 / 源侧工具出错 / 源变更 / 内容对账正反 / 镜像缺席 / 对账工具出错 / 生产盘形正例与截尾·分区类型·卷签名四坏样本 / 接线七腿：正例·账本被重写·--ensure 重建·源变更·引导件源变更·工具出错·镜像缺席）"
    ;;
  --ensure)
    run_check
    rc=$?
    if [ "$rc" -ne 0 ]; then
      echo "image-fresh: 陈旧、缺件或对账工具出错——触发重建（just image）"
      just image || { echo "image-fresh: just image 失败" >&2; exit 1; }
    fi
    run_check; rc=$?
    case "$rc" in
      0) echo "$PASS_NOTE" ;;
      3) echo "image-fresh: 重建后镜像内容对账工具仍出错——不背书（查 python3 与 tools/imgledger.py）" >&2; exit 1 ;;
      *) echo "image-fresh: 重建后仍不符——manifest 与产物链断裂，查 mkimage 产链" >&2; exit 1 ;;
    esac
    ;;
  check|"")
    run_check
    rc=$?
    case "$rc" in
      0) echo "$PASS_NOTE" ;;
      1) echo "image-fresh: FAIL——镜像陈旧，先 just image（规则/16 §2：陈旧镜像得出的验证结论作废）" >&2; exit 1 ;;
      2) echo "image-fresh: 缺件（镜像或输入未烘全）——check 模式放行；--ensure 模式将触发重建" ;;
      *) echo "image-fresh: FAIL——镜像内容对账工具出错，不背书（查 python3 与 tools/imgledger.py）" >&2; exit 1 ;;
    esac
    ;;
  *) echo "usage: $0 [check|--ensure|--selftest]" >&2; exit 2 ;;
esac
