#!/usr/bin/env python3
"""Generate/check the libc + raw bindings porting map, not a POSIX conformance claim.

Source states describe paths in the two musl guest configurations. Evidence from
an existing program ELF is deliberately separate: LTO/GC can discard any unused
definition. Only a *strong unresolved reference* witnesses a missing symbol.
"""

import argparse
from itertools import zip_longest
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib

import gen_abi
from image_arch import ARCHITECTURES, elf_machine
from shim_audit import acc_archive_nm, net_surface
from unsafe_audit import find_span, mask_rust

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = 'docs/berry-libc-surface.json'
SCHEMA = 'berry.libc-surface.v1'
LIBC = 'user/berry-libc/src'
SYS = 'user/berry-sys/src/lib.rs'
ABI = 'tools/abi.toml'
TEST = 'tools/test-libc-surface.py'
TARGETS = ('aarch64', 'x86_64')


def line(text, pos):
    return text.count('\n', 0, pos) + 1


def row(symbol, kind, width, target, source, location, state='real', errno=None, note=''):
    if state.startswith('stub_') and (not note or not location or (state == 'stub_errno') != bool(errno)):
        raise ValueError(f'{symbol}: incomplete stub evidence')
    consumer = ('Rust' if kind.endswith('_rust') else 'berry-libc / userland' if kind == 'sys_c'
                else 'ELF linker' if kind == 'elf' else 'musl std / C')
    test = '#TestTargets' if kind == 'elf' else '#TestSurface'
    return dict(symbol=symbol, abi_kind=kind, return_width=width, target=target,
                state=state, errno=errno, source=source, file_line=location,
                consumer=consumer, known_gotcha=note, test_refs=[TEST + test])


def width(ty, aliases, rust=False):
    """Bits on these two LP64 targets. Do not invent a layout for Rust aggregates."""
    if ty in ('', '()', '!'):
        return 'noreturn' if ty == '!' else 'void'
    if ty.startswith('*'):
        return 64
    if ty in aliases:
        ty = aliases[ty]
    if ty in ('usize', 'isize', 'core::sync::atomic::AtomicUsize'):
        return 64
    if re.fullmatch('[iuf](8|16|32|64)', ty):
        return int(ty[1:])
    if ty == 'bool':
        return 8
    if not rust:
        raise ValueError(f'unclassified ABI return type: {ty}')
    return None


def stubs(raw, text, aliases, errors):
    """neg_errno is split into neg_int and neg_ssize in stubs.rs. Check the
    expansion too: a renamed macro, changed return or lost no_mangle is not OK.
    The position of each exported symbol is its invocation argument, not $f.
    """
    names = {'neg_int': 'c_int', 'neg_ssize': 'isize', 'ok': 'c_int'}
    for name, ty in names.items():
        matches = list(re.finditer(rf'(?m)^macro_rules!\s+{name}\s*\{{', text))
        if len(matches) != 1:
            raise ValueError(f'stubs.rs: expected one {name} definition')
        start, end = find_span(text, matches[0].end() - 1, 'block')
        definition = re.sub(r'\s+', '', text[start:end+1])
        arg = '$f:ident' if name == 'ok' else '$f:ident=>$e:expr'
        result = '0' if name == 'ok' else 'crate::set_errno($e);-1'
        # mask_rust blanks the ABI string; the macro still must export a C fn.
        expected = ('{($(' + arg + '),*$(,)?)=>{$(#[no_mangle]pubexternfn$f()->'
                    + ty + '{' + result + '})*};}')
        if definition != expected or 'extern "C"' not in raw[start:end]:
            raise ValueError(f'stubs.rs:{line(text, start)}: {name} expansion changed')

    for invocation in re.finditer(r'\b(neg_\w+|ok)\s*!\s*', text):
        name = invocation[1]
        if name not in names or not text.startswith('(', invocation.end()):
            raise ValueError(f'unclassified stub macro: {name}!')
        start, end = find_span(text, invocation.end(), 'block')
        if text[end] != ')':
            raise ValueError(f'unterminated {name}!')
        body = text[start+1:end]
        pattern = r'(\w+)' if name == 'ok' else r'(\w+)\s*=>\s*crate::(E\w+)'
        for item in re.finditer(r'[^,]+', body):
            if not item.group().strip():
                continue
            match = re.fullmatch(r'\s*' + pattern + r'\s*', item.group())
            pos = start + 1 + item.start()
            if not match:
                raise ValueError(f'stubs.rs:{line(text, pos)}: bad {name}! argument')
            symbol = match[1]
            location = line(text, pos + match.start(1))
            if name == 'ok':
                status = ('stub_success', None, 'returns 0; no operation')
            else:
                status = ('stub_errno', match[2], f'returns -1; sets errno={match[2]} ({errors[match[2]]})')
            for target in TARGETS:
                yield row(symbol, 'libc_c', width(names[name], aliases), target,
                          LIBC + '/stubs.rs', location, *status)


# Nontrivial handwritten compatibility paths. Check the distinguishing expression
# as well as the symbol: moving a name out of the stub bucket requires review.
FIXED = {
    'clock_getres': ('tv_nsec=1;', 'returns 0; reports 1 ns for every clock'),
    'sched_getaffinity': ('0x01', 'returns 0; CPU 0 only'),
    'getrlimit': ('write(1024)', 'returns 0; fixed limits 1024/1024'),
    'sysinfo': ('write(128*1024*1024)', 'returns 0; fixed 128 MiB total RAM'),
    'pthread_attr_getguardsize': ('*guardsize=4096', 'returns 0; reports 4096 bytes'),
    'pthread_attr_getstack': ('*stacksize=64*1024', 'returns 0; assumes 64 KiB below stack top'),
    'setlocale': ('s.as_ptr()', 'returns C locale; ignores request'),
    'nl_langinfo': ('NL_CODESET=>UTF8', 'returns UTF-8 for CODESET, empty string otherwise'),
    'setsockopt': ('!sock_valid(fd)', 'returns 0 on valid sockets; ignores options'),
    'getsockopt': ('SO_TYPE', 'returns 0 on valid sockets; SO_TYPE=stream, otherwise zero'),
    'atexit': ('ATEXIT_TAB[ATEXIT_N]', 'returns 0 until table full (-1); handlers never run'),
}
NOTES = {
    'poll': 'socket snapshot only; ignores timeout',
    'fcntl': 'limited console duplication and socket flags',
    'access': 'stat existence only; ignores mode',
    'syscall': 'futex subset only',
    '__errno_location': 'process-global, not thread-local',
    'sigaction': 'cooperative signal delivery, not asynchronous interruption',
    'getrandom': 'clock-seeded fallback when kernel draw is unsupported',
}


def libc_state(symbol, target, body, errors):
    """Never classify a function by its filename: e.g. poll, pow and getenv
    are real paths inside stubs.rs; fflush and fseek are stubs outside it."""
    code = re.sub(r'\s+', '', body)
    if symbol == 'pthread_create' and target == 'x86_64':
        if code != 'ifthread.is_null(){crate::EINVAL}else{crate::EAGAIN}':
            raise ValueError('x86 pthread_create fallback changed')
        return ('stub_errno', 'EAGAIN', f"returns EAGAIN ({errors['EAGAIN']}) directly "
                f"(EINVAL {errors['EINVAL']} for NULL); no thread created")
    if symbol in FIXED:
        anchor, semantics = FIXED[symbol]
        if anchor not in code:
            raise ValueError(f'{symbol}: fixed-result path changed')
        return 'stub_success', None, semantics
    if not code:
        return 'stub_success', None, 'void; no operation'
    fixed = re.fullmatch(r'(?:return)?(0o[0-7]+|\d+|SELF_PID);?', code)
    if fixed:
        return 'stub_success', None, f'fixed return {fixed[1]}; no operation'
    if code == 'ptr::null_mut()':
        return 'stub_success', None, 'returns NULL (no entry); leaves errno unchanged'
    direct = re.fullmatch(r'(unsafe\{\*result=ptr::null_mut\(\)\};)?crate::(E[A-Z0-9]+)', code)
    if direct:
        err = direct[2]
        return 'stub_errno', err, f'returns {err} ({errors[err]}) directly' + ('; result=NULL' if direct[1] else '')
    fail = re.fullmatch(r'crate::set_errno\(crate::(E\w+)\);(.*?)(-1|ptr::null_mut\(\))', code)
    if fail and (not fail[2] or symbol == 'realpath'):
        err = fail[1]
        result = '-1' if fail[3] == '-1' else 'NULL'
        return 'stub_errno', err, f'returns {result}; sets errno={err} ({errors[err]})'
    reject = re.fullmatch(r'reject\(berry_signal::(E\w+)\)', code)
    if reject:
        return 'stub_errno', reject[1], f'returns -1; sets errno={reject[1]}'
    if re.fullmatch(r'(return)?-\d+;?|(?:todo|unimplemented|unreachable|panic)!\(.*\);?', code):
        raise ValueError(f'{symbol}: unclassified stub body')
    return 'real', None, NOTES.get(symbol, '')


def syscall_table(root):
    text = (root / ABI).read_text('utf-8')
    abi = gen_abi.validate(tomllib.loads(text))
    entries = re.finditer(r'(?m)^\[\[group\.syscall\]\]\s+num\s*=.*\s+name\s*=\s*"(\w+)"', text)
    calls = {}
    for entry, match in zip(gen_abi.all_rows(abi), entries, strict=True):
        if match[1] != entry['name']:
            raise ValueError('abi.toml: syscall location mismatch')
        location = line(text, match.start(1))
        name = 'berry_' + entry['name'].removeprefix('berry_')
        if name in calls:
            raise ValueError(f'duplicate syscall: {name}')
        live = gen_abi.row_live(entry)
        calls[name] = (entry['num'], live, location, f"abi.toml 0x{entry['num']:02x} {entry['stage']} "
                       + ('implemented' if live else 'reserved'))
    status = abi['types']['status'] * 8
    unsupported, = [e['expr'] for e in abi['errno'] if e['name'] == 'NOT_SUPPORTED']
    return calls, status, unsupported


# Additional fixed-window paths, not general support on every x86 image.
GUI_SYS = {
    'berry_tier_receipt': 'self only, op=10',
    'berry_tier_receipt_read': 'self only, op=10',
    'berry_vmo_read': 'fbinfo only',
    'berry_channel_create': 'bounded pairs only',
    'berry_handle_close': 'boot handles only',
    'berry_handle_duplicate': 'channel transfer-only alias',
    'berry_object_wait_many': 'cooperative channel wait',
}


def sys_state(symbol, target, body, calls, unsupported):
    # v3 op wrappers share one number; do not invent a new syscall per wrapper.
    if symbol.startswith('berry_') and symbol != 'berry_lock_svc_trampoline':
        # Pressure, tier, CAPS_READ and independent syscall trace ops 12..14 all use 0x83.
        name = ('berry_policy_bind' if symbol.startswith(('berry_policy_', 'berry_pressure_', 'berry_tier_receipt_', 'berry_syscall_trace_'))
                or symbol in ('berry_tier_receipt', 'berry_caps_read') else
                'berry_telemetry_open' if symbol.startswith('berry_telemetry_') else symbol)
        # Runtime-isolation evidence deliberately reuses the existing 0x64
        # process_stats dispatch; it is an add-only UserDebug magic-buffer
        # extension, not a new syscall number.
        if symbol == 'berry_process_debug_dump':
            name = 'berry_process_stats'
        nr = re.search(r'\bsys\(\s*(?:nr::(\w+)|(\w+)_NR)\s*,', body)
        if symbol == 'berry_clock_read' and target == 'x86_64':
            if 'x86_guest::__berry_x86_clock_read(' not in body:
                raise ValueError('missing x86 clock backend')
        elif not nr or 'berry_' + (nr[1] or nr[2]).lower() != name:
            raise ValueError(f'{symbol}: unexpected syscall dispatch')
        _, live, _, note = calls[name]
        if not live:
            raise ValueError(f'{symbol}: wrapper for reserved ABI requires review')
    else:
        note = ''
    if target == 'x86_64':
        if symbol == 'svc_trampoline_range':
            return 'stub_success', None, 'returns (0, 0); no SVC trampoline'
        if symbol in GUI_SYS:
            note += '; x86-guest-gui only: ' + GUI_SYS[symbol]
        elif symbol == 'berry_process_exit' or 'x86_guest::' in body:
            note = (note + '; ' if note else '') + 'requires matching x86-guest feature'
        elif symbol.startswith('berry_'):
            # sys() still has no general x86 dispatch.
            detail = f'BERRY_ERR_NOT_SUPPORTED ({unsupported}, ENOTSUP); not libc errno'
            if symbol == 'berry_thread_exit':
                detail += '; ignored, spins forever'
            return 'stub_errno', 'ENOTSUP', (note + '; ' if note else '') + detail
    return 'real', None, note


# This is intentionally a scanner for the two crates' top-level declarations,
# not a general Rust parser. Match on masked text, pair nested fn() arguments,
# and consult original text only at matched attributes and global_asm! spans.
ITEM = re.compile(
    r'(?m)^(?P<attrs>(?:#\[[^\]]+\]\s*)*)'
    r'(?P<decl>(?P<vis>pub(?:\(crate\))?\s+)?(?:unsafe\s+)?(?:const\s+)?(?:extern\s+)?'
    r'(?:fn\s+(?P<fn>\w+)\s*\(|static\s+(?:mut\s+)?(?P<data>\w+)\s*:'
    r'|(?P<asm>(?:core::arch::)?global_asm!)\s*\())')


def cfg(attrs):
    targets = TARGETS
    for attr in attrs:
        if attr.startswith('#[cfg('):
            if attr == '#[cfg(test)]':
                return ()
            match = re.search(r'target_arch\s*=\s*"(\w+)"', attr)
            if not match or match[1] not in TARGETS:
                raise ValueError(f'unhandled target condition: {attr}')
            negate = attr.startswith('#[cfg(not(')
            targets = tuple(t for t in targets if (t == match[1]) != negate)
    return targets


def declarations(source, raw, text, aliases, errors, calls, unsupported):
    family = 'sys' if source == SYS else 'libc'
    covered = 0
    if source == LIBC + '/stubs.rs':
        yield from stubs(raw, text, aliases, errors)
        covered += 3  # verified macro expansions
    for m in ITEM.finditer(text):
        attrs = [raw[a.start():a.end()] for a in re.compile(r'#\[[^\]]+\]').finditer(
            text, m.start(), m.start('decl'))]
        export = '#[no_mangle]' in attrs
        conditional = '#[cfg_attr(target_arch = "x86_64", no_mangle)]' in attrs
        covered += int(export or conditional)
        public = (m['vis'] or '').strip() == 'pub'
        if m['asm']:
            if family == 'libc':
                start, end = find_span(text, m.end() - 1, 'block')
                block = raw[start:end]
                for asm in re.finditer(r'(?m)^[ \t]*"\.globa?l (\w+)"', block):
                    symbol = asm[1]
                    if not re.search(rf'(?m)^[ \t]*"{symbol}:"', block):
                        raise ValueError(f'{source}: no assembly body for {symbol}')
                    bits = {'_start': 'noreturn', 'snprintf': 32, 'fprintf': 32}[symbol]
                    for target in cfg(attrs):
                        yield row(symbol, 'libc_asm', bits, target, source, line(text, start + asm.start()))
            continue
        if not (export or conditional or public):
            continue
        symbol = m['fn'] or m['data']
        location = line(text, m.start('decl'))
        if m['fn'] and (export or conditional or 'extern' in m['decl']):
            if 'extern "C"' not in raw[m.start('decl'):m.end()]:
                raise ValueError(f'{source}:{location}: unexpected calling convention')
        if m['data']:
            ty = text[m.end():text.index('=', m.end())].strip()
            body = text[text.index('=', m.end()) + 1:text.index(';', m.end())]
        else:
            _, args_end = find_span(text, m.end() - 1, 'block')
            start, end = find_span(text, args_end + 1, 'fn')
            ty = text[args_end+1:start].strip().removeprefix('->').strip()
            body = text[start+1:end]
        for target in cfg(attrs):
            c_export = export or (conditional and target == 'x86_64')
            if not (public or c_export):
                continue
            kind = 'rust' if not c_export else 'data' if m['data'] else 'c'
            bits = width(ty, aliases, rust=kind == 'rust')
            if family == 'sys':
                status = sys_state(symbol, target, body, calls, unsupported)
            elif m['data']:
                if symbol.startswith('__llvm_profile_') or symbol == '__dso_handle':
                    status = ('stub_success', None, 'link-only data; fixed value ' + body.strip())
                else:
                    status = ('real', None, 'data symbol; width is storage size')
            else:
                status = libc_state(symbol, target, body, errors)
            name = symbol
            if not c_export:
                module = '' if source.endswith('/lib.rs') else Path(source).stem + '::'
                name = f'berry_{family}::{module}{symbol}'
                if 'extern' in m['decl']:
                    yield row(symbol, family + '_c', bits, target, source, location, 'missing',
                              note=f'no #[no_mangle]; Rust path only: {name}')
            yield row(name, family + '_' + kind, bits, target, source, location, *status)
    if covered != len(re.findall(r'\bno_mangle\b', text)):
        raise ValueError(f'{source}: unparsed no_mangle export')


def source_rows(root):
    calls, status, unsupported = syscall_table(root)
    lib_path = LIBC + '/lib.rs'
    lib = (root / lib_path).read_text('utf-8')
    modules = re.findall(r'(?m)^pub mod (\w+);', mask_rust(lib))
    sources = {path: (root / path).read_text('utf-8')
               for path in [SYS, *(f'{LIBC}/{module}.rs' for module in modules)]}
    sources[lib_path] = lib
    masked = {path: mask_rust(raw) for path, raw in sources.items()}
    aliases = {k: v for text in masked.values() for k, v in re.findall(r'pub type (\w+) = (\w+);', text)}
    errors = dict(re.findall(r'pub const (E\w+): c_int = (\d+);', masked[lib_path]))
    if width('Status', aliases) != status:
        raise ValueError('berry-sys Status width differs from abi.toml')
    dispatch = re.search(r'(?ms)^unsafe fn sys\(.*?^}', masked[SYS])
    if not dispatch or not all(s in dispatch[0] for s in ('__berry_svc_trampoline(',
            'if n == nr::PROCESS_EXIT', 'x86_guest::__berry_x86_process_exit(', 'BERRY_ERR_NOT_SUPPORTED',
            'x86_gui_sys(')):
        raise ValueError('berry-sys dispatch backends changed; review target classification')
    gui = re.search(r'(?ms)^fn x86_gui_sys\(.*?match n \{(.*?)^    }', masked[SYS])
    expected = {s.removeprefix('berry_').upper() for s in GUI_SYS if not s.startswith('berry_tier_')}
    if not gui or 'POLICY_BIND_NR if args[1] as u64 == w::TIER_RECEIPT' not in gui[1] or (
            set(re.findall(r'nr::(\w+)', gui[1])) != expected | {'OBJECT_WAIT_ONE', 'CLOCK_READ'}):
        raise ValueError('x86 GUI dispatch changed; review bounded paths')
    for name, value in re.findall(r'(?m)^const (\w+)_NR: usize = (0x\w+);', masked[SYS]):
        if calls['berry_' + name.lower()][0] != int(value, 16):
            raise ValueError(f'{name}_NR differs from abi.toml')
    result = {}
    for source, raw in sources.items():
        for entry in declarations(source, raw, masked[source], aliases, errors, calls, unsupported):
            key = entry['target'], entry['symbol']
            if key in result:
                raise ValueError(f'duplicate symbol {key}: {source}:{entry["file_line"]}')
            result[key] = entry
    for symbol, (_, _, location, description) in calls.items():
        for target in TARGETS:
            key = target, symbol
            if key not in result:
                result[key] = row(symbol, 'sys_c', None, target, ABI, location, 'missing',
                                  note=description + '; no same-name C wrapper')
    return result


def elf_evidence(path, target):
    with path.open('rb') as f:
        elf_machine(f.read(64), ARCHITECTURES[target][2], path)
    # shim_audit.run_nm historically ignores the exit status: never use partial
    # stdout as evidence. Share its pure definition/undefined/weak rules instead.
    p = subprocess.run(['nm', '-g', '--', str(path)], capture_output=True, text=True,
                       env={**os.environ, 'LC_ALL': 'C'})
    p.check_returncode()
    if not p.stdout.strip() and re.fullmatch(r'.+: no symbols', p.stderr.strip()):
        return None  # normal stripped release executable: no symbol evidence
    if p.stderr or not p.stdout.strip():
        raise ValueError(f'{path}: nm: {p.stderr or "empty output"}')
    defined, undefined = set(), {}
    for record in p.stdout.splitlines():
        if not re.fullmatch(r'\s*(?:[0-9a-fA-F]+\s+[A-Za-z]|[Uwv])\s+\S+', record):
            raise ValueError(f'{path}: invalid nm record {record!r}')
        found = set()
        acc_archive_nm([record], found, undefined)
        if found & defined:
            raise ValueError(f'{path}: duplicate nm definition: {record}')
        defined.update(found)
    net = net_surface(defined, undefined)
    return defined, sorted(s for s in net if net[s] == 'U'), sorted(s for s in net if net[s] == 'w')


def generate(root):
    rows = source_rows(root)
    targets = {}
    for target in TARGETS:
        evidence = {}
        for build in ('user/cargo-target', 'cargo-target', 'cargo-target/x86-headless'):
            if build.endswith('x86-headless') and target != 'x86_64':
                continue
            for program in ('stdhello', 'bsh'):
                source = f'{build}/{target}-unknown-linux-musl/release/{program}'
                path = root / source
                try:
                    path.lstat()
                except FileNotFoundError:
                    continue
                observed = elf_evidence(path, target)
                if observed is None:
                    continue
                defined, strong, weak = observed
                evidence[source] = dict(defined=sorted(s for s in defined if (target, s) in rows),
                                        missing=strong, weak=weak)
                for symbol in strong:
                    expected = rows.get((target, symbol))
                    if expected is None:
                        rows[target, symbol] = row(symbol, 'elf', None, target, source, None, 'missing',
                                                   note='strong unresolved reference in this ELF')
                    elif expected['state'] != 'missing':
                        # Preserve source, width and semantics even when the ELF
                        # wins: a later source drift must still fail --check.
                        note = f"strong unresolved; source={expected['state']} {expected['known_gotcha']}".rstrip()
                        expected.update(state='missing', errno=None, known_gotcha=note)
                        expected['test_refs'].append(TEST + '#TestTargets')
        targets[target] = dict(state='measured' if evidence else 'unknown', elf=evidence)
    return dict(schema=SCHEMA, targets=targets, rows=sorted(rows.values(), key=lambda r: (r['symbol'], r['target'])))


def render(table):
    # One symbol/target per line keeps diffs reviewable and the byte gate strict.
    records = ',\n'.join('    ' + json.dumps(r, ensure_ascii=False) for r in table['rows'])
    return ('{\n  "schema": ' + json.dumps(table['schema']) + ',\n  "targets": '
            + json.dumps(table['targets']) + ',\n  "rows": [\n' + records + '\n  ]\n}\n').encode()


def main(argv=None, root=ROOT):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    modes = parser.add_mutually_exclusive_group(required=True)
    for action in ('write', 'check', 'selftest'):
        modes.add_argument('--' + action, action='store_true')
    args = parser.parse_args(argv)
    try:
        if args.selftest:
            # One suite for the CLI, just test-host and direct unittest invocation.
            tests = subprocess.run([sys.executable, '-B', str(root / TEST)], capture_output=True, text=True)
            if tests.returncode:
                raise ValueError(tests.stdout + tests.stderr)
        table = generate(root)
        path = root / MANIFEST
        if args.write:
            path.write_bytes(render(table))
        elif args.check:
            actual, expected = path.read_bytes(), render(table)
            if actual != expected:
                pairs = zip_longest(actual.splitlines(True), expected.splitlines(True))
                location = next(i for i, (a, b) in enumerate(pairs, 1) if a != b)
                raise ValueError(f'{MANIFEST}:{location}: drift; inspect source/ELF and rerun --write')
    except (OSError, ValueError, KeyError, gen_abi.Fail, subprocess.CalledProcessError) as exc:
        print(f'libc_surface: {exc}', file=sys.stderr)
        return 1
    print(json.dumps({'schema': SCHEMA, 'rows': len(table['rows'])}))
    return 0


if __name__ == '__main__':
    sys.exit(main())
