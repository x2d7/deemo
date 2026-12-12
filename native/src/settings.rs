//! Пользовательские настройки (скорость нот, скорость скролла меню и т.п.).
//! Хранятся в data/settings.json рядом с ассетами.
//!
//! Окна судейства Perfect/Good и сырые X краёв планшетов сюда НЕ входят:
//! они зашиты в игру (`play::PERFECT_MS`/`GOOD_MS`, `tablet::GAOMON_X_MAX`/
//! `PARBLO_X_MAX`) и не редактируются из UI. Старые settings.json с этими
//! ключами читаются как обычно — serde просто игнорирует неизвестные поля.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy)]
pub struct Settings {
    /// скорость падения нот (Deenote NoteFallSpeed, 0.5..9.5)
    #[serde(default = "def_speed")]
    pub speed: f32,
    /// множитель скорости прокрутки меню
    #[serde(default = "def_scroll")]
    pub scroll_speed: f32,
    /// полноэкранный режим
    #[serde(default)]
    pub fullscreen: bool,
    /// во сколько раз уменьшить зону планшета (центр тот же, движений меньше)
    #[serde(default = "def_zoom")]
    pub tablet_zoom: f32,
    /// поправка синхронизации аудио (мс): + если звук отстаёт
    #[serde(default)]
    pub audio_offset_ms: f32,
    /// направляющие линии от нот до линии нажатия
    #[serde(default)]
    pub note_guides: bool,
    /// горизонтальный допуск тапа (мировые ед.): 0.75 = аутентичный Deemo, шире = удобнее на ПК
    #[serde(default = "def_xtol")]
    pub x_tolerance: f32,
    /// мышь: абсолютная позиция курсора (клик по колонке ноты) вместо относительного delta
    #[serde(default)]
    pub mouse_absolute: bool,
    /// «Hide cursor (1D aim)»: в игре скрыть системный курсор в обоих режимах
    /// (relative/absolute); прицел остаётся только по X. Без новых визуалов.
    /// По умолчанию on: системный pointer в игре не нужен, курсоры — засечки.
    #[serde(default = "def_true")]
    pub line_cursor: bool,
    /// «RMB = pen press»: правая кнопка мыши управляет левой рукой (тап/слайд
    /// с планшетным оффсетом), собственный press пера игнорируется.
    #[serde(default)]
    pub rmb_pen_press: bool,
    /// доп. оффсет мыши (мс): + сдвигает тап позже (компенсирует ранний bias мыши)
    #[serde(default)]
    pub mouse_offset_ms: f32,
    /// доп. оффсет планшета (мс): + сдвигает тап позже
    #[serde(default)]
    pub tablet_offset_ms: f32,
    /// порог нажатия стилуса Parblo (давление > порога); 0 = любой тап (лёгкие тапы p=1..5)
    #[serde(default)]
    pub tablet_press_threshold: i32,
    /// громкость музыки (0..1)
    #[serde(default = "def_volume")]
    pub volume: f32,
    /// пресет хитсаундов: 0 off, 1 click, 2 hammer, 3 mechanical, 4 room
    #[serde(default)]
    pub hitsound_mode: u8,
    /// выбранный банк звуков (индекс в crate::hitsound::BANKS)
    #[serde(default)]
    pub hitsound_bank: u8,
    /// тихая тональная подложка пианино (0..1), 0 = выключена
    #[serde(default = "def_hitsound_tonal")]
    pub hitsound_tonal: f32,
    /// громкость механической атаки (0..1.5), 1 = как задумано
    #[serde(default = "def_hitsound_attack")]
    pub hitsound_attack: f32,
    /// держать slide-цепочку активной до её конца, если окно потеряло hold
    #[serde(default)]
    pub slide_latch: bool,
    /// громкость хитсаундов (0..1)
    #[serde(default = "def_hit_volume")]
    pub hitsound_volume: f32,
}

fn def_volume() -> f32 {
    1.0
}

fn def_hitsound_tonal() -> f32 {
    0.15
}

fn def_hitsound_attack() -> f32 {
    1.0
}

fn def_hit_volume() -> f32 {
    0.65
}

fn def_xtol() -> f32 {
    0.75
}

fn def_zoom() -> f32 {
    1.8
}

fn def_speed() -> f32 {
    6.5
}
fn def_scroll() -> f32 {
    1.0
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            speed: def_speed(),
            scroll_speed: def_scroll(),
            fullscreen: false,
            tablet_zoom: def_zoom(),
            audio_offset_ms: 0.0,
            note_guides: false,
            x_tolerance: def_xtol(),
            mouse_absolute: false,
            line_cursor: true,
            rmb_pen_press: false,
            mouse_offset_ms: 0.0,
            tablet_offset_ms: 0.0,
            tablet_press_threshold: 0,
            volume: def_volume(),
            hitsound_mode: 0,
            hitsound_bank: 0,
            hitsound_tonal: def_hitsound_tonal(),
            hitsound_attack: def_hitsound_attack(),
            slide_latch: false,
            hitsound_volume: def_hit_volume(),
        }
    }
}

impl Settings {
    /// Привести значения к допустимым диапазонам (защита от битого json и
    /// от выхода за границы при правке в экране настроек).
    pub fn sanitize(&mut self) {
        self.speed = (self.speed.clamp(0.5, 9.5) * 10.0).round() / 10.0;
        self.scroll_speed = (self.scroll_speed.clamp(0.25, 5.0) * 100.0).round() / 100.0;
        self.tablet_zoom = (self.tablet_zoom.clamp(0.5, 4.0) * 100.0).round() / 100.0;
        self.audio_offset_ms = self.audio_offset_ms.clamp(-500.0, 500.0).round();
        self.x_tolerance = (self.x_tolerance.clamp(0.1, 6.0) * 100.0).round() / 100.0;
        self.mouse_offset_ms = self.mouse_offset_ms.clamp(-250.0, 250.0).round();
        self.tablet_offset_ms = self.tablet_offset_ms.clamp(-250.0, 250.0).round();
        self.tablet_press_threshold = self.tablet_press_threshold.clamp(0, 255);
        self.volume = (self.volume.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        self.hitsound_mode = self.hitsound_mode.min(4);
        self.hitsound_bank = crate::hitsound::bank_index(self.hitsound_bank) as u8;
        self.hitsound_tonal = (self.hitsound_tonal.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        self.hitsound_attack = (self.hitsound_attack.clamp(0.0, 1.5) * 20.0).round() / 20.0;
        self.hitsound_volume =
            (self.hitsound_volume.clamp(0.0, 1.0) * 100.0).round() / 100.0;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn hitsound_offset_clamps_in_ms_not_seconds() {
        assert!((super::hitsound_offset_seconds(15.0) - 0.015).abs() < 1e-6);
        assert!((super::hitsound_offset_seconds(-30.0) + 0.030).abs() < 1e-6);
        assert!((super::hitsound_offset_seconds(1000.0) - 0.100).abs() < 1e-6);
        assert!((super::hitsound_offset_seconds(-1000.0) + 0.060).abs() < 1e-6);
        assert_eq!(super::hitsound_offset_seconds(f32::NAN), 0.0);
    }

    use super::*;

    /// Новые опции по умолчанию выключены; старый settings.json без них
    /// читается (serde default = false), а включённые значения переживают
    /// round-trip файла.
    #[test]
    fn cursor_options_default_and_round_trip() {
        let d = Settings::default();
        assert!(d.line_cursor && !d.rmb_pen_press);
        let old: Settings = serde_json::from_str(r#"{"speed":6.5,"mouse_absolute":true}"#)
            .expect("old settings file");
        assert!(old.line_cursor && !old.rmb_pen_press);
        let on = Settings {
            line_cursor: true,
            rmb_pen_press: true,
            ..Settings::default()
        };
        let text = serde_json::to_string(&on).unwrap();
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert!(back.line_cursor && back.rmb_pen_press);

        let hs = Settings {
            hitsound_mode: 3,
            hitsound_bank: 4,
            hitsound_tonal: 0.25,
            hitsound_attack: 0.8,
            slide_latch: true,
            hitsound_volume: 0.4,
            ..Settings::default()
        };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&hs).unwrap()).unwrap();
        assert_eq!(back.hitsound_mode, 3);
        assert_eq!(back.hitsound_bank, 4);
        assert!((back.hitsound_tonal - 0.25).abs() < 1e-6);
        assert!((back.hitsound_attack - 0.8).abs() < 1e-6);
        assert!(back.slide_latch);
        assert!((back.hitsound_volume - 0.4).abs() < 1e-6);
    }
}

fn def_true() -> bool {
    true
}

const PATH: &str = "data/settings.json";

/// Per-song piano-tone overrides: `"song:diff" -> tonal 0..1`.
/// A song that already has the same piano line (rac05, AD:PIANO) can be kept
/// quieter while the rest keep the global value.
/// Per-song hitsound timing offset in ms (positive = play later). Used when
/// the chart grid sits slightly before/after the audio; it affects only the
/// click/tonal layer, not judgement or note visuals.
/// Clamp and convert a per-song offset from milliseconds to seconds.
pub fn hitsound_offset_seconds(ms: f32) -> f32 {
    if !ms.is_finite() {
        return 0.0;
    }
    ms.clamp(-60.0, 100.0) / 1000.0
}

pub fn load_song_offsets() -> std::collections::HashMap<String, f32> {
    std::fs::read_to_string("data/hitsound_offsets.json")
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn load_song_tonal() -> std::collections::HashMap<String, f32> {
    std::fs::read_to_string("data/hitsound_songs.json")
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_song_tonal(map: &std::collections::HashMap<String, f32>) {
    if let Ok(t) = serde_json::to_string_pretty(map) {
        let _ = std::fs::write("data/hitsound_songs.json", t + "\n");
    }
}

pub fn load() -> Settings {
    let mut s: Settings = std::fs::read_to_string(PATH)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    s.sanitize();
    s
}

pub fn save(s: &Settings) {
    let mut s = *s;
    s.sanitize();
    if let Ok(t) = serde_json::to_string_pretty(&s) {
        let _ = std::fs::write(PATH, t);
    }
}