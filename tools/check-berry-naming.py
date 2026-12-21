#!/usr/bin/env python3
"""berry- 命名 inventory（只读 tools Cargo 清单，不构建）。"""
from __future__ import annotations
import argparse, json, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCHEMA = "berry.naming.v1"
# 历史独立工具包：本门记录而不伪装成已完成改名；新包不得加入此表。
PACKAGE_LEGACY = {
    "bctsrun": "历史 BCTS runner，保持 CLI 兼容",
    "berry": "历史 berry 工具聚合包，保持工作区兼容",
    "berryassemble": "历史装配器包，CLI 已使用 berry-assemble",
    "elf2flat": "历史 ELF 工具包，构建链兼容",
    "elf2pe": "历史 ELF/PE 工具包，构建链兼容",
    "gensourceindex": "历史源码索引工具包，构建链兼容",
    "mkapp": "历史应用打包工具包，脚本链兼容",
    "mkcpio": "历史 CPIO 工具包，镜像链兼容",
    "mkfat": "历史 FAT 工具包，镜像链兼容",
    "mkimage": "历史镜像工具包，发布链兼容",
}
# 现有非 berry bin 作为存量记录；新 bin 仍须 berry- 或规范短名白名单。
BIN_LEGACY = {
    "elf2flat": "历史构建命令",
    "elf2pe": "历史构建命令",
    "mkcpio": "历史镜像命令",
    "mkimage": "历史镜像命令",
    "berryassemble": "历史装配命令，输出名保持 berry-assemble",
    "gensourceindex": "历史源码索引命令",
    "berry": "历史聚合命令",
    "mkfat": "历史 FAT 命令",
    "repro-diff": "发布复现差异命令",
    "timestamp-lint": "发布时间戳命令",
}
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
    out=[]; violations=[]
    for r in rows:
        name=r["name"]
        if name.startswith("berry-"):
            status="compliant"; reason="berry- prefix"
        elif name in legacy:
            status="legacy-exception"; reason=legacy[name]
        elif allow_bin and name in BIN_ALLOW:
            status="whitelist"; reason="命名规范短 bin/POSIX 白名单"
        else:
            status="violation"; reason="缺少 berry- 前缀且无显式例外"
            violations.append(dict(r,reason=reason))
        out.append(dict(r,status=status,reason=reason))
    return out,violations

def result(pk=None,bn=None):
    pk,bn = (collect() if pk is None else (pk,bn))
    packages,pv=classify(pk,PACKAGE_LEGACY)
    bins,bv=classify(bn,BIN_LEGACY,True)
    if not pk: pv.append({"kind":"package","path":"<inventory>","line":0,"name":"","reason":"package inventory empty"})
    if not bn: bv.append({"kind":"bin","path":"<inventory>","line":0,"name":"","reason":"bin inventory empty"})
    return {"schema":SCHEMA,"scope":"tools","packages":packages,"bins":bins,
            "legacy_exceptions":sorted([{"kind":"package","name":k,"reason":v} for k,v in PACKAGE_LEGACY.items()],key=lambda x:x["name"]),
            "violations":pv+bv,"counts":{"packages":len(packages),"bins":len(bins),"violations":len(pv)+len(bv),"legacy_packages":sum(x["status"]=="legacy-exception" for x in packages),"legacy_bins":sum(x["status"]=="legacy-exception" for x in bins)}}

def selftest():
    pk,bn=collect(); base=result(pk,bn)
    assert base["counts"]["violations"]==0
    mutations=[]
    def m_pk(i=0,name="rogue"): 
        x=[dict(z) for z in pk]; x[i]["name"]=name; return result(x,bn)
    def m_bn(i=0,name="rogue-bin"):
        x=[dict(z) for z in bn]; x[i]["name"]=name; return result(pk,x)
    mutations += [m_pk(name="rogue-package"),m_pk(name="mkapp-new"),m_pk(name="berryassemble-new"),m_pk(name="helper")]
    mutations += [m_bn(name="rogue-bin"),m_bn(name="helper-bin"),m_bn(name="mkcpio-new")]
    # parser/section mutations: package name accidentally read as bin, bin as package.
    mutations += [result([],bn),result(pk,[]),result([dict(pk[0],name="" )],bn),result([dict(pk[0],name="berry_x")],bn),result(pk,[dict(bn[0],name="nonstandard-tool")])]
    assert all(r["counts"]["violations"]>0 for r in mutations), "naming mutation escaped"
    print(f"berry naming self-test: {len(mutations)} mutations rejected; baseline clean")

def main():
    ap=argparse.ArgumentParser(); ap.add_argument("--self-test",action="store_true"); ap.add_argument("--tsv",action="store_true"); args=ap.parse_args()
    if args.self_test: selftest(); return 0
    r=result();
    if args.tsv:
        for group in (r["packages"],r["bins"]):
            for x in group: print("\t".join((x["kind"],x["path"],str(x["line"]),x["name"],x["status"],x["reason"])))
    else: print(json.dumps(r,ensure_ascii=False,sort_keys=True,indent=2))
    if r["violations"]:
        print(f"berry naming: FAIL ({len(r['violations'])} violations)",file=sys.stderr); return 1
    print(f"berry naming: PASS ({r['counts']['packages']} packages, {r['counts']['bins']} bins; legacy packages={r['counts']['legacy_packages']}, legacy bins={r['counts']['legacy_bins']})",file=sys.stderr); return 0
if __name__=="__main__":
    try: raise SystemExit(main())
    except (OSError,subprocess.CalledProcessError) as e: print(f"berry naming: ERROR: {e}",file=sys.stderr); raise SystemExit(2)
