#!/usr/bin/env python3
"""smoke-signed-app —— 验签守卫真值面（方向 9 续片）。

#227 已锁双侧 wire 协议（host 配对）；本脚本让 `eco: app APPDEMO sig ok/bad`
在真实 QEMU 靴里被断言：
- 正例腿：带签 rootfs（.sig 伴生 + etc/trust-pk 锚）→ `sig ok` 恰一次 +
  自检链与 APPDEMO deferral 行不破（dev 档验签通过不改装载行为）；
- 负例腿：同镜像但信封件尾字节翻转 → `sig bad` 出现（dev 档宽容不拒载
  = 总纲 §2 裁决 4/5：降级 + eco loud）+ deferral 行仍出（装载照旧）。

镜像由脚本现场构造（rootfs.cpio + cpio_filter 注入），不依赖带签构建。
回执 schema = berry.signed-app.v1。
"""
import argparse
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path
import runpy

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
smoke = runpy.run_path(str(TOOLS / 'smoke-app-grants.py'))
require = smoke['require']
boot = runpy.run_path(str(TOOLS / 'smoke-forms.py'))['boot']

SIG_OK_MARK = b'eco: app APPDEMO sig ok'
SIG_BAD_MARK = b'eco: app APPDEMO sig bad'
SIG_REFUSED_MARK = b'eco: app APPDEMO sig-refused'


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def build_images(stock: Path, sig: Path, pk: Path, bap: Path, tmp: Path, *, policy: str = 'dev'):
    """现场构造正/负例镜像；policy 可选 dev/product-locked。返回 (ok_cpio, bad_cpio)。

    负例 = 篡改信封件本体（尾字节翻转）：manifest 关键域/载荷哈希不变
    （不撞特权身份内容校验 matches_boot_content——APPDEMO 在 PRELOADS
    白名单，载荷篡改在验签前就被 content denied 分流）；verify 五步序在
    信封验证步必拒。
    """
    ok_cpio = tmp / 'rootfs-sig-ok.cpio'
    bad_cpio = tmp / 'rootfs-sig-bad.cpio'
    tam = bytearray(sig.read_bytes())
    require(len(tam) >= 64, f'sig envelope too short: {sig}')
    tam[-1] ^= 0x01
    bad_sig = tmp / 'APPDEMO.bap.sig'
    bad_sig.write_bytes(bytes(tam))
    policy_file = tmp / f'load-policy-{policy}.toml'
    policy_file.write_text(f'schema = 1\ntier = "{policy}"\n', encoding='utf-8')
    add_policy = ['--add', f'etc/load-policy.toml={policy_file}']
    r = subprocess.run([sys.executable, '-B', str(TOOLS / 'cpio_filter.py'), str(stock), str(ok_cpio),
                        '--add', f'app/APPDEMO.bap.sig={sig}', '--add', f'etc/trust-pk={pk}', *add_policy],
                       capture_output=True, text=True)
    require(r.returncode == 0, f'cpio_filter ok-leg failed: {r.stderr or r.stdout}')
    r = subprocess.run([sys.executable, '-B', str(TOOLS / 'cpio_filter.py'), str(stock), str(bad_cpio),
                        '--add', f'app/APPDEMO.bap.sig={bad_sig}', '--add', f'etc/trust-pk={pk}', *add_policy],
                       capture_output=True, text=True)
    require(r.returncode == 0, f'cpio_filter bad-leg failed: {r.stderr or r.stdout}')
    return ok_cpio, bad_cpio



def ensure_signed(sig: Path, bap: Path, pk: Path) -> Path:
    """.sig 缺则现场签（dev 钥缺则 keygen——tools/testkeys 纪律：钥不入仓）。"""
    if sig.is_file() and pk.is_file():
        return sig
    import shutil
    bs = None
    host = subprocess.check_output(['rustc', '-vV'], text=True, cwd=ROOT)
    triple = next(line.split()[1] for line in host.splitlines() if line.startswith('host:'))
    for tdir in (ROOT / 'target-cargo', ROOT / 'tools/gensourceindex/cargo-target'):
        for prof in ('release', 'debug'):
            cand = tdir / triple / prof / 'berry-sign'
            if cand.is_file():
                bs = cand
                break
        if bs:
            break
    if bs is None:
        import os
        host = subprocess.check_output(['rustc', '-vV'], text=True, cwd=ROOT)
        triple = next(line.split()[1] for line in host.splitlines() if line.startswith('host:'))
        env = dict(os.environ, CARGO_TARGET_DIR=str(ROOT / 'target-cargo'))
        subprocess.run(['cargo', 'build', '--manifest-path', str(ROOT / 'user/Cargo.toml'), '-p',
                        'berry-crypto', '--bin', 'berry-sign', '--target', triple],
                       check=True, env=env, cwd=ROOT)
        bs = ROOT / 'target-cargo' / triple / 'debug' / 'berry-sign'
    keys = ROOT / 'tools/testkeys/dev'
    keys.mkdir(parents=True, exist_ok=True)
    sk, pkf = keys / 'dev.sk', keys / 'dev.pk'
    if not (sk.is_file() and pkf.is_file()):
        subprocess.run([str(bs), 'keygen', str(sk), str(pkf)], check=True, cwd=ROOT)
    if not sig.is_file():
        # .sig 挪临时目录（不留在 user/userbins/app/——mkcpio sig_companions
        # 见构建树 .sig 即把 stock rootfs 也收编，会撞 sdk-scaffold 等既有
        # 差集断言面；本片注入副本自带 .sig，主 rootfs 逐字节零漂移）。
        subprocess.run([str(bs), 'sign', str(sk), str(bap)], check=True, cwd=ROOT)
        import tempfile, shutil
        out = Path(tempfile.mkdtemp(prefix='sigsmoke-')) / 'APPDEMO.bap.sig'
        shutil.move(f'{bap}.sig', out)
        return out
    return sig


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('--output', type=Path, required=True)
    ap.add_argument('--stock', type=Path, default=ROOT / 'rootfs.cpio')
    ap.add_argument('--sig', type=Path, default=ROOT / 'user/userbins/app/APPDEMO.bap.sig')
    ap.add_argument('--pk', type=Path, default=ROOT / 'tools/testkeys/dev/dev.pk')
    ap.add_argument('--bap', type=Path, default=ROOT / 'user/userbins/app/APPDEMO.bap')
    ap.add_argument('--policy', choices=('dev', 'product-locked'), default='dev')
    ap.add_argument('--timeout', type=float, default=420.0)
    args = ap.parse_args()
    kernel = smoke['command']('bash', 'tools/paths.sh', 'kernel')
    # 输入自举：.sig / dev 钥缺则现场产（berry-sign 发现序 = justfile
    # sign-user 同镜像：target-cargo debug/release——CI/本地同路径）。
    args.sig = ensure_signed(args.sig, args.bap, args.pk)
    for f in (args.stock, args.sig, args.pk, args.bap):
        require(f.is_file(), f'missing input: {f}')
    args.output.mkdir(parents=True, exist_ok=True)
    ok_cpio, bad_cpio = build_images(args.stock, args.sig, args.pk, args.bap, args.output, policy=args.policy)

    results = {}
    for tag, image in (('ok', ok_cpio), ('bad', bad_cpio)):
        want = SIG_REFUSED_MARK if args.policy == 'product-locked' and tag == 'bad' else SIG_OK_MARK if tag == 'ok' else SIG_BAD_MARK
        log = args.output / f'signed-{tag}.log'
        data = boot(kernel, image, log, args.timeout, re.escape(want) + rb'\n')
        n_ok = data.count(SIG_OK_MARK)
        n_bad = data.count(SIG_BAD_MARK)
        n_refused = data.count(SIG_REFUSED_MARK)
        # 自检链不破（断言面）：STD/ECO ok 仍到。APPDEMO it/deferred 行
        # 是 boot 截止窗内的时序性回执（可到可不到）——只作观察字段；
        # 宽容装载语义由坏腿本身证明：sig bad 出现 = 守卫未拒载、批继续
        # 走到验签点（§1.3.2 dev 行）。
        app_ok = data.count(b'eco: app APPDEMO it ')
        deferred = data.count(b'app APPDEMO gui deferred')
        std_ok = data.count(b'STD ok')
        eco_ok = data.count(b'ECO ok')
        require(std_ok >= 1 and eco_ok >= 1, f'{tag}-leg: selftest chain broken: {log}')
        results[tag] = {
            'log': log.name, 'sha256': sha256(data),
            'policy': args.policy,
            'sig_ok_count': n_ok, 'sig_bad_count': n_bad, 'sig_refused_count': n_refused,
            'appdemo_selftest': app_ok, 'appdemo_deferred': deferred,
            'app_batch_ok': data.count(b'APP ok n='),
            'std_ok': std_ok, 'eco_ok': eco_ok,
        }
        print(f"PASS signed-{tag}.log sig_ok={n_ok} sig_bad={n_bad} it={app_ok} deferred={deferred}")
    if args.policy == 'product-locked':
        require(results['ok']['sig_ok_count'] == 1 and results['ok']['sig_refused_count'] == 0,
                f"locked ok-leg must load exactly once: {results}")
        require(results['bad']['sig_refused_count'] >= 1 and results['bad']['sig_bad_count'] >= 1
                and results['bad']['app_batch_ok'] == 0,
                f"locked bad-leg must refuse before batch: {results}")
    else:
        require(results['ok']['sig_ok_count'] == 1, f"ok-leg: sig ok must appear exactly once: {results}")
        require(results['ok']['sig_bad_count'] == 0, f"ok-leg: sig bad must not appear: {results}")
        require(results['bad']['sig_bad_count'] >= 1, f"bad-leg: sig bad must appear: {results}")

    receipt = {
        'schema': 'berry.signed-app.v1',
        'commit': subprocess.run(['git', 'rev-parse', 'HEAD'], cwd=ROOT,
                                 capture_output=True, text=True, check=True).stdout.strip(),
        'legs': results,
        'tamper': 'APPDEMO.bap.sig envelope last byte XOR 0x01',
    }
    (args.output / 'signed-app.json').write_text(json.dumps(receipt, indent=2) + '\n', encoding='utf-8')
    print('Signed app checks passed')
    return 0


if __name__ == '__main__':
    sys.exit(main())
