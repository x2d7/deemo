# Audio and hitsounds

How music and hitsounds are mixed, how to capture the real output, and how to
tell a click from a low thump before players complain that "there is no sound".

## Signal chain

* **Music** — its own cpal stream, 2048-frame buffer (~46 ms at 44.1 kHz). The
  game clock is anchored to `Sink::get_pos()` and then integrated from wall
  time (`clock.rs`), so it does not jitter with the audio buffer ladder.
* **Hitsounds** — a separate cpal stream with a 512-frame buffer (~12 ms);
  1024/2048 are tried if 512 fails. (256 frames worked in isolation but hit
  `POLLERR` under PipeWire now and then; the watchdog recovers, but a stable
  buffer is better than a restarted one.)
* **Velocity layers** — `v` is the primary expression axis: `<=70` uses the
  muted `hammer_soft` layer (-4 dB), `71-100` the normal `key` (-2 dB),
  `101-127` the brighter `hammer_hard` (0 dB), with a continuous gain between
  them. `size` is secondary: ±1.5 dB and an extreme-size bias one layer toward
  normal. `pos` pans continuously up to ±0.18. Slides use a muted `slide`
  sample at about -5 dB; near-simultaneous notes share one attack (12 ms
  window, so a chord is one mechanism, not N clicks); notes with an empty
  `sounds` array stay silent. A second, quiet low body voice (`pedal`
  file) is layered under every normal attack for depth.
* **Tonal bed** — under that unpitched attack, `sounds[].p` selects a real
  piano sample (`data/hitsounds/piano/NNN.wav`, one per MIDI note 21-108).
  Official charts already carry `p`; generated charts get it from a piano
  transcription of the song in `tools/osu_to_deemo.py` (cached under
  `.work/transcription_cache`).
  It is mixed far below the attack (`Piano tone` in Settings, default 15%),
  so a chord is heard as a chord, not as a second melody. `d` sets the gate
  (0.10-1.05 s) plus a 120 ms release, so a short chart decay still sounds like
  a piano rather than a cut click. `w` delays an arpeggio component
  (0-0.35 s), slides are
  quieter (×0.65), and dense simultaneous notes are attenuated so the bed
  never builds into a cluster. This is the only place `p` is used; the attacks
  themselves are never transposed.
* **Round-robin / density** — each attack slot has three nearly identical
  variants (`key.wav`, `key_rr2.wav`, `key_rr3.wav`); the mixer rotates them so
  a fast run does not machine-gun one waveform. A gesture of more than four
  notes inside ±45 ms is attenuated by `sqrt(4/n)` (floor 0.45).
* **Timing** — a click is scheduled on the **chart note**, not on the finger:
  `delay = clamp(note.time - now, 0 .. 60 ms)`. With the player's input offset
  the finger often lands 20-60 ms before the note; scheduling on the note makes
  the click land on the judge line and on the beat instead of before it. A late
  tap plays immediately. See `hitsound::delay_to_note`.
* **Levels** — velocity layers are peak/A-level matched on disk; every
  `Sample::trim()` is 1.0. The gain curve (velocity + a small size term) sets
  the dynamics, and a separate low body voice adds depth under the attack.
  `soft_clip()` is a soft-knee limiter for stacked voices.
* **Resampling** — samples are 44.1 kHz mono; 48 kHz output devices get
  Catmull-Rom interpolation (`resample`), not linear, so the attack is not
  dulled.
* **Watchdog** — if the backend kills the stream (`alsa::poll()` POLLERR),
  `Player::failed()` becomes true and `App::ensure_hitsounds()` rebuilds the
  stream within 2 seconds. Before this, one device glitch meant silence for the
  rest of the session.

## Quick checks

```bash
# play all five slots of bank 0 (VEL 07) and exit (no window/GPU)
./native/target/release/deemo --hitsound-test

# in game: H = hitsounds ON/OFF, Shift+H = volume, B = base sound,
# T = piano tone ON/OFF, Shift+T = piano tone level
# Settings (F1): GAMEPLAY has Hitsounds / volume / tone / character,
# AUDIO has music volume, latency offset, fullscreen, mechanical attack
```

Verbose diagnostics (stderr):

```bash
DEEMO_HS_DEBUG=1 ./native/target/release/deemo
# [hitsound] bank vel_07 (VEL 07), 5 samples, 44100 Hz, 2 ch, 512-frame buffer (~12 ms) on "default"
# [hitsound] piano layer: 88 notes
# [hs] play HammerSoft gain=0.215 pan=-0.09 delay=13ms
# [hs] piano 64 gain=0.073 delay=86ms dur=479ms
```

Useful lines and what they mean:

| log | meaning |
|---|---|
| `disabled: no WAV samples in data/hitsounds/<bank>` | bank directory/file missing |
| `stream error: ... POLLERR` | stream died; watchdog rebuilds it in <=2 s |
| `bank <dir> (<LABEL>)` | which bank was loaded |
| `[hs] play ...` | a click was queued; `gain` includes trim, `delay` is the note grid delay |
| `[hs] hit ... Slide` | a slide note was judged and queued for a hitsound |

The stream buffer can be forced for experiments:

```bash
DEEMO_HS_BUFFER=512 ./native/target/release/deemo
```

## Replay hold flags

Local replays are written as `DMR4`: one hold-flags byte per note
(`bit0` mouse, `bit1` pen) plus a `(time, flags)` input track. Score uploads
stay `DMR3` because the server validates that magic. Use
`.work/analyze_replay.py` to see whether a missed slide had a device down at
the note (and whether a press arrived late).

## Reproduce hits without a human

`DEEMO_PLAY` starts a chart directly (only songs whose `data/songs/<id>.json`
lists charts; `mirainaughty` has an empty `charts` array and will not start):

```bash
DEEMO_PLAY=12thchance:hard ./native/target/release/deemo
```

For clicks on X11/XWayland, force the X11 backend and drive the window:

```bash
export DISPLAY=:0
WAYLAND_DISPLAY= DEEMO_PLAY=12thchance:hard DEEMO_HS_DEBUG=1 \
  ./native/target/release/deemo &
sleep 5
WID=$(xdotool search --name '^Deemo$' | head -1)
xdotool windowfocus "$WID"
eval "$(xdotool getwindowgeometry --shell "$WID")"
for i in $(seq 1 120); do
  xdotool mousemove $((X + 100 + (i*173)%(WIDTH-200))) $((Y + HEIGHT/2)) click 1
  sleep 0.05
done
```

The cursor is confined to the window during play (`CursorGrabMode::Confined`;
released on focus loss), so `xdotool` moves inside it. On Wayland use
`ydotool`; the game itself works natively there.

To capture video/PNG instead of playing, `--screen play --chart ... --time ...`
renders a frame, but it does not exercise the audio path.

## Record the real output (Linux / PipeWire)

```bash
SINK=$(pactl info | awk -F': ' '/Default Sink/{print $2}')
ffmpeg -y -f pulse -i "$SINK.monitor" -t 11 /tmp/hs.wav
```

On this machine `parecord` returned a silent (or zero-frame) file, while
`ffmpeg -f pulse` captured the real mix. Check the capture: a 50 ms bank
sample played with `paplay` should peak near -1 dBFS, not -180 dBFS.

Measured with music volume 0, attack 100%, piano tone 0 vs 30%:
overall RMS -40.9 -> -39.8 dB, peak -12.9 -> -12.1 dB, but the tail between
attacks -81.4 -> -65.7 dB and the active fraction 11.2% -> 19.3%. The tonal
bed fills the space between hits without raising the attack peaks.

Analyse the raw capture in 10 ms windows and compare the 2-6 kHz envelope with
its local median. A hit should be a clear spike; if the music bed and the hit
are within ~2 dB, the hitsound is effectively masked.

## Analyse the WAVs

The venv needs numpy, scipy and matplotlib:

```bash
python3 -m venv .venv
.venv/bin/pip install numpy scipy matplotlib
```

```bash
.venv/bin/python native/scripts/analyse-hitsounds.py            # data/hitsounds/*/
.venv/bin/python native/scripts/analyse-hitsounds.py --png .work/shots
.venv/bin/python native/scripts/analyse-hitsounds.py --json /tmp/hs.json
```

Columns: duration, peak dBFS, peak position, spectral centroid, energy in
2-6 kHz / 6-12 kHz / <200 Hz, 1-6 kHz onset, "phone ratio" (RMS above 500 Hz
vs full band), A-weighted level.

What a good hitsound looks like:

| metric | target |
|---|---|
| `peak@` | < 5 ms (the attack must be the peak, not a late bloom) |
| `1-6k` onset | < 2 ms |
| 2-6 kHz | >= 40 % for a click; a pedal may be low-heavy but still needs a bright onset |
| phone ratio | within ~5 dB; below -10 dB it disappears on laptop/phone speakers |
| DC | < 0.005 |
| first / last sample | exactly 0.0 (0.3 ms fade-in, 6 ms fade-out) |
| clipped | 0 |
| A-level | used to set `Sample::trim()` and to compare banks |

The failure this tool was written for: the first `key.wav` had **89 % of its
energy below 200 Hz and 0 % in 2-6 kHz** (centroid 105 Hz, peak at 32 ms). It
was a bass thump, inaudible on small speakers; `CLICK` used it for almost every
note. A good click now has 56 % in 2-6 kHz, 15 % in 6-12 kHz and its peak at
1.2 ms.

## Design notes (sources)

The sound choices above follow a few standard rules for rhythm-game feedback:

* **osu! wiki, Hitsound** — hitsounds are feedback so the player can judge
  timing; active hitsounds need a clear impact, passive ones (slider
  repeat/end) do not need to be audible. Sliders also have their own
  `sliderslide`/`slidertick` samples instead of reusing the hit sound. That is
  why slides here get a separate, dull key-press sample rather than the bright
  tap. <https://osu.ppy.sh/wiki/en/Beatmapping/Hitsound>
* **osu! wiki, Using custom hitsounds** — WAV/OGG have no playback delay;
  MP3 can be late. We use 16-bit WAV.
  <https://osu.ppy.sh/wiki/en/Guides/Using_custom_hitsounds>
* **osu!taiko** — normal notes and large notes are distinguished by different
  samples (hit vs finisher), not by volume alone. Our `key` vs `hammer_hard`
  split is the same idea: big notes get their own deep sample.
* **Native Audio rhythm-game crash course** — pitch relevancy (higher notes go
  right/up) and keysounds: a keysound gives low timing feedback because it is
  part of the music. The attack stays mechanical and pitch-independent; the
  quiet tonal bed follows `p` so the feedback still agrees with the chart
  without doubling the melody at an audible level.
  <https://exceed7.com/native-audio/rhythm-game-crash-course/game-design-and-notecharting.html>
* **UI audio practice (Audiokinetic, Material)** — short transient, clean
  attack, and repeated feedback sounds must stay subtle; a bright tick on every
  slide becomes fatiguing. This is why slides are low-passed and 80 ms long.
  <https://www.audiokinetic.com/en/community/blog/approaching-ui-audio-ui-design-perspective-2/>

Measured VEL 07: soft 1343 Hz / 23% 2-6 kHz, normal 3270 Hz / 58%,
forte 3268 Hz / 62%, low body 86 Hz, slide 414 Hz / 1.2%. The body is a second
voice at about -20 dB, so the spectrum of the attack is not diluted.

## Reading the spectrogram

`--png` writes `waveform + log-colour spectrogram` per file. Look for:

* a **vertical broadband stripe** at t=0 (the attack) up to at least 8-10 kHz;
* the brightest stripe should be at the start, not 30-50 ms later;
* a smooth decay, no gaps or a noise floor that jumps;
* no silence before the attack (trim leading room tone);
* no hard cut at the end (fade-out to zero).

## Banks and auditioning

Banks live in `data/hitsounds/<bank>/` with the same five slots:

```
data/hitsounds/<bank>/{key,hammer_soft,hammer_hard,pedal,slide}.wav
data/hitsounds/<bank>/{key,hammer_soft,hammer_hard,slide}_rr{2,3}.wav
data/hitsounds/piano/{021..108}.wav    # tonal bed shared by all banks
```

| id | label | character |
|---|---|---|
| `vel_07` | VEL 07 | hammer 07: soft/normal/forte layers + low body |
| `vel_19` | VEL 19 | big strike: same three velocity layers |
| `vel_tick` | VEL TICK | short mechanism tick, brightest bank |
| `vel_wood` | VEL WOOD | drier tick, softer top end |
| `vel_dry` | VEL DRY | bright hammer with little filtering |

In game:

* `B` — next base sound (bank): `VEL 07 -> VEL 19 -> VEL TICK ->
  VEL WOOD -> VEL DRY -> VEL 07`. The toast shows the bank and its five
  slots play 160 ms apart for an A/B. Saved to `data/settings.json`
  (`hitsound_bank`). The physical key is used, so it works on a Russian layout.
* `H` — hitsounds ON/OFF, `Shift+H` — volume (35/55/75/95%).
* `T` — piano tone ON/OFF for the **current chart**, `Shift+T` —
  5/10/15/20%/OFF. In play the value is saved per song in
  `data/hitsound_songs.json`; songs without an entry use the global
  `Hitsound → Piano tone`. This is how a piano-heavy chart can stay quiet
  while the rest keep the bed. If a song is silent, check that hitsounds are
  ON first; if it sounds flat, check the tone level.
* Settings: GAMEPLAY has Hitsounds, Hitsound volume, Piano tone, Piano
  character (Felt/Upright/Grand); AUDIO has Music volume, Audio offset
  (latency calibration), Fullscreen and Mechanical attack.

Rebuild the banks (needs the CC0 recordings in
`.work/freesound_piano/wav_orig`):

```bash
.venv/bin/python native/scripts/build-hitsound-banks.py
```

All five banks are mono 44.1 kHz 16-bit, built only from the CC0 pack 7967
(149203, "Piano Ambience"). Each bank has three velocity layers of the same
hammer, a separate low body voice and two round-robin variants per attack
slot. The tonal bed is rendered separately from FluidR3_GM.sf2 (MIT); see
`data/hitsounds/piano/LICENSE.txt`.

## Failure modes

| symptom | check |
|---|---|
| no hitsounds at all | profile OFF? bank dir missing? `[hitsound] disabled`? sink is the one you listen to? |
| sound stopped mid-song | `stream error` in stderr; watchdog should log `stream restarted: true` |
| click before the note | `[hs] play ... delay=`; check `mouse_offset_ms` and `delay_to_note` cap |
| click feels late | delay capped at 60 ms; a Good hit 100 ms early plays 60 ms later, by design |
| inaudible on laptop/phone | `phone_ratio_db` below -10; rebuild with more 1-6 kHz energy |
| harsh/distorted chords | check the limiter and the per-bank peak; capture for samples at +-1.0 |
| sound differs between Windows/Linux | device rate 44.1 vs 48 kHz; `resample` is Catmull-Rom, check with `--hitsound-test` |
| tonal bed too loud/muddy | lower `hitsound_tonal`; dense chords are already attenuated, check the capture tail level |
| piano tone missing | `data/hitsounds/piano/` missing or < 88 files; stderr should log `piano layer: 88 notes` |

## Files

| path | purpose |
|---|---|
| `native/src/hitsound.rs` | mixer, banks, mapping, note-grid delay, limiter |
| `native/src/audio.rs` | music stream, clock anchor, volume |
| `native/scripts/analyse-hitsounds.py` | metrics, spectrograms, JSON |
| `native/scripts/build-hitsound-banks.py` | builds `data/hitsounds/<bank>/` |
| `data/hitsounds/` | banks, round-robin variants and the CC0 licence |
| `data/hitsounds/piano/` | 88-note tonal bed + its MIT licence |
| `.work/render_piano_all.py` | renders the tonal bed from FluidR3_GM.sf2 |
