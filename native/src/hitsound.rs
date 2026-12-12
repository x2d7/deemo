//! Short mechanical hitsounds layered over the song.
//!
//! The attack is a set of fixed-pitch CC0 recordings from the Freesound pack
//! "Piano Ambience" (hammer/key/pedal). A second, very quiet tonal bed uses
//! one piano sample per MIDI note, so a hit is felt at the pitch of the chart
//! note without turning the hitsound into a melody of its own.

use crate::chart::{Chart, Note, NoteKind};
use rodio::Source;
use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Sample {
    Key,
    HammerSoft,
    HammerHard,
    Pedal,
    Slide,
}

impl Sample {
    /// Loudness trim measured with A-weighting, so a bright tick and a low
    /// pedal thump sit at a sensible level relative to each other instead of
    /// following their raw peak.
    fn trim(self) -> f32 {
        match self {
            // Velocity layers are level-matched on disk; dynamics come from
            // the gain curve in `choose`.
            Sample::Key => 1.0,
            Sample::HammerSoft => 1.0,
            Sample::HammerHard => 1.0,
            Sample::Pedal => 1.0,
            Sample::Slide => 1.0,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Sample::Key => "key",
            Sample::HammerSoft => "hammer_soft",
            Sample::HammerHard => "hammer_hard",
            Sample::Pedal => "pedal",
            Sample::Slide => "slide",
        }
    }
}

/// Tone characters exposed in Settings. The index is a bank id, so a
/// character change and `B` share one saved value.
pub const CHARACTERS: [u8; 3] = [0, 1, 4];

pub fn character_of(bank: u8) -> &'static str {
    match bank {
        0 => "Felt",
        1 => "Upright",
        4 => "Grand",
        _ => bank_label(bank),
    }
}

pub fn character_step(bank: u8, dir: i32) -> u8 {
    let pos = CHARACTERS
        .iter()
        .position(|&b| b == bank)
        .unwrap_or(0) as i32;
    CHARACTERS[(pos + dir).rem_euclid(CHARACTERS.len() as i32) as usize]
}

/// Selectable sound set. Every bank has the same five slots, so the mapping
/// and the tonal bed stay independent of the chosen character.
pub const BANKS: [(&str, &str); 5] = [
    ("vel_07", "VEL 07"),
    ("vel_19", "VEL 19"),
    ("vel_tick", "VEL TICK"),
    ("vel_wood", "VEL WOOD"),
    ("vel_dry", "VEL DRY"),
];

pub fn bank_index(v: u8) -> usize {
    (v as usize).min(BANKS.len() - 1)
}

pub fn bank_label(v: u8) -> &'static str {
    BANKS[bank_index(v)].1
}

fn bank_dir(v: u8) -> &'static str {
    BANKS[bank_index(v)].0
}

/// Hitsound preset. `u8` is what settings.json stores.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mode {
    #[default]
    Off,
    Click,
    Hammer,
    Mechanical,
    Room,
}

impl Mode {
    pub const ALL: [Mode; 5] = [Mode::Off, Mode::Click, Mode::Hammer, Mode::Mechanical, Mode::Room];

    pub fn from_u8(v: u8) -> Mode {
        Mode::ALL.get(v as usize).copied().unwrap_or_default()
    }

    pub fn as_u8(self) -> u8 {
        Mode::ALL.iter().position(|m| *m == self).unwrap_or(0) as u8
    }

    pub fn next(self) -> Mode {
        Mode::from_u8((self.as_u8() + 1) % Mode::ALL.len() as u8)
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Off => "OFF",
            Mode::Click => "CLICK",
            Mode::Hammer => "HAMMER",
            Mode::Mechanical => "MECHANICAL",
            Mode::Room => "ROOM",
        }
    }
}

/// A single sample that represents a preset, for the switch preview.
pub fn preview(mode: Mode) -> Option<(Sample, f32)> {
    // Values are pre-trim: `play_at` applies `Sample::trim`, so these land at
    // roughly the same perceived level for every profile.
    match mode {
        Mode::Off => None,
        Mode::Click => Some((Sample::Key, 1.00)),
        Mode::Hammer => Some((Sample::HammerHard, 0.62)),
        Mode::Mechanical => Some((Sample::HammerSoft, 0.70)),
        Mode::Room => Some((Sample::Pedal, 0.34)),
    }
}

/// Delay from the moment of the tap to the chart note. A late tap (negative)
/// plays immediately; a long-early outlier is capped so it cannot sound in the
/// distant future.
pub fn delay_to_note(note_time: f32, now: f32) -> f32 {
    // 60 ms is enough to cover a normal early tap (the input offset + frame
    // jitter) while keeping a sloppy Good hit from sounding far too late.
    (note_time - now).clamp(0.0, 0.060)
}

/// One pedal accent per simultaneous chord: the first note of the group (lowest
/// chart index) gets the pedal layer, the rest get their normal tap sound.
/// Anti-overlap: a chart can put a chord or a very fast run inside 12 ms.
/// Greedily allow one attack per 12 ms window so near-simultaneous notes share
/// one mechanical click, but a 10 ms stream still gets an attack every other
/// note instead of being silenced by a chain of suppressed neighbours.
fn attack_first(chart: &Chart, index: usize) -> bool {
    let mut last = f32::NEG_INFINITY;
    for (j, n) in chart.notes.iter().enumerate() {
        if n.kind == NoteKind::NoSound || n.sounds.is_empty() {
            continue;
        }
        let fresh = n.time - last >= 0.012;
        if fresh {
            last = n.time;
        }
        if j == index {
            return fresh;
        }
    }
    false
}

/// Gain trim for dense passages. A stack of notes within one hand-span of
/// time is one musical gesture, not N separate accents, so extra attacks are
/// attenuated instead of building a wall of clicks.
fn density_factor(chart: &Chart, note: &Note) -> f32 {
    let mut count = 0usize;
    for n in &chart.notes {
        if n.kind == NoteKind::NoSound || n.sounds.is_empty() {
            continue;
        }
        if (n.time - note.time).abs() <= 0.045 {
            count += 1;
        }
    }
    if count <= 4 {
        1.0
    } else {
        (4.0 / count as f32).sqrt().clamp(0.45, 1.0)
    }
}

/// Which sample to play for one judged note. `index` is the chart-note index;
/// it is used only to alternate dry variants, never to transpose anything.
pub fn choose(mode: Mode, chart: &Chart, index: usize) -> Option<(Sample, f32, f32)> {
    let note = chart.notes.get(index)?;
    if mode == Mode::Off || note.kind == NoteKind::NoSound || note.sounds.is_empty() {
        return None;
    }
    let pan = (note.pos / 2.0).clamp(-1.0, 1.0) * 0.18;
    let slide = matches!(note.kind, NoteKind::Slide | NoteKind::Swipe);

    // Velocity is the main expressive axis. Bad/negative values fall back to
    // the median (87) instead of silencing the note.
    let mut raw_v = note.sounds.first().map(|s| s.v).unwrap_or(87.0);
    if !raw_v.is_finite() || raw_v < 0.0 {
        raw_v = 87.0;
    }
    let v127 = raw_v.clamp(0.0, 127.0);
    let v = v127 / 127.0;
    let size = note.size.clamp(0.6, 2.0);
    let size_db = (size - 1.0) * 1.5;

    if slide {
        // Slides are the same instrument, but a quiet/muted attack.
        let gain = 0.55 * (0.65 + 0.35 * v) * 0.55 * density_factor(chart, note);
        return Some((Sample::Slide, gain, pan));
    }

    // One common mechanical attack per near-simultaneous group; the other
    // notes stay silent here (their tonal voices belong to the pitched layer).
    if !attack_first(chart, index) {
        return None;
    }

    let (mut sample, base_db) = if v127 <= 70.0 {
        (Sample::HammerSoft, -4.0)
    } else if v127 <= 100.0 {
        (Sample::Key, -2.0)
    } else {
        (Sample::HammerHard, 0.0)
    };
    // Size is secondary: it can pull an extreme layer one step toward normal.
    if size >= 1.45 && sample == Sample::HammerSoft {
        sample = Sample::Key;
    } else if size <= 0.75 && sample == Sample::HammerHard {
        sample = Sample::Key;
    }

    let db = base_db + size_db;
    let gain = 0.55 * (0.65 + 0.35 * v) * 10f32.powf(db / 20.0)
        * density_factor(chart, note);
    Some((sample, gain, pan))
}

/// A quiet low body under the attack. This is the second voice that adds
/// weight/depth without a pitched note.
pub fn body_layer(mode: Mode, chart: &Chart, index: usize) -> Option<(Sample, f32, f32)> {
    if std::env::var_os("DEEMO_HS_DEBUG").is_some() {
        eprintln!("[hs] body enter {}", index);
    }
    let note = chart.notes.get(index)?;
    if mode == Mode::Off || note.kind == NoteKind::NoSound || note.sounds.is_empty() {
        return None;
    }
    if matches!(note.kind, NoteKind::Slide | NoteKind::Swipe) {
        return None;
    }
    if !attack_first(chart, index) {
        return None;
    }
    let mut raw_v = note.sounds.first().map(|s| s.v).unwrap_or(87.0);
    if !raw_v.is_finite() || raw_v < 0.0 {
        raw_v = 87.0;
    }
    let v = raw_v.clamp(0.0, 127.0) / 127.0;
    let size = note.size.clamp(0.6, 2.0);
    let size_mul = (1.0 + 0.30 * (size - 1.0)).clamp(0.85, 1.25);
    let pan = (note.pos / 2.0).clamp(-1.0, 1.0) * 0.18;
    let gain = ((0.06 + 0.10 * v) * size_mul * density_factor(chart, note))
        .clamp(0.02, 0.20);
    if std::env::var_os("DEEMO_HS_DEBUG").is_some() {
        eprintln!("[hs] body {} gain={:.3}", index, gain);
    }
    Some((Sample::Pedal, gain, pan))
}

/// One pitched sample for the quiet tonal bed. The pitch comes from the
/// chart's `sounds[].p`; the attack stays unpitched and separate.
pub struct Tonal {
    pub midi: u8,
    pub gain: f32,
    pub pan: f32,
    pub delay: f32,
    pub dur: f32,
}

/// Placeholder/imported charts used to carry `p=60` on every sound. A tonal
/// bed built from that is a constant C4 drone, so skip it until the chart has
/// at least two distinct pitches.
fn has_pitch_variety(chart: &Chart) -> bool {
    let mut first: Option<i32> = None;
    for n in &chart.notes {
        for s in &n.sounds {
            if !s.p.is_finite() || s.p < 10.0 {
                continue;
            }
            let p = s.p.round() as i32;
            match first {
                None => first = Some(p),
                Some(f) if f != p => return true,
                _ => {}
            }
        }
    }
    false
}

pub fn tonal_events(chart: &Chart, index: usize, level: f32, now: f32) -> Vec<Tonal> {
    let Some(note) = chart.notes.get(index) else { return Vec::new() };
    if level <= 0.0 || note.sounds.is_empty() || note.kind == NoteKind::NoSound {
        return Vec::new();
    }
    if !has_pitch_variety(chart) {
        return Vec::new();
    }
    // Count every tonal voice that will sound at the same instant, so a big
    // chord does not turn into a loud piano cluster.
    let mut total = 0usize;
    for n in &chart.notes {
        if n.kind == NoteKind::NoSound || n.sounds.is_empty() {
            continue;
        }
        if (n.time - note.time).abs() <= 0.04 {
            total += n.sounds.len();
        }
    }
    let density = (3.0 / total.max(1) as f32).sqrt().clamp(0.35, 1.0);
    let kind_gain = if matches!(note.kind, NoteKind::Slide | NoteKind::Swipe) {
        0.65
    } else {
        1.0
    };
    // The tonal bed must sit with the music, not at the gameplay lane. A wide
    // lane pan made a high `Piano tone` sound like a second piano/echo at the
    // side; keep only a hint of position.
    let pan = (note.pos / 2.0).clamp(-1.0, 1.0) * 0.06;
    let mut out = Vec::new();
    for s in note.sounds.iter().take(8) {
        if !s.p.is_finite() {
            continue;
        }
        let midi = s.p.round().clamp(21.0, 108.0) as u8;
        if out.iter().any(|e: &Tonal| e.midi == midi) {
            continue;
        }
        let mut v = s.v;
        if !v.is_finite() || v < 0.0 {
            v = 87.0;
        }
        let v = v.clamp(0.0, 127.0) / 127.0;
        let dur = if s.d.is_finite() && s.d > 0.0 {
            s.d.clamp(0.10, 1.05)
        } else {
            0.8
        };
        let w = if s.w.is_finite() { s.w.clamp(0.0, 0.35) } else { 0.0 };
        let delay = (note.time + w - now).max(0.0);
        let gain = level * (0.45 + 0.55 * v) * 0.90 * density * kind_gain;
        out.push(Tonal { midi, gain, pan, delay, dur });
    }
    out
}

struct Voice {
    data: Arc<Vec<f32>>,
    pos: usize,
    end: usize,
    /// Fade-out length in samples; short for attacks, long for tonal tails.
    fade: usize,
    /// Fade-in for the tonal bed so it swells under the attack instead of
    /// adding a second sharp piano transient (heard as an echo).
    fade_in: usize,
    gain_l: f32,
    gain_r: f32,
    /// When the first sample should reach the mixer. Early taps can be
    /// scheduled on the chart grid instead of the finger.
    start: Instant,
    /// Tonal piano voices are polyphony-capped so a dense chart does not turn
    /// the quiet bed into a wash/echo at a high `Piano tone`.
    is_tonal: bool,
}

#[derive(Default)]
struct Shared {
    voices: Vec<Voice>,
    /// Set from the cpal error callback when the device stream dies; the app
    /// rebuilds the player instead of staying silent for the rest of the play.
    failed: AtomicBool,
}

/// A small independent cpal mixer for short one-shot samples. Keeping it
/// separate from `MusicPlayer` avoids touching the music sink/clock and gives
/// a shorter buffer for input feedback.
pub struct Player {
    _stream: rodio::cpal::Stream,
    shared: Arc<Mutex<Shared>>,
    samples: HashMap<Sample, Arc<Vec<f32>>>,
    /// 3 round-robin variants per attack slot (base + `_rr2` + `_rr3`).
    rr: HashMap<Sample, Vec<Arc<Vec<f32>>>>,
    rr_counter: AtomicUsize,
    piano: HashMap<u8, Arc<Vec<f32>>>,
    channels: usize,
    rate: u32,
}

impl Player {
    pub fn new(bank: u8) -> Option<Player> {
        use rodio::cpal::{self, traits::{DeviceTrait, HostTrait, StreamTrait}};
        let host = cpal::default_host();
        let device = host.default_output_device()?;
        let def = device.default_output_config().ok()?;
        let channels = def.channels() as usize;
        let rate = def.sample_rate().0;
        let shared = Arc::new(Mutex::new(Shared::default()));
        let mut stream = None;
        let mut actual_frames = 512u32;
        let sizes: Vec<u32> = std::env::var("DEEMO_HS_BUFFER")
            .ok()
            .and_then(|v| v.parse().ok())
            .map(|v| vec![v])
            .unwrap_or_else(|| vec![512, 1024, 2048]);
        for frames in sizes {
            let config = cpal::StreamConfig {
                channels: def.channels(),
                sample_rate: def.sample_rate(),
                buffer_size: cpal::BufferSize::Fixed(frames),
            };
            let cb_shared = shared.clone();
            let err_shared = shared.clone();
            match device.build_output_stream::<f32, _, _>(
                &config,
                move |data: &mut [f32], _| mix(&cb_shared, data, channels),
                move |err| {
                    let first = err_shared
                        .lock()
                        .map(|s| !s.failed.swap(true, Ordering::Relaxed))
                        .unwrap_or(false);
                    if first {
                        eprintln!("[hitsound] stream error: {err}");
                    }
                },
                None,
            ) {
                Ok(s) => {
                    stream = Some(s);
                    actual_frames = frames;
                    break;
                }
                Err(e) => eprintln!("[hitsound] {frames}-frame stream: {e}"),
            }
        }
        let stream = stream?;
        if let Err(e) = stream.play() {
            eprintln!("[hitsound] play: {e}");
            return None;
        }
        let mut samples = HashMap::new();
        let mut rr = HashMap::new();
        let dir = bank_dir(bank);
        for sample in [Sample::Key, Sample::HammerSoft, Sample::HammerHard, Sample::Pedal, Sample::Slide] {
            let path = format!("data/hitsounds/{dir}/{}.wav", sample.name());
            if let Some(data) = load_mono(&path, rate) {
                let base = Arc::new(data);
                samples.insert(sample, base.clone());
                let mut variants = vec![base];
                for k in 2..=3 {
                    let p = format!("data/hitsounds/{dir}/{}_rr{k}.wav", sample.name());
                    if let Some(v) = load_mono(&p, rate) {
                        variants.push(Arc::new(v));
                    }
                }
                rr.insert(sample, variants);
            }
        }
        let mut piano = HashMap::new();
        for midi in 21u8..=108 {
            let path = format!("data/hitsounds/piano/{midi:03}.wav");
            if let Some(data) = load_mono(&path, rate) {
                piano.insert(midi, Arc::new(data));
            }
        }
        if !piano.is_empty() {
            eprintln!("[hitsound] piano layer: {} notes", piano.len());
        }
        if samples.is_empty() {
            eprintln!(
                "[hitsound] disabled: no WAV samples in data/hitsounds/{dir} (cwd {:?})",
                std::env::current_dir().ok()
            );
            return None;
        }
        let device_name = device.name().unwrap_or_else(|_| "<unknown>".into());
        eprintln!(
            "[hitsound] bank {} ({}), {} samples, {} Hz, {} ch, {}-frame buffer (~{:.0} ms) on \"{}\"",
            bank_dir(bank),
            bank_label(bank),
            samples.len(),
            rate,
            channels,
            actual_frames,
            actual_frames as f32 / rate as f32 * 1000.0,
            device_name
        );
        Some(Player { _stream: stream, shared, samples, rr, rr_counter: AtomicUsize::new(0), piano, channels, rate })
    }

    pub fn play(&self, sample: Sample, gain: f32, pan: f32) {
        self.play_at(sample, gain, pan, 0.0);
    }

    /// Play a one-shot after `delay` seconds. The mixer skips the voice until
    /// its start instant, so a tap that lands early in the judge window still
    /// produces the click on the chart note instead of before it.
    pub fn play_at(&self, sample: Sample, gain: f32, pan: f32, delay: f32) {
        let gain = gain * sample.trim();
        let picked = self.rr.get(&sample).map(|variants| {
            let i = self.rr_counter.fetch_add(1, Ordering::Relaxed) % variants.len();
            (i, variants[i].clone())
        });
        let (variant, data) = match picked {
            Some((i, data)) => (i, Some(data)),
            None => (0, self.samples.get(&sample).cloned()),
        };
        if std::env::var_os("DEEMO_HS_DEBUG").is_some() {
            eprintln!(
                "[hs] play {:?} rr={} gain={:.3} pan={:.2} delay={:.0}ms",
                sample,
                variant + 1,
                gain,
                pan,
                delay.max(0.0) * 1000.0
            );
        }
        let Some(data) = data else {
            eprintln!("[hs] MISSING sample {:?}", sample);
            return;
        };
        let pan = pan.clamp(-1.0, 1.0);
        let l = gain * (1.0 - pan.max(0.0));
        let r = gain * (1.0 + pan.min(0.0));
        let start = Instant::now() + Duration::from_secs_f32(delay.max(0.0));
        if let Ok(mut s) = self.shared.lock() {
            let end = data.len();
            s.voices.push(Voice {
                data,
                pos: 0,
                end,
                fade: 220,
                fade_in: 0,
                gain_l: l,
                gain_r: r,
                start,
                is_tonal: false,
            });
        }
    }

    /// Quiet tonal piano layer: one sample per MIDI note, stopped after
    /// `dur` seconds. Pitch comes from the chart's `sounds[].p`.
    pub fn play_piano(&self, midi: u8, gain: f32, pan: f32, delay: f32, dur: f32) {
        let key = midi.clamp(21, 108);
        let Some(data) = self.piano.get(&key).cloned() else { return };
        if std::env::var_os("DEEMO_HS_DEBUG").is_some() {
            eprintln!("[hs] piano {} gain={:.3} delay={:.0}ms dur={:.0}ms", key, gain, delay.max(0.0)*1000.0, dur*1000.0);
        }
        let pan = pan.clamp(-1.0, 1.0);
        let l = gain * (1.0 - pan.max(0.0));
        let r = gain * (1.0 + pan.min(0.0));
        // `dur` is the gate from `d`; use a short 30 ms release. The old
        // 120 ms tail made every chart note ring past the song's own piano,
        // which at a high `Piano tone` sounded like an echo.
        let release = (0.03 * self.rate as f32) as usize;
        let end = ((dur.max(0.06) * self.rate as f32) as usize + release).min(data.len());
        let start = Instant::now() + Duration::from_secs_f32(delay.max(0.0));
        if let Ok(mut s) = self.shared.lock() {
            // Polyphony cap: at most 8 tonal voices. A dense chart can have
            // 10-20 overlapping piano notes; at high tone that is heard as a
            // wash/echo, not as a chord. Eight still covers a big two-hand
            // chord; steal the oldest tonal voice.
            const TONAL_CAP: usize = 8;
            let active: Vec<usize> = s
                .voices
                .iter()
                .enumerate()
                .filter(|(_, v)| v.is_tonal && v.pos < v.end && v.pos < v.data.len())
                .map(|(i, _)| i)
                .collect();
            if active.len() >= TONAL_CAP {
                if let Some(oldest) = active.into_iter().min_by_key(|&i| s.voices[i].start) {
                    let v = &mut s.voices[oldest];
                    // 3 ms fade instead of a hard cut, so stealing does not click.
                    v.end = (v.pos + 128).min(v.data.len());
                    v.fade = 128;
                }
            }
            s.voices.push(Voice {
                data,
                pos: 0,
                end,
                fade: release.max(32),
                fade_in: (0.008 * self.rate as f32) as usize,
                gain_l: l,
                gain_r: r,
                start,
                is_tonal: true,
            });
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// The output stream reported a backend error and will not produce audio.
    pub fn failed(&self) -> bool {
        self.shared
            .lock()
            .map(|s| s.failed.load(Ordering::Relaxed))
            .unwrap_or(true)
    }

    /// Diagnostic: play every bundled sample once, 400 ms apart.
    pub fn self_test() -> bool {
        let Some(p) = Player::new(0) else {
            eprintln!("[hitsound] self-test: no output");
            return false;
        };
        for sample in [Sample::Key, Sample::HammerSoft, Sample::HammerHard, Sample::Pedal, Sample::Slide] {
            println!("[hitsound] self-test {:?}", sample);
            p.play(sample, 0.55, 0.0);
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
        true
    }

    pub fn channels(&self) -> usize {
        self.channels
    }
}

fn mix(shared: &Arc<Mutex<Shared>>, data: &mut [f32], channels: usize) {
    let Ok(mut s) = shared.lock() else {
        data.fill(0.0);
        return;
    };
    let now = Instant::now();
    for frame in data.chunks_mut(channels) {
        let mut l = 0.0f32;
        let mut r = 0.0f32;
        for v in &mut s.voices {
            if v.start > now || v.pos >= v.end || v.pos >= v.data.len() {
                continue;
            }
            let x = v.data[v.pos];
            let remain = v.end - v.pos;
            let fade = if remain < v.fade {
                remain as f32 / v.fade as f32
            } else {
                1.0
            };
            let fade_in = if v.fade_in > 0 && v.pos < v.fade_in {
                v.pos as f32 / v.fade_in as f32
            } else {
                1.0
            };
            let g = fade * fade_in;
            l += x * v.gain_l * g;
            r += x * v.gain_r * g;
            v.pos += 1;
        }
        frame[0] = soft_clip(l);
        if channels > 1 {
            frame[1] = soft_clip(r);
            for x in &mut frame[2..] {
                *x = 0.0;
            }
        }
    }
    s.voices.retain(|v| v.pos < v.end && v.pos < v.data.len());
}

/// Soft-knee limiter for overlapping chords: keeps the sum below full scale
/// without the hard digital edge of `clamp` on stacked hits.
fn soft_clip(x: f32) -> f32 {
    const KNEE: f32 = 0.75;
    const CEIL: f32 = 0.99;
    let a = x.abs();
    if a <= KNEE {
        x
    } else {
        let over = (a - KNEE) / (CEIL - KNEE);
        x.signum() * (KNEE + (CEIL - KNEE) * over.tanh())
    }
}

fn load_mono(path: &str, target_rate: u32) -> Option<Vec<f32>> {
    // Game CWD is normally the install root (`data/hitsounds`), `cargo test`
    // runs from `native/` (`../data/hitsounds`), and a shortcut may start the
    // exe from another CWD. Try CWD, parent and the exe directory.
    let mut candidates = vec![PathBuf::from(path), PathBuf::from(format!("../{path}"))];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(path));
            if let Some(parent) = dir.parent() {
                candidates.push(parent.join(path));
            }
        }
    }
    let file = candidates
        .iter()
        .find_map(|p| File::open(p).ok())?;
    let decoder = rodio::Decoder::new(BufReader::new(file)).ok()?;
    let channels = decoder.channels().max(1) as usize;
    let rate = decoder.sample_rate();
    let samples: Vec<f32> = decoder.convert_samples::<f32>().collect();
    if samples.is_empty() {
        return None;
    }
    let mono: Vec<f32> = samples
        .chunks(channels)
        .map(|c| c.iter().sum::<f32>() / channels as f32)
        .collect();
    Some(resample(&mono, rate, target_rate))
}

fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    // Catmull-Rom keeps the attack of a short click much cleaner than linear
    // interpolation, which dulls 6-10 kHz on 48 kHz output devices.
    let ratio = from as f64 / to as f64;
    let out_len = ((input.len() as f64) * to as f64 / from as f64).floor() as usize;
    let sample = |i: isize| -> f32 {
        let i = i.clamp(0, input.len() as isize - 1) as usize;
        input[i]
    };
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let p = i as f64 * ratio;
        let i0 = p.floor() as isize;
        let t = (p - i0 as f64) as f32;
        let p0 = sample(i0 - 1);
        let p1 = sample(i0);
        let p2 = sample(i0 + 1);
        let p3 = sample(i0 + 2);
        // Catmull-Rom spline
        let a = -0.5 * p0 + 1.5 * p1 - 1.5 * p2 + 0.5 * p3;
        let b = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
        let c = -0.5 * p0 + 0.5 * p2;
        out.push(((a * t + b) * t + c) * t + p1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chart::{Chart, Link, Note};
    use crate::chart::NoteKind;

    fn note(pos: f32, kind: NoteKind, sounds: usize) -> Note {
        Note {
            time: 1.0,
            pos,
            size: 1.0,
            speed: 1.0,
            kind,
            hold: 0.0,
            sounds: (0..sounds)
                .map(|i| crate::chart::RawSound { d: 0.1, p: 60.0 + i as f32, v: 90.0, w: 0.0 })
                .collect(),
        }
    }

    fn chart(notes: Vec<Note>) -> Chart {
        Chart { speed: 6.0, notes, links: Vec::<Link>::new() }
    }

    #[test]
    #[ignore = "needs a real audio output device; run manually"]
    fn audio_device_plays_a_short_sample() {
        let p = Player::new(0).expect("audio output");
        p.play(Sample::HammerHard, 0.4, 0.0);
        std::thread::sleep(std::time::Duration::from_millis(250));
    }

    #[test]
    fn soft_clip_is_bounded_and_monotonic() {
        let mut prev = f32::NEG_INFINITY;
        for i in -300..=300 {
            let x = i as f32 * 0.01;
            let y = soft_clip(x);
            assert!(y.abs() < 1.0);
            assert!(y >= prev, "not monotonic at {x}");
            prev = y;
        }
        assert!((soft_clip(0.0)).abs() < 1e-9);
    }

    #[test]
    fn resample_preserves_a_sine_and_its_level() {
        let sr = 44100u32;
        let input: Vec<f32> = (0..4410)
            .map(|i| (2.0 * std::f32::consts::PI * 2000.0 * i as f32 / sr as f32).sin())
            .collect();
        let out = resample(&input, sr, 48000);
        assert!((out.len() as i64 - 4800).abs() <= 2, "len {}", out.len());
        let rms = (out.iter().map(|x| x * x).sum::<f32>() / out.len() as f32).sqrt();
        assert!((rms - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.02, "rms {rms}");
    }

    #[test]
    fn hitsound_delay_follows_the_note_grid() {
        assert!((delay_to_note(1.035, 1.0) - 0.035).abs() < 1e-6);
        assert_eq!(delay_to_note(1.0, 1.05), 0.0);
        assert!((delay_to_note(10.0, 1.0) - 0.060).abs() < 1e-6);
    }

    #[test]
    fn every_bank_has_all_five_samples() {
        for (dir, _) in BANKS {
            for sample in [Sample::Key, Sample::HammerSoft, Sample::HammerHard, Sample::Pedal, Sample::Slide] {
                let path = format!("../data/hitsounds/{dir}/{}.wav", sample.name());
                let data = load_mono(&path, 44100).unwrap_or_else(|| panic!("missing {path}"));
                assert!(data.len() > 100, "{path} too short");
                if sample != Sample::Pedal {
                    for k in 2..=3 {
                        let p = format!("../data/hitsounds/{dir}/{}_rr{k}.wav", sample.name());
                        let d = load_mono(&p, 44100).unwrap_or_else(|| panic!("missing {p}"));
                        assert_eq!(d.len(), data.len(), "{p} length differs");
                    }
                }
            }
        }
    }

    #[test]
    fn tonal_bed_reads_pitch_and_respects_note_kind() {
        let mut n = note(0.0, NoteKind::Normal, 2);
        n.time = 5.0;
        n.sounds[0].p = 60.0;
        n.sounds[0].v = 110.0;
        n.sounds[0].d = 0.5;
        n.sounds[1].p = 64.0;
        n.sounds[1].w = 0.1;
        let c = chart(vec![n]);
        let ev = tonal_events(&c, 0, 0.2, 5.0);
        assert_eq!(ev.len(), 2, "one tonal voice per pitch");
        assert_eq!(ev[0].midi, 60);
        assert_eq!(ev[1].midi, 64);
        assert!((ev[0].delay - 0.0).abs() < 1e-6);
        assert!((ev[1].delay - 0.1).abs() < 1e-6);
        assert!((ev[0].dur - 0.5).abs() < 1e-6);
        assert!(ev[0].gain > 0.0 && ev[0].gain < 0.25);

        // same pitch twice -> one voice, no phase doubling
        let mut dup = note(0.0, NoteKind::Normal, 2);
        dup.sounds[1].p = 60.0;
        let mut other = note(0.0, NoteKind::Normal, 1);
        other.time = 1.0;
        other.sounds[0].p = 64.0;
        let c = chart(vec![dup, other]);
        assert_eq!(tonal_events(&c, 0, 0.2, 1.0).len(), 1);

        // placeholder charts with one pitch everywhere must not drone C4
        let drone = chart(vec![note(0.0, NoteKind::Normal, 1),
                               note(0.5, NoteKind::Normal, 1)]);
        assert!(tonal_events(&drone, 0, 0.2, 1.0).is_empty());

        let silent = chart(vec![note(0.0, NoteKind::NoSound, 1)]);
        assert!(tonal_events(&silent, 0, 0.2, 1.0).is_empty());
        let empty = chart(vec![note(0.0, NoteKind::Normal, 0)]);
        assert!(tonal_events(&empty, 0, 0.2, 1.0).is_empty());
    }

    #[test]
    fn tonal_bed_clamps_bad_pitch_and_decay() {
        let mut n = note(0.0, NoteKind::Normal, 4);
        n.sounds[0].p = f32::NAN;
        n.sounds[1].p = -50.0;
        n.sounds[2].p = 500.0;
        n.sounds[3].p = 60.0;
        n.sounds[3].d = 99.0;
        n.sounds[3].w = f32::INFINITY;
        n.sounds[3].v = -99.0;
        let c = chart(vec![n]);
        let ev = tonal_events(&c, 0, 0.2, 0.0);
        assert_eq!(ev.len(), 3, "NaN is skipped, extremes clamp");
        assert_eq!(ev[0].midi, 21);
        assert_eq!(ev[1].midi, 108);
        assert_eq!(ev[2].midi, 60);
        assert!(ev[2].dur <= 1.05 + 1e-6, "dur {}", ev[2].dur);
        assert!(ev[2].delay.is_finite());
        assert!(ev[2].gain > 0.0 && ev[2].gain.is_finite());
    }

    #[test]
    fn dense_chords_are_attenuated() {
        let mut dense = Vec::new();
        for i in 0..12 {
            let mut n = note(0.0, NoteKind::Normal, 1);
            n.time = 2.0 + i as f32 * 0.001;
            n.sounds[0].p = 60.0 + i as f32;
            dense.push(n);
        }
        let c = chart(dense);
        let ev = tonal_events(&c, 0, 0.2, 2.0);
        assert_eq!(ev.len(), 1);
        assert!(ev[0].gain < 0.12, "dense gain {}", ev[0].gain);

        let mut one_note = note(0.0, NoteKind::Normal, 1);
        one_note.sounds[0].p = 60.0;
        let mut other = note(0.0, NoteKind::Normal, 1);
        other.time = 1.0;
        other.sounds[0].p = 64.0;
        let single = chart(vec![one_note, other]);
        let one = tonal_events(&single, 0, 0.2, 1.0);
        assert!(one[0].gain > ev[0].gain * 1.5);
    }

    #[test]
    fn characters_cycle_between_three_tones() {
        assert_eq!(character_of(0), "Felt");
        assert_eq!(character_of(1), "Upright");
        assert_eq!(character_of(4), "Grand");
        assert_eq!(character_step(0, 1), 1);
        assert_eq!(character_step(1, 1), 4);
        assert_eq!(character_step(4, 1), 0);
        assert_eq!(character_step(0, -1), 4);
        // banks outside the three characters still return their own label
        assert_eq!(character_of(2), bank_label(2));
    }

    #[test]
    fn bundled_samples_decode_at_the_playback_rate() {
        let data = load_mono("../data/hitsounds/vel_07/key.wav", 48000).expect("vel_07/key.wav");
        assert!(data.len() > 1000);
        assert!(data.iter().all(|x| x.abs() <= 1.0));
        assert!((resample(&[0.0, 1.0, 0.0], 44100, 22050).len() as i64 - 1).abs() <= 1);
    }

    #[test]
    fn banks_are_listed_and_clamped() {
        assert_eq!(bank_label(0), "VEL 07");
        assert_eq!(bank_label(1), "VEL 19");
        assert_eq!(bank_label(2), "VEL TICK");
        assert_eq!(bank_label(4), "VEL DRY");
        assert_eq!(bank_index(255) as usize, BANKS.len() - 1);
        let dirs: std::collections::HashSet<_> = BANKS.iter().map(|(d, _)| *d).collect();
        assert_eq!(dirs.len(), BANKS.len());
    }

    #[test]
    fn modes_cycle_and_map_to_fixed_samples() {
        assert_eq!(Mode::from_u8(0), Mode::Off);
        assert_eq!(Mode::Off.next(), Mode::Click);
        assert_eq!(Mode::Room.next(), Mode::Off);

        let single = chart(vec![note(0.5, NoteKind::Normal, 1)]);
        assert!(choose(Mode::Off, &single, 0).is_none());
        // v = 90 -> normal layer, independent of the profile
        assert_eq!(choose(Mode::Hammer, &single, 0).unwrap().0, Sample::Key);

        let mut soft = chart(vec![note(0.5, NoteKind::Normal, 1)]);
        soft.notes[0].sounds[0].v = 50.0;
        assert_eq!(choose(Mode::Hammer, &soft, 0).unwrap().0, Sample::HammerSoft);

        let mut forte = chart(vec![note(0.5, NoteKind::Normal, 1)]);
        forte.notes[0].sounds[0].v = 120.0;
        assert_eq!(choose(Mode::Hammer, &forte, 0).unwrap().0, Sample::HammerHard);

        // size is secondary: it can pull an extreme velocity layer to normal
        let mut big_soft = chart(vec![note(0.5, NoteKind::Normal, 1)]);
        big_soft.notes[0].sounds[0].v = 50.0;
        big_soft.notes[0].size = 1.6;
        assert_eq!(choose(Mode::Hammer, &big_soft, 0).unwrap().0, Sample::Key);

        let mut tiny_forte = chart(vec![note(0.5, NoteKind::Normal, 1)]);
        tiny_forte.notes[0].sounds[0].v = 120.0;
        tiny_forte.notes[0].size = 0.7;
        assert_eq!(choose(Mode::Hammer, &tiny_forte, 0).unwrap().0, Sample::Key);

        let slide = chart(vec![note(0.0, NoteKind::Slide, 1)]);
        assert_eq!(choose(Mode::Hammer, &slide, 0).unwrap().0, Sample::Slide);
        assert_eq!(choose(Mode::Click, &slide, 0).unwrap().0, Sample::Slide);

        let silent = chart(vec![note(0.0, NoteKind::NoSound, 0)]);
        assert!(choose(Mode::Room, &silent, 0).is_none());

        // one note with two sounds (chord/arpeggio) -> one attack
        let chord = chart(vec![note(0.0, NoteKind::Normal, 2)]);
        assert_eq!(choose(Mode::Hammer, &chord, 0).unwrap().0, Sample::Key);

        // a group of simultaneous notes -> only the first one gets the attack
        let pair = chart(vec![
            note(0.0, NoteKind::Normal, 1),
            note(0.0, NoteKind::Normal, 1),
        ]);
        assert_eq!(choose(Mode::Hammer, &pair, 0).unwrap().0, Sample::Key);
        assert!(choose(Mode::Hammer, &pair, 1).is_none());

        // a 8 ms stream must not be silenced by a chain of suppressed notes:
        // one attack, skip, one attack, skip.
        let mut stream = Vec::new();
        for i in 0..4 {
            let mut n = note(0.0, NoteKind::Normal, 1);
            n.time = 3.0 + i as f32 * 0.008;
            stream.push(n);
        }
        let stream = chart(stream);
        let attacks: Vec<bool> = (0..4)
            .map(|i| choose(Mode::Hammer, &stream, i).is_some())
            .collect();
        assert_eq!(attacks, vec![true, false, true, false]);

        // body layer: present for normal notes, absent for slides/nosound and
        // for the non-first notes of a chord group
        assert_eq!(body_layer(Mode::Hammer, &single, 0).unwrap().0, Sample::Pedal);
        assert!(body_layer(Mode::Off, &single, 0).is_none());
        assert!(body_layer(Mode::Hammer, &slide, 0).is_none());
        assert!(body_layer(Mode::Hammer, &silent, 0).is_none());
        assert!(body_layer(Mode::Hammer, &pair, 1).is_none());
    }
}
