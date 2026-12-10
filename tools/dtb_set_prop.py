#!/usr/bin/env python3
"""dtb_set_prop.py —— 给设备树二进制（DTB）根下的直接子节点设置或改写一个 u32 属性。

    python3 tools/dtb_set_prop.py <输入.dtb> <输出.dtb> <根下子节点名> <属性名> <u32 值>
    python3 tools/dtb_set_prop.py --selftest

用途：`tools/boot-probes.sh dtbfreq` 探针给 QEMU virt 的设备树 `/timer` 节点补
`clock-frequency`，起「寄存器读零、补值在席」的补值靴（内核 hal 频率契约的
设备树补值一路在目标上的载具）。纯标准库、不依赖 dtc / fdtput。

只认 FDT 规范（https://www.devicetree.org/specifications/）的结构块标记
（BEGIN_NODE 1、END_NODE 2、PROP 3、NOP 4、END 9）与 40 字节头。目标只认根的
直接子节点——挂在更深一层的同名节点不算。属性已在席且值长恰 4 字节时原位改写，
缺席时补在节点名之后（属性必须先于子节点）；值长不是 4 字节即拒绝（不猜 cells 数）。
"""
import struct
import sys

FDT_MAGIC = 0xD00D_FEED
FDT_BEGIN_NODE = 1
FDT_END_NODE = 2
FDT_PROP = 3
FDT_NOP = 4
FDT_END = 9
HDR = struct.Struct(">10I")


class DtbError(Exception):
    pass


def parse(blob: bytes) -> dict:
    """拆头：取保留内存块、结构块、字符串块与版本三元。"""
    if len(blob) < HDR.size:
        raise DtbError(f"文件不足 {HDR.size} 字节，不是设备树")
    # 头 10 个 u32：魔数、总长、结构块偏移、字符串块偏移、保留内存块偏移、版本、
    # 向下兼容版本、启动 CPU 号、字符串块长、结构块长。
    (magic, _total, off_struct, off_strings, off_rsv, version,
     last_comp, boot_cpu, size_strings, size_struct) = HDR.unpack_from(blob, 0)
    if magic != FDT_MAGIC:
        raise DtbError(f"魔数 {magic:#x} 不是 {FDT_MAGIC:#x}——不是设备树二进制")
    if version < 17:
        raise DtbError(f"设备树版本 {version} 低于 17（头 40 字节形），不认")
    for name, off, size in (("结构块", off_struct, size_struct),
                            ("字符串块", off_strings, size_strings),
                            ("保留内存块", off_rsv, off_struct - off_rsv)):
        if off < HDR.size or size < 0 or off + size > len(blob):
            raise DtbError(f"{name}越界：off={off} size={size} 文件长 {len(blob)}")
    return {
        "rsv": blob[off_rsv:off_struct],
        "struct": blob[off_struct:off_struct + size_struct],
        "strings": blob[off_strings:off_strings + size_strings],
        "version": version,
        "last_comp": last_comp,
        "boot_cpu": boot_cpu,
    }


def build(parts: dict) -> bytes:
    """装头：保留内存块居首（8 字节对齐），其后结构块、字符串块；偏移与长度全部重算。"""
    rsv = parts["rsv"]
    off_struct = HDR.size + ((len(rsv) + 7) & ~7)
    off_strings = off_struct + len(parts["struct"])
    total = off_strings + len(parts["strings"])
    head = HDR.pack(FDT_MAGIC, total, off_struct, off_strings, HDR.size,
                    parts["version"], parts["last_comp"], parts["boot_cpu"],
                    len(parts["strings"]), len(parts["struct"]))
    return head + rsv + b"\0" * (off_struct - HDR.size - len(rsv)) + parts["struct"] + parts["strings"]


def _name(strings: bytes, off: int) -> bytes:
    end = strings.find(b"\0", off)
    if end < 0:
        raise DtbError(f"字符串块偏移 {off} 处没有结尾 NUL")
    return strings[off:end]


def _root_child(st: bytes, strings: bytes, node: bytes):
    """定位根的直接子节点 `node`：返回 (节点体首标记的位置, [(值起始位, 值长, 属性名)])。"""
    pos = 0
    depth = 0
    while pos + 4 <= len(st):
        (tok,) = struct.unpack_from(">I", st, pos)
        pos += 4
        if tok == FDT_BEGIN_NODE:
            end = st.index(b"\0", pos)
            name = st[pos:end]
            pos += (end + 1 - pos + 3) & ~3
            # 进节点之前 depth 是 1 = 正要进的是根的直接子节点。
            is_target = depth == 1 and name == node
            depth += 1
            if is_target:
                return _node_props(st, strings, pos)
        elif tok == FDT_END_NODE:
            depth -= 1
        elif tok == FDT_PROP:
            (plen, _nameoff) = struct.unpack_from(">II", st, pos)
            pos += 8 + ((plen + 3) & ~3)
        elif tok == FDT_END:
            break
        elif tok != FDT_NOP:
            raise DtbError(f"结构块偏移 {pos - 4} 处出现未知的标记 {tok}")
    raise DtbError(f"根下没有直接子节点 {node.decode()}")


def _node_props(st: bytes, strings: bytes, body: int):
    """从节点体首标记扫到本节点的 END_NODE：返回 body 与本节点直属属性的 (值起始位, 值长, 属性名)。"""
    props = []
    depth = 1
    pos = body
    while pos + 4 <= len(st):
        (tok,) = struct.unpack_from(">I", st, pos)
        pos += 4
        if tok == FDT_BEGIN_NODE:
            end = st.index(b"\0", pos)
            pos += (end + 1 - pos + 3) & ~3
            depth += 1
        elif tok == FDT_END_NODE:
            depth -= 1
            if depth == 0:
                return body, props
        elif tok == FDT_PROP:
            (plen, nameoff) = struct.unpack_from(">II", st, pos)
            props.append((pos + 8, plen, _name(strings, nameoff)))   # 标记 = 值的起始位置
            pos += 8 + ((plen + 3) & ~3)
        elif tok not in (FDT_NOP, FDT_END):
            raise DtbError(f"结构块偏移 {pos - 4} 处出现未知的标记 {tok}")
    raise DtbError("结构块在节点闭合前用尽")


def _intern(strings: bytearray, name: bytes) -> int:
    """字符串块里已有 `name` 就回它的偏移，否则追加。"""
    hay = bytes(strings)
    off = 0
    while off < len(hay):
        end = hay.find(b"\0", off)
        if hay[off:end] == name:
            return off
        off = end + 1
    strings += name + b"\0"
    return len(hay)


def set_prop(blob: bytes, node: bytes, prop: bytes, value: int) -> bytes:
    """给根的直接子节点 `node` 设置 `prop`（u32 大端）。返回新的设备树字节串。"""
    parts = parse(blob)
    st = parts["struct"]
    strings = bytearray(parts["strings"])
    val = struct.pack(">I", value & 0xFFFF_FFFF)
    body, props = _root_child(st, bytes(strings), node)
    hits = [(mark, plen) for (mark, plen, name) in props if name == prop]
    if len(hits) > 1:
        raise DtbError(f"/{node.decode()} 里属性 {prop.decode()} 有 {len(hits)} 条，不猜取哪条")
    if hits:
        mark, plen = hits[0]
        if plen != 4:
            raise DtbError(f"/{node.decode()} 的 {prop.decode()} 长 {plen} 字节，不是 4")
        st = st[:mark] + val + st[mark + 4:]
    else:
        nameoff = _intern(strings, prop)
        st = st[:body] + struct.pack(">III", FDT_PROP, 4, nameoff) + val + st[body:]
    parts["struct"] = st
    parts["strings"] = bytes(strings)
    return build(parts)


def get_prop(blob: bytes, node: bytes, prop: bytes) -> int:
    """读根的直接子节点 `node` 的 `prop`（4 字节 u32）；缺席或长度不是 4 抛 DtbError。"""
    parts = parse(blob)
    _body, props = _root_child(parts["struct"], parts["strings"], node)
    hits = [(mark, plen) for (mark, plen, name) in props if name == prop]
    if len(hits) != 1:
        raise DtbError(f"/{node.decode()} 的属性 {prop.decode()} 有 {len(hits)} 条，期望 1 条")
    mark, plen = hits[0]
    if plen != 4:
        raise DtbError(f"/{node.decode()} 的 {prop.decode()} 长 {plen} 字节，不是 4")
    return struct.unpack_from(">I", parts["struct"], mark)[0]


def _fixture(deep: bool = False) -> bytes:
    """最小设备树：根下 `chosen`（一条 4 字节属性）与 `timer`（无属性）；deep = 另有一个挂在
    `soc` 之下的同名 `timer`，不算根的直接子节点。"""

    def node(name: bytes) -> bytes:
        raw = struct.pack(">I", FDT_BEGIN_NODE) + name + b"\0"
        return raw + b"\0" * ((-len(raw)) % 4)

    end = struct.pack(">I", FDT_END_NODE)
    st = node(b"") + node(b"chosen") + struct.pack(">III", FDT_PROP, 4, 0) + struct.pack(">I", 7) + end
    st += node(b"timer") + end
    if deep:
        st += node(b"soc") + node(b"timer") + end + end
    st += end + struct.pack(">I", FDT_END)
    return build({"rsv": struct.pack(">QQ", 0, 0), "struct": st, "strings": b"bootargs\0",
                  "version": 17, "last_comp": 16, "boot_cpu": 0})


def selftest() -> int:
    fails = []

    def check(name, cond):
        if not cond:
            fails.append(name)

    def rejects(name, fn):
        try:
            fn()
            fails.append(name)
        except DtbError:
            pass

    base = _fixture()
    deep = _fixture(deep=True)
    try:
        a = set_prop(base, b"timer", b"clock-frequency", 62_400_000)
        check("① 无属性节点加属性后回读", get_prop(a, b"timer", b"clock-frequency") == 62_400_000)
        check("① 头部魔数在位且长度自洽", struct.unpack_from(">II", a, 0)[0] == FDT_MAGIC
              and struct.unpack_from(">I", a, 4)[0] == len(a))
        check("① 兄弟节点的属性不动", get_prop(a, b"chosen", b"bootargs") == 7)
        b = set_prop(a, b"timer", b"clock-frequency", 24_000_000)
        check("② 在席属性改写后回读", get_prop(b, b"timer", b"clock-frequency") == 24_000_000)
        check("② 改写不增长结构块", len(parse(b)["struct"]) == len(parse(a)["struct"]))
        c = set_prop(base, b"chosen", b"clock-frequency", 1)
        check("③ 带属性节点加属性后回读", get_prop(c, b"chosen", b"clock-frequency") == 1)
        check("③ 原属性仍在", get_prop(c, b"chosen", b"bootargs") == 7)
        rejects("④ 节点缺席须拒", lambda: set_prop(base, b"nope", b"x", 1))
        rejects("④ 根不可作目标须拒", lambda: set_prop(base, b"", b"x", 1))
        rejects("④ 非设备树须拒", lambda: set_prop(b"\0" * 64, b"timer", b"x", 1))
        rejects("④ 读缺席属性须拒", lambda: get_prop(base, b"timer", b"clock-frequency"))
        rejects("④ 只有深层同名节点须拒", lambda: set_prop(_fixture_only_deep(), b"timer", b"x", 1))
        e = set_prop(deep, b"timer", b"clock-frequency", 3)
        check("④ 根下同名节点被改写、只多一条属性", get_prop(e, b"timer", b"clock-frequency") == 3
              and len(parse(e)["struct"]) == len(parse(deep)["struct"]) + 16)
        d = set_prop(c, b"timer", b"clock-frequency", 2)
        check("⑤ 两节点同名属性各自回读", get_prop(d, b"timer", b"clock-frequency") == 2
              and get_prop(d, b"chosen", b"clock-frequency") == 1)
        check("⑤ 属性名在字符串块只一份", parse(d)["strings"].count(b"clock-frequency\0") == 1)
        rejects("⑥ 值长不是 4 字节须拒", lambda: set_prop(_eight_byte(), b"timer", b"wide", 1))
    except (DtbError, struct.error, ValueError) as exc:
        fails.append(f"自检抛异常：{exc}")
    if fails:
        print("dtb_set_prop selftest FAIL: " + "；".join(fails), file=sys.stderr)
        return 1
    print("dtb_set_prop selftest: PASS（6 面：无属性节点加属性 / 在席改写 / 带属性节点前置 / "
          "六条拒绝面 / 深层同名不认 / 字符串去重）")
    return 0


def _fixture_only_deep() -> bytes:
    """根下没有 `timer`，只有挂在 `soc` 之下的同名节点——以 `timer` 为目标须被拒。"""
    end = struct.pack(">I", FDT_END_NODE)

    def node(name: bytes) -> bytes:
        raw = struct.pack(">I", FDT_BEGIN_NODE) + name + b"\0"
        return raw + b"\0" * ((-len(raw)) % 4)

    st = node(b"") + node(b"soc") + node(b"timer") + end + end + end + struct.pack(">I", FDT_END)
    return build({"rsv": struct.pack(">QQ", 0, 0), "struct": st, "strings": b"",
                  "version": 17, "last_comp": 16, "boot_cpu": 0})


def _eight_byte() -> bytes:
    """`/timer` 带 8 字节属性 `wide` 的设备树——改写它须被拒。"""
    end = struct.pack(">I", FDT_END_NODE)

    def node(name: bytes) -> bytes:
        raw = struct.pack(">I", FDT_BEGIN_NODE) + name + b"\0"
        return raw + b"\0" * ((-len(raw)) % 4)

    st = (node(b"") + node(b"timer") + struct.pack(">III", FDT_PROP, 8, 0) + struct.pack(">Q", 1)
          + end + end + struct.pack(">I", FDT_END))
    return build({"rsv": struct.pack(">QQ", 0, 0), "struct": st, "strings": b"wide\0",
                  "version": 17, "last_comp": 16, "boot_cpu": 0})


def main(argv) -> int:
    if len(argv) == 2 and argv[1] in ("--selftest", "--self-test"):
        return selftest()
    if len(argv) != 6:
        print("用法: python3 tools/dtb_set_prop.py <输入.dtb> <输出.dtb> <根下子节点名> <属性名> <u32 值>", file=sys.stderr)
        return 2
    src, dst, node, prop, value = argv[1:6]
    try:
        want = int(value, 0) & 0xFFFF_FFFF
        new = set_prop(open(src, "rb").read(), node.encode(), prop.encode(), want)
        got = get_prop(new, node.encode(), prop.encode())
        if got != want:
            raise DtbError(f"回读值 {got} 与写入值 {want} 不同")
        open(dst, "wb").write(new)
    except (OSError, ValueError, DtbError, struct.error) as exc:
        print(f"dtb_set_prop: FAIL: {exc}", file=sys.stderr)
        return 1
    print(f"dtb_set_prop: ok /{node} {prop} = {want}（{len(new)} 字节 → {dst}）")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
