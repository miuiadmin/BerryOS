#!/usr/bin/env python3
"""生成 IANA 向量夹具——berry-tzdb 的独立参照（i18n-a11y §一 建造清单「IANA 向量门」）。

用法：gen_vectors.py <快照 .tar> <输出 vectors.txt>

参照是 Python 标准库的 ``zoneinfo``：把快照里的 TZif 解到临时目录，让 ``zoneinfo`` 只从那里
读（``reset_tzpath``），再按 UTC 时刻问它偏移。它与被测的读面不共用一行代码——TZif 是它自己
解析的，末次跳变之后的规则串是它自己推的。

恰好 500 组，分六层，层的条数写死：

=====  ====  =====================================================
层     条数  取什么
=====  ====  =====================================================
A      128   16 个规则各异的时区，2025 年起的前四次跳变，每次取前一秒与那一秒
B       50   10 个时区在 2038 年起的前两次跳变各取前一秒与那一秒，外加 2061 年的一个时刻——全靠规则串推
C       20   闰秒年代（1972 到 2017）的十个时刻，问两个时区
D       10   epoch 与 1970 年第九十九天，问五个时区
E      280   按名字序的前 280 个时区各一个错开的时刻
F       12   三个时区跨过 2100、2104 元旦的 UTC 前一秒与那一秒；另记录夏令时标志
=====  ====  =====================================================

标准 IANA 构建的跳变表不建模闰秒，所以 C 层只验当时偏移（``23:59:60`` 那一秒在 POSIX 时间
线上不存在，取它前后各一秒）。零依赖，只用标准库。
"""

import datetime as dt
import hashlib
import io
import os
import sys
import tarfile
import tempfile
import zoneinfo

TOTAL = 500
EDGE_ZONES = [
    "America/New_York",
    "Europe/London",
    "Europe/Dublin",
    "Europe/Berlin",
    "Australia/Sydney",
    "Pacific/Chatham",
    "America/Santiago",
    "Pacific/Auckland",
    "Africa/Casablanca",
    "America/Nuuk",
    "Asia/Gaza",
    "Antarctica/Troll",
    "America/St_Johns",
    "Africa/Cairo",
    "Australia/Lord_Howe",
    "Antarctica/McMurdo",
]
FUTURE_ZONES = [
    "America/New_York",
    "Europe/London",
    "Europe/Dublin",
    "Australia/Sydney",
    "Pacific/Chatham",
    "America/Santiago",
    "America/Nuuk",
    "Asia/Gaza",
    "Pacific/Auckland",
    "Asia/Jerusalem",
]
FUTURE_INSTANT = "2061-07-01T00:00:00"
LEAP_INSTANTS = [
    "1972-01-01T00:00:00",
    "1972-07-01T00:00:00",
    "1972-12-31T23:59:59",
    "1998-12-31T23:59:59",
    "1999-01-01T00:00:00",
    "2012-06-30T23:59:59",
    "2012-07-01T00:00:00",
    "2015-06-30T23:59:59",
    "2015-07-01T00:00:00",
    "2016-12-31T23:59:59",
]
LEAP_ZONES = ["Europe/London", "America/New_York"]
EARLY_ZONES = ["Asia/Tokyo", "Africa/Cairo", "Asia/Shanghai", "America/Argentina/Buenos_Aires", "Europe/Moscow"]
UTC = dt.timezone.utc


def epoch(text):
    return int(dt.datetime.fromisoformat(text).replace(tzinfo=UTC).timestamp())


def offset(zone, unix):
    """zoneinfo 在这个 UTC 时刻给出的偏移（秒）。"""
    local = dt.datetime.fromtimestamp(unix, tz=UTC).astimezone(zone)
    return int(local.utcoffset().total_seconds())


def transitions_since(zone, start, count):
    """start 起的前 count 次跳变的时刻（UTC 秒）——按天扫、再二分到秒。"""
    found = []
    day = start - start % 86400
    while len(found) < count and day < start + 86400 * 800:
        if offset(zone, day) != offset(zone, day + 86400):
            lo, hi = day, day + 86400
            while hi - lo > 1:
                mid = (lo + hi) // 2
                if offset(zone, mid) == offset(zone, day):
                    lo = mid
                else:
                    hi = mid
            found.append(hi)
        day += 86400
    return found


def main(argv):
    if len(argv) != 3:
        print(__doc__.strip().splitlines()[2])
        return 2
    snapshot, out_path = argv[1], argv[2]
    blob = open(snapshot, "rb").read()
    with tempfile.TemporaryDirectory(prefix="tzdb-vectors-") as tmp:
        with tarfile.open(fileobj=io.BytesIO(blob)) as tar:
            names = []
            for member in tar.getmembers():
                if member.isfile():
                    data = tar.extractfile(member).read()
                    if data[:4] == b"TZif":
                        path = os.path.join(tmp, member.name)
                        os.makedirs(os.path.dirname(path), exist_ok=True)
                        with open(path, "wb") as fh:
                            fh.write(data)
                        names.append(member.name)
                    elif member.name == "+VERSION":
                        version = data.decode("ascii").strip()
        zoneinfo.reset_tzpath(to=[tmp])
        zoneinfo.ZoneInfo.clear_cache()
        zones = {name: zoneinfo.ZoneInfo(name) for name in sorted(names)}

        rows = []

        def add(layer, name, unix):
            rows.append((layer, name, unix, offset(zones[name], unix)))

        start = epoch("2025-01-01T00:00:00")
        for name in EDGE_ZONES:
            for at in transitions_since(zones[name], start, 4):
                add("A", name, at - 1)
                add("A", name, at)
        future = epoch("2038-01-01T00:00:00")
        for name in FUTURE_ZONES:
            for at in transitions_since(zones[name], future, 2):
                add("B", name, at - 1)
                add("B", name, at)
            add("B", name, epoch(FUTURE_INSTANT))
        for name in LEAP_ZONES:
            for text in LEAP_INSTANTS:
                add("C", name, epoch(text))
        for name in EARLY_ZONES:
            add("D", name, 0)
            add("D", name, 86400 * 99)
        # 元旦层覆盖南半球夏令时、欧洲冬季与西格陵兰冬季。
        year_edges = [
            (name, at)
            for year in (2100, 2104)
            for name in ("Pacific/Chatham", "Europe/Dublin", "America/Nuuk")
            for at in (epoch(f"{year}-01-01T00:00:00") - 1, epoch(f"{year}-01-01T00:00:00"))
        ]
        for i, name in enumerate(sorted(names)[: TOTAL - len(rows) - len(year_edges)]):
            add("E", name, 86400 * (90 + i * 97))
        for name, at in year_edges:
            local = dt.datetime.fromtimestamp(at, tz=UTC).astimezone(zones[name])
            rows.append(("F", name, at, int(local.utcoffset().total_seconds()), int(local.dst() != dt.timedelta(0))))

    assert len(rows) == TOTAL, len(rows)
    # 头注只用 ASCII：夹具是数据件，读它的 Rust 测试按字节解析。
    lines = [
        "# berry-tzdb IANA vectors -- generated by tests/gen_vectors.py, do not edit.",
        f"# regenerate: python3 tests/gen_vectors.py {os.path.basename(snapshot)} tests/fixtures/vectors.txt",
        f"# tzdata {version}; snapshot sha256 {hashlib.sha256(blob).hexdigest()}",
        f"# reference: Python {sys.version.split()[0]} stdlib zoneinfo reading the same snapshot; exactly {TOTAL} rows.",
        "# columns: layer, zone, UTC instant (seconds since 1970-01-01T00:00:00Z), expected offset (seconds, east positive).",
        "# layer F adds a fifth column: expected DST flag (0 or 1, including negative DST).",
    ]
    last = None
    for row in rows:
        layer = row[0]
        if layer != last:
            lines.append(f"# layer {layer}")
            last = layer
        lines.append("\t".join(map(str, row)))
    tmp = out_path + ".tmp"
    os.makedirs(os.path.dirname(out_path) or ".", exist_ok=True)
    with open(tmp, "w", encoding="ascii", newline="\n") as fh:
        fh.write("\n".join(lines) + "\n")
    os.replace(tmp, out_path)
    print(f"vectors ok version={version} rows={len(rows)} zones={len(set(r[1] for r in rows))}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
