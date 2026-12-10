#!/usr/bin/env python3
"""把一份 IANA 时区数据（系统 zoneinfo 目录）定格成 tar 快照——berry-tzdb 的数据源。

用法：snap-tzdb.py <zoneinfo 目录> <输出 .tar>

收哪些：目录下全部 TZif 文件（魔数 ``TZif``），外加三份文本——``+VERSION``（tzdata 版本）、
``iso3166.tab``（ISO 3166-1 两字代码与英文名）、``zone.tab``（国家代码到时区的对照）。
``leapseconds``、``tzdata.zi``、``posix/``、``right/`` 不收；``posixrules`` 与 ``localtime``
虽然是 TZif 形，但不是时区，也不收。

快照是确定的：成员按路径字节升序，mtime 一律 0，uid/gid 一律 0，属主名留空，权限 0644，
USTAR 形。同一个目录再跑一遍，字节相同。出表件（``cargo run -p berry-tzdb --features bake
--bin tzdb-bake``）只读这份快照，不读宿主的系统数据——换一台机器、换一个系统版本，
烘出来的表不变。

零依赖，只用标准库。
"""

import io
import os
import sys
import tarfile

TEXT_MEMBERS = ("+VERSION", "iso3166.tab", "zone.tab")
# 也是 TZif 形，但不是时区：posixrules 是「规则串缺省值」的旧机制，localtime 指向本机时区。
SKIP = ("posixrules", "localtime")


def collect(root):
    """返回 [(成员名, 字节)]，按成员名升序。成员名是相对 root 的路径（``/`` 分隔）。"""
    out = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames.sort()
        for name in sorted(filenames):
            if name in SKIP:
                continue
            path = os.path.join(dirpath, name)
            if os.path.islink(path) or not os.path.isfile(path):
                continue
            member = os.path.relpath(path, root).replace(os.sep, "/")
            with open(path, "rb") as fh:
                data = fh.read()
            if member in TEXT_MEMBERS or data[:4] == b"TZif":
                out.append((member, data))
    out.sort(key=lambda item: item[0].encode("utf-8"))
    return out


def build_tar(members):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        for member, data in members:
            info = tarfile.TarInfo(member)
            info.size = len(data)
            info.mtime = 0
            info.mode = 0o644
            info.type = tarfile.REGTYPE
            info.uid = info.gid = 0
            info.uname = info.gname = ""
            tar.addfile(info, io.BytesIO(data))
    return buf.getvalue()


def main(argv):
    if len(argv) != 3:
        print(__doc__.strip().splitlines()[2])
        return 2
    root, out_path = argv[1], argv[2]
    if not os.path.isdir(root):
        print(f"不是目录：{root}", file=sys.stderr)
        return 2
    members = collect(root)
    names = {name for name, _ in members}
    missing = [name for name in TEXT_MEMBERS if name not in names]
    if missing:
        print(f"缺文本件：{' '.join(missing)}", file=sys.stderr)
        return 2
    blob = build_tar(members)
    tmp = out_path + ".tmp"
    with open(tmp, "wb") as fh:
        fh.write(blob)
    os.replace(tmp, out_path)
    tzif = sum(1 for _, data in members if data[:4] == b"TZif")
    version = dict(members)["+VERSION"].decode("ascii").strip()
    print(f"snapshot ok version={version} tzif={tzif} text={len(TEXT_MEMBERS)} bytes={len(blob)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
