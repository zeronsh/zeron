#!/usr/bin/env python3
"""
Repeatable 120 Hz scroll, 100-tool torture, and over-time soak benchmark for Zeron (zgx).

Launches `zeron-zgx fixture=scroll_torture_fixture.luau --inspect` with `ZGX_PRESENT_LOG=1`
and `ZGX_GPU_STATS=1`, drives deterministic 120 Hz trackpad & fling tapes over the `--inspect`
socket, and collects:
  - Hardware scanout metrics (`ZGX_PRESENT_LOG` drawables: shown, skipped, late, gap p50/p95/p99,
    start_to_shown p50/p99)
  - Engine frame trace (`frames --summary`: FPS, gap median/p95/p99/max, late, work_ms p50/p95/p99/max,
    per-phase p50/p95/max breakdown, top layout nodes)
  - GPU renderer stats (`ZGX_GPU_STATS`: draws/frame, passes/frame, blur_passes/frame, damaged_mpx/frame,
    layer_repaints, layer_hits, GPU caches & device MB)
  - Process resource usage (`phys_footprint` MB, RSS MB, CPU% over each scroll window, Luau heap MB)

Usage:
  python3 apps/zgx/scripts/scroll_bench.py [--bin apps/zgx/target/release/zeron-zgx] [--cases all|steady,torture,...] [--json out.json]
"""

from __future__ import annotations

import argparse
import json
import math
import os
import re
import signal
import socket
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from typing import Any


REPO_ROOT = Path(__file__).resolve().parents[3]
DEFAULT_BIN = REPO_ROOT / "apps/zgx/target/release/zeron-zgx"


def percentile(values: list[float], pct: float) -> float:
    if not values:
        return 0.0
    s = sorted(values)
    idx = min(len(s) - 1, max(0, int(math.ceil((pct / 100.0) * len(s))) - 1))
    return s[idx]


def make_smooth_tape(
    duration_ms: float = 3000.0,
    dt_ms: float = 8.333,
    dy_per_tick: float = -18.0,
    with_pointer_sweep: bool = False,
) -> str:
    """Continuous 120 Hz smooth trackpad drag (one direction) with optional pointer sweeps."""
    lines = ["# zgx wheel tape 1"]
    t = 0.0
    lines.append(f"{t:.3f} pixel 0 {dy_per_tick:.3f} started")
    step = 0
    while t + dt_ms < duration_ms:
        t += dt_ms
        step += 1
        lines.append(f"{t:.3f} pixel 0 {dy_per_tick:.3f} moved")
        if with_pointer_sweep and step % 4 == 0:
            # Sweep pointer gently across the transcript rows while scrolling to exercise hover/hit-test
            px = math.sin(step * 0.15) * 140.0
            py = math.cos(step * 0.11) * 120.0
            lines.append(f"{t + 0.5:.3f} pointer {px:.1f} {py:.1f} moved")
    lines.append(f"{duration_ms:.3f} pixel 0 0.000 ended")
    return "\n".join(lines) + "\n"


def make_up_down_tape(
    half_ms: float = 2800.0,
    dt_ms: float = 8.333,
    dy_mag: float = 22.0,
    with_pointer_sweep: bool = False,
) -> str:
    """Scroll up from bottom (dy > 0) then smoothly reverse down (dy < 0) in one continuous benchmark."""
    lines = ["# zgx wheel tape 1"]
    t = 0.0
    # Start each gesture over the outer transcript margin (outside the 760px
    # centered content column) so scroll-latch always targets #transcript rather
    # than a nested bounded ToolDetail output well.
    lines.append(f"{t:.3f} pointer -440.0 0.0 moved")
    # Phase 1: scroll UP (content moves down, positive pixel delta on macOS)
    lines.append(f"{t:.3f} pixel 0 {dy_mag:.3f} started")
    step = 0
    while t + dt_ms < half_ms:
        t += dt_ms
        step += 1
        lines.append(f"{t:.3f} pixel 0 {dy_mag:.3f} moved")
        if with_pointer_sweep and step % 6 == 0:
            px = math.sin(step * 0.17) * 140.0
            py = math.cos(step * 0.13) * 100.0
            lines.append(f"{t + 0.4:.3f} pointer {px:.1f} {py:.1f} moved")
    t += dt_ms
    lines.append(f"{t:.3f} pixel 0 0.000 ended")

    # Brief 120 ms pause, then scroll DOWN (negative pixel delta) with a faster fling profile
    t += 120.0
    lines.append(f"{t - 2.0:.3f} pointer -440.0 0.0 moved")
    lines.append(f"{t:.3f} pixel 0 {-dy_mag * 1.15:.3f} started")
    end_t = t + half_ms
    while t + dt_ms < end_t:
        t += dt_ms
        step += 1
        # Smooth sinusoidal speed modulation from 0.7x to 1.6x (realistic fast fling & cruise)
        speed = 1.0 + 0.45 * math.sin(step * 0.06)
        lines.append(f"{t:.3f} pixel 0 {-dy_mag * speed:.3f} moved")
        if with_pointer_sweep and step % 6 == 0:
            px = math.cos(step * 0.19) * 140.0
            py = math.sin(step * 0.14) * 100.0
            lines.append(f"{t + 0.4:.3f} pointer {px:.1f} {py:.1f} moved")
    t += dt_ms
    lines.append(f"{t:.3f} pixel 0 0.000 ended")
    return "\n".join(lines) + "\n"


def make_jittery_90hz_tape(duration_ms: float = 3500.0, dy_mag: float = 24.0) -> str:
    """Irregular ~90 Hz Bluetooth/USB trackpad bursts (8.5–14.5 ms gaps) that test resampler stability."""
    lines = ["# zgx wheel tape 1"]
    # Deterministic pseudo-irregular arrival intervals averaging ~11.1 ms (~90 Hz)
    pattern = [9.2, 12.8, 10.4, 13.5, 8.9, 11.7, 14.1, 9.6, 10.8, 12.2]
    t = 0.0
    half = duration_ms / 2.0
    lines.append(f"{t:.3f} pointer -440.0 0.0 moved")
    lines.append(f"{t:.3f} pixel 0 {dy_mag:.3f} started")
    idx = 0
    while t < half:
        dt = pattern[idx % len(pattern)]
        t += dt
        idx += 1
        dy = dy_mag * (dt / 11.1)
        lines.append(f"{t:.3f} pixel 0 {dy:.3f} moved")
    t += 10.0
    lines.append(f"{t:.3f} pixel 0 0.000 ended")

    t += 100.0
    lines.append(f"{t - 2.0:.3f} pointer -440.0 0.0 moved")
    lines.append(f"{t:.3f} pixel 0 {-dy_mag:.3f} started")
    while t < duration_ms:
        dt = pattern[idx % len(pattern)]
        t += dt
        idx += 1
        dy = -dy_mag * (dt / 11.1)
        lines.append(f"{t:.3f} pixel 0 {dy:.3f} moved")
    t += 10.0
    lines.append(f"{t:.3f} pixel 0 0.000 ended")
    return "\n".join(lines) + "\n"


def get_proc_stats(pid: int) -> dict[str, float]:
    """Return RSS MB, phys_footprint MB (via footprint -p if available), and cumulative CPU sec."""
    rss_mb = 0.0
    cpu_sec = 0.0
    try:
        out = subprocess.check_output(
            ["ps", "-o", "rss=,time=", "-p", str(pid)], text=True, stderr=subprocess.DEVNULL
        ).strip()
        if out:
            parts = out.split()
            rss_mb = float(parts[0]) / 1024.0
            # Parse MM:SS.hh or HH:MM:SS
            tstr = parts[1]
            tparts = tstr.split(":")
            if len(tparts) == 2:
                cpu_sec = int(tparts[0]) * 60.0 + float(tparts[1])
            elif len(tparts) == 3:
                cpu_sec = int(tparts[0]) * 3600.0 + int(tparts[1]) * 60.0 + float(tparts[2])
    except Exception:
        pass

    footprint_mb = 0.0
    try:
        out = subprocess.check_output(
            ["footprint", "-p", str(pid)], text=True, stderr=subprocess.DEVNULL, timeout=5
        )
        m = re.search(r"phys_footprint:\s+([0-9.]+)\s*(KB|MB|GB|B)", out)
        if m:
            val = float(m.group(1))
            unit = m.group(2)
            if unit == "GB":
                footprint_mb = val * 1024.0
            elif unit == "MB":
                footprint_mb = val
            elif unit == "KB":
                footprint_mb = val / 1024.0
            else:
                footprint_mb = val / (1024.0 * 1024.0)
    except Exception:
        pass

    return {"rss_mb": round(rss_mb, 2), "footprint_mb": round(footprint_mb, 2), "cpu_sec": cpu_sec}


def activate_pid(pid: int) -> None:
    """Bring the app window to front on macOS so CAMetalLayer presents live to the 120 Hz display."""
    script = (
        f'tell application "System Events" to set frontmost of '
        f'(first process whose unix id is {pid}) to true'
    )
    subprocess.run(["osascript", "-e", script], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


class InspectClient:
    def __init__(self, sock_path: Path):
        self.sock_path = sock_path

    def call(self, payload: dict[str, Any], timeout: float = 30.0) -> dict[str, Any]:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.settimeout(timeout)
            s.connect(str(self.sock_path))
            line = json.dumps(payload) + "\n"
            s.sendall(line.encode("utf-8"))
            chunks = []
            while True:
                data = s.recv(65536)
                if not data:
                    break
                chunks.append(data)
                if b"\n" in data:
                    break
        raw = b"".join(chunks).decode("utf-8", errors="replace").strip()
        if not raw:
            raise RuntimeError(f"Empty reply from inspect socket for {payload.get('cmd')}")
        resp = json.loads(raw.splitlines()[0])
        if not resp.get("ok"):
            raise RuntimeError(f"inspect `{payload.get('cmd')}` failed: {resp.get('error')}")
        return resp


class StderrCollector:
    """Reads stderr lines continuously and stores timestamped GPU_STATS + PRESENT_LOG events."""

    GPU_RE = re.compile(
        r"GPU_STATS frames=(\d+) draws=(\d+) passes=(\d+) blur_passes=(\d+) instances=(\d+) "
        r"damaged_mpx=([0-9.]+) geometry=(\d+) glyphs=(\d+) vbuf_allocs=(\d+) "
        r"layer_repaints=(\d+) layer_hits=(\d+) layer_allocs=(\d+) \| "
        r"layers=(\d+) \(([0-9.]+) MB\) atlas=([0-9.]+) MB images=([0-9.]+) MB "
        r"vertices=([0-9.]+) MB shaped=([0-9.]+) MB prepared=([0-9.]+)\+([0-9.]+) MB "
        r"device=([^\s]+(?:\s+MB)?)"
    )
    DRAWABLES_RE = re.compile(
        r"drawables shown=(\d+) skipped=(\d+) gap_p50=([0-9.]+)ms "
        r"(?:gap_p95=([0-9.]+)ms )?gap_p99=([0-9.]+)ms (?:gap_max=([0-9.]+)ms )?"
        r"late=(\d+) start_to_shown_p50=([0-9.]+)ms p99=([0-9.]+)ms"
        r"(?:.*input_to_shown_p50=([0-9.]+)ms p99=([0-9.]+)ms)?"
    )
    DRAWABLE_PER_FRAME_RE = re.compile(
        r"drawable_shown\s+presented=([0-9.]+)\s+gap_ms=([0-9.]+)\s+start_to_shown_ms=([0-9.]+)"
        r"(?:\s+input_to_shown_ms=([0-9.]+))?"
        r"(?:\s+t2s_ms=([-0-9.]+))?"
        r"(?:\s+skipped=(\d+))?"
    )
    SCROLL_PHASE_RE = re.compile(
        r"PRESENT\s+([0-9.]+)\s+scroll-received\b.*phase=(Started|Ended)"
    )

    def __init__(self, stream):
        self.stream = stream
        self.lock = threading.Lock()
        self.raw_lines: list[tuple[float, str]] = []
        self.gpu_stats: list[tuple[float, dict[str, Any]]] = []
        self.drawables_summaries: list[tuple[float, dict[str, Any]]] = []
        self.drawable_frames: list[tuple[float, dict[str, Any]]] = []
        self.scroll_phases: list[tuple[float, float, str]] = []
        self.present_events: list[tuple[float, str]] = []
        self.thread = threading.Thread(target=self._run, daemon=True)
        self.thread.start()

    def _run(self) -> None:
        for line in self.stream:
            ts = time.monotonic()
            s = line.rstrip("\n")
            with self.lock:
                self.raw_lines.append((ts, s))
                m = self.GPU_RE.search(s)
                if m:
                    dev_raw = m.group(21).replace(" MB", "")
                    dev_mb = float(dev_raw) if dev_raw != "n/a" else -1.0
                    self.gpu_stats.append((
                        ts,
                        {
                            "frames": int(m.group(1)),
                            "draws": int(m.group(2)),
                            "passes": int(m.group(3)),
                            "blur_passes": int(m.group(4)),
                            "instances": int(m.group(5)),
                            "damaged_mpx": float(m.group(6)),
                            "geometry": int(m.group(7)),
                            "glyphs": int(m.group(8)),
                            "vbuf_allocs": int(m.group(9)),
                            "layer_repaints": int(m.group(10)),
                            "layer_hits": int(m.group(11)),
                            "layer_allocs": int(m.group(12)),
                            "layers": int(m.group(13)),
                            "layer_mb": float(m.group(14)),
                            "atlas_mb": float(m.group(15)),
                            "images_mb": float(m.group(16)),
                            "vertices_mb": float(m.group(17)),
                            "shaped_mb": float(m.group(18)),
                            "prepared_mb": float(m.group(19)) + float(m.group(20)),
                            "device_mb": dev_mb,
                        },
                    ))
                    continue
                md = self.DRAWABLES_RE.search(s)
                if md:
                    self.drawables_summaries.append((
                        ts,
                        {
                            "shown": int(md.group(1)),
                            "skipped": int(md.group(2)),
                            "gap_p50": float(md.group(3)),
                            "gap_p95": float(md.group(4)) if md.group(4) else None,
                            "gap_p99": float(md.group(5)),
                            "gap_max": float(md.group(6)) if md.group(6) else None,
                            "late": int(md.group(7)),
                            "start_to_shown_p50": float(md.group(8)),
                            "start_to_shown_p99": float(md.group(9)),
                            "input_to_shown_p50": float(md.group(10)) if md.group(10) else None,
                            "input_to_shown_p99": float(md.group(11)) if md.group(11) else None,
                        },
                    ))
                    continue
                mf = self.DRAWABLE_PER_FRAME_RE.search(s)
                if mf:
                    self.drawable_frames.append((
                        ts,
                        {
                            "presented": float(mf.group(1)),
                            "gap_ms": float(mf.group(2)),
                            "start_to_shown_ms": float(mf.group(3)),
                            "input_to_shown_ms": float(mf.group(4)) if mf.group(4) else None,
                            "t2s_ms": float(mf.group(5)) if mf.group(5) else None,
                            "skipped": int(mf.group(6)) if mf.group(6) else 0,
                        },
                    ))
                    continue
                ms = self.SCROLL_PHASE_RE.search(s)
                if ms:
                    self.scroll_phases.append((ts, float(ms.group(1)), ms.group(2)))
                    continue
                if "present:" in s or "scroll_copy" in s or "drawable" in s or "tile" in s:
                    self.present_events.append((ts, s))

    def slice(self, t0: float, t1: float) -> dict[str, Any]:
        with self.lock:
            gpu = [d for ts, d in self.gpu_stats if t0 <= ts <= t1 + 1.1]
            ds = [d for ts, d in self.drawables_summaries if t0 <= ts <= t1 + 0.6]
            df = [d for ts, d in self.drawable_frames if t0 <= ts <= t1 + 0.6]
            sp = [(host, ph) for ts, host, ph in self.scroll_phases if t0 - 0.1 <= ts <= t1 + 0.6]
            ev = [s for ts, s in self.present_events if t0 <= ts <= t1 + 0.6]
        return {
            "gpu": gpu,
            "drawables_summaries": ds,
            "drawable_frames": df,
            "scroll_phases": sp,
            "present_events": ev,
        }


def aggregate_gpu(samples: list[dict[str, Any]]) -> dict[str, Any]:
    if not samples:
        return {}
    total_frames = sum(s["frames"] for s in samples)
    if total_frames == 0:
        return {}
    last = samples[-1]
    return {
        "gpu_frames": total_frames,
        "draws_per_frame": round(sum(s["draws"] for s in samples) / total_frames, 2),
        "passes_per_frame": round(sum(s["passes"] for s in samples) / total_frames, 2),
        "blur_passes_per_frame": round(sum(s["blur_passes"] for s in samples) / total_frames, 2),
        "instances_per_frame": round(sum(s["instances"] for s in samples) / total_frames, 1),
        "damaged_mpx_per_frame": round(sum(s["damaged_mpx"] for s in samples) / total_frames, 3),
        "geometry_per_frame": round(sum(s["geometry"] for s in samples) / total_frames, 2),
        "glyph_uploads": sum(s["glyphs"] for s in samples),
        "layer_repaints": sum(s["layer_repaints"] for s in samples),
        "layer_hits": sum(s["layer_hits"] for s in samples),
        "layer_allocs": sum(s["layer_allocs"] for s in samples),
        "layers_mb": last["layer_mb"],
        "atlas_mb": last["atlas_mb"],
        "shaped_mb": last["shaped_mb"],
        "device_mb": last["device_mb"],
    }


def extract_trace_metrics(
    client: InspectClient,
    since_mark: str,
    until_mark: str,
) -> dict[str, Any]:
    # Request full frame list + summary between marks
    summary_resp = client.call(
        {"cmd": "frames", "since": since_mark, "until": until_mark, "summary": True}
    )
    summary = summary_resp.get("data") or {}
    raw_resp = client.call(
        {"cmd": "frames", "since": since_mark, "until": until_mark, "n": 4000, "all": True}
    )
    raw_frames = raw_resp.get("data") or []
    # Compute CPU-delivery frame gaps directly from frame ended_ms if present
    gaps: list[float] = []
    if isinstance(raw_frames, list) and len(raw_frames) >= 2:
        # Handle either ascending or descending frame list
        ended = [
            f.get("ended_ms")
            for f in raw_frames
            if isinstance(f, dict) and isinstance(f.get("ended_ms"), (int, float))
        ]
        if len(ended) >= 2:
            if ended[0] > ended[-1]:
                ended.reverse()
            for a, b in zip(ended, ended[1:]):
                d = b - a
                if 0.0 < d < 100.0:
                    gaps.append(d)

    phases = {}
    for p in summary.get("phases") or []:
        if isinstance(p, dict) and "name" in p:
            phases[p["name"]] = {
                "p50": p.get("p50", 0.0),
                "p95": p.get("p95", 0.0),
                "p99": p.get("p99", 0.0),
                "max": p.get("max", 0.0),
                "total_ms": p.get("total_ms", 0.0),
            }

    layout = summary.get("layout") or {}
    work = summary.get("work_ms") or {}
    return {
        "frames": int(summary.get("frames") or 0),
        "cpu_interval_ms": summary.get("interval_ms", 0.0),
        "cpu_gap_p50": round(percentile(gaps, 50), 2) if gaps else summary.get("interval_ms", 0.0),
        "cpu_gap_p95": round(percentile(gaps, 95), 2) if gaps else 0.0,
        "cpu_gap_p99": round(percentile(gaps, 99), 2) if gaps else 0.0,
        "cpu_longest_gap_ms": summary.get("longest_gap_ms", 0.0),
        "cpu_late": int(summary.get("late") or 0),
        "work_p50_ms": work.get("p50", summary.get("work_median_ms", 0.0)),
        "work_p95_ms": work.get("p95", 0.0),
        "work_p99_ms": work.get("p99", 0.0),
        "work_max_ms": work.get("max", summary.get("work_most_ms", 0.0)),
        "phases": phases,
        "layout_measured": int(layout.get("measured") or 0),
        "layout_top": (layout.get("top") or [])[:5],
        "summary_text": summary_resp.get("text", ""),
    }


def extract_hardware_metrics(stderr_slice: dict[str, Any]) -> dict[str, Any]:
    frames = stderr_slice["drawable_frames"]
    summaries = stderr_slice["drawables_summaries"]
    scroll_phases = stderr_slice.get("scroll_phases") or []
    if frames:
        # Pair input replay Started -> Ended scroll legs in the host clock so
        # intentional inter-leg / inter-case pauses are excluded by input
        # timeline rather than by capping gap duration (so any >=80 ms freeze
        # inside an active scroll leg is always caught).
        legs: list[tuple[float, float]] = []
        cur_start: float | None = None
        for host_t, phase in scroll_phases:
            if phase == "Started":
                cur_start = host_t
            elif phase == "Ended" and cur_start is not None:
                if host_t > cur_start:
                    legs.append((cur_start, host_t))
                cur_start = None

        active_frames = [
            f for f in frames if f.get("input_to_shown_ms") is not None
        ]
        if legs and len(active_frames) >= 20:
            active_gaps: list[float] = []
            leg_active_frames: list[dict[str, Any]] = []
            for leg_start, leg_end in legs:
                # Match every presented frame whose triggering input fell inside
                # this scroll leg, keeping skipped frames (presented == 0) too.
                in_leg = [
                    f
                    for f in active_frames
                    if f["presented"] > 0.0
                    and (leg_start - 0.005)
                    <= (f["presented"] - f["input_to_shown_ms"] / 1000.0)
                    <= (leg_end + 0.025)
                ]
                in_leg.sort(key=lambda f: f["presented"])
                leg_active_frames.extend(in_leg)
                if not in_leg:
                    if (leg_end - leg_start) > 0.1:
                        active_gaps.append((leg_end - leg_start) * 1000.0)
                    continue
                # Catch a catastrophic freeze at the start or end of a leg.
                first_inp = in_leg[0]["presented"] - in_leg[0]["input_to_shown_ms"] / 1000.0
                if (first_inp - leg_start) > 0.080:
                    active_gaps.append((first_inp - leg_start) * 1000.0)
                for i in range(1, len(in_leg)):
                    dt_ms = (in_leg[i]["presented"] - in_leg[i - 1]["presented"]) * 1000.0
                    if dt_ms > 1.0:
                        active_gaps.append(dt_ms)
                last_inp = in_leg[-1]["presented"] - in_leg[-1]["input_to_shown_ms"] / 1000.0
                if (leg_end - last_inp) > 0.050:
                    active_gaps.append((leg_end - last_inp) * 1000.0)

            s2s = [f["start_to_shown_ms"] for f in leg_active_frames if f["start_to_shown_ms"] > 0.0]
            t2s = [f["t2s_ms"] for f in leg_active_frames if f.get("t2s_ms") is not None and f["t2s_ms"] > 0.0]
            i2s = [f["input_to_shown_ms"] for f in leg_active_frames if f["input_to_shown_ms"] > 0.0]
            skipped_active = sum(f.get("skipped", 0) for f in active_frames)
            shown_count = len(leg_active_frames)
            source_label = "per_drawable_legs"
        else:
            # Fallback when scroll_phases weren't captured: drop only frame 0's
            # inter-case gap and keep ALL subsequent gaps with no upper cap.
            shown_frames = [f for f in frames if f["presented"] > 0.0]
            active_gaps = [f["gap_ms"] for f in shown_frames[1:] if f["gap_ms"] > 1.0]
            s2s = [f["start_to_shown_ms"] for f in frames if f["start_to_shown_ms"] > 0.0]
            t2s = [f["t2s_ms"] for f in frames if f.get("t2s_ms") is not None and f["t2s_ms"] > 0.0]
            i2s = [
                f["input_to_shown_ms"]
                for f in frames
                if f.get("input_to_shown_ms") is not None and f["input_to_shown_ms"] > 0.0
            ]
            skipped_active = sum(f.get("skipped", 0) for f in frames)
            shown_count = len(frames)
            source_label = "per_drawable"
        if active_gaps:
            median_gap = percentile(active_gaps, 50)
            late = sum(1 for g in active_gaps if g > median_gap * 1.5)
            fps = 1000.0 / (sum(active_gaps) / len(active_gaps))
            return {
                "source": source_label,
                "legs": len(legs),
                "shown": shown_count,
                "shown_total": len(frames),
                "skipped": skipped_active,
                "skipped_total": sum(f.get("skipped", 0) for f in frames),
                "fps": round(fps, 2),
                "gap_p50_ms": round(median_gap, 2),
                "gap_p95_ms": round(percentile(active_gaps, 95), 2),
                "gap_p99_ms": round(percentile(active_gaps, 99), 2),
                "gap_max_ms": round(max(active_gaps), 2),
                "late": late,
                "start_to_shown_p50_ms": round(percentile(s2s, 50), 2) if s2s else 0.0,
                "start_to_shown_p95_ms": round(percentile(s2s, 95), 2) if s2s else 0.0,
                "start_to_shown_p99_ms": round(percentile(s2s, 99), 2) if s2s else 0.0,
                "t2s_p50_ms": round(percentile(t2s, 50), 2) if t2s else None,
                "t2s_p99_ms": round(percentile(t2s, 99), 2) if t2s else None,
                "input_to_shown_p50_ms": round(percentile(i2s, 50), 2) if i2s else None,
                "input_to_shown_p99_ms": round(percentile(i2s, 99), 2) if i2s else None,
            }
    if summaries:
        last = summaries[-1]
        first = summaries[0]
        shown_delta = last["shown"] - first["shown"] if len(summaries) > 1 else last["shown"]
        skipped_delta = last["skipped"] - first["skipped"] if len(summaries) > 1 else last["skipped"]
        # `late` in Feedback::summary() is over the recent sliding window, not monotonic.
        late_window = max(s["late"] for s in summaries)
        return {
            "source": "present_log_240",
            "shown": shown_delta,
            "skipped": skipped_delta,
            "fps": round(1000.0 / last["gap_p50"], 2) if last["gap_p50"] > 0 else 0.0,
            "gap_p50_ms": last["gap_p50"],
            "gap_p95_ms": last.get("gap_p95"),
            "gap_p99_ms": last["gap_p99"],
            "gap_max_ms": last.get("gap_max"),
            "late": late_window,
            "start_to_shown_p50_ms": last["start_to_shown_p50"],
            "start_to_shown_p99_ms": last["start_to_shown_p99"],
            "input_to_shown_p50_ms": last.get("input_to_shown_p50"),
            "input_to_shown_p99_ms": last.get("input_to_shown_p99"),
        }
    return {"source": "none"}


def get_scroll_range(client: InspectClient) -> tuple[float, float]:
    """Return (offset, max_offset) of #transcript."""
    text = client.call({"cmd": "node", "target": "#transcript"}).get("text") or ""
    m = re.search(r"scroll:\s*offset\s+([0-9.]+)\s+of\s+0\s+to\s+([0-9.]+)", text)
    if not m:
        return (0.0, 0.0)
    return (float(m.group(1)), float(m.group(2)))


def open_all_torture_tools(client: InspectClient) -> None:
    """Open the 100-tool + 40-tool + soak groups and expand 25+10+soak tools in ds/activity.luau's module-scoped states."""
    groups: dict[str, bool] = {
        "torture_m2:torture_b_100": True,
        "torture_m4:torture_b_40": True,
    }
    calls: dict[str, bool] = {}
    for i in range(1, 101):
        if i % 4 == 1:
            calls[f"torture_g1_t{i}"] = True
    for i in range(1, 41):
        if i % 4 == 1:
            calls[f"torture_g2_t{i}"] = True
    for s in range(1, 11):
        p = f"soak_{s}"
        groups[f"{p}_m2:{p}_b_100"] = True
        groups[f"{p}_m4:{p}_b_40"] = True
        for i in range(1, 61):
            if i % 4 == 1:
                calls[f"{p}_g1_t{i}"] = True
        for i in range(1, 21):
            if i % 4 == 1:
                calls[f"{p}_g2_t{i}"] = True

    client.call({"cmd": "set", "name": "ds/activity.luau::activity_groups_chosen", "value": groups})
    client.call({"cmd": "set", "name": "ds/activity.luau::activity_calls_open", "value": calls})


def run_case(
    name: str,
    client: InspectClient,
    collector: StderrCollector,
    pid: int,
    tape: str,
    setup_cmds: list[dict[str, Any]],
) -> dict[str, Any]:
    for cmd in setup_cmds:
        client.call(cmd)
        time.sleep(0.25)

    # Give layout + fold animation (200 ms) 450 ms to settle cleanly, then ensure
    # #transcript starts deterministically at the bottom before measuring.
    time.sleep(0.45)
    off_before, max_before = get_scroll_range(client)
    if max_before > 0.0 and off_before < max_before - 50.0:
        client.call({"cmd": "scroll", "target": "#transcript", "by": int(max_before - off_before + 200)})
        time.sleep(0.25)
        off_before, max_before = get_scroll_range(client)
    print(f"    #transcript before {name}: offset={off_before:.0f} / max={max_before:.0f}")
    if max_before < 4000.0:
        raise RuntimeError(
            f"Case {name} #transcript max scroll is only {max_before:.0f}px (< 4000px) — tool groups did not expand!"
        )
    # Keep large ring buffer of trace frames so nothing wraps during 6-second scrolls
    client.call({"cmd": "frames", "keep": 2000})

    m_start = f"{name}_start"
    m_end = f"{name}_end"
    client.call({"cmd": "mark", "name": m_start})
    proc_before = get_proc_stats(pid)
    t0 = time.monotonic()

    replay_resp = client.call(
        {"cmd": "replay", "target": "#transcript", "tape": tape},
        timeout=60.0,
    )

    t1 = time.monotonic()
    proc_after = get_proc_stats(pid)
    client.call({"cmd": "mark", "name": m_end})
    time.sleep(0.25)
    off_after, max_after = get_scroll_range(client)
    print(f"    #transcript after  {name}: offset={off_after:.0f} / max={max_after:.0f}")

    wall_s = max(0.001, t1 - t0)
    cpu_pct = round(((proc_after["cpu_sec"] - proc_before["cpu_sec"]) / wall_s) * 100.0, 1)

    trace = extract_trace_metrics(client, m_start, m_end)
    stderr_slice = collector.slice(t0, t1)
    hw = extract_hardware_metrics(stderr_slice)
    gpu = aggregate_gpu(stderr_slice["gpu"])

    mem_resp = client.call({"cmd": "memory"})
    luau_mb = None
    for line in (mem_resp.get("text") or "").splitlines():
        if "luau" in line.lower() or "script" in line.lower():
            m = re.search(r"([0-9.]+)\s*MB", line)
            if m:
                luau_mb = float(m.group(1))
                break

    return {
        "case": name,
        "wall_s": round(wall_s, 2),
        "replay_text": replay_resp.get("text", ""),
        "replay_data": replay_resp.get("data", {}),
        "hw": hw,
        "trace": trace,
        "gpu": gpu,
        "proc": {
            "cpu_pct": cpu_pct,
            "rss_mb": proc_after["rss_mb"],
            "footprint_mb": proc_after["footprint_mb"],
            "luau_mb": luau_mb,
        },
        "present_notes": stderr_slice["present_events"][-10:],
    }


def print_scorecard(results: list[dict[str, Any]]) -> None:
    print("\n" + "=" * 116)
    print("ZERON 120 Hz SCROLL & 100-TOOL TORTURE SCORECARD")
    print("=" * 116)
    hdr = (
        f"{'Case':<22} {'Frames':>6} {'HW FPS':>7} {'HW Gap p50/p95/p99':>19} "
        f"{'Late/Skp':>8} {'S2S p50':>8} {'Work p50/p95/max':>18} {'CPU%':>6} {'FootMB':>7} {'LuauMB':>7}"
    )
    print(hdr)
    print("-" * 116)
    for r in results:
        hw = r["hw"]
        tr = r["trace"]
        pr = r["proc"]
        hw_fps = f"{hw.get('fps', 0):.1f}" if hw.get("fps") else "n/a"
        g50 = hw.get("gap_p50_ms")
        g95 = hw.get("gap_p95_ms")
        g99 = hw.get("gap_p99_ms")
        if g50 is not None:
            g95_s = f"{g95:.2f}" if g95 is not None else "-"
            g99_s = f"{g99:.2f}" if g99 is not None else "-"
            hw_gap = f"{g50:.2f}/{g95_s}/{g99_s}"
        else:
            hw_gap = f"cpu:{tr['cpu_gap_p50']:.2f}/{tr['cpu_gap_p95']:.2f}"
        late_skp = (
            f"{hw.get('late', tr['cpu_late'])}/{hw.get('skipped', 0)}"
            if hw.get("source") != "none"
            else f"{tr['cpu_late']}/-"
        )
        s2s = f"{hw['start_to_shown_p50_ms']:.2f}ms" if hw.get("start_to_shown_p50_ms") else "n/a"
        work = f"{tr['work_p50_ms']:.2f}/{tr['work_p95_ms']:.2f}/{tr['work_max_ms']:.2f}"
        luau = f"{pr['luau_mb']:6.1f}" if pr.get("luau_mb") is not None else "   n/a"
        print(
            f"{r['case']:<22} {tr['frames']:>6} {hw_fps:>7} {hw_gap:>19} "
            f"{late_skp:>8} {s2s:>8} {work:>18} {pr['cpu_pct']:>5.1f}% {pr['footprint_mb']:>6.1f} {luau}"
        )

    print("\n--- Per-Case Breakdown (Phases p50/p95/max, GPU stats, Top Layout Nodes) ---")
    for r in results:
        tr = r["trace"]
        gpu = r["gpu"]
        hw = r["hw"]
        print(f"\n[{r['case']}] replay: {r['replay_text']}")
        print(
            f"  CPU gaps: p50={tr['cpu_gap_p50']:.2f}ms p95={tr['cpu_gap_p95']:.2f}ms "
            f"p99={tr['cpu_gap_p99']:.2f}ms max={tr['cpu_longest_gap_ms']:.2f}ms late={tr['cpu_late']}"
        )
        if hw.get("source") != "none":
            extra = ""
            if hw.get("t2s_p50_ms") is not None:
                extra += f" t2s_p50={hw['t2s_p50_ms']:.2f}ms p99={hw['t2s_p99_ms']:.2f}ms"
            if hw.get("input_to_shown_p50_ms") is not None:
                extra += f" input_to_shown_p50={hw['input_to_shown_p50_ms']:.2f}ms p99={hw['input_to_shown_p99_ms']:.2f}ms"
            print(
                f"  HW ({hw['source']}): shown={hw.get('shown')} skipped={hw.get('skipped')} "
                f"fps={hw.get('fps')} gap_p50={hw.get('gap_p50_ms')}ms gap_p95={hw.get('gap_p95_ms')}ms "
                f"gap_p99={hw.get('gap_p99_ms')}ms gap_max={hw.get('gap_max_ms')}ms late={hw.get('late')} "
                f"s2s_p50={hw.get('start_to_shown_p50_ms')}ms s2s_p99={hw.get('start_to_shown_p99_ms')}ms{extra}"
            )
        if tr["phases"]:
            ordered = sorted(tr["phases"].items(), key=lambda kv: kv[1]["p95"], reverse=True)
            pstr = ", ".join(
                f"{k}={v['p50']:.2f}/{v['p95']:.2f}/{v['max']:.2f}ms" for k, v in ordered[:7]
            )
            print(f"  Phases (p50/p95/max): {pstr}")
        if gpu:
            print(
                f"  GPU: draws/f={gpu['draws_per_frame']} passes/f={gpu['passes_per_frame']} "
                f"blur/f={gpu['blur_passes_per_frame']} dmg={gpu['damaged_mpx_per_frame']}MPx/f "
                f"geom/f={gpu['geometry_per_frame']} glyphs={gpu['glyph_uploads']} "
                f"layer_repaints={gpu['layer_repaints']} layer_hits={gpu['layer_hits']} "
                f"layers={gpu['layers_mb']}MB dev={gpu['device_mb']}MB"
            )
        if tr["layout_measured"] > 0:
            top = ", ".join(
                f"{n.get('what')}({n.get('self_micros', 0)/1000:.2f}ms/{n.get('frames')}f)"
                for n in tr["layout_top"][:4]
            )
            print(f"  Layout: {tr['layout_measured']} nodes measured afresh; top: {top}")
        if r["present_notes"]:
            print(f"  Present log tail: {r['present_notes'][-1]}")


def main() -> int:
    ap = argparse.ArgumentParser(description="Zeron 120 Hz scroll & 100-tool torture benchmark")
    ap.add_argument("--bin", type=Path, default=DEFAULT_BIN, help="Path to zeron-zgx binary")
    ap.add_argument(
        "--cases",
        default="all",
        help="Comma-separated subset: steady,torture,zoom110,jitter90,soak (default: all)",
    )
    ap.add_argument("--frame", default="120,80,3200,1920,2", help="ZERON_ZGX_FRAME x,y,w,h,scale")
    ap.add_argument("--json", type=Path, default=None, help="Write full JSON report here")
    ap.add_argument("--keep-stderr", type=Path, default=None, help="Dump raw stderr log here")
    ap.add_argument(
        "--check",
        action="store_true",
        help="Exit non-zero if any case misses 120 Hz scroll budgets (gap p95<=8.5, p99<=8.8, late=0, skipped=0, work p95<=1.0ms)",
    )
    args = ap.parse_args()

    if not args.bin.exists():
        print(f"ERROR: binary not found: {args.bin}", file=sys.stderr)
        return 1

    want = (
        {"steady", "torture", "zoom110", "jitter90", "soak"}
        if args.cases == "all"
        else {c.strip() for c in args.cases.split(",") if c.strip()}
    )

    inspect_dir = Path(tempfile.mkdtemp(prefix="zgx-bench-", dir="/tmp"))
    os.chmod(inspect_dir, 0o700)

    env = os.environ.copy()
    env["ZERON_ZGX_FRAME"] = args.frame
    env["ZERON_ZGX_UI"] = str(REPO_ROOT / "apps/zgx/ui")
    env["ZGX_INSPECT_DIR"] = str(inspect_dir)
    env["ZGX_PRESENT_LOG"] = "1"
    env["ZGX_GPU_STATS"] = "1"

    proc = subprocess.Popen(
        [str(args.bin), "fixture=scroll_torture_fixture.luau", "--inspect"],
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        bufsize=1,
    )
    collector = StderrCollector(proc.stderr)

    results: list[dict[str, Any]] = []
    try:
        sock_path = inspect_dir / f"{proc.pid}.sock"
        deadline = time.monotonic() + 20.0
        while not sock_path.exists():
            if proc.poll() is not None:
                err_tail = "\n".join(line for _, line in collector.raw_lines[-30:])
                raise RuntimeError(f"zeron-zgx exited early ({proc.returncode}):\n{err_tail}")
            if time.monotonic() > deadline:
                err_tail = "\n".join(line for _, line in collector.raw_lines[-30:])
                raise RuntimeError(f"Timed out waiting for inspect socket {sock_path}:\n{err_tail}")
            time.sleep(0.05)

        client = InspectClient(sock_path)
        activate_pid(proc.pid)
        time.sleep(0.8)

        # Verify fixture loaded cleanly with zero errors
        errs = client.call({"cmd": "errors"})
        err_text = (errs.get("text") or "").strip()
        if err_text and "no errors" not in err_text.lower() and "none" not in err_text.lower():
            print(f"[WARN] fixture reported errors/warnings:\n{err_text}", file=sys.stderr)

        # Verify #transcript exists and expand all torture + soak tool groups/calls
        open_all_torture_tools(client)
        time.sleep(0.5)
        node_info = client.call({"cmd": "node", "target": "#transcript"})
        off0, max0 = get_scroll_range(client)
        print(
            f"Connected pid={proc.pid} | #transcript: {(node_info.get('text') or '').splitlines()[0]} "
            f"(scroll {off0:.0f}/{max0:.0f})"
        )

        # Calibrate tape magnitudes so we travel across ~7,000-10,000 px up AND back down without hitting edges!
        tape_steady = make_up_down_tape(half_ms=2600.0, dt_ms=8.333, dy_mag=20.0, with_pointer_sweep=False)
        tape_torture = make_up_down_tape(half_ms=2800.0, dt_ms=8.333, dy_mag=28.0, with_pointer_sweep=True)
        tape_jitter = make_jittery_90hz_tape(duration_ms=4200.0, dy_mag=28.0)
        tape_short_soak = make_up_down_tape(half_ms=350.0, dt_ms=8.333, dy_mag=32.0, with_pointer_sweep=False)

        if "steady" in want:
            print("Running Case 1: steady_120hz (60-turn rich markdown/code/table)...")
            activate_pid(proc.pid)
            results.append(
                run_case(
                    "steady_120hz",
                    client,
                    collector,
                    proc.pid,
                    tape_steady,
                    [
                        {"cmd": "zoom", "to": "reset"},
                        {"cmd": "command", "id": "torture.open_steady"},
                    ],
                )
            )

        if "torture" in want:
            print("Running Case 2: torture_100tools (100-tool group + 40-tool group, 35 expanded)...")
            activate_pid(proc.pid)
            results.append(
                run_case(
                    "torture_100tools",
                    client,
                    collector,
                    proc.pid,
                    tape_torture,
                    [
                        {"cmd": "zoom", "to": "reset"},
                        {"cmd": "command", "id": "torture.open_100tools"},
                    ],
                )
            )

        if "zoom110" in want:
            print("Running Case 3: torture_110pct_zoom (100-tool group at 110% fractional zoom)...")
            activate_pid(proc.pid)
            results.append(
                run_case(
                    "torture_110pct_zoom",
                    client,
                    collector,
                    proc.pid,
                    tape_torture,
                    [
                        {"cmd": "command", "id": "torture.open_100tools"},
                        {"cmd": "zoom", "to": "1.1"},
                    ],
                )
            )

        if "jitter90" in want:
            print("Running Case 4: torture_jittery_90hz (irregular ~90 Hz trackpad bursts)...")
            activate_pid(proc.pid)
            results.append(
                run_case(
                    "torture_jittery_90hz",
                    client,
                    collector,
                    proc.pid,
                    tape_jitter,
                    [
                        {"cmd": "zoom", "to": "reset"},
                        {"cmd": "command", "id": "torture.open_100tools"},
                    ],
                )
            )

        if "soak" in want:
            print("Running Case 5: soak (10 thread switches + toggles + streaming + scrolls -> re-measure 100-tool)...")
            activate_pid(proc.pid)
            client.call({"cmd": "zoom", "to": "reset"})
            for i in range(10):
                client.call({"cmd": "command", "id": "torture.soak_step"})
                time.sleep(0.15)
                client.call({"cmd": "replay", "target": "#transcript", "tape": tape_short_soak}, timeout=20.0)
            results.append(
                run_case(
                    "post_soak_100tools",
                    client,
                    collector,
                    proc.pid,
                    tape_torture,
                    [{"cmd": "command", "id": "torture.open_100tools"}],
                )
            )

        print_scorecard(results)

        if args.check:
            failures: list[str] = []
            for r in results:
                c = r["case"]
                hw = r["hw"]
                tr = r["trace"]
                if hw.get("source") == "none":
                    failures.append(f"{c}: missing hardware presentation telemetry")
                    continue
                if hw.get("source") == "per_drawable_legs" and (hw.get("legs") or 0) < 2:
                    failures.append(f"{c}: captured only {hw.get('legs')} scroll legs (expected >= 2)")
                if (hw.get("fps") or 0.0) < 119.5:
                    failures.append(f"{c}: HW FPS {hw.get('fps')} < 119.5")
                if (hw.get("gap_p95_ms") or 99.0) > 8.5:
                    failures.append(f"{c}: HW gap p95 {hw.get('gap_p95_ms')}ms > 8.5ms")
                if (hw.get("gap_p99_ms") or 99.0) > 8.8:
                    failures.append(f"{c}: HW gap p99 {hw.get('gap_p99_ms')}ms > 8.8ms")
                if (hw.get("late") or 0) > 0:
                    failures.append(f"{c}: HW late frames {hw.get('late')} > 0")
                if (hw.get("skipped") or 0) > 0:
                    failures.append(f"{c}: HW skipped frames {hw.get('skipped')} > 0")
                if (tr.get("work_p95_ms") or 99.0) > 1.0:
                    failures.append(f"{c}: CPU work p95 {tr.get('work_p95_ms')}ms > 1.0ms")
            if failures:
                print("\nBUDGET CHECK FAILED:", file=sys.stderr)
                for f in failures:
                    print(f"  - {f}", file=sys.stderr)
                return 2
            print("\nBUDGET CHECK PASSED: all cases met 120 Hz locked, 0 dropped, < 1.0 ms work p95.")

    finally:
        if args.keep_stderr:
            args.keep_stderr.parent.mkdir(parents=True, exist_ok=True)
            args.keep_stderr.write_text("\n".join(line for _, line in collector.raw_lines) + "\n")
            print(f"Wrote raw stderr log to {args.keep_stderr}")
        if results and args.json:
            args.json.parent.mkdir(parents=True, exist_ok=True)
            args.json.write_text(json.dumps(results, indent=2))
            print(f"Wrote partial/full JSON report to {args.json}")
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()
        try:
            for p in inspect_dir.iterdir():
                p.unlink(missing_ok=True)
            inspect_dir.rmdir()
        except Exception:
            pass

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
