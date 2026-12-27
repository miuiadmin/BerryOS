#!/usr/bin/env python3
"""Require the four mainline jobs to have passed at one commit before tagging it."""

# 打标前置门（总纲轮 11「同 SHA 主线四作业通过设为打标前置」；版本管理标准 §3.1
# 「打标只绑定已验证的主线提交」）。只读：查询公开 GitHub Actions 记录，不写 tag、
# 不发请求以外的任何操作。接入面 = ver_inventory.py --require-mainline-jobs
# （打标前流程单命令）；CLI 可独立跑。
#
# 四作业口径：public-ci.yml 的 arm64 / x86_64 / supply-chain 与 host-tests.yml 的
# test-host——push 到 main 才跑、tag push 不重跑的四件（Release 的 image /
# x86-image 在 tag 上会自行重跑，不属此门）。作业名按 workflow YAML 的显示名
# 钉死：改名必须让本门变红（同批改 MAINLINE_JOBS），静默漂移是缺陷。

import argparse
import json
import os
import re
import subprocess
from urllib.request import Request, urlopen

REPO = 'miuiadmin/BerryOS'
API = 'https://api.github.com/repos/' + REPO

MAINLINE_JOBS = (
    ('.github/workflows/public-ci.yml', 'ARM64 · build + boot smoke'),
    ('.github/workflows/public-ci.yml', 'x86_64 · build + boot smoke'),
    ('.github/workflows/public-ci.yml', 'Dependency policy'),
    ('.github/workflows/host-tests.yml', 'just test-host (ubuntu-24.04)'),
)


def api(path):
    headers = {'User-Agent': 'BerryOS-mainline-gate'}
    token = os.environ.get('GH_TOKEN') or os.environ.get('GITHUB_TOKEN')
    if token:
        headers['Authorization'] = 'Bearer ' + token
    with urlopen(Request(API + path, headers=headers), timeout=30) as response:
        result = json.loads(response.read(4 * 1024 * 1024))
    if not isinstance(result, dict):
        raise ValueError('unexpected GitHub API result')
    return result


def runs_at(sha):
    runs = []
    for page in range(1, 101):
        batch = api(f'/actions/runs?head_sha={sha}&per_page=100&page={page}')
        page_runs = batch.get('workflow_runs')
        if not isinstance(page_runs, list):
            raise ValueError('unexpected GitHub API run list')
        runs.extend(page_runs)
        if len(page_runs) < 100:
            return runs
    raise ValueError('too many runs at one commit')


def successful_run(runs, workflow, sha):
    matches = [run for run in runs
               if run.get('path') == workflow and run.get('head_sha') == sha
               and run.get('head_branch') == 'main' and run.get('event') == 'push'
               and run.get('repository', {}).get('full_name') == REPO]
    if not matches:
        raise ValueError(f'no main push run of {workflow} at {sha[:12]}')
    for run in matches:
        if run.get('status') == 'completed' and run.get('conclusion') == 'success':
            return run
    states = ', '.join(f"{run.get('status')}/{run.get('conclusion')}" for run in matches)
    raise ValueError(f'{workflow} at {sha[:12]} is not green on main: {states}')


def successful_job(run, job_name):
    jobs = api(f"/actions/runs/{run['id']}/jobs?per_page=100").get('jobs')
    if not isinstance(jobs, list):
        raise ValueError('unexpected GitHub API job list')
    for job in jobs:
        if job.get('name') == job_name:
            if job.get('status') == 'completed' and job.get('conclusion') == 'success':
                return job
            raise ValueError(f"mainline job '{job_name}' in run {run['id']} is "
                             f"{job.get('status')}/{job.get('conclusion')}")
    raise ValueError(f"mainline job '{job_name}' is absent from run {run['id']}")


def require_mainline(sha):
    """Return one evidence row per mainline job, or raise for any job not green at sha."""
    if not re.fullmatch('[0-9a-f]{40}', sha):
        raise ValueError('mainline gate requires a full commit SHA')
    runs = runs_at(sha)
    rows = []
    for workflow, job_name in MAINLINE_JOBS:
        run = successful_run(runs, workflow, sha)
        job = successful_job(run, job_name)
        rows.append({'workflow': workflow, 'job': job_name, 'run_id': run['id'],
                     'run_url': run.get('html_url'), 'job_url': job.get('html_url')})
    return rows


def resolve(revision):
    if re.fullmatch('[0-9a-f]{40}', revision):
        return revision
    return subprocess.check_output(
        ['git', 'rev-parse', '--verify', '--end-of-options', f'{revision}^{{commit}}'],
        text=True).strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--revision', default='HEAD',
                        help='Git revision to gate (default: HEAD); a full 40-hex SHA skips local Git')
    parser.add_argument('--json', action='store_true',
                        help='emit a machine-readable berry.mainline-gate.v1 evidence object')
    args = parser.parse_args()
    try:
        sha = resolve(args.revision)
        rows = require_mainline(sha)
    except (OSError, ValueError, TypeError, subprocess.CalledProcessError) as exc:
        parser.exit(1, f'mainline gate: {exc}\n')
    if args.json:
        print(json.dumps({'schema': 'berry.mainline-gate.v1', 'commit': sha, 'jobs': rows},
                         indent=2, sort_keys=True))
    else:
        print(f'mainline gate: {sha} has all {len(rows)} mainline jobs green on main')
        for row in rows:
            print(f"  {row['workflow']}: {row['job']} -> {row['job_url']}")


if __name__ == '__main__':
    main()
