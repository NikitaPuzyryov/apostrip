#!/usr/bin/env python3
"""Render a simple SVG from a wavproc --trace CSV file.

Usage:
    python scripts/plot_trace.py trace.csv trace.svg

The script uses only the Python standard library so it works on a fresh VM.
Panels: input RMS, gate GR, compressor GR, limiter GR.
"""

from __future__ import annotations

import csv
import sys
from pathlib import Path

WIDTH = 1200
HEIGHT = 720
LEFT = 70
RIGHT = 20
TOP = 30
BOTTOM = 40
COLORS = {
    "input_rms_db": "#2b7de9",
    "gate_gr_db": "#8a4fd1",
    "comp_gr_db": "#c9821a",
    "lim_gr_db": "#d14f4f",
}
LABELS = {
    "input_rms_db": "Input RMS (dB)",
    "gate_gr_db": "Gate GR (dB)",
    "comp_gr_db": "Compressor GR (dB)",
    "lim_gr_db": "Limiter GR (dB)",
}
RANGES = {
    "input_rms_db": (-90.0, 0.0),
    "gate_gr_db": (0.0, 60.0),
    "comp_gr_db": (0.0, 24.0),
    "lim_gr_db": (0.0, 24.0),
}


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    source, destination = Path(sys.argv[1]), Path(sys.argv[2])
    with source.open(newline="") as handle:
        rows = list(csv.DictReader(handle))
    if not rows:
        print("empty trace", file=sys.stderr)
        return 1

    times = [float(row["time_s"]) for row in rows]
    duration = max(times[-1], 0.01)
    plot_width = WIDTH - LEFT - RIGHT
    plot_height = (HEIGHT - TOP - BOTTOM) / len(COLORS)

    parts = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEIGHT}" '
        f'viewBox="0 0 {WIDTH} {HEIGHT}">',
        '<rect width="100%" height="100%" fill="#11161d"/>',
    ]
    for index, (key, color) in enumerate(COLORS.items()):
        top = TOP + index * plot_height
        bottom = top + plot_height - 8
        low, high = RANGES[key]
        parts.append(
            f'<text x="8" y="{top + 14}" fill="#d7dde5" font-size="13">'
            f"{LABELS[key]}</text>"
        )
        parts.append(
            f'<rect x="{LEFT}" y="{top + 20}" width="{plot_width}" '
            f'height="{bottom - top - 20}" fill="#0a0e13" stroke="#2a3441"/>'
        )
        points = []
        for row, t in zip(rows, times):
            try:
                value = float(row[key])
            except (KeyError, ValueError):
                continue
            x = LEFT + (t / duration) * plot_width
            y = bottom - ((value - low) / (high - low)) * (bottom - top - 20)
            points.append(f"{x:.1f},{y:.1f}")
        if points:
            parts.append(
                f'<polyline fill="none" stroke="{color}" stroke-width="1.4" '
                f'points="{" ".join(points)}"/>'
            )
    parts.append(
        f'<text x="{LEFT}" y="{HEIGHT - 12}" fill="#aab4c0" font-size="12">'
        f"time (s), duration {duration:.2f}</text>"
    )
    parts.append("</svg>")
    destination.write_text("\n".join(parts), encoding="utf-8")
    print(f"wrote {destination}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
