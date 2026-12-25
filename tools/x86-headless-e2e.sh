#!/usr/bin/env bash
# Boot an x86 pure-Shell disk headless (no keystrokes) and wait for a marker
# line that etc/profile.bsh prints; then stop the VM and print the session
# transcript. The AI/e2e contract of the product disk: everything a test needs
# is baked into the archive (profile + commands), the serial console is the
# only output channel, and the marker is the deterministic end of the run.
#
#   tools/x86-headless-e2e.sh <OVMF_CODE.fd> <OVMF_VARS.fd> <disk.img> <marker> [timeout_s]
set -euo pipefail
[ $# -ge 4 ] && [ $# -le 5 ] || { echo "usage: $0 <OVMF_CODE.fd> <OVMF_VARS.fd> <disk.img> <marker> [timeout_s]" >&2; exit 2; }
code=$1 vars=$2 disk=$3 marker=$4 timeout=${5:-180}
[ -f "$code" ] && [ -f "$vars" ] && [ -f "$disk" ] || { echo "e2e: missing input file" >&2; exit 2; }
[[ $marker =~ ^[A-Za-z0-9._-]+$ ]] || { echo "e2e: marker must be one plain word" >&2; exit 2; }
work=$(mktemp -d "${TMPDIR:-/tmp}/berry-x86-e2e.XXXXXXXX")
trap 'kill "${qemu:-}" 2>/dev/null || true; rm -rf -- "$work"' EXIT
cp "$vars" "$work/vars.fd"
log="$work/console.log"
qemu-system-x86_64 -machine q35 -accel tcg -m 256 -display none -monitor none -serial "file:$log" \
  -nic none -no-reboot \
  -drive if=pflash,format=raw,readonly=on,file="$code" \
  -drive if=pflash,format=raw,file="$work/vars.fd" \
  -drive if=none,id=os,format=raw,snapshot=on,file="$disk" \
  -device qemu-xhci -device usb-storage,drive=os,bootindex=0 -vga none &
qemu=$!
elapsed=0
while ! grep -q "^${marker}\r\?$" "$log" 2>/dev/null; do
  if ! kill -0 "$qemu" 2>/dev/null; then
    echo "e2e: FAIL — VM exited before the marker" >&2
    sed -n '/pages ready/,$p' "$log" | tr -d '\r' >&2
    exit 1
  fi
  if [ "$elapsed" -ge "$timeout" ]; then
    echo "e2e: FAIL — marker '$marker' not seen within ${timeout}s" >&2
    sed -n '/pages ready/,$p' "$log" | tr -d '\r' >&2
    exit 1
  fi
  sleep 1
  elapsed=$((elapsed + 1))
done
# The marker is the last profile line: the prompt that follows proves the session
# reached its interactive state before we stopped the machine.
sleep 2
sed -n '/pages ready/,$p' "$log" | tr -d '\r'
grep -q "^bsh> \r\?$" "$log" || { echo "e2e: FAIL — no prompt after the marker" >&2; exit 1; }
echo "e2e: PASS — marker '$marker' after ${elapsed}s"
