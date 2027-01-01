"""Global black-box health sentinel & deterministic metric collector.

Every E2E journey attaches a `HealthSentinel` to the live guest serial log.
Any fatal signature aborts the journey immediately (fail-fast), while
non-fatal counters (frame drops, submit busy, wedge events, vector font ok/bad,
app launch counts) are aggregated into structured KPIs for every run.
"""
from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path
import re


class E2EError(RuntimeError):
    """Base error for E2E harness and assertions."""

    def __init__(self, message: str, *, stage: str = "", log_path: Path | None = None):
        super().__init__(message)
        self.stage = stage
        self.log_path = log_path


class FatalGuestError(E2EError):
    """Raised immediately when the guest emits a fatal signature."""


# Fatal signatures: any match fails the run immediately.
FATAL_PATTERNS: tuple[tuple[str, re.Pattern[str]], ...] = (
    ("KERNEL PANIC", re.compile(r"KERNEL PANIC")),
    ("=== EXCEPTION", re.compile(r"^=== EXCEPTION", re.M)),
    ("G1.5: kill", re.compile(r"^G1\.5: kill", re.M)),
    ("launcher died", re.compile(r"launcher died")),
    ("guifbd: sample mismatch", re.compile(r"guifbd: sample mismatch")),
    ("launcher_busy_cap", re.compile(r"(?<![A-Za-z_])launcher: [a-z ]+busy[^:：]*[:：] ?帽到点")),
    ("text_fallback_or_bad", re.compile(r"text bitmap fallback|vector font bad")),
    ("eco_app_crash", re.compile(r"^eco: app [A-Z]+ (recycle|evict|killed|no EOF|exit code)(?![A-Za-z])", re.M)),
    ("app_no_win", re.compile(r"^app [A-Z]+: no win 10s", re.M)),
)

# Observable milestones and deterministic counters.
RE_LAUNCH = re.compile(r"^LAUNCH ok(?![A-Za-z])", re.M)
RE_ROUTE = re.compile(r"(?<![A-Za-z_])launcher: route on(?![A-Za-z])")
RE_FRAME_DROP = re.compile(r"launcher: submit busy: frame dropped")
RE_SUBMIT_BUSY = re.compile(r"launcher: submit busy（")
RE_FEEDER_EVICT = re.compile(r"launcher: feeders full, oldest evicted")
RE_RESTART_CAP = re.compile(r"(?<![A-Za-z_])eco: launcher restart cap exhausted(?![A-Za-z])")
RE_STUCK_USER = re.compile(r"STUCK-W '(user_[A-Za-z0-9_]+)'.*?\bage=(\d+)s")
RE_QUIET_WAIT = re.compile(r"wm WAIT 安静段（(\d+)s 无应答）")
RE_APP_LAUNCH = re.compile(r"^eco: app ([A-Z]+) (?:it [0-9A-Fa-f]{2}(?![0-9A-Fa-f])|alive\b)", re.M)
RE_VECTOR_FONT_OK = re.compile(r"^app ([A-Z]+): [^:\n]+: vector font ok\b", re.M)
RE_SEMTREE_END = re.compile(r"^launcher: SEMTREE end n=(\d+)\b", re.M)

VECTOR_APPS: frozenset[str] = frozenset(
    {"BROWSER", "CAMERA", "FILES", "MMS", "CONTACTS", "PHOTOS", "SETTINGS"}
)
WEDGE_MIN_S = 60


@dataclass
class SentinelReport:
    fatal_hits: list[dict[str, str]] = field(default_factory=list)
    wedge_hits: list[dict[str, object]] = field(default_factory=list)
    app_launches: dict[str, int] = field(default_factory=dict)
    vector_font_ok: list[str] = field(default_factory=list)
    frame_drops: int = 0
    submit_busy: int = 0
    feeder_evictions: int = 0
    restart_cap_exhausted: bool = False
    route_on: bool = False
    semtree_frames: int = 0
    line_count: int = 0

    def to_dict(self) -> dict[str, object]:
        return {
            "fatal_hits": self.fatal_hits,
            "wedge_hits": self.wedge_hits,
            "app_launches": self.app_launches,
            "vector_font_ok": sorted(set(self.vector_font_ok)),
            "frame_drops": self.frame_drops,
            "submit_busy": self.submit_busy,
            "feeder_evictions": self.feeder_evictions,
            "restart_cap_exhausted": self.restart_cap_exhausted,
            "route_on": self.route_on,
            "semtree_frames": self.semtree_frames,
            "line_count": self.line_count,
        }


class HealthSentinel:
    """Incrementally reads a guest serial log and enforces health invariants."""

    def __init__(
        self,
        log_path: Path,
        *,
        allow_fatal_names: frozenset[str] = frozenset(),
    ) -> None:
        self.log_path = Path(log_path)
        self.allow_fatal_names = allow_fatal_names
        self._pos = 0
        self._buf = b""
        self.lines: list[str] = []
        self._checked_idx = 0
        self.report = SentinelReport()

    def poll(self) -> list[str]:
        """Read newly completed lines from the serial log."""
        if not self.log_path.exists():
            return []
        try:
            with self.log_path.open("rb") as f:
                f.seek(self._pos)
                chunk = f.read()
                self._pos = f.tell()
        except OSError:
            return []
        if not chunk:
            return []
        parts = (self._buf + chunk).split(b"\n")
        self._buf = parts.pop()
        new_lines = [p.decode("utf-8", "replace").rstrip("\r") for p in parts]
        self.lines.extend(new_lines)
        self._scan_new_lines()
        return new_lines

    def feed_text(self, text: str) -> None:
        """Feed synthetic serial text directly (for unit/self-test verification)."""
        new_lines = [line.rstrip("\r") for line in text.splitlines()]
        self.lines.extend(new_lines)
        self._scan_new_lines()

    def _scan_new_lines(self) -> None:
        while self._checked_idx < len(self.lines):
            line = self.lines[self._checked_idx]
            lineno = self._checked_idx + 1
            self._checked_idx += 1
            self.report.line_count = self._checked_idx

            for name, rx in FATAL_PATTERNS:
                if name in self.allow_fatal_names:
                    continue
                if rx.search(line):
                    self.report.fatal_hits.append(
                        {"kind": name, "line": str(lineno), "text": line[:200]}
                    )

            if RE_FRAME_DROP.search(line):
                self.report.frame_drops += 1
            if RE_SUBMIT_BUSY.search(line):
                self.report.submit_busy += 1
            if RE_FEEDER_EVICT.search(line):
                self.report.feeder_evictions += 1
            if RE_RESTART_CAP.search(line):
                self.report.restart_cap_exhausted = True
            if RE_ROUTE.search(line):
                self.report.route_on = True
            if RE_SEMTREE_END.search(line):
                self.report.semtree_frames += 1

            m = RE_APP_LAUNCH.search(line)
            if m:
                app_id = m.group(1)
                self.report.app_launches[app_id] = self.report.app_launches.get(app_id, 0) + 1

            m = RE_VECTOR_FONT_OK.search(line)
            if m:
                self.report.vector_font_ok.append(m.group(1))

            m = RE_STUCK_USER.search(line)
            if m and int(m.group(2)) >= WEDGE_MIN_S:
                self.report.wedge_hits.append(
                    {"kind": "stuck_user", "task": m.group(1), "age_s": int(m.group(2)), "line": lineno}
                )
            m = RE_QUIET_WAIT.search(line)
            if m and int(m.group(1)) >= WEDGE_MIN_S:
                self.report.wedge_hits.append(
                    {"kind": "wm_quiet", "age_s": int(m.group(1)), "line": lineno}
                )

    @property
    def text(self) -> str:
        return "\n".join(self.lines)

    def has_launched(self) -> bool:
        self.poll()
        return RE_LAUNCH.search(self.text) is not None

    def app_launch_count(self, app_id: str) -> int:
        self.poll()
        return self.report.app_launches.get(app_id, 0)

    def assert_healthy(self, *, stage: str = "sentinel") -> None:
        """Poll log and raise FatalGuestError immediately if any fatal hit occurred."""
        self.poll()
        if self.report.fatal_hits:
            hit = self.report.fatal_hits[0]
            raise FatalGuestError(
                f"fatal [{hit['kind']}] at serial line {hit['line']}: {hit['text']}",
                stage=stage,
                log_path=self.log_path,
            )

    def assert_vector_fonts(self, launched_apps: list[str], *, stage: str = "vector-font") -> None:
        """Verify every launched vector app reported `vector font ok` via svcmgr."""
        self.poll()
        ok_set = set(self.report.vector_font_ok)
        missing = [a for a in launched_apps if a in VECTOR_APPS and a not in ok_set]
        if missing:
            raise E2EError(
                f"vector font ok missing for launched apps: {', '.join(missing)}",
                stage=stage,
                log_path=self.log_path,
            )
