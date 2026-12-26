#!/usr/bin/env python3
"""Create a local beta tag only after verifying a pinned mainline commit. Never push."""
import argparse
import subprocess
import sys
from pathlib import Path


def create(tag, sha):
    if subprocess.check_output(['git', 'status', '--porcelain']):
        raise ValueError('tagging requires a clean worktree')
    head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
    if head != sha:
        raise ValueError('check out the full merged commit before tagging')
    notes = Path('releases/notes') / f'{tag}.md'
    if not notes.is_file():
        raise ValueError(f'missing release notes: {notes} (see tools/release_notes.py --template)')
    from release_notes import check_file
    issues = check_file(notes)
    if issues:
        raise ValueError('release notes fail check: ' + '; '.join(issues))
    subprocess.run([sys.executable, '-B', str(Path(__file__).with_name('ver_inventory.py')),
                    '--revision', sha, '--expect-beta-tag', tag, '--require-mainline-jobs'],
                   stdout=subprocess.DEVNULL, check=True)
    # 不使用 -f；即便当前分支在等待中变化，标签仍只指向通过核验的对象。
    subprocess.run(['git', 'tag', '--', tag, sha], check=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('tag')
    parser.add_argument('commit')
    args = parser.parse_args()
    try:
        create(args.tag, args.commit)
    except (ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f'tag not created: {error}\n')
