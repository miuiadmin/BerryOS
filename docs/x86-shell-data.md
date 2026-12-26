# x86_64 Shell preview · writable text files

The same `berryos-x86_64-shell-preview.img` boots with or without a data disk. It is an experimental UEFI console, not the full ARM64 `bsh` or an x86 desktop. The archive containing `/bin` and `/etc` stays read-only. The guest never formats disks. Use `storage` before relying on persistence.

```text
storage
echo hello > /data/note
upper second line >> /data/note
ls /data
cat /data/note
```

Expected contents: `hello` and `SECOND LINE` on separate lines. `rm /data/note` deletes it. `>` replaces, `>>` appends. Only the two external utilities `echo` and `upper` implement redirection. There is no quoting or escaping syntax. If a command fails, its captured output is discarded; `status` immediately after the command shows the exit value. A failed redirect returns 125. A file is limited to 448 printable ASCII bytes including newlines; at most eight files. Use a flat `/data/NAME` where `NAME` is 1–24 ASCII letters, digits, `_`, `-` or `.`, with no leading dot. The command line limit is 128 bytes.

- `/data: RAM only`: data disappears when the VM stops. This includes the usual q35/SATA configuration.
  The x86-headless product has one exception at the raw-sector level only: a second disk attached as
  `virtio-blk-pci` answers `blkinfo`/`blkrd <lba>`/`blkwr <lba> <text>` (one 512-byte sector per call, no
  filesystem, so nothing under `/data` sees it).
- `/data: persistent`: optional local volume attached. Use the **same** data file next boot. Do not attach a data volume to multiple guests simultaneously.
- `/data: I/O error`: writes disabled. Preserve the data file before diagnosing. Do not recreate it over your data.

## Persistent QEMU example

Use `qemu-system-x86_64`, x86_64 OVMF without Secure Boot and the `pc` machine (PIIX IDE). Set `OVMF_CODE` and `OVMF_VARS` to a matching firmware pair. The example assumes the repository root and a disk downloaded in the current directory. For a source build run `just image-x86-shell` and change the OS path to `out/berryos-x86_64-shell-preview.img`.

Create a **new** blank, 1 MiB data file and private firmware variables once. The helper uses exclusive creation; it never overwrites an existing file.

```sh
python3 tools/mk-mini-data.py berry-data.img
cp -n "$OVMF_VARS" berry-vars.fd
```

For every boot, attach the OS as primary master with an ephemeral snapshot and the writable disk as primary slave. Do not apply a global `-snapshot` to the data disk.

```sh
qemu-system-x86_64 -machine pc -accel tcg -m 256 -nic none -serial none \
  -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE" \
  -drive if=pflash,format=raw,file=berry-vars.fd \
  -drive if=none,id=os,format=raw,snapshot=on,file=berryos-x86_64-shell-preview.img \
  -device ide-hd,bus=ide.0,unit=0,drive=os,bootindex=0 \
  -drive if=none,id=data,format=raw,file=berry-data.img \
  -device ide-hd,bus=ide.0,unit=1,drive=data,serial=BERRYDATA1
```

After the prompt returns, close QEMU, start it again and run `cat /data/note`. To use the serial path instead of PS/2 and GOP, replace `-serial none` with `-display none -monitor none -vga none -serial stdio`.

This is a bounded text store, not FAT or a POSIX filesystem. The supported legacy IDE location, explicit serial, capacity and header select the optional medium. Each slot alternates between two sectors, with generation, length and CRC. A successful write includes flush and readback. A damaged newest copy can fall back to the previous one, including an older version of a deleted file. Deletion is not secure erasure. Both copies invalid or a failed write disable subsequent writes. The format does not support hotplug, hostile disks, encryption, or multiple writers.

## Delayed commit regression

The `save` boot limits writes on the disposable data volume to 1 KiB/s. After a
possible first burst, the append must still complete, survive flush and readback,
and be present on the next cold boot. No command is resubmitted after a timeout.
Only completion after the sector transfer and cache flush gets the extended
budget (5 billion TSC ticks after entering the wait, checked after the first
200,000 polls, with an independent 8 million poll ceiling). This is not a
wall-clock guarantee. Ordinary handshakes, device checks, error bits and
fail-closed write behavior remain unchanged.

## Reproduce

```sh
python3 tools/smoke-x86-mini.py out/berryos-x86_64-shell-preview.img \
  --code "$OVMF_CODE" --vars "$OVMF_VARS" --output out/data-receipts --storage
```

Use a fresh output directory. The tests create their own disposable data disks, never open a user's data file. `--containers` additionally boots converted VMDK and VDI images **under QEMU**; it does not test VMware or VirtualBox.
