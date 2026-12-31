#!/usr/bin/env python3
"""berry- 命名 inventory v2（只读全仓 git-tracked Cargo 清单，不构建）。

口径（docs/命名与前缀规范-v1.1.md §契约/§例外白名单）：
- scope 按路径分：tools / user / drivers / bootloader / root（根 workspace 成员与
  顶层 crate）/ standalone（自带 [workspace] 的独立小工作区）。
- crate/包/工具 = `berry-`；例外精确绑定 (Cargo.toml 路径, 名称)，旧名出现在其他
  路径、例外没有对应 observed 行、或新增未登记的非 berry- 包/命令，都判违规。
- 规范白名单按**路径规则**落地（不写死名单）：`user/bins/<d>/` 与 `drivers/bins/<d>/`
  的包名 == 目录名 = 仓内守护/测试/演示/POSIX/应用 bin 短名；`user/bins/uu/**` =
  uu/ POSIX 命令族；bootloader 的 BerryBoot/BerryDump 组件专名。包名与目录名不等
  （别名）即违规。
- workspace 归属按最近的 [workspace] 声明核对，不推断 Cargo 依赖图。既非成员、
  非 exclude、也非独立根的清单一律违规；短名白名单不豁免归属检查。
"""
from __future__ import annotations
import argparse, json, subprocess, sys, tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCHEMA = "berry.naming.v2"
WORKSPACE_ROOTS = ("Cargo.toml", "user/Cargo.toml", "drivers/Cargo.toml")
# 历史独立工具包（tools）：本门记录而不伪装成已完成改名；新包不得加入此表。
PACKAGE_LEGACY = {
    ("tools/bctsrun/Cargo.toml", "bctsrun"): "历史 BCTS runner，保持 CLI 兼容",
    ("tools/berry/Cargo.toml", "berry"): "历史 berry 工具聚合包，保持工作区兼容",
    ("tools/berryassemble/Cargo.toml", "berryassemble"): "历史装配器包，CLI 已使用 berry-assemble",
    ("tools/elf2flat/Cargo.toml", "elf2flat"): "历史 ELF 工具包，构建链兼容",
    ("tools/elf2pe/Cargo.toml", "elf2pe"): "历史 ELF/PE 工具包，构建链兼容",
    ("tools/gensourceindex/Cargo.toml", "gensourceindex"): "历史源码索引工具包，构建链兼容",
    ("tools/mkapp/Cargo.toml", "mkapp"): "历史应用打包工具包，脚本链兼容",
    ("tools/mkcpio/Cargo.toml", "mkcpio"): "历史 CPIO 工具包，镜像链兼容",
    ("tools/mkfat/Cargo.toml", "mkfat"): "历史 FAT 工具包，镜像链兼容",
    ("tools/mkimage/Cargo.toml", "mkimage"): "历史镜像工具包，发布链兼容",
    # bootloader：BerryBoot/BerryDump 组件专名的 crate 形（存量零迁移）
    ("bootloader/berryboot/app/Cargo.toml", "berryboot"): "组件专名 BerryBoot 的 crate 形（存量）",
    ("bootloader/berrydump/app/Cargo.toml", "berrydump"): "组件专名 BerryDump 的 crate 形（存量）",
    # user：非 bins 生态的存量短名（CLI 名 / 宿主测试 crate / 兼容层与集成 crate）
    ("user/bins/berryctl/Cargo.toml", "berryctl"): "用户天天敲的 CLI 名 berryctl（同 bsh 短名逻辑，无连字符）",
    ("user/bins/fsmgr/host/fake-sys/Cargo.toml", "fsmgr-fake-sys"): "fsmgr 宿主测试桩 crate（随宿主小工作区）",
    ("user/bins/fsmgr/host/fat-host/Cargo.toml", "fsmgr-fat-host"): "fsmgr 宿主 FAT 夹具 crate（随宿主小工作区）",
    ("user/compat/linux_runner/Cargo.toml", "linux-runner"): "兼容层 crate（Linux runner）",
    ("user/compat/wayland-bridge/Cargo.toml", "compat-wayland-bridge"): "兼容层 crate（Wayland 桥）",
    ("user/pm-integration/Cargo.toml", "pm-integration"): "策略管理集成测试 crate",
}
BIN_LEGACY = {
    ("tools/berry/Cargo.toml", "berry"): "历史聚合命令",
    ("tools/berryassemble/Cargo.toml", "berryassemble"): "历史装配命令，输出名保持 berry-assemble",
    ("tools/elf2flat/Cargo.toml", "elf2flat"): "历史构建命令",
    ("tools/elf2pe/Cargo.toml", "elf2pe"): "历史构建命令",
    ("tools/gensourceindex/Cargo.toml", "gensourceindex"): "历史源码索引命令",
    ("tools/mkcpio/Cargo.toml", "mkcpio"): "历史镜像命令",
    ("tools/mkfat/Cargo.toml", "mkfat"): "历史 FAT 命令",
    ("tools/mkimage/Cargo.toml", "mkimage"): "历史镜像命令",
    ("tools/repro_diff/Cargo.toml", "repro-diff"): "发布复现差异命令",
    ("tools/timestamp_lint/Cargo.toml", "timestamp-lint"): "发布时间戳命令",
    ("bootloader/berrydump/app/Cargo.toml", "berrydump-x86"): "组件专名 BerryDump 的 x86 EFI 命令",
    ("user/bins/berryctl/Cargo.toml", "berryctl"): "用户天天敲的 CLI 命令 berryctl",
    ("user/berry-tzdb/Cargo.toml", "tzdb-bake"): "berry-tzdb 包内宿主烘焙工具（包名合规）",
}
# 反向核对真实 exclude，不参与 membership 判定、不放行漂移。撤销保留驱动或
# 上游补丁时须同步撤掉对应约束；具体原因随各自工作区清单维护。
REQUIRED_EXCLUSIONS = (
    ("drivers/Cargo.toml", "bins/vgpud", "vgpud"),
    ("user/bins/uu/Cargo.toml", "vendor/uu_wc", "uu_wc"),
)


def files():
    p = subprocess.run(["git", "ls-files", "-z", "--", "*/Cargo.toml", "Cargo.toml"], cwd=ROOT, check=True, stdout=subprocess.PIPE)
    return [Path(x) for x in p.stdout.decode().split("\0") if x]


def parse(path: Path, text: str | None = None):
    lines = (text if text is not None else path.read_text()).splitlines()
    section = None; packages=[]; bins=[]
    for no, line in enumerate(lines, 1):
        s=line.partition("#")[0].strip()
        if s.startswith("[") and s.endswith("]"):
            section=s; continue
        if "=" in s and s.split("=",1)[0].strip() == "name":
            val=s.split("=",1)[1].strip()
            if len(val)>=2 and val[0] in "\"'" and val[-1]==val[0]: val=val[1:-1]
            if section=="[package]": packages.append((no,val))
            elif section=="[[bin]]": bins.append((no,val))
    return packages,bins


def workspaces(paths):
    """读取显式成员与排除项；读坏的清单不能静默改归上层工作区。"""
    out = {}
    for p in paths:
        try:
            data = tomllib.loads((ROOT / p).read_text(encoding="utf-8"))
        except tomllib.TOMLDecodeError as exc:
            raise ValueError(f"{p}: {exc}") from exc
        if isinstance(data.get("workspace"), dict):
            w = data["workspace"]
            for key in ("members", "exclude"):
                entries = w.get(key, [])
                if not isinstance(entries, list) or not all(isinstance(x, str) and x for x in entries):
                    raise ValueError(f"{p}: workspace.{key} 须为目录字符串数组")
            out[p.as_posix()] = (w.get("members", []), w.get("exclude", []))
    return out


def membership(path: Path, roots: dict):
    """root / own-workspace / member / excluded / drift + 所属 workspace 清单路径。"""
    key = path.as_posix()
    if key in roots:
        return ("root" if key in WORKSPACE_ROOTS else "own-workspace"), key
    for parent in path.parents:
        owner = (parent / "Cargo.toml").as_posix()
        if owner not in roots:
            continue
        members, exclude = roots[owner]
        # 锚定工作区根，* 只匹配一段；bins/* 不能吞掉 bins 或 bins/x/child。
        directory = Path("/") / path.parent.relative_to(parent)
        for status, patterns in (("member", members), ("excluded", exclude)):
            if any(directory.match("/" + pattern) for pattern in patterns):
                return status, owner
        return "drift", owner
    return "standalone", None


def scope_of(path: Path, roots: dict):
    key = path.as_posix()
    top = key.split("/")[0] if "/" in key else ""
    if top == "tools":
        return "tools"
    if top in ("user", "drivers", "bootloader"):
        return top
    return "root"


def collect(paths=None, *, roots=None):
    paths = files() if paths is None else paths
    if roots is None:
        roots = workspaces(paths)
    pk=[]; bn=[]
    for p in paths:
        ps,bs=parse(ROOT / p)
        m, ws = membership(p, roots)
        if not ps and p.as_posix() not in roots:
            raise ValueError(f"{p}: 非工作区根却未读到 [package].name")
        meta = dict(scope=scope_of(p, roots), workspace=ws, membership=m)
        for line,name in ps[:1]: pk.append({"path":p.as_posix(),"line":line,"name":name,"kind":"package", **meta})
        for line,name in bs: bn.append({"path":p.as_posix(),"line":line,"name":name,"kind":"bin", **meta})
    key=lambda x:(x["path"],x["line"])
    return sorted(pk,key=key), sorted(bn,key=key), roots


def rule_whitelist(r):
    """规范白名单的路径规则（返回理由或 None）。"""
    parts = r["path"].split("/")
    if r["kind"] == "package" and len(parts) == 4 and parts[1] == "bins" and parts[0] in ("user", "drivers") and parts[3] == "Cargo.toml":
        # user/bins/<d>/Cargo.toml 与 drivers/bins/<d>/Cargo.toml：包名 == 目录名
        if r["name"] == parts[2]:
            return "仓内守护/测试/演示/POSIX/应用 bin 短名（规范 v1.1 白名单，包名 = 目录名）"
        return None
    if parts[:3] == ["user", "bins", "uu"]:
        return "uu/ POSIX 命令族（规范 v1.1 白名单）"
    return None


def classify(rows, legacy):
    """逐行分类并返回 observed 键集合，供陈旧例外对账。"""
    out=[]; violations=[]; observed=set()
    for r in rows:
        name=r["name"]; key=(r["path"],name)
        reason = rule_whitelist(r)
        if name.startswith("berry-") and r["kind"] == "package":
            status="compliant"; reason="berry- prefix"
        elif r["kind"] == "bin" and name.startswith("berry-"):
            status="compliant"; reason="berry- prefix"
        elif key in legacy:
            status="legacy-exception"; reason=legacy[key]; observed.add(key)
        elif reason:
            status="whitelist"
        else:
            status="violation"; reason="缺少 berry- 前缀且无显式例外/路径白名单"
            violations.append(dict(r,reason=reason))
        out.append(dict(r,status=status,reason=reason))
    return out,violations,observed


def stale(legacy, observed, kind):
    return sorted([{"kind":kind,"path":k[0],"name":k[1],"reason":"例外没有对应的 observed 行"} for k in legacy if k not in observed],key=lambda x:(x["path"],x["name"]))


def result(pk=None, bn=None, paths=None, *, roots=None):
    if pk is None:
        pk,bn,roots = collect(paths, roots=roots)
    elif roots is None:
        roots = {}
    packages,pv,po = classify(pk,PACKAGE_LEGACY)
    bins,bv,bo = classify(bn,BIN_LEGACY)
    ps,bs = stale(PACKAGE_LEGACY,po,"package"), stale(BIN_LEGACY,bo,"bin")
    if not pk: pv.append({"kind":"package","path":"<inventory>","line":0,"name":"","reason":"package inventory empty","scope":"<inventory>","membership":""})
    if not bn: bv.append({"kind":"bin","path":"<inventory>","line":0,"name":"","reason":"bin inventory empty","scope":"<inventory>","membership":""})
    drift = sorted({(x["path"], x.get("workspace")) for x in pk + bn if x.get("membership") == "drift"})
    drift_rows = [{"path": p, "workspace": ws, "note": None} for p, ws in drift]
    for p, ws in drift:
        pv.append(dict(kind="membership", path=p, line=0, name="", scope="<membership>",
                       membership="drift", reason=f"{ws}: 非成员、非 exclude、非独立根"))
    observed = {x["path"]: x for x in pk}
    for owner, directory, name in REQUIRED_EXCLUSIONS:
        path = (Path(owner).parent / directory / "Cargo.toml").as_posix()
        package = observed.get(path, {})
        status = package.get("membership", "missing")
        if status == "drift":  # 已按清单报错，不因同一清单同时声明 bin 而重复计数。
            continue
        if (status != "excluded" or package.get("workspace") != owner or package.get("name") != name
                or (roots and roots[owner][1] != [directory])):
            pv.append(dict(kind="membership", path=path, line=0, name=name, scope="<membership>",
                           membership=status, reason=f"{owner}: exclude 必须精确对应 {directory} 的 {name}，检查陈旧或扩大排除项"))
    legacy_exceptions=sorted(
        [dict(kind="package",path=k[0],name=k[1],reason=v) for k,v in PACKAGE_LEGACY.items()]
        +[dict(kind="bin",path=k[0],name=k[1],reason=v) for k,v in BIN_LEGACY.items()],key=lambda x:(x["kind"],x["path"],x["name"]))
    for e in legacy_exceptions: e["status"]="observed" if (e["path"],e["name"]) in (po if e["kind"]=="package" else bo) else "stale"
    scopes = {}
    for x in packages + bins:
        s = scopes.setdefault(x["scope"], {"packages":0,"bins":0,"violations":0})
        s["packages" if x["kind"] == "package" else "bins"] += 1
    for v in pv + bv:
        scopes.setdefault(v.get("scope","<inventory>"), {"packages":0,"bins":0,"violations":0})["violations"] += 1
    return {"schema":SCHEMA,"scope":"tools+user+drivers+bootloader+root (git-tracked Cargo manifests)",
            "workspaces":sorted(roots),"scopes":scopes,
            "packages":packages,"bins":bins,
            "legacy_exceptions":legacy_exceptions,
            "membership":{"drift":drift_rows,"notes":{}},  # 保留 v2 字段，不再用注记放行
            "stale_exceptions":ps+bs,"violations":pv+bv+ps+bs,
            "counts":{"packages":len(packages),"bins":len(bins),
                      "compliant_packages":sum(x["status"]=="compliant" for x in packages),"compliant_bins":sum(x["status"]=="compliant" for x in bins),
                      "legacy_packages":sum(x["status"]=="legacy-exception" for x in packages),"legacy_bins":sum(x["status"]=="legacy-exception" for x in bins),
                      "whitelist_packages":sum(x["status"]=="whitelist" for x in packages),"whitelist_bins":sum(x["status"]=="whitelist" for x in bins),
                      "membership_drift":len(drift_rows),"stale_exceptions":len(ps)+len(bs),"violations":len(pv)+len(bv)+len(ps)+len(bs)}}


def selftest():
    paths = files()
    pk,bn,roots = collect(paths)
    base = result(pk,bn,roots=roots)
    assert base["counts"]["violations"] == 0 and base["counts"]["stale_exceptions"] == 0, base["counts"]
    assert base["membership"] == {"drift": [], "notes": {}}
    assert all(e["status"] == "observed" for e in base["legacy_exceptions"])
    assert set(base["scopes"]) >= {"tools","user","drivers","bootloader","root"}
    checked=[]
    def expect(label,r,fn,msg):
        assert fn(r),f"{label}: {msg}"
        checked.append(label)
    def by(rows,path,name): return next(x for x in rows if x["path"]==path and x["name"]==name)
    # 1) 每条 package 例外：同名换到未登记路径 -> 违规且旧例外陈旧。
    for i,(path,name) in enumerate(sorted(PACKAGE_LEGACY)):
        x=[dict(z) for z in pk]; x[next(j for j,z in enumerate(x) if (z["path"],z["name"])==(path,name))]=dict(by(pk,path,name),path=f"tools/reloc{i}/Cargo.toml",scope="tools")
        expect(f"package-legacy-relocated:{name}",result(x,bn),lambda r,i=i,name=name:by(r["packages"],f"tools/reloc{i}/Cargo.toml",name)["status"]=="violation","a legacy name on an unregistered path is a violation")
    # 2) 每条 bin 例外：同名换到未登记路径 -> 违规且旧例外陈旧。
    for i,(path,name) in enumerate(sorted(BIN_LEGACY)):
        x=[dict(z) for z in bn]; x[next(j for j,z in enumerate(x) if (z["path"],z["name"])==(path,name))]=dict(by(bn,path,name),path=f"tools/reloc{i}/Cargo.toml",scope="tools")
        expect(f"bin-legacy-relocated:{name}",result(pk,x),lambda r,i=i,name=name:by(r["bins"],f"tools/reloc{i}/Cargo.toml",name)["status"]=="violation" and r["counts"]["stale_exceptions"]>=1,"a legacy bin name on an unregistered path is a violation")
    # 3) 删除一行 -> 对应例外陈旧。
    drop_pk = [x for x in pk if (x["path"], x["name"]) != sorted(PACKAGE_LEGACY)[0]]
    drop_bn = [x for x in bn if (x["path"], x["name"]) != sorted(BIN_LEGACY)[0]]
    expect("package-legacy-removed",result(drop_pk,bn),lambda r:r["counts"]["stale_exceptions"]==1 and r["violations"][0]["kind"]=="package","dropping a legacy row must surface a stale exception")
    expect("bin-legacy-removed",result(pk,drop_bn),lambda r:r["counts"]["stale_exceptions"]==1 and r["violations"][0]["kind"]=="bin","dropping a legacy bin must surface a stale exception")
    # 4) 路径规则的正负例。
    def m_pk(i=0,**kw):
        x=[dict(z) for z in pk]; x[i]=dict(x[i],**kw); return result(x,bn)
    def m_bn(i=0,**kw):
        x=[dict(z) for z in bn]; x[i]=dict(x[i],**kw); return result(pk,x)
    row = lambda rows,path: next(j for j,z in enumerate(rows) if z["path"]==path)
    svcmgr = row(pk, "user/bins/svcmgr/Cargo.toml")
    expect("bins-dir-alias", m_pk(svcmgr, name="svc-manager"), lambda r: by(r["packages"],"user/bins/svcmgr/Cargo.toml","svc-manager")["status"]=="violation", "package name must equal the bins directory")
    expect("bins-dir-berry-still-compliant", m_pk(svcmgr, name="berry-svcmgr"), lambda r: by(r["packages"],"user/bins/svcmgr/Cargo.toml","berry-svcmgr")["status"]=="compliant", "berry- name stays compliant")
    x=[dict(z) for z in pk]; x.append({"path":"user/bins/rogue/Cargo.toml","line":1,"name":"rogue","kind":"package","scope":"user","workspace":"user/Cargo.toml","membership":"drift"})
    r=result(x,bn); expect("bins-dir-new-short-name-whitelisted", r, lambda r: by(r["packages"],"user/bins/rogue/Cargo.toml","rogue")["status"]=="whitelist" and any(v["kind"]=="membership" and v["path"]=="user/bins/rogue/Cargo.toml" for v in r["violations"]), "a new bin dir short name is whitelisted but its membership drift is reported")
    x=[dict(z) for z in pk]; x.append({"path":"user/lib/rogue/Cargo.toml","line":1,"name":"rogue","kind":"package","scope":"user","workspace":"user/Cargo.toml","membership":"member"})
    expect("library-short-name", result(x,bn), lambda r: by(r["packages"],"user/lib/rogue/Cargo.toml","rogue")["status"]=="violation", "non-bin short crate names are violations")
    expect("driver-daemon-whitelisted", base, lambda r: by(r["packages"],"drivers/bins/vgpud/Cargo.toml","vgpud")["status"]=="whitelist", "driver daemon short names are whitelisted by path rule")
    expect("uu-family", base, lambda r: by(r["packages"],"user/bins/uu/box/Cargo.toml","uubox")["status"]=="whitelist" and by(r["bins"],"user/bins/uu/vendor/uu_wc/Cargo.toml","wc")["status"]=="whitelist", "uu/ family is whitelisted")
    # 5) 从实扫工作区变异，重新归属 package 和 bin，而不是手填 drift。
    for owner, directory, name in REQUIRED_EXCLUSIONS:
        path = (Path(owner).parent / directory / "Cargo.toml").as_posix()
        members, _ = roots[owner]
        def rejected(r, path=path):
            return any(v["kind"] == "membership" and v["path"] == path for v in r["violations"])
        missing = result(paths=paths, roots={**roots, owner: (members, [])})
        expect(f"removed-exclude:{name}", missing, lambda r: rejected(r) and
               r["membership"]["drift"] == [{"path": path, "workspace": owner, "note": None}]
               and r["counts"]["violations"] == 1, "removing exclude must report the manifest exactly once")
        broad = str(Path(directory).parent / "*")
        expect(f"broad-exclude:{name}", result(paths=paths, roots={**roots, owner: (members, [broad])}),
               rejected, "a glob cannot stand in for a precise exclusion")
        expect(f"stale-exclude:{name}", result(paths=[p for p in paths if p.as_posix() != path]),
               rejected, "an exclusion without a tracked package is stale")
        expect(f"renamed-exclude:{name}", m_pk(row(pk,path), name="berry-replacement"),
               rejected, "a compliant new package must not inherit the old exclusion")
        expect(f"promoted-exclude:{name}", result(paths=paths, roots={**roots, owner: (members + [directory], [])}),
               rejected, "moving to members requires retiring the exclusion contract")
        sibling = Path(path).parent.with_name(name + "x") / "Cargo.toml"
        status, ws = membership(sibling, roots)
        extra = dict(by(pk,path,name), path=sibling.as_posix(), name=name + "x", membership=status, workspace=ws)
        expect(f"new-drift:{name}", result(pk + [extra],bn), lambda r: r["membership"]["drift"] ==
               [{"path": sibling.as_posix(), "workspace": owner, "note": None}] and r["counts"]["violations"] == 1,
               "a whitelisted sibling must not inherit the exclusion")
    for directory, status in (("bins", "drift"), ("bins/a", "member"), ("bins/a/nested", "drift")):
        expect(f"anchored-glob:{directory}", membership(Path(directory) / "Cargo.toml", {"Cargo.toml": (["bins/*"], [])}),
               lambda m: m == (status, "Cargo.toml"), "a wildcard must consume exactly one path segment")
    expect("bootloader-component", base, lambda r: by(r["packages"],"bootloader/berryboot/app/Cargo.toml","berryboot")["status"]=="legacy-exception", "bootloader component names are precise exceptions")
    rogue=[("rogue-package",m_pk(name="rogue-package")),("legacy-variant",m_pk(name="mkapp-new")),("legacy-suffix",m_pk(name="berryassemble-new")),("helper",m_pk(name="helper")),("underscore",m_pk(name="berry_x")),("empty-name",m_pk(name="")),
           ("rogue-bin",m_bn(name="rogue-bin")),("helper-bin",m_bn(name="helper-bin")),("legacy-variant-bin",m_bn(name="mkcpio-new")),("nonstandard-bin",m_bn(name="nonstandard"))]
    for label,r in rogue: expect(label,r,lambda r:r["counts"]["violations"]>0,"must be rejected")
    expect("bin-as-package",result(bn,bn),lambda r:any(x["status"]=="violation" for x in r["packages"]),"bin names must not pass as packages")
    for label,r in [("empty-packages",result([],bn)),("empty-bins",result(pk,[])),("empty-both",result([],[]))]:
        expect(label,r,lambda r:r["counts"]["violations"]>0,"empty inventory must fail closed")
    print(f"berry naming self-test: {len(checked)} checks passed; baseline clean "
          f"({base['counts']['packages']} packages, {base['counts']['bins']} bins, scopes={sorted(base['scopes'])}, drift={base['counts']['membership_drift']})")


def main():
    ap=argparse.ArgumentParser(); ap.add_argument("--self-test",action="store_true"); ap.add_argument("--tsv",action="store_true"); args=ap.parse_args()
    if args.self_test: selftest(); return 0
    r=result()
    if args.tsv:
        for group in (r["packages"],r["bins"]):
            for x in group: print("\t".join((x["scope"],x["kind"],x["path"],str(x["line"]),x["name"],x["status"],x["membership"],x["reason"])))
    else: print(json.dumps(r,ensure_ascii=False,sort_keys=True,indent=2))
    if r["violations"]:
        print(f"berry naming: FAIL ({len(r['violations'])} violations; stale exceptions={r['counts']['stale_exceptions']})",file=sys.stderr); return 1
    c=r["counts"]
    print(f"berry naming: PASS ({c['packages']} packages, {c['bins']} bins across {len(r['scopes'])} scopes; legacy packages={c['legacy_packages']}, legacy bins={c['legacy_bins']}, whitelist packages={c['whitelist_packages']}, whitelist bins={c['whitelist_bins']}, membership drift={c['membership_drift']}, stale={c['stale_exceptions']})")
    return 0
if __name__=="__main__":
    try: raise SystemExit(main())
    except (OSError,ValueError,subprocess.CalledProcessError) as e: print(f"berry naming: ERROR: {e}",file=sys.stderr); raise SystemExit(2)
