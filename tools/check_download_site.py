#!/usr/bin/env python3
"""Read back the verified release identity and homepage after Pages deployment."""
import argparse
import hashlib
from http.client import HTTPException
import json
import time
from urllib.request import urlopen


def fetch(url, limit):
    with urlopen(url, timeout=10) as response:
        data = response.read(limit + 1)
        if response.status != 200 or len(data) > limit:
            raise ValueError(f'unexpected Pages response: {response.status}, {len(data)} bytes')
        return data


def check(url, expected, index_sha):
    base = url.rstrip('/') + '/'
    for attempt in range(8):
        # A new query per attempt avoids reusing a stale CDN response.
        query = f'?verify={time.time_ns()}'
        try:
            record = json.loads(fetch(base + 'release.json' + query, 65536))
            if record != expected:
                raise ValueError(f'Pages release mismatch: expected {expected}, got {str(record)[:512]}')
            html = fetch(base + query, 8 * 1024 * 1024)
            if hashlib.sha256(html).hexdigest() != index_sha:
                raise ValueError('Pages homepage digest mismatch')
        except (OSError, HTTPException, ValueError) as error:
            if attempt == 7:
                raise
            print(f'Waiting for Pages: {error}', flush=True)
            time.sleep(10)
        else:
            print(f"Verified {base} v{record['version']} at {record['commit']}, run {record['run_id']}")
            return


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('url')
    parser.add_argument('record', type=json.loads)
    parser.add_argument('index_sha')
    args = parser.parse_args()
    check(args.url, args.record, args.index_sha)
