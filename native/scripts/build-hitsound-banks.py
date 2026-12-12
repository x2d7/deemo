#!/usr/bin/env python3
"""Build mechanical piano hitsound banks from the CC0 pack 7967.

Every sound is a mechanical key/hammer/pedal recording by 149203
(https://freesound.org/people/149203/packs/7967/, CC0). No synthetic layers,
no pitched notes.

Slots:
  key          smallest notes -> a hammer strike
  hammer_soft  medium         -> a key-press body with a small hammer tick
  hammer_hard  big            -> a deeper key-press/pedal body
  pedal        chords         -> pedal/body
  slide        slides         -> the dullest key-press

The banks differ only in which hammer is used for `key` and how dark the
key-press body is. Run from the project root:

    .venv/bin/python native/scripts/build-hitsound-banks.py
"""

from __future__ import annotations

import math
import os
import wave

import numpy as np
from scipy.signal import butter, iirpeak, lfilter, sosfilt

SR = 44100
SRC = ".work/freesound_piano/wav_orig"
OUT = "data/hitsounds"

SLOTS = ("key", "hammer_soft", "hammer_hard", "pedal", "slide")
A_REF = {
    "key": -20.0,
    "hammer_soft": -20.0,
    "hammer_hard": -20.0,
    "pedal": -20.0,
    "slide": -20.0,
}


def read(sid: str) -> np.ndarray:
    w = wave.open(f"{SRC}/{sid}.wav")
    sr, ch, n = w.getframerate(), w.getnchannels(), w.getnframes()
    d = np.frombuffer(w.readframes(n), dtype="<i2").astype(np.float64) / 32768.0
    w.close()
    if ch > 1:
        d = d.reshape(-1, ch).mean(axis=1)
    if sr != SR:
        raise SystemExit(f"{sid}: {sr} Hz, expected {SR}")
    return d


def take(d: np.ndarray, dur_ms: float, pre_ms: float = 0.5) -> np.ndarray:
    """Trim from the first attack sample, keep dur_ms."""
    peak = float(np.max(np.abs(d)))
    onset = int(np.argmax(np.abs(d) >= peak * 0.02))
    start = max(0, onset - int(pre_ms * SR / 1000))
    n = int(dur_ms * SR / 1000)
    seg = d[start : start + n].copy()
    return np.pad(seg, (0, n - len(seg))) if len(seg) < n else seg


def take_at(d: np.ndarray, dur_ms: float, start: int) -> np.ndarray:
    n = int(dur_ms * SR / 1000)
    seg = d[max(0, int(start)) : max(0, int(start)) + n].copy()
    return np.pad(seg, (0, n - len(seg))) if len(seg) < n else seg


def bright_onset(d: np.ndarray, guess_ms: float) -> int:
    g = int(guess_ms * SR / 1000)
    lo = max(0, g - int(0.03 * SR))
    hi = min(len(d), g + int(0.03 * SR))
    env = np.abs(sosfilt(butter(2, [1000 / (SR / 2), 6000 / (SR / 2)], btype="bandpass", output="sos"), d[lo:hi]))
    k = max(1, int(0.002 * SR))
    env = np.convolve(env, np.ones(k) / k, mode="same")
    peak_i = int(np.argmax(env))
    half = env[peak_i] * 0.5
    i = peak_i
    while i > 0 and env[i] > half:
        i -= 1
    return max(0, lo + i - int(0.0004 * SR))


def hp(x, f, order=2):
    return sosfilt(butter(order, f / (SR / 2), btype="highpass", output="sos"), x)


def bp(x, lo, hi, order=2):
    return sosfilt(butter(order, [lo / (SR / 2), hi / (SR / 2)], btype="bandpass", output="sos"), x)


def resonant(x, f, q):
    b, a = iirpeak(f / (SR / 2), q)
    return lfilter(b, a, x)


def lp(x, f, order=2):
    return sosfilt(butter(order, f / (SR / 2), btype="lowpass", output="sos"), x)


def unit(x):
    p = float(np.max(np.abs(x)))
    return x / p if p > 1e-9 else x


def mix(*layers):
    n = max(len(x) for x, _ in layers)
    out = np.zeros(n)
    for x, g in layers:
        out[: len(x)] += x * g
    return out


def fade(x, in_ms=0.3, out_ms=7.0):
    x = x.copy()
    n = len(x)
    fi = min(n, max(1, int(in_ms * SR / 1000)))
    fo = min(n, max(1, int(out_ms * SR / 1000)))
    x[:fi] *= np.linspace(0, 1, fi)
    k = np.linspace(0, 1, fo)
    x[-fo:] *= 0.5 * (1 + np.cos(np.pi * k))
    return x - np.mean(x)


def write_bank(name: str, slots: dict[str, np.ndarray]) -> None:
    os.makedirs(f"{OUT}/{name}", exist_ok=True)
    # A-match the five slots to the reference hierarchy, then peak-normalise.
    a = {}
    for slot in SLOTS:
        x = unit(fade(slots[slot]))
        n = 1 << int(np.ceil(np.log2(max(len(x), 2))))
        spec = np.fft.rfft(x, n)
        f = np.fft.rfftfreq(n, 1 / SR) + 1e-9
        ra = (12194.0**2 * f**4) / (
            (f**2 + 20.6**2) * np.sqrt((f**2 + 107.7**2) * (f**2 + 737.9**2)) * (f**2 + 12194.0**2)
        )
        aw = np.fft.irfft(spec * ra * 10 ** (2 / 20), n)
        a[slot] = 20 * math.log10(math.sqrt(float(np.mean(aw * aw)) + 1e-20))
    for slot in SLOTS:
        gain_db = A_REF[slot] - a[slot]
        base = unit(fade(slots[slot]))
        variants = [base]
        if slot != "pedal":
            # Round-robin variants: same hammer, a small resonant tilt so a
            # fast run does not machine-gun one identical waveform.
            variants.append(
                unit(mix((base, 1.0), (resonant(bp(base, 900, 7000), 2600, 2.2), 0.22)))
            )
            variants.append(
                unit(mix((base, 1.0), (resonant(bp(base, 1200, 8000), 5400, 2.8), 0.18)))
            )
        for k, x in enumerate(variants):
            x = x * 10 ** (gain_db / 20)
            peak = 20 * math.log10(float(np.max(np.abs(x))) + 1e-12)
            if peak > -1.0:
                x *= 10 ** ((-1.0 - peak) / 20)
            pcm = np.round(np.clip(x, -1, 1) * 32767).astype("<i2")
            suffix = "" if k == 0 else f"_rr{k + 1}"
            w = wave.open(f"{OUT}/{name}/{slot}{suffix}.wav", "wb")
            w.setnchannels(1)
            w.setsampwidth(2)
            w.setframerate(SR)
            w.writeframes(pcm.tobytes())
            w.close()
    print(f"[{name}] " + "  ".join(f"{s} {len(slots[s])/SR*1000:.0f}ms" for s in SLOTS))


# ---------------------------------------------------------------- material
PACK = {sid: read(sid) for sid in [
    "127778", "127779", "127780", "127781", "127782", "127783", "127784",
    "127785", "127786", "127787", "127788", "127789", "127790", "127791", "127792",
]}

# hammer candidates for the smallest notes
HAMMERS = {
    "07": ("127779", 50, 250, 8000),    # bright strike
    "19": ("127788", 45, 200, 10000),   # big burst
    "tick": ("127785", 45, 900, 11000), # short bright mechanism tick
    "wood": ("127786", 50, 600, 7000),  # drier mechanism tick
    "dry": ("127779", 55, 100, 9000),  # bright, little filtering
}


def hammer(key: str, cut: float, dur: float | None = None) -> np.ndarray:
    sid, key_dur, default_hp, default_cut = HAMMERS[key]
    dur = key_dur if dur is None else dur
    if key in ("tick", "wood"):
        start = bright_onset(PACK[sid], 70 if key == "tick" else 78)
    else:
        start = None
    seg = take_at(PACK[sid], dur, start) if start is not None else take(PACK[sid], dur)
    return unit(lp(hp(seg, default_hp), min(cut, default_cut)))


def dull(key: str, dur: float, cut: float, low_gain: float = 0.0) -> np.ndarray:
    """The same hammer as the small notes, only low-passed. This keeps the
    character identical and makes bigger notes duller, not a different sound."""
    x = hammer(key, cut, dur)
    if low_gain > 0.0:
        b = low_body(dur, 220)
        n = min(len(x), len(b))
        x[:n] += b[:n] * low_gain
    return x


CLICKS = {
    "785": ("127785", 70, 700),
    "786": ("127786", 78, 500),
    "779": ("127779", 8, 900),
    "788": ("127788", 0, 600),
}


def key_press(click: str, dur: float, body_gain: float, body_cut: float = 800) -> np.ndarray:
    """Mechanical key press: the click is the main sound, the 127787 body is a
    quiet low layer. The old version did the opposite and sounded like a pedal."""
    sid, guess, hpf = CLICKS[click]
    d = PACK[sid]
    start = bright_onset(d, guess) if click in ("785", "786") else None
    seg = take_at(d, min(70, dur), start) if start is not None else take(d, min(70, dur))
    c = unit(lp(hp(seg, hpf), 9000))
    b = unit(lp(take(PACK["127787"], dur), body_cut))
    out = np.zeros(max(len(c), len(b)))
    out[: len(c)] += c
    out[: len(b)] += b * body_gain
    return out


def low_body(dur: float, cut: float) -> np.ndarray:
    return unit(lp(take(PACK["127784"], dur), cut))


def mech_click(dur: float = 45.0) -> np.ndarray:
    return unit(lp(hp(take_at(PACK["127785"], dur, bright_onset(PACK["127785"], 70)), 700), 9000))


def hard_ring(h: str) -> np.ndarray:
    base = hammer(h, 12000, 90)
    ring = resonant(bp(base, 1500, 8000), 3500, 3.0)
    out = np.zeros(int(0.15 * SR))
    out[: len(base)] += base
    out[: len(ring)] += ring * 0.7
    b = low_body(150, 220)
    out[: len(b)] += b * 0.10
    return out


def press_body(dur: float, cut: float, click_gain: float = 0.0) -> np.ndarray:
    """Dull key-press body; optional small mechanism click for the medium slot."""
    out = unit(lp(take(PACK["127787"], dur), cut))
    if click_gain > 0.0:
        c = unit(lp(hp(take_at(PACK["127785"], 45, bright_onset(PACK["127785"], 70)), 700), 8000))
        n = min(len(out), len(c))
        out[:n] += c[:n] * click_gain
    return out


def bank(h: str, key_cut: float, soft_cut: float, slide_cut: float) -> dict[str, np.ndarray]:
    # Bigger note = brighter: dull body for small, click+body for medium,
    # hammer + 3.5 kHz ring for big, muted body for slides.
    key = press_body(HAMMERS[h][1], key_cut)
    soft = hammer(h, soft_cut, 95)
    hard = mix((hammer(h, 12000, 65), 1.0), (low_body(65, 220), 0.15))
    pedal = mix((low_body(185, 800), 1.0), (press_body(185, 900), 0.30))
    slide = press_body(78, slide_cut)
    return {
        "key": key,
        "hammer_soft": unit(soft),
        "hammer_hard": unit(hard),
        "pedal": unit(pedal),
        "slide": unit(slide),
    }


def velocity_bank(h: str) -> dict[str, np.ndarray]:
    """One instrument, three velocity layers (short attacks) plus a separate
    low body layer. No pitched notes: depth is a second, quiet voice."""
    normal = hammer(h, 12000, HAMMERS[h][1])
    soft = lp(hammer(h, 12000, HAMMERS[h][1] + 8), 2200)
    forte = mix((hammer(h, 12000, max(35, HAMMERS[h][1] - 5)), 1.0), (mech_click(18), 0.55))
    slide = lp(hammer(h, 12000, 80), 900)
    body = low_body(90, 200)
    return {
        "key": unit(normal),
        "hammer_soft": unit(soft),
        "hammer_hard": unit(forte),
        "pedal": unit(body),
        "slide": unit(slide),
    }

BANKS = {
    "vel_07": velocity_bank("07"),
    "vel_19": velocity_bank("19"),
    "vel_tick": velocity_bank("tick"),
    "vel_wood": velocity_bank("wood"),
    "vel_dry": velocity_bank("dry"),
}


def main() -> None:
    os.makedirs(OUT, exist_ok=True)
    for name, slots in BANKS.items():
        write_bank(name, slots)
    print("\nbanks:", ", ".join(BANKS))


if __name__ == "__main__":
    main()
