#!/usr/bin/env python3
"""Run the real image-product routing with a fixture plan and a build sentinel."""

import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

ROOT = Path(__file__).resolve().parents[1]


class DispatchTest(unittest.TestCase):
    def test_actual_recipe(self):
        script = subprocess.run(
            ["just", "--dry-run", "image-product", "route-fixture"],
            cwd=ROOT, capture_output=True, text=True, check=True,
        ).stderr
        self.assertIn("#!/bin/sh", script)
        expected = {
            "server": "build build-boot", "server-headless": "build build-boot",
            "pc": "image", "desktop": "image", "phone": None, "tablet": None, "watch": None,
        }
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "tools").symlink_to(ROOT / "tools", target_is_directory=True)
            bin_dir = root / "bin"
            bin_dir.mkdir()

            def stub(name, script):
                exe = bin_dir / name
                exe.write_text("#!/bin/sh\nset -eu\n" + script, encoding="utf-8")
                exe.chmod(0o700)

            stub("python3", r'''case "$1 $2" in
  'tools/berry_assemble.py --product')
    dir="out/products/$3"
    if [ "${4:-}" = --out-dir ]; then dir=$5; fi
    mkdir -p "$dir"
    printf '{"product":{"form":"%s"},"storage":{"image_size_mib":96}}\n' "$FIXTURE_FORM" \
      > "$dir/resolved-plan.json" ;;
  *) exec "$REAL_PYTHON" "$@" ;;
esac
''')
            stub("just", 'printf "%s\\n" "$*" > "$TRACE"\nexit 42\n')
            trace = root / "trace"
            for form, command in expected.items():
                with self.subTest(form=form):
                    trace.unlink(missing_ok=True)
                    env = os.environ | {
                        "PATH": str(bin_dir) + os.pathsep + os.environ["PATH"],
                        "FIXTURE_FORM": form, "TRACE": str(trace), "REAL_PYTHON": sys.executable,
                        "PYTHONDONTWRITEBYTECODE": "1",
                    }
                    run = subprocess.run(["sh", "-c", script], cwd=root, env=env, text=True, capture_output=True)
                    self.assertEqual(run.returncode, 42 if command else 1, run.stdout + run.stderr)
                    self.assertEqual(trace.read_text().strip() if trace.exists() else None, command)


if __name__ == "__main__":
    unittest.main()
