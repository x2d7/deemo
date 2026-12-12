#!/usr/bin/env python3
"""Measure hitsound WAVs: levels, bands, onset, spectrogram.

Used to catch the failure mode where a "click" is actually a low thump that
laptop/phone speakers cannot reproduce. See native/AUDIO.md for the workflow.

    # project venv (numpy, scipy, matplotlib)
    .venv/bin/python native/scripts/analyse-hitsounds.py
    .venv/bin/python native/scripts/analyse-hitsounds.py --png .work/shots
    .venv/bin/python native/scripts/analyse-hitsounds.py data/hitsounds/key.wav

The numbers to aim for (see AUDIO.md):
  * click: peak < 5 ms, 1-6 kHz onset < 2 ms, >= 40% energy in 2-6 kHz;
  * a low accent (pedal) may keep most energy below 200 Hz but must still
    have an audible 1-6 kHz attack;
  * phone ratio (RMS above 500 Hz vs full band) within ~5 dB;
  * DC near zero, first/last sample exactly zero, no clipped samples.
"""

from __future__ import annotations

import argparse
import glob
import json
import math
import os
import sys
import wave

import numpy as np
from scipy.signal import butter, sosfilt


def read_wav(path: str) -> tuple[np.ndarray, int]:
    w = wave.open(path)
    sr, ch, n = w.getframerate(), w.getnchannels(), w.getnframes()
    raw = w.readframes(n)
    w.close()
    d = np.frombuffer(raw, dtype="<i2").astype(np.float64) / 32768.0
    if ch > 1:
        d = d.reshape(-1, ch).mean(axis=1)
    return d, sr


def bandpass(x: np.ndarray, sr: int, lo: float, hi: float, order: int = 4) -> np.ndarray:
    sos = butter(order, [lo / (sr / 2), hi / (sr / 2)], btype="bandpass", output="sos")
    return sosfilt(sos, x)


def highpass(x: np.ndarray, sr: int, f: float, order: int = 2) -> np.ndarray:
    sos = butter(order, f / (sr / 2), btype="highpass", output="sos")
    return sosfilt(sos, x)


def rms(x: np.ndarray) -> float:
    return float(np.sqrt(np.mean(x * x) + 1e-20))


def db(x: float) -> float:
    return 20.0 * math.log10(max(x, 1e-12))


def a_weight_db(f: np.ndarray) -> np.ndarray:
    """IEC 261 A-weighting, in dB, for an array of frequencies."""
    f = f.astype(np.float64) + 1e-9
    ra = (12194.0**2 * f**4) / (
        (f**2 + 20.6**2)
        * np.sqrt((f**2 + 107.7**2) * (f**2 + 737.9**2))
        * (f**2 + 12194.0**2)
    )
    return 20.0 * np.log10(ra + 1e-30) + 2.0


def a_weighted_rms(x: np.ndarray, sr: int) -> float:
    n = 1 << int(np.ceil(np.log2(max(len(x), 2))))
    spec = np.fft.rfft(x, n)
    freqs = np.fft.rfftfreq(n, 1.0 / sr)
    weighted = np.fft.irfft(spec * 10 ** (a_weight_db(freqs) / 20.0), n)
    return rms(weighted)


def envelope(x: np.ndarray, sr: int, lo: float, hi: float, ms: float = 2.0) -> np.ndarray:
    b = bandpass(x, sr, lo, hi)
    k = max(1, int(sr * ms / 1000))
    return np.sqrt(np.convolve(b * b, np.ones(k) / k, mode="same") + 1e-20)


def analyse(path: str) -> dict:
    x, sr = read_wav(path)
    n = len(x)
    peak = float(np.max(np.abs(x))) if n else 0.0
    peak_i = int(np.argmax(np.abs(x))) if n else 0
    total_rms = rms(x)
    dc = float(np.mean(x)) if n else 0.0

    # broadband onset at 1% of peak
    above = np.abs(x) >= peak * 0.01
    onset = int(np.argmax(above)) if above.any() else 0

    # 1-6 kHz onset: the audible attack of a click
    e = envelope(x, sr, 1000, 6000, ms=1.0)
    e_peak = float(e.max()) if len(e) else 0.0
    bright = np.where(e >= e_peak * 0.1)[0] if e_peak else []
    bright_onset = int(bright[0]) if len(bright) else 0

    # attack 10-90% of the early envelope
    broad = envelope(x, sr, 200, 12000, ms=0.7)
    early = broad[: int(0.03 * sr)]
    ep = float(early.max()) if len(early) else 0.0
    a10 = int(np.argmax(early >= ep * 0.1)) if ep else 0
    a90 = int(np.argmax(early >= ep * 0.9)) if ep else 0

    tail = np.abs(x[peak_i:]) if n else np.array([0.0])
    def first_below(level: float) -> int:
        idx = np.where(tail <= level)[0]
        return int(idx[0]) if len(idx) else len(tail)

    spec = np.abs(np.fft.rfft(x * np.hanning(n))) if n else np.zeros(1)
    freqs = np.fft.rfftfreq(n, 1.0 / sr) if n else np.zeros(1)
    power = spec**2
    total = float(power.sum() + 1e-20)
    centroid = float((freqs * power).sum() / total)
    rolloff = float(freqs[np.searchsorted(np.cumsum(power) / total, 0.95)])

    def band(lo: float, hi: float) -> float:
        m = (freqs >= lo) & (freqs < hi)
        return float(power[m].sum() / total * 100.0)

    step = float(np.max(np.abs(np.diff(x)))) if n > 1 else 0.0
    phone = highpass(x, sr, 500)
    phone_ratio = db(rms(phone) / total_rms) if total_rms > 0 else -99.0

    return {
        "file": os.path.basename(path),
        "duration_ms": round(n / sr * 1000.0, 1),
        "sr": sr,
        "peak_dbfs": round(db(peak), 1),
        "peak_at_ms": round(peak_i / sr * 1000.0, 1),
        "rms_dbfs": round(db(total_rms), 1),
        "a_dbfs": round(db(a_weighted_rms(x, sr)), 1),
        "crest_db": round(db(peak / total_rms) if total_rms else 0.0, 1),
        "dc": round(dc, 5),
        "onset_ms": round(onset / sr * 1000.0, 1),
        "bright_onset_ms": round(bright_onset / sr * 1000.0, 1),
        "attack_10_90_ms": round((a90 - a10) / sr * 1000.0, 1),
        "t_to_-20db_ms": round((peak_i + first_below(peak * 0.1)) / sr * 1000.0, 1),
        "t_to_-40db_ms": round((peak_i + first_below(peak * 0.01)) / sr * 1000.0, 1),
        "first_sample": round(float(x[0]), 4) if n else 0.0,
        "last_sample": round(float(x[-1]), 4) if n else 0.0,
        "max_step": round(step, 4),
        "clipped": int(np.sum(np.abs(x) >= 32767 / 32768)) if n else 0,
        "centroid_hz": round(centroid),
        "rolloff95_hz": round(rolloff),
        "bands": {
            "<200": round(band(0, 200), 1),
            "200-2k": round(band(200, 2000), 1),
            "2-6k": round(band(2000, 6000), 1),
            "6-12k": round(band(6000, 12000), 1),
            ">12k": round(band(12000, sr / 2), 1),
        },
        "phone_ratio_db": round(phone_ratio, 1),
    }


def print_table(rows: list[dict]) -> None:
    head = (
        f"{'file':16} {'ms':>5} {'peak':>6} {'@ms':>5} {'cen':>6} "
        f"{'2-6k':>6} {'6-12k':>6} {'<200':>6} {'1-6k':>6} {'phone':>6} {'A':>6}"
    )
    print(head)
    print("-" * len(head))
    for r in rows:
        b = r["bands"]
        print(
            f"{r['file']:16} {r['duration_ms']:5.1f} {r['peak_dbfs']:6.1f} "
            f"{r['peak_at_ms']:5.1f} {r['centroid_hz']:6.0f} "
            f"{b['2-6k']:6.1f} {b['6-12k']:6.1f} {b['<200']:6.1f} "
            f"{r['bright_onset_ms']:6.1f} {r['phone_ratio_db']:6.1f} {r['a_dbfs']:6.1f}"
        )


def plot(path: str, out_dir: str) -> str:
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt

    x, sr = read_wav(path)
    win, hop = 512, 64
    window = np.hanning(win)
    frames = []
    for i in range(0, max(1, len(x) - win + 1), hop):
        seg = x[i : i + win]
        if len(seg) < win:
            seg = np.pad(seg, (0, win - len(seg)))
        frames.append(np.abs(np.fft.rfft(seg * window)))
    s = np.array(frames).T
    s = 20 * np.log10(s + 1e-9)
    s -= s.max()
    t = np.arange(s.shape[1]) * hop / sr * 1000.0
    f = np.arange(s.shape[0]) * (sr / win)
    keep = f <= 16000

    name = os.path.splitext(os.path.basename(path))[0]
    fig, ax = plt.subplots(2, 1, figsize=(10, 6), gridspec_kw={"height_ratios": [1, 2]})
    ax[0].plot(np.arange(len(x)) / sr * 1000.0, x, lw=0.7, color="#2277cc")
    ax[0].set_xlim(0, len(x) / sr * 1000.0)
    ax[0].set_ylabel("amplitude")
    ax[0].grid(alpha=0.25)
    mesh = ax[1].pcolormesh(t, f[keep], s[keep], shading="auto", cmap="magma", vmin=-70, vmax=0)
    ax[1].set_ylim(0, 16000)
    ax[1].set_xlim(0, len(x) / sr * 1000.0)
    ax[1].set_xlabel("ms")
    ax[1].set_ylabel("Hz")
    fig.colorbar(mesh, ax=ax[1], label="dB re. peak")
    fig.suptitle(name)
    fig.tight_layout()
    os.makedirs(out_dir, exist_ok=True)
    target = os.path.join(out_dir, f"{name}_spec.png")
    fig.savefig(target, dpi=110)
    plt.close(fig)
    return target


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("files", nargs="*", help="WAV files or directories (default: data/hitsounds/*.wav)")
    ap.add_argument("--png", metavar="DIR", help="write waveform+spectrogram PNGs here")
    ap.add_argument("--json", metavar="PATH", help="write the full report as JSON")
    args = ap.parse_args()

    paths: list[str] = []
    for item in args.files or ["data/hitsounds"]:
        if os.path.isdir(item):
            found = sorted(glob.glob(os.path.join(item, "*.wav")))
            if not found:
                found = sorted(glob.glob(os.path.join(item, "*", "*.wav")))
            paths.extend(found)
        else:
            paths.append(item)
    if not paths:
        print("no WAV files found", file=sys.stderr)
        return 1

    rows = [analyse(p) for p in paths]
    print_table(rows)
    if args.json:
        with open(args.json, "w", encoding="utf-8") as fh:
            json.dump(rows, fh, indent=2)
        print(f"\nreport: {args.json}")
    if args.png:
        for p in paths:
            print(f"plot: {plot(p, args.png)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
