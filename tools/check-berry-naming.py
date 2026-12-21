#!/usr/bin/env python3
"""berry- 命名 inventory（只读 tools Cargo 清单，不构建）。

例外按精确 (Cargo.toml 路径, 名称) 绑定：旧名出现在其他路径、例外没有对应
observed 行、或新增未登记的非 berry- 包/命令，都直接判违规。BIN_ALLOW 是
面向 user/drivers 的名称策略预留，不绑定 tools 路径，命中 0 不是陈旧例外。
"""
from __future__ import annotations
import argparse, json, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCHEMA = "berry.naming.v1"
# 历史独立工具包：本门记录而不伪装成已完成改名；新包不得加入此表。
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
}
# 现有非 berry bin 作为存量记录；新 bin 仍须 berry- 或规范短名白名单。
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
}
# 名称策略预留（user/drivers 的短 bin 与 POSIX 命令），不绑定 tools 路径。
BIN_ALLOW = {"appdemo", "bench1", "dpgp", "svcmgr", "fsmgr", "gui-wmd", "vblk", "vnet", "vprobe", "bsh", "cat", "cp", "ls", "uu"}

def files():
    p = subprocess.run(["git", "ls-files", "-z", "--", "tools/*/Cargo.toml"], cwd=ROOT, check=True, stdout=subprocess.PIPE)
    return [Path(x) for x in p.stdout.decode().split("\0") if x]

def parse(path: Path, text: str | None = None):
    lines = (text if text is not None else path.read_text()).splitlines()
    section = None; packages=[]; bins=[]
    for no, line in enumerate(lines, 1):
        s=line.strip()
        if s.startswith("[") and s.endswith("]"):
            section=s; continue
        if s.startswith("name") and "=" in s:
            val=s.split("=",1)[1].strip()
            if len(val)>=2 and val[0] in "\"'" and val[-1]==val[0]: val=val[1:-1]
            if section=="[package]": packages.append((no,val))
            elif section=="[[bin]]": bins.append((no,val))
    return packages,bins

def collect():
    pk=[]; bn=[]
    for p in files():
        ps,bs=parse(p)
        for line,name in ps[:1]: pk.append({"path":p.as_posix(),"line":line,"name":name,"kind":"package"})
        for line,name in bs: bn.append({"path":p.as_posix(),"line":line,"name":name,"kind":"bin"})
    return sorted(pk,key=lambda x:(x["path"],x["line"])), sorted(bn,key=lambda x:(x["path"],x["line"]))

def classify(rows, legacy, allow_bin=False):
    """逐行分类并返回 observed 键集合，供陈旧例外对账。"""
    out=[]; violations=[]; observed=set(); hits=0
    for r in rows:
        name=r["name"]; key=(r["path"],name)
        if name.startswith("berry-"):
            status="compliant"; reason="berry- prefix"
        elif key in legacy:
            status="legacy-exception"; reason=legacy[key]; observed.add(key)
        elif allow_bin and name in BIN_ALLOW:
            status="whitelist"; reason="命名规范短 bin/POSIX 白名单"; hits+=1
        else:
            status="violation"; reason="缺少 berry- 前缀且无显式例外"
            violations.append(dict(r,reason=reason))
        out.append(dict(r,status=status,reason=reason))
    return out,violations,observed,hits

def stale(legacy, observed, kind):
    return sorted([{"kind":kind,"path":k[0],"name":k[1],"reason":"例外没有对应的 observed 行"} for k in legacy if k not in observed],key=lambda x:(x["path"],x["name"]))

def result(pk=None,bn=None):
    pk,bn = (collect() if pk is None else (pk,bn))
    packages,pv,po,_=classify(pk,PACKAGE_LEGACY)
    bins,bv,bo,bh=classify(bn,BIN_LEGACY,True)
    ps,bs=stale(PACKAGE_LEGACY,po,"package"),stale(BIN_LEGACY,bo,"bin")
    if not pk: pv.append({"kind":"package","path":"<inventory>","line":0,"name":"","reason":"package inventory empty"})
    if not bn: bv.append({"kind":"bin","path":"<inventory>","line":0,"name":"","reason":"bin inventory empty"})
    legacy_exceptions=sorted(
        [dict(kind="package",path=k[0],name=k[1],reason=v) for k,v in PACKAGE_LEGACY.items()]
        +[dict(kind="bin",path=k[0],name=k[1],reason=v) for k,v in BIN_LEGACY.items()],key=lambda x:(x["kind"],x["path"],x["name"]))
    for e in legacy_exceptions: e["status"]="observed" if (e["path"],e["name"]) in (po if e["kind"]=="package" else bo) else "stale"
    return {"schema":SCHEMA,"scope":"tools","packages":packages,"bins":bins,
            "legacy_exceptions":legacy_exceptions,
            "bin_allow":{"policy":"user/drivers 短 bin 与 POSIX 名称预留，不绑定 tools 路径","configured":sorted(BIN_ALLOW),"hits":bh,"misses":sorted(BIN_ALLOW-set(x["name"] for x in bins))},
            "stale_exceptions":ps+bs,"violations":pv+bv+ps+bs,
            "counts":{"packages":len(packages),"bins":len(bins),
                      "compliant_packages":sum(x["status"]=="compliant" for x in packages),"compliant_bins":sum(x["status"]=="compliant" for x in bins),
                      "legacy_packages":sum(x["status"]=="legacy-exception" for x in packages),"legacy_bins":sum(x["status"]=="legacy-exception" for x in bins),
                      "whitelist_bins":sum(x["status"]=="whitelist" for x in bins),
                      "stale_exceptions":len(ps)+len(bs),"violations":len(pv)+len(bv)+len(ps)+len(bs)}}

def selftest():
    pk,bn=collect(); base=result(pk,bn)
    assert base["counts"]=={"packages":15,"bins":11,"compliant_packages":5,"compliant_bins":1,"legacy_packages":10,"legacy_bins":10,"whitelist_bins":0,"stale_exceptions":0,"violations":0},base["counts"]
    assert len(base["legacy_exceptions"])==20 and all(e["status"]=="observed" for e in base["legacy_exceptions"])
    assert base["bin_allow"]["configured"]==sorted(BIN_ALLOW) and base["bin_allow"]["hits"]==0 and base["bin_allow"]["misses"]==sorted(BIN_ALLOW)
    checked=[]
    def expect(label,r,fn,msg):
        assert fn(r),f"{label}: {msg}"
        checked.append(label)
    def by(rows,path,name): return next(x for x in rows if x["path"]==path and x["name"]==name)
    # 1-10 每条 package 例外：同名换到未登记路径 -> 违规且旧例外陈旧。
    for i,(path,name) in enumerate(sorted(PACKAGE_LEGACY)):
        x=[dict(z) for z in pk]; x[next(j for j,z in enumerate(x) if (z["path"],z["name"])==(path,name))]=dict(by(pk,path,name),path=f"tools/reloc{i}/Cargo.toml")
        expect(f"package-legacy-relocated:{name}",result(x,bn),lambda r,i=i,path=path,name=name:by(r["packages"],f"tools/reloc{i}/Cargo.toml",name)["status"]=="violation" and {"kind":"package","path":path,"name":name,"reason":"例外没有对应的 observed 行"} in r["stale_exceptions"],"relocated legacy name must violate and stale the old exception")
    # 11-20 每条 bin 例外：同名换到未登记路径 -> 违规且旧例外陈旧。
    for i,(path,name) in enumerate(sorted(BIN_LEGACY)):
        x=[dict(z) for z in bn]; x[next(j for j,z in enumerate(x) if (z["path"],z["name"])==(path,name))]=dict(by(bn,path,name),path=f"tools/reloc{i}/Cargo.toml")
        expect(f"bin-legacy-relocated:{name}",result(pk,x),lambda r,i=i,path=path,name=name:by(r["bins"],f"tools/reloc{i}/Cargo.toml",name)["status"]=="violation" and {"kind":"bin","path":path,"name":name,"reason":"例外没有对应的 observed 行"} in r["stale_exceptions"],"relocated legacy bin must violate and stale the old exception")
    # 删除一行 -> 对应例外陈旧。
    expect("package-legacy-removed",result(pk[1:],bn),lambda r:r["counts"]["stale_exceptions"]==1 and r["violations"][0]["kind"]=="package","dropping a legacy row must surface a stale package exception")
    expect("bin-legacy-removed",result(pk,bn[1:]),lambda r:r["counts"]["stale_exceptions"]==1 and r["violations"][0]["kind"]=="bin","dropping a legacy bin must surface a stale bin exception")
    # 21-34 每条 BIN_ALLOW 正例（tools 路径命中白名单，不计陈旧）。
    for i,name in enumerate(sorted(BIN_ALLOW)):
        x=[dict(z) for z in bn]; x.append({"path":f"tools/policy{i}/Cargo.toml","line":1,"name":name,"kind":"bin"})
        expect(f"bin-allow:{name}",result(pk,x),lambda r,n=name:by(r["bins"],f"tools/policy{sorted(BIN_ALLOW).index(n)}/Cargo.toml",n)["status"]=="whitelist" and r["bin_allow"]["hits"]==1 and r["counts"]["stale_exceptions"]==0,"whitelisted bin must pass without touching legacy state")
    # 未登记的新名 / 旧名变体 / 空名 / 下划线写法。
    def m_pk(i=0,**kw):
        x=[dict(z) for z in pk]; x[i]=dict(x[i],**kw); return result(x,bn)
    def m_bn(i=0,**kw):
        x=[dict(z) for z in bn]; x[i]=dict(x[i],**kw); return result(pk,x)
    rogue=[("rogue-package",m_pk(name="rogue-package")),("legacy-variant",m_pk(name="mkapp-new")),("legacy-suffix",m_pk(name="berryassemble-new")),("helper",m_pk(name="helper")),
           ("underscore",m_pk(name="berry_x")),("empty-name",m_pk(name="")),
           ("rogue-bin",m_bn(name="rogue-bin")),("helper-bin",m_bn(name="helper-bin")),("legacy-variant-bin",m_bn(name="mkcpio-new")),("nonstandard-bin",m_bn(name="nonstandard-tool"))]
    for label,r in rogue: expect(label,r,lambda r:r["counts"]["violations"]>0,"must be rejected")
    # 段落混淆：把 bin 行喂给 package 分类、package 行喂给 bin 分类。
    expect("bin-as-package",result(bn,bn),lambda r:any(x["status"]=="violation" for x in r["packages"]),"bin names must not pass as packages")
    # package 名喂给 bin 分类：同 (path,name) 的 bin 例外可放行，但不得获得 whitelist，其余必须违规。
    expect("package-as-bin",result(pk,pk),lambda r:r["counts"]["whitelist_bins"]==0 and sum(x["status"]=="violation" for x in r["bins"])==sum(1 for z in pk if not z["name"].startswith("berry-") and (z["path"],z["name"]) not in BIN_LEGACY),"package names must not gain whitelist status as bins")
    # 空 inventory 必须安全失败。
    for label,r in [("empty-packages",result([],bn)),("empty-bins",result(pk,[])),("empty-both",result([],[]))]:
        expect(label,r,lambda r:r["counts"]["violations"]>0,"empty inventory must fail closed")
    print(f"berry naming self-test: {len(checked)} mutations rejected; baseline clean")

def main():
    ap=argparse.ArgumentParser(); ap.add_argument("--self-test",action="store_true"); ap.add_argument("--tsv",action="store_true"); args=ap.parse_args()
    if args.self_test: selftest(); return 0
    r=result();
    if args.tsv:
        for group in (r["packages"],r["bins"]):
            for x in group: print("\t".join((x["kind"],x["path"],str(x["line"]),x["name"],x["status"],x["reason"])))
    else: print(json.dumps(r,ensure_ascii=False,sort_keys=True,indent=2))
    if r["violations"]:
        print(f"berry naming: FAIL ({len(r['violations'])} violations; stale exceptions={r['counts']['stale_exceptions']})",file=sys.stderr); return 1
    c=r["counts"]
    print(f"berry naming: PASS ({c['packages']} packages, {c['bins']} bins; legacy packages={c['legacy_packages']}, legacy bins={c['legacy_bins']}, bin_allow configured={len(BIN_ALLOW)} hits={r['bin_allow']['hits']})",file=sys.stderr); return 0
if __name__=="__main__":
    try: raise SystemExit(main())
    except (OSError,subprocess.CalledProcessError) as e: print(f"berry naming: ERROR: {e}",file=sys.stderr); raise SystemExit(2)
