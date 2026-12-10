#!/usr/bin/env python3
r"""tlsscan——rootfs TLS lint 门 + census 审计（T-1 §1，
docs/T-1实施设计草案-v1.0.md；崩因背景见 docs/法证-TLS原位方案崩因归因.md）。

用法：
  tlsscan.py --check <rootfs.cpio>   FAIL 门（挂 justfile build-user 的
                                     mkcpio 步之后——smoke/check/run 全经
                                     build-user = CI 自然被护）
  tlsscan.py --audit [rootfs.cpio]   census 恒绿清单 + adrp 同页计数审计行
                                     （挂 just test-host；只审计不 FAIL；
                                     rootfs.cpio 缺席打跳过不 FAIL）
  tlsscan.py --selftest              合成 ELF 向量钉判定逻辑（挂 test-host，
                                     mkfat --selftest 同位先例）

--check 每 ELF 三条判据（解析 cpio 含递归 app/*.bap 内层；bin/* 条目必须
是 ELF64 LE、.bap 必须是可解析 cpio——畸形即 FAIL，loud not silent）：
  F1 放置可行性 = tls_place 的 python 逐行镜像（同 CAP 同算术）。
     FAIL ⟺ crt0 运行期 berry_tls_setup 的 placement None → brk #0x7C1
     会被引爆——无任意阈值。
  F2 .tdata 文件字节含指向 TLS 窗 [p_vaddr, p_vaddr+memsz) 的 u64 自指针
     （实测零基线 0/38——拷贝式迁移后镜像原位指针即悬垂直址，出现即 FAIL）。
  F3 PT_TLS 装载侧可提取（appspawn TLS 寄存器协议刀 2026-11-22 改写）：
     crt0 不再自走 ehdr（__ehdr_start 走查退役——X-4e 失败类灭绝），PT_TLS
     四元组由 berry-loader elf_head 首窗单源提取经 process_start x6 递子
     入口 x2..x5。镜像装载侧提取门（对拍 berry-loader elf_head 新面）：
     ① phdr 表在装载首窗内（phoff+phnum*56 ≤ 4096——出窗 = elf_head
     Truncated 拒载，或 PT_TLS 静默不可见）；② filesz ≤ memsz；③
     vaddr+memsz 不溢出且 ≤ USER_TOP。旧「ELF 头在段内/exec 族/0x1000
     平像豁免」条款整体退役——布局无关（任意链接布局下协议恒成立）。

**python/rust 双份算术（义务注记）**：TLS_ARENA_CAP 与 tls_place 放置算术
逐行镜像 `user/berry-tls/src/lib.rs`（消费方 = berry-libc crt0 的
berry_tls_setup）——改任一侧后必须同步另一侧；两侧同向量钉板
（4080 恰合/4081 溢/align32 边界，见 --selftest 与 berry-tls
#[cfg(test)] mod tests）。镜像基准 base=0 = 真实 16 对齐 arena 的 worst
case（align ≥ 32 时 base=0 最大化 data−base；align ≤ 16 时两者同得 0x10）。

census 审计关键认知：拷贝式落地后 .tbss∩文件字节重叠**变无害**（主线程
TLS 窗已搬进 arena，镜像原位字节不再被读）——「污染即 FAIL」门会永久红
24 件，census 只配审计不配 FAIL。adrp 同页计数同样只审计（法证：9 处
同页全为窗外 .data.rel.ro/.data 假阳性）。
"""
import os
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from mkapp import Reject, _cpio_entries, _cpio_entries_typed  # noqa: E402（解码单源：X-3c 4096 垫几何）
from mkcpio import (  # noqa: E402（单编码器纪律：合成档与链接词法复用，不长第二套）
    MODE_REG,
    MODE_SYMLINK,
    SYMLINK_HOP_MAX,
    build_archive,
    build_archive_with_modes,
    symlink_resolve,
)

S_IFMT = 0o170000
S_IFLNK = 0o120000

# ---- python 侧镜像（对账锚点：user/berry-tls/src/lib.rs）----
# 改本常量/算术必须同步 rust 侧（义务注记双向点名）。
TLS_ARENA_CAP = 4096

PT_LOAD = 1
PT_TLS = 7
PF_X = 1


def tls_place(base: int, cap: int, filesz: int, memsz: int, align: int):
    """berry_tls::tls_place 的逐行镜像（同拒绝面/同算术）。"""
    if align == 0 or (align & (align - 1)) != 0:
        return None  # 非 2 幂（0 显式拒：幂检对 0 失明）
    if filesz > memsz:
        return None
    data = (base + 0x10 + align - 1) & ~(align - 1)
    if data + memsz > base + cap:
        return None
    return data


# ---- cpio newc 解码（单源 = mkapp._cpio_entries，宿主侧唯一解码器；
#      X-3c 起头+名/数据垫 4096。本地旧 4 垫步进 = 几何第二套，rootfs
#      垫页化后即撞（build-user 实证），已删）----


def parse_cpio_typed(blob: bytes):
    """newc 归档 → [(name bytes, mode int, data bytes)]；walk 到 TRAILER!!! 即停。"""
    try:
        return _cpio_entries_typed(blob)
    except Reject as e:
        raise ValueError(f"cpio: {e}") from e


def parse_cpio(blob: bytes):
    """newc 归档 → [(name bytes, data bytes)]；walk 到 TRAILER!!! 即停。
    Reject → ValueError 翻译：iter_rootfs 的 .bap 内层面捕 ValueError。"""
    try:
        return _cpio_entries(blob)
    except Reject as e:
        raise ValueError(f"cpio: {e}") from e


# ---- ELF 面 ----


class Elf:
    """ELF64 LE 只读视图：phdrs + 供 F2/audit 的文件字节。"""

    def __init__(self, blob: bytes, name: str):
        self.name = name
        self.blob = blob
        if blob[:4] != b"\x7fELF":
            raise ValueError("非 ELF（magic）")
        if blob[4] != 2 or blob[5] != 1:
            raise ValueError("非 ELF64/LE")
        if len(blob) < 64:
            raise ValueError("ehdr 截断")
        (self.phoff,) = struct.unpack_from("<Q", blob, 0x20)
        (phentsize, phnum) = struct.unpack_from("<HH", blob, 0x36)
        self.e_phoff = self.phoff
        self.e_phnum = phnum
        self.e_phentsize = phentsize
        self.phdrs = []
        for i in range(phnum):
            p = self.phoff + i * phentsize
            if p + 56 > len(blob):
                raise ValueError(f"phdr[{i}] 截断")
            (ptype, flags) = struct.unpack_from("<II", blob, p)
            (offset, vaddr) = struct.unpack_from("<QQ", blob, p + 8)
            (filesz, memsz, align) = struct.unpack_from("<QQQ", blob, p + 0x20)
            self.phdrs.append(
                {
                    "type": ptype,
                    "flags": flags,
                    "offset": offset,
                    "vaddr": vaddr,
                    "filesz": filesz,
                    "memsz": memsz,
                    "align": align,
                }
            )

    def ptls(self):
        for p in self.phdrs:
            if p["type"] == PT_TLS:
                return p
        return None

    def file_bytes(self, vaddr: int, n: int) -> bytes:
        """虚拟窗 [vaddr, vaddr+n) 的文件背书字节（无背书页返回 None）。"""
        for p in self.phdrs:
            if p["type"] != PT_LOAD:
                continue
            base, span = p["vaddr"], p["filesz"]
            if base <= vaddr and vaddr + n <= base + span:
                off = p["offset"] + (vaddr - base)
                if off + n > len(self.blob):
                    return None
                return self.blob[off:off + n]
        return None


def check_elf(name: str, blob: bytes) -> list:
    """F1/F2/F3 三判据 → FAIL 理由清单（空 = 过）。畸形 ELF 也是 FAIL。"""
    try:
        elf = Elf(blob, name)
    except ValueError as e:
        return [f"{name}: 非可解析 ELF64 LE（{e}）"]
    fails = []
    # F3（v2——appspawn TLS 寄存器协议刀 2026-11-22）：PT_TLS 装载侧可提取。
    # crt0 的 __ehdr_start 自走查已退役（X-4e 失败类灭绝——运行期 PT_TLS
    # 唯一真源 = berry-loader elf_head 首窗提取，经 process_start x6 递
    # 子入口 x2..x5）。本门镜像装载侧提取约束（对拍 elf_head 新面）：
    # ① phdr 表在首窗（出窗 = elf_head Truncated 拒载 / PT_TLS 静默不可见
    # → std bin 静默失去 TLS）；②③ 几何界检（filesz ≤ memsz、vaddr+memsz
    # ≤ USER_TOP）。布局无关——旧 exec 族/0x1000 平像豁免条款退役。
    LOADER_FIRST_WIN = 4096  # berry-exec spawn_rootfs_elf 的 ELF_WIN 首窗
    USER_TOP = 1 << 39  # berry-loader 同值（对拍锚点）
    phend = elf.e_phoff + elf.e_phnum * 56
    if phend > LOADER_FIRST_WIN:
        fails.append(
            f"{name}: F3 phdr 表出装载首窗（phend={phend} > {LOADER_FIRST_WIN}）——"
            "elf_head Truncated 拒载或 PT_TLS 静默不可见（装载侧协议刀）"
        )
    tls = elf.ptls()
    if tls is None:
        return fails  # 无 PT_TLS：crt0 空操作面，免疫
    vaddr, filesz, memsz, align = (
        tls["vaddr"], tls["filesz"], tls["memsz"], tls["align"],
    )
    if filesz > memsz or vaddr + memsz > USER_TOP:
        fails.append(
            f"{name}: F3 PT_TLS 几何过界 filesz={filesz} memsz={memsz} "
            f"vaddr={vaddr:#x}（装载侧 elf_head BadSegment 同口径）"
        )
    # F1：放置可行性（python 镜像，base=0 = worst case，见模块头注）。
    if tls_place(0, TLS_ARENA_CAP, filesz, memsz, align) is None:
        fails.append(
            f"{name}: F1 放置溢出 memsz={memsz} align={align} "
            f"cap={TLS_ARENA_CAP}（crt0 brk #0x7C1 面实际可达）"
        )
    # F2：.tdata 文件字节里的 TLS 窗自指针（拷贝式下 = 悬垂直址）。
    if filesz > 0:
        tdata = elf.file_bytes(vaddr, filesz)
        if tdata is None:
            fails.append(f"{name}: .tdata 窗无文件背书（p_offset/filesz 畸形）")
        else:
            lo, hi = vaddr, vaddr + memsz
            for i in range(0, len(tdata) - 7):
                (v,) = struct.unpack_from("<Q", tdata, i)
                if lo <= v < hi:
                    fails.append(
                        f"{name}: F2 .tdata@+{i:#x} 自指针 {v:#x} "
                        f"落 TLS 窗 [{lo:#x},{hi:#x})"
                    )
                    break
    return fails


# ---- census / adrp 审计（--audit；只审计不 FAIL）----


def adrp_same_page_hits(elf: Elf) -> int:
    """执行段内 adrp 解算页与 TLS 窗相交的计数（AArch64 解码；假阳性
    （同页窗外 .data.rel.ro/.data）已知无害——审计行不设门）。"""
    tls = elf.ptls()
    if tls is None:
        return 0
    lo, hi = tls["vaddr"], tls["vaddr"] + tls["memsz"]
    hits = 0
    for p in elf.phdrs:
        if p["type"] != PT_LOAD or not (p["flags"] & PF_X):
            continue
        seg = elf.blob[p["offset"]:p["offset"] + p["filesz"]]
        for i in range(0, len(seg) - 3, 4):
            (insn,) = struct.unpack_from("<I", seg, i)
            if insn & 0x9F00_0000 != 0x9000_0000:
                continue
            immlo = (insn >> 29) & 3
            immhi = (insn >> 5) & 0x7FFF
            imm = (immhi << 2) | immlo
            if imm & (1 << 20):
                imm -= 1 << 21
            pc = p["vaddr"] + i
            page = pc & ~0xFFF
            target = page + (imm << 12)
            if target < hi and target + 0x1000 > lo:
                hits += 1
    return hits


def census_line(name: str, blob: bytes) -> str:
    """单 ELF census 审计行（恒绿）。"""
    try:
        elf = Elf(blob, name)
    except ValueError as e:
        return f"  {name}: 非 ELF（{e}）——不判"
    tls = elf.ptls()
    if tls is None:
        return f"  {name}: 无 PT_TLS（免疫面）"
    v, f, m, a = tls["vaddr"], tls["filesz"], tls["memsz"], tls["align"]
    # 法证判定法：.tbss 窗 [v+f, v+m) 落 PT_LOAD filesz 文件背书内且非零
    # → 拷贝式前「带毒形态」（现无害，census 只审计）。
    w0, w1 = v + f, v + m
    shape = "纯 .tbss 尾外零区（结构性干净形态）"
    if w1 > w0:
        win = elf.file_bytes(w0, w1 - w0)
        if win is not None:
            shape = (
                "旧带毒形态（.tbss∩文件背书非零——拷贝式后无害）"
                if any(win) else "文件背书零字节形态"
            )
    adrp = adrp_same_page_hits(elf)
    return (
        f"  {name}: PT_TLS vaddr={v:#x} filesz={f:#x} memsz={m:#x} "
        f"align={a:#x}；{shape}；adrp 同页入窗 {adrp} 处（假阳性已知）"
    )


# ---- 各入口 ----


def iter_rootfs(path: str):
    """rootfs.cpio → [(entry name str, ELF bytes or None, err str or None, mode int)]；app/*.bap 递归。"""
    with open(path, "rb") as fh:
        blob = fh.read()
    for name, mode, data in parse_cpio_typed(blob):
        n = name.decode("ascii", "replace")
        if n.startswith("app/") and n.endswith(".bap") and (mode & S_IFMT) != S_IFLNK:
            try:
                inner = parse_cpio_typed(data)
            except ValueError as e:
                yield (n, None, f"（.bap 解析失败：{e}）", mode)
                continue
            for iname, imode, idata in inner:
                if iname.startswith(b"bin/"):
                    yield (f"{n}!{iname.decode('ascii', 'replace')}", idata, None, imode)
        else:
            yield (n, data, None, mode)


def do_check(path: str) -> int:
    fails = []
    n_elf = 0
    n_sym = 0
    # 第一趟收全归档顶层名表（用于校验 bin/* 符号链接最终必须落到一个合法 ELF）。
    items = list(iter_rootfs(path))
    reg_elfs: set[str] = set()
    symlinks: dict[str, str] = {}
    for name, data, err, mode in items:
        if err is not None:
            fails.append(f"{name}: {err}")
            continue
        if (mode & S_IFMT) == S_IFLNK:
            n_sym += 1
            try:
                target = data.decode("utf-8")
            except UnicodeDecodeError:
                fails.append(f"{name}: 符号链接目标非 UTF-8")
                continue
            if not target or "\x00" in target:
                fails.append(f"{name}: 符号链接目标空或含 NUL")
                continue
            symlinks[name] = target
            continue
        if data[:4] == b"\x7fELF":
            n_elf += 1
            reg_elfs.add(name)
            fails += check_elf(name, data)
        elif name.startswith("bin/"):
            fails.append(f"{name}: bin/ 条目非 ELF（头 4 字节 {data[:4]!r}）")
    # 校验每条 bin/* 符号链接：必须 ≤ SYMLINK_HOP_MAX 跳落到一个真 ELF 条目。
    for name, target in symlinks.items():
        if not name.startswith("bin/"):
            continue
        cur, cur_target, landed = name, target, False
        for _ in range(SYMLINK_HOP_MAX):
            nxt = symlink_resolve(cur, cur_target)
            if nxt is None:
                fails.append(f"{name}: 符号链接目标非法（{target!r}）")
                break
            if nxt in reg_elfs:
                landed = True
                break
            if nxt in symlinks:
                cur, cur_target = nxt, symlinks[nxt]
                continue
            fails.append(f"{name}: 符号链接悬空或未指向 ELF（{target!r} -> {nxt!r}）")
            break
        else:
            fails.append(f"{name}: 符号链接成环或超过 {SYMLINK_HOP_MAX} 跳上限（{target!r}）")
    if fails:
        for f in fails:
            print(f"tlsscan: FAIL {f}")
        print(f"tlsscan: {len(fails)} 处 FAIL（F1/F2/F3 门）")
        return 1
    sym_note = f" + x{n_sym} 符号链接" if n_sym else ""
    print(f"tlsscan: {os.path.basename(path)} x{n_elf} ELF{sym_note} 全过（F1 放置/F2 自指针/F3 PT_TLS 装载侧可提取）")
    return 0


def do_audit(path: str) -> int:
    if not os.path.isfile(path):
        print(f"tlsscan audit: 跳过（{path} 缺席——先 just build-user）")
        return 0
    print(f"tlsscan audit: census（恒绿——拷贝式后 .tbss∩文件字节无害，只审计）")
    for name, data, err, mode in iter_rootfs(path):
        if (mode & S_IFMT) == S_IFLNK:
            print(f"  {name}: 符号链接 -> {data.decode('utf-8', 'replace')}")
            continue
        if err is not None or data[:4] != b"\x7fELF":
            print(f"  {name}: 非 ELF/畸形——不判")
            continue
        print(census_line(name, data))
    return 0


# ---- selftest：合成 ELF 向量钉判定逻辑（与 berry-tls host 测同向量）----


def mk_phdr(ptype: int, vaddr: int, filesz: int, memsz: int, align: int,
            offset: int = 0, flags: int = 5) -> bytes:
    p = bytearray(56)
    struct.pack_into("<II", p, 0, ptype, flags)
    struct.pack_into("<QQ", p, 8, offset, vaddr)
    struct.pack_into("<QQQ", p, 0x20, filesz, memsz, align)
    return bytes(p)


def mk_elf(phdrs) -> bytes:
    """ehdr(64) + 56B phdr 串（标准形态：文件 = 头 + phdrs + 段数据）。"""
    e = bytearray(64)
    e[:4] = b"\x7fELF"
    e[4], e[5] = 2, 1
    struct.pack_into("<Q", e, 0x20, 64)  # e_phoff
    struct.pack_into("<HH", e, 0x36, 56, len(phdrs))
    out = bytes(e) + b"".join(phdrs)
    return out


def tls_elf(vaddr: int, filesz: int, memsz: int, align: int,
            tdata: bytes = b"") -> bytes:
    """真实形态单 TLS ELF：PT_LOAD 盖全文件 + PT_TLS 窗背书 .tdata
    （.tdata 落 LOAD 文件尾，off = 头+双 phdr；真 ELF 同形——PT_TLS
    恒在 PT_LOAD 文件背书区内）。"""
    data_off = 64 + 2 * 56
    if len(tdata) < filesz:  # 向量自洽：filesz 必有等量文件背书（真 ELF 同形）
        tdata += b"\0" * (filesz - len(tdata))
    load = mk_phdr(PT_LOAD, vaddr - data_off, data_off + len(tdata),
                   data_off + len(tdata), 0x1000, offset=0, flags=6)
    tls = mk_phdr(PT_TLS, vaddr, filesz, memsz, align, offset=data_off)
    return mk_elf([load, tls]) + tdata


def expect(label: str, got, want) -> int:
    ok = got == want
    print(f"  selftest {'过（预期）' if ok else 'FAIL'}: {label} → {got!r}")
    return 0 if ok else 1


def selftest() -> int:
    bad = 0
    print("  —— tls_place python 镜像（对拍 berry_tls::tls_place 同向量）——")
    bad += expect("镜像家族形状 align=8", tls_place(0x5000, TLS_ARENA_CAP, 0x258, 0x301, 8), 0x5010)
    bad += expect("镜像 4080 恰合", tls_place(0, TLS_ARENA_CAP, 0, 4080, 8), 0x10)
    bad += expect("镜像 4081 溢", tls_place(0, TLS_ARENA_CAP, 0, 4081, 8), None)
    bad += expect("镜像 align32 边界 4064 恰合", tls_place(0, TLS_ARENA_CAP, 0, 4064, 32), 0x20)
    bad += expect("镜像 align32 边界 4065 溢", tls_place(0, TLS_ARENA_CAP, 0, 4065, 32), None)
    bad += expect("镜像非 2 幂拒", tls_place(0, TLS_ARENA_CAP, 0, 8, 3), None)
    bad += expect("镜像 align=0 拒", tls_place(0, TLS_ARENA_CAP, 0, 8, 0), None)
    bad += expect("镜像 filesz>memsz 拒", tls_place(0, TLS_ARENA_CAP, 100, 50, 8), None)

    print("  —— F1/F2 全链（check_elf 合成 ELF）——")
    bad += expect("F1 家族形状过", check_elf("t", tls_elf(0x300000, 0x258, 0x301, 8)), [])
    bad += expect("F1 4081 溢 FAIL", bool(check_elf("t", tls_elf(0x300000, 0, 4081, 8))),
                  True)
    bad += expect("F1 align32 4065 溢 FAIL",
                  bool(check_elf("t", tls_elf(0x300000, 0, 4065, 32))), True)
    bad += expect("F1 无 PT_TLS 免疫", check_elf("t", mk_elf([mk_phdr(PT_LOAD, 0x1000, 0x100, 0x100, 0x1000)])), [])
    # F3 v2（装载侧协议刀 2026-11-22）：布局无关——无头 exec 形/0x1000 平像
    # 形都不再拦（运行期不读 ehdr）；负例 = PT_TLS 几何过界 + phdr 出首窗。
    bad += expect("F3 v2 无头无 TLS 过（协议族）",
                  check_elf("t", mk_elf([mk_phdr(PT_LOAD, 0x200000, 0x100, 0x100,
                                                       0x1000, offset=0x1000)])),
                  [])
    bad += expect("F3 v2 头段内过",
                  check_elf("t", mk_elf([mk_phdr(PT_LOAD, 0x200000, 0x100, 0x100,
                                                0x1000, offset=0)])),
                  [])
    bad += expect("F3 v2 平像形过",
                  check_elf("t", mk_elf([mk_phdr(PT_LOAD, 0x1000, 0x100, 0x100,
                                                0x1000, offset=0x1000)])),
                  [])
    bad += expect("F3 v2 filesz>memsz FAIL",
                  bool(check_elf("t", tls_elf(0x300000, 100, 50, 8))),
                  True)
    bad += expect("F3 v2 vaddr+memsz 越 USER_TOP FAIL",
                  bool(check_elf("t", tls_elf(1 << 39, 0, 16, 8))),
                  True)
    # phdr 表出装载首窗（64 + 73×56 = 4152 > 4096——装载侧 elf_head 首窗
    # 只读 4KB，出窗 = Truncated 拒载/PT_TLS 静默不可见）。
    wide = mk_elf([mk_phdr(PT_LOAD, 0x1000, 0x100, 0x100, 0x1000, offset=0)]
                  + [mk_phdr(0x6ffffffb, 0, 0, 0, 0) for _ in range(72)])
    bad += expect("F3 v2 phdr 出首窗 FAIL", bool(check_elf("t", wide)), True)
    # F2：.tdata 内嵌指向 TLS 窗的 u64 自指针（拷贝式下悬垂直址）。
    bad += expect("F2 自指针 FAIL",
                  bool(check_elf("t", tls_elf(0x300000, 16, 32, 8,
                                              tdata=struct.pack("<QQ", 0x300008, 0)))),
                  True)
    bad += expect(
        "F2 窗外指针过",
        check_elf("t", tls_elf(0x300000, 16, 32, 8,
                               tdata=struct.pack("<QQ", 0x400000, 0))),
        [],
    )

    print("  —— cpio 面（解码 + .bap 递归；编码复用 mkcpio 单源）——")
    good = tls_elf(0x300000, 0x258, 0x301, 8)
    over = tls_elf(0x300000, 0, 4081, 8)
    bap_bad = build_archive([(b"bin/inner", over), (b"manifest.toml", b"[app]\n")])
    bap_ok = build_archive([(b"bin/inner", good), (b"manifest.toml", b"[app]\n")])
    cases = [
        ("cpio F1 溢 FAIL", [(b"bin/good", good), (b"bin/over", over)], 1),
        ("cpio 全过", [(b"bin/good", good)], 0),
        (".bap 递归 F1 FAIL", [(b"app/T.bap", bap_bad), (b"bin/good", good)], 1),
        (".bap 递归全过", [(b"app/T.bap", bap_ok), (b"bin/good", good)], 0),
        ("bin/ 非 ELF FAIL", [(b"bin/notelf", b"#!/bin/sh\n")], 1),
    ]
    import contextlib
    import io
    import tempfile

    with tempfile.NamedTemporaryFile(suffix=".cpio", delete=False) as tf:
        tmp = tf.name
    try:
        for label, items, want in cases:
            with open(tmp, "wb") as fh:
                fh.write(build_archive(items))
            with contextlib.redirect_stdout(io.StringIO()):  # 静音内层门输出
                got = do_check(tmp)
            bad += expect(label, got, want)
        # 符号链接门（uubox 多入口刀）：合法链接放行，悬空/成环/指向非 ELF 一律 FAIL。
        sym_cases = [
            ("bin/ 符号链接落合法 ELF 全过", [
                (b"bin/uubox", good, MODE_REG),
                (b"bin/ls", b"uubox", MODE_SYMLINK),
                (b"bin/dir", b"ls", MODE_SYMLINK),
            ], 0),
            ("bin/ 符号链接悬空 FAIL", [
                (b"bin/uubox", good, MODE_REG),
                (b"bin/ls", b"missing", MODE_SYMLINK),
            ], 1),
            ("bin/ 符号链接成环 FAIL", [
                (b"bin/uubox", good, MODE_REG),
                (b"bin/a", b"b", MODE_SYMLINK),
                (b"bin/b", b"a", MODE_SYMLINK),
            ], 1),
            ("bin/ 符号链接指向非 ELF FAIL", [
                (b"etc/note", b"hello", MODE_REG),
                (b"bin/ls", b"../etc/note", MODE_SYMLINK),
            ], 1),
        ]
        for label, items, want in sym_cases:
            with open(tmp, "wb") as fh:
                fh.write(build_archive_with_modes(items))
            with contextlib.redirect_stdout(io.StringIO()):
                got = do_check(tmp)
            bad += expect(label, got, want)
    finally:
        os.unlink(tmp)

    if bad:
        print(f"tlsscan selftest: FAIL x{bad}")
        return 1
    print("tlsscan selftest: ok")
    return 0


def main() -> int:
    args = sys.argv[1:]
    if args[:1] == ["--check"] and len(args) == 2:
        return do_check(args[1])
    if args[:1] == ["--audit"] and len(args) <= 2:
        return do_audit(args[1] if len(args) == 2 else "rootfs.cpio")
    if args == ["--selftest"]:
        return selftest()
    sys.stderr.write(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
