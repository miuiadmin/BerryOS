#!/usr/bin/env bash
# Stage the x86 pure-Shell product disk as a release bundle (release.yml x86-image
# job and the local rehearsal run the same commands): re-verify the built disk
# against its sources, boot with the bundled FAT16 disk and v16 dialogue, bind the
# evidence to the image digest, then lay out the stable internal names that
# tools/release_assets.py renames to berryos-<version>-core-x86_64.*.
#
#   tools/stage-x86-headless-bundle.sh <OVMF_CODE.fd> <OVMF_VARS.fd> <out-bundle-dir>
set -euo pipefail
code="$1" vars="$2" bundle="$3"
[ -f "$code" ] && [ -f "$vars" ] || { echo "usage: $0 <OVMF_CODE.fd> <OVMF_VARS.fd> <out-bundle-dir>" >&2; exit 2; }
[ ! -e "$bundle" ] && [ ! -L "$bundle" ] || { echo "bundle directory already exists: $bundle" >&2; exit 1; }
product=out/products/x86-headless
image="$product/berryos-x86-headless.img"
data=out/x86-headless-data.img
[ -f "$image" ] || { echo "missing $image (run: just image-product x86-headless)" >&2; exit 1; }
[ -f "$data" ] && [ ! -L "$data" ] || { echo "missing or invalid $data" >&2; exit 1; }
just verify-product-image x86-headless
mkdir -p "$(dirname "$bundle")"
tmp=$(mktemp -d "$bundle.tmp.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
cp "$image" "$data" "$product/x86-headless.manifest.txt" "$tmp/"
rm -rf "$product/evidence"
just smoke-x86-headless-product "$code" "$vars" "$tmp/x86-headless-data.img"
python3 -B tools/smoke-x86-headless-product.py --verify "$product/evidence" "$(git rev-parse HEAD)" \
  --image "$tmp/berryos-x86-headless.img"
cp "$product/evidence/receipt.json" "$tmp/x86-headless-receipt.json"
cp "$product/evidence/console.log" "$tmp/x86-headless-boot.log"
python3 -B tools/image-build-record.py > "$tmp/build-record.json"
python3 -B tools/release_assets.py --seal "$tmp" > /dev/null
python3 -B tools/release_assets.py --verify "$tmp"
mv "$tmp" "$bundle"
