"""BerryOS black-box production E2E testing framework (Phase 1).

Schema: berry.e2e.v1
Design goals:
- Always boot the real shipped production image (`noktest=1`, `demo-face=off`).
- Separate concerns into clean modules:
    sentinel.py  -> real-time serial health sentinel + deterministic counters
    qmp.py       -> QMP unix socket control + PPM/diff/keyboard helpers
    evidence.py  -> PNG conversion + structured failure evidence bundles
    harness.py   -> ProdVM lifecycle, persistent disk creation/readback, app nav
    journeys.py  -> User-level E2E journeys (J1_boot_persist, J2_all_apps_walk,
                    J3_multitask_lifecycle)
    runner.py    -> CLI runner, JSON receipt output, --self-test, --dry-run
"""
from __future__ import annotations

SCHEMA = "berry.e2e.v1"
