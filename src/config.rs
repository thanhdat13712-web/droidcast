//! Normalized TOML keymap configuration and SDL2 scancode resolution.

use std::io::ErrorKind;
use std::path::Path;

use sdl2::keyboard::Scancode;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::{info, warn};

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read/write keymap config: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse TOML keymap config: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("failed to serialize TOML keymap config: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("unknown SDL scancode name in config: '{0}'")]
    UnknownScancode(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
pub struct NormalizedPoint {
    pub nx: f32,
    pub ny: f32,
}

impl NormalizedPoint {
    /// Converts normalized `[0.0, 1.0]` coordinates into clamped Android pixel coordinates.
    pub fn to_pixels(self, width: u16, height: u16) -> (i32, i32) {
        let max_x = width.saturating_sub(1) as f32;
        let max_y = height.saturating_sub(1) as f32;
        let x = (self.nx.clamp(0.0, 1.0) * width as f32)
            .round()
            .clamp(0.0, max_x) as i32;
        let y = (self.ny.clamp(0.0, 1.0) * height as f32)
            .round()
            .clamp(0.0, max_y) as i32;
        (x, y)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct AppConfig {
    pub toggle_keys: Vec<String>,
    pub mouse_look: MouseLookConfig,
    pub joystick: JoystickConfig,
    pub mouse_buttons: MouseButtonsConfig,
    pub key_bindings: Vec<KeyBindingConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            toggle_keys: vec!["F1".to_string(), "RCtrl".to_string()],
            mouse_look: MouseLookConfig::default(),
            joystick: JoystickConfig::default(),
            mouse_buttons: MouseButtonsConfig::default(),
            key_bindings: default_key_bindings(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct MouseLookConfig {
    pub anchor_nx: f32,
    pub anchor_ny: f32,
    pub bound_radius_nx: f32,
    pub bound_radius_ny: f32,
    pub sensitivity_x: f32,
    pub sensitivity_y: f32,
    pub reset_delay_us: u64,
    pub anchor_jitter_px: u16,
}

impl Default for MouseLookConfig {
    fn default() -> Self {
        Self {
            anchor_nx: 0.68,
            anchor_ny: 0.50,
            bound_radius_nx: 0.16,
            bound_radius_ny: 0.28,
            sensitivity_x: 1.25,
            sensitivity_y: 1.45,
            reset_delay_us: 2500,
            anchor_jitter_px: 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct JoystickConfig {
    pub center_nx: f32,
    pub center_ny: f32,
    pub radius_nx: f32,
    pub radius_ny: f32,
    pub sprint_multiplier: f32,
}

impl Default for JoystickConfig {
    fn default() -> Self {
        Self {
            center_nx: 0.14,
            center_ny: 0.74,
            radius_nx: 0.08,
            radius_ny: 0.14,
            sprint_multiplier: 1.35,
        }
    }
}

fn default_fire_drag() -> bool {
    true
}

fn default_fire_smoothing() -> f32 {
    0.35
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct MouseButtonsConfig {
    #[serde(default = "default_fire_drag")]
    pub fire_drag: bool,
    #[serde(default)]
    pub fire_sensitivity_x: Option<f32>,
    #[serde(default)]
    pub fire_sensitivity_y: Option<f32>,
    #[serde(default = "default_fire_smoothing")]
    pub fire_smoothing: f32,
    pub left_fire: NormalizedPoint,
    pub right_scope: NormalizedPoint,
}

impl Default for MouseButtonsConfig {
    fn default() -> Self {
        Self {
            fire_drag: true,
            fire_sensitivity_x: None,
            fire_sensitivity_y: None,
            fire_smoothing: default_fire_smoothing(),
            left_fire: NormalizedPoint { nx: 0.88, ny: 0.78 },
            right_scope: NormalizedPoint { nx: 0.93, ny: 0.44 },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct KeyBindingConfig {
    pub key: String,
    pub label: String,
    pub nx: f32,
    pub ny: f32,
}

impl KeyBindingConfig {
    pub fn point(&self) -> NormalizedPoint {
        NormalizedPoint {
            nx: self.nx,
            ny: self.ny,
        }
    }
}

fn default_key_bindings() -> Vec<KeyBindingConfig> {
    let entries = [
        ("Space", "Jump", 0.91, 0.65),
        ("C", "Crouch", 0.86, 0.86),
        ("Z", "Prone", 0.79, 0.88),
        ("R", "Reload", 0.74, 0.80),
        ("1", "Weapon 1", 0.80, 0.14),
        ("2", "Weapon 2", 0.86, 0.14),
        ("3", "Weapon 3", 0.92, 0.14),
        ("4", "Medkit", 0.26, 0.86),
        ("G", "Grenade", 0.33, 0.86),
        ("F", "Loot/Interact", 0.62, 0.58),
        ("Tab", "Backpack", 0.08, 0.56),
    ];
    entries
        .into_iter()
        .map(|(key, label, nx, ny)| KeyBindingConfig {
            key: key.to_string(),
            label: label.to_string(),
            nx,
            ny,
        })
        .collect()
}

impl AppConfig {
    /// Loads and validates an [`AppConfig`] from a TOML file.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let content = std::fs::read_to_string(path)?;
        let cfg: Self = toml::from_str(&content)?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Loads `path`, or falls back to [`AppConfig::default`] with a warning if the file is absent.
    pub fn load_or_default(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let path_ref = path.as_ref();
        match Self::load(path_ref) {
            Ok(cfg) => {
                info!(path = %path_ref.display(), bindings = cfg.key_bindings.len(), "loaded keymap profile");
                Ok(cfg)
            }
            Err(ConfigError::Io(err)) if err.kind() == ErrorKind::NotFound => {
                warn!(path = %path_ref.display(), "keymap profile not found; using built-in defaults");
                Ok(Self::default())
            }
            Err(err) => Err(err),
        }
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        for key in &self.toggle_keys {
            parse_scancode(key)?;
        }
        for binding in &self.key_bindings {
            parse_scancode(&binding.key)?;
        }
        Ok(())
    }

    /// Serializes this configuration as pretty TOML and writes it to `path`.
    pub fn save_to_path(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let encoded = toml::to_string_pretty(self)?;
        std::fs::write(path, encoded)?;
        Ok(())
    }
}

/// Maps a TOML key name (including common aliases like `"RCtrl"`) to an SDL [`Scancode`].
pub fn parse_scancode(name: &str) -> Result<Scancode, ConfigError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(ConfigError::UnknownScancode(name.to_string()));
    }

    let aliased = match trimmed.to_ascii_lowercase().as_str() {
        "rctrl" | "rightctrl" | "right_ctrl" | "right ctrl" => Some(Scancode::RCtrl),
        "lctrl" | "leftctrl" | "left_ctrl" | "left ctrl" | "ctrl" => Some(Scancode::LCtrl),
        "lshift" | "leftshift" | "left_shift" | "left shift" | "shift" => Some(Scancode::LShift),
        "rshift" | "rightshift" | "right_shift" | "right shift" => Some(Scancode::RShift),
        "lalt" | "leftalt" | "left_alt" | "left alt" | "alt" => Some(Scancode::LAlt),
        "ralt" | "rightalt" | "right_alt" | "right alt" => Some(Scancode::RAlt),
        "esc" | "escape" => Some(Scancode::Escape),
        "enter" | "return" => Some(Scancode::Return),
        "space" | "spacebar" => Some(Scancode::Space),
        "tab" => Some(Scancode::Tab),
        "backspace" => Some(Scancode::Backspace),
        "del" | "delete" => Some(Scancode::Delete),
        "tilde" | "grave" | "`" => Some(Scancode::Grave),
        "minus" | "-" => Some(Scancode::Minus),
        "equals" | "=" => Some(Scancode::Equals),
        "leftbracket" | "left_bracket" | "[" => Some(Scancode::LeftBracket),
        "rightbracket" | "right_bracket" | "]" => Some(Scancode::RightBracket),
        "semicolon" | ";" => Some(Scancode::Semicolon),
        "apostrophe" | "'" => Some(Scancode::Apostrophe),
        "comma" | "," => Some(Scancode::Comma),
        "period" | "." => Some(Scancode::Period),
        "slash" | "/" => Some(Scancode::Slash),
        "capslock" | "caps_lock" | "caps lock" => Some(Scancode::CapsLock),
        "up" => Some(Scancode::Up),
        "down" => Some(Scancode::Down),
        "left" => Some(Scancode::Left),
        "right" => Some(Scancode::Right),
        _ => None,
    };

    if let Some(sc) = aliased {
        return Ok(sc);
    }

    Scancode::from_name(trimmed).ok_or_else(|| ConfigError::UnknownScancode(name.to_string()))
}

/// Converts common gameplay SDL [`Scancode`]s into canonical TOML-friendly key names.
pub fn scancode_to_name(sc: Scancode) -> Option<&'static str> {
    Some(match sc {
        Scancode::A => "A",
        Scancode::B => "B",
        Scancode::C => "C",
        Scancode::D => "D",
        Scancode::E => "E",
        Scancode::F => "F",
        Scancode::G => "G",
        Scancode::H => "H",
        Scancode::I => "I",
        Scancode::J => "J",
        Scancode::K => "K",
        Scancode::L => "L",
        Scancode::M => "M",
        Scancode::N => "N",
        Scancode::O => "O",
        Scancode::P => "P",
        Scancode::Q => "Q",
        Scancode::R => "R",
        Scancode::S => "S",
        Scancode::T => "T",
        Scancode::U => "U",
        Scancode::V => "V",
        Scancode::W => "W",
        Scancode::X => "X",
        Scancode::Y => "Y",
        Scancode::Z => "Z",
        Scancode::Num0 => "0",
        Scancode::Num1 => "1",
        Scancode::Num2 => "2",
        Scancode::Num3 => "3",
        Scancode::Num4 => "4",
        Scancode::Num5 => "5",
        Scancode::Num6 => "6",
        Scancode::Num7 => "7",
        Scancode::Num8 => "8",
        Scancode::Num9 => "9",
        Scancode::Space => "Space",
        Scancode::Tab => "Tab",
        Scancode::LShift => "LShift",
        Scancode::RShift => "RShift",
        Scancode::LCtrl => "LCtrl",
        Scancode::RCtrl => "RCtrl",
        Scancode::LAlt => "LAlt",
        Scancode::RAlt => "RAlt",
        Scancode::Grave => "Grave",
        Scancode::Minus => "Minus",
        Scancode::Equals => "Equals",
        Scancode::LeftBracket => "LeftBracket",
        Scancode::RightBracket => "RightBracket",
        Scancode::Semicolon => "Semicolon",
        Scancode::Apostrophe => "Apostrophe",
        Scancode::Comma => "Comma",
        Scancode::Period => "Period",
        Scancode::Slash => "Slash",
        Scancode::F4 => "F4",
        Scancode::F6 => "F6",
        Scancode::F7 => "F7",
        Scancode::F8 => "F8",
        Scancode::F9 => "F9",
        Scancode::F10 => "F10",
        Scancode::F11 => "F11",
        Scancode::F12 => "F12",
        Scancode::CapsLock => "CapsLock",
        Scancode::Up => "Up",
        Scancode::Down => "Down",
        Scancode::Left => "Left",
        Scancode::Right => "Right",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bundled_free_fire_profile_and_resolves_scancodes() {
        let toml_src = include_str!("../profiles/free_fire.toml");
        let cfg: AppConfig = toml::from_str(toml_src).unwrap();
        cfg.validate().unwrap();

        assert_eq!(cfg.toggle_keys, vec!["F1", "RCtrl"]);
        assert_eq!(parse_scancode("F1").unwrap(), Scancode::F1);
        assert_eq!(parse_scancode("RCtrl").unwrap(), Scancode::RCtrl);
        assert_eq!(parse_scancode("Space").unwrap(), Scancode::Space);
        assert_eq!(parse_scancode("Tab").unwrap(), Scancode::Tab);
        assert!(cfg.key_bindings.len() >= 11);
        assert!(cfg.mouse_buttons.fire_drag);
        assert_eq!(cfg.mouse_buttons.fire_sensitivity_x, Some(0.875));
        assert_eq!(cfg.mouse_buttons.fire_sensitivity_y, Some(1.45));
        assert!((cfg.mouse_buttons.fire_smoothing - 0.35).abs() < 1e-6);
    }

    #[test]
    fn unknown_scancode_returns_error() {
        let err = parse_scancode("NoSuchKey123").unwrap_err();
        assert!(matches!(err, ConfigError::UnknownScancode(_)));
    }

    #[test]
    fn load_missing_file_falls_back_to_default() {
        let cfg = AppConfig::load_or_default("/nonexistent/droidcast_missing_profile.toml").unwrap();
        assert_eq!(cfg.toggle_keys, vec!["F1", "RCtrl"]);
        assert_eq!(cfg.key_bindings.len(), 11);
    }

    #[test]
    fn scancode_name_round_trips_every_supported_key() {
        let keys = [
            Scancode::A,
            Scancode::Q,
            Scancode::Z,
            Scancode::Num0,
            Scancode::Num9,
            Scancode::Space,
            Scancode::Tab,
            Scancode::LShift,
            Scancode::RShift,
            Scancode::LCtrl,
            Scancode::RCtrl,
            Scancode::LAlt,
            Scancode::RAlt,
            Scancode::Grave,
            Scancode::Minus,
            Scancode::Equals,
            Scancode::LeftBracket,
            Scancode::RightBracket,
            Scancode::Semicolon,
            Scancode::Apostrophe,
            Scancode::Comma,
            Scancode::Period,
            Scancode::Slash,
            Scancode::F4,
            Scancode::F6,
            Scancode::F12,
            Scancode::CapsLock,
            Scancode::Up,
            Scancode::Down,
            Scancode::Left,
            Scancode::Right,
        ];
        for sc in keys {
            let name = scancode_to_name(sc).expect("supported key should have canonical name");
            assert_eq!(parse_scancode(name).unwrap(), sc, "failed on {name}");
        }
        assert_eq!(scancode_to_name(Scancode::Escape), None);
    }

    #[test]
    fn app_config_serialize_save_and_reload_round_trip() {
        let mut cfg = AppConfig::default();
        cfg.joystick.center_nx = 0.22;
        cfg.key_bindings.push(KeyBindingConfig {
            key: "Q".to_string(),
            label: "Q".to_string(),
            nx: 0.45,
            ny: 0.35,
        });

        let tmp_dir = std::env::temp_dir().join("droidcast_rs_test_cfg");
        let path = tmp_dir.join("profile.toml");
        cfg.save_to_path(&path).unwrap();

        let reloaded = AppConfig::load(&path).unwrap();
        assert_eq!(reloaded, cfg);

        cfg.mouse_buttons.fire_sensitivity_x = Some(0.875);
        cfg.mouse_buttons.fire_sensitivity_y = Some(1.45);
        cfg.mouse_buttons.fire_smoothing = 0.4;
        cfg.save_to_path(&path).unwrap();

        let reloaded_fire = AppConfig::load(&path).unwrap();
        assert_eq!(reloaded_fire, cfg);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
