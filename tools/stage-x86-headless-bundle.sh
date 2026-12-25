#!/usr/bin/env bash
# Stage the x86 pure-Shell product disk as a release bundle (release.yml x86-image
# job and the local rehearsal run the same commands): re-verify the built disk
# against its sources, boot it under OVMF with the v14 serial dialogue, bind the
# evidence to the image digest, then lay out the stable internal names that
# tools/release_assets.py renames to berryos-<version>-core-x86_64.*.
#
#   tools/stage-x86-headless-bundle.sh <OVMF_CODE.fd> <OVMF_VARS.fd> <out-bundle-dir>
set -euo pipefail
code="$1" vars="$2" bundle="$3"
[ -f "$code" ] && [ -f "$vars" ] || { echo "usage: $0 <OVMF_CODE.fd> <OVMF_VARS.fd> <out-bundle-dir>" >&2; exit 2; }
[ -e "$bundle" ] && { echo "bundle directory already exists: $bundle" >&2; exit 1; }
product=out/products/x86-headless
image="$product/berryos-x86-headless.img"
[ -f "$image" ] || { echo "missing $image (run: just image-product x86-headless)" >&2; exit 1; }
just verify-product-image x86-headless
rm -rf "$product/evidence"
just smoke-x86-headless-product "$code" "$vars"
python3 -B tools/smoke-x86-headless-product.py --verify "$product/evidence" "$(git rev-parse HEAD)" --image "$image"
mkdir -p "$bundle"
cp "$image" "$bundle/berryos-x86-headless.img"
cp "$product/x86-headless.manifest.txt" "$bundle/x86-headless.manifest.txt"
cp "$product/evidence/receipt.json" "$bundle/x86-headless-receipt.json"
cp "$product/evidence/console.log" "$bundle/x86-headless-boot.log"
python3 tools/image-build-record.py > "$bundle/build-record.json"
(cd "$bundle" && shasum -a 256 berryos-x86-headless.img x86-headless.manifest.txt \
  x86-headless-receipt.json x86-headless-boot.log build-record.json > SHA256SUMS.txt)
cat "$bundle/SHA256SUMS.txt"
