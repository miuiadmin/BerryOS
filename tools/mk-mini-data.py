#!/usr/bin/env python3
"""Create a new, blank x86 mini-shell data volume. Never replace a file."""
import argparse
from pathlib import Path


def create(path):
    with path.open('xb') as disk:
        disk.write(b'BerryOS mini data v1\n')
        disk.truncate(1024 * 1024)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('path', type=Path)
    create(parser.parse_args().path)
