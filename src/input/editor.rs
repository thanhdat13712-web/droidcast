//! Visual HUD keymap editor state machine operating in normalized `[0.0, 1.0]` coordinates.

use sdl2::keyboard::Scancode;

use crate::config::{AppConfig, KeyBindingConfig, parse_scancode, scancode_to_name};

const BADGE_HIT_RX: f32 = 0.025;
const BADGE_HIT_RY: f32 = 0.035;
const COORD_MIN: f32 = 0.01;
const COORD_MAX: f32 = 0.99;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorTarget {
    Joystick,
    MouseLook,
    LeftFire,
    RightScope,
    KeyBinding(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorKeyResult {
    None,
    Cancelled,
    Rejected(&'static str),
    Added(String),
    Updated(String),
    Deleted(String),
}

#[derive(Debug, Default)]
pub struct HudEditor {
    pub active: bool,
    pub selected: Option<EditorTarget>,
    pub dragging: Option<EditorTarget>,
    pub drag_offset: (f32, f32),
    pub pending_add_pos: Option<(f32, f32)>,
    pub dirty: bool,
}

impl HudEditor {
    pub fn reset_selection(&mut self) {
        self.selected = None;
        self.dragging = None;
        self.pending_add_pos = None;
        self.drag_offset = (0.0, 0.0);
    }

    /// Hit-tests HUD elements in priority order: key bindings (topmost) -> mouse buttons -> joystick -> mouse look.
    pub fn hit_test(cfg: &AppConfig, nx: f32, ny: f32) -> Option<EditorTarget> {
        for (idx, binding) in cfg.key_bindings.iter().enumerate().rev() {
            if (nx - binding.nx).abs() <= BADGE_HIT_RX && (ny - binding.ny).abs() <= BADGE_HIT_RY {
                return Some(EditorTarget::KeyBinding(idx));
            }
        }

        if (nx - cfg.mouse_buttons.left_fire.nx).abs() <= BADGE_HIT_RX
            && (ny - cfg.mouse_buttons.left_fire.ny).abs() <= BADGE_HIT_RY
        {
            return Some(EditorTarget::LeftFire);
        }

        if (nx - cfg.mouse_buttons.right_scope.nx).abs() <= BADGE_HIT_RX
            && (ny - cfg.mouse_buttons.right_scope.ny).abs() <= BADGE_HIT_RY
        {
            return Some(EditorTarget::RightScope);
        }

        let jrx = cfg.joystick.radius_nx.max(0.03);
        let jry = cfg.joystick.radius_ny.max(0.04);
        let jdx = (nx - cfg.joystick.center_nx) / jrx;
        let jdy = (ny - cfg.joystick.center_ny) / jry;
        if jdx * jdx + jdy * jdy <= 1.0 {
            return Some(EditorTarget::Joystick);
        }

        if (nx - cfg.mouse_look.anchor_nx).abs() <= cfg.mouse_look.bound_radius_nx
            && (ny - cfg.mouse_look.anchor_ny).abs() <= cfg.mouse_look.bound_radius_ny
        {
            return Some(EditorTarget::MouseLook);
        }

        None
    }

    /// Selects and starts dragging the element under `(nx, ny)` while preserving grab offset.
    pub fn on_left_down(&mut self, cfg: &AppConfig, nx: f32, ny: f32) {
        self.pending_add_pos = None;
        let hit = Self::hit_test(cfg, nx, ny);
        self.selected = hit;
        self.dragging = hit;
        self.drag_offset = match hit {
            Some(target) => {
                let (tx, ty) = target_center(cfg, target);
                (tx - nx, ty - ny)
            }
            None => (0.0, 0.0),
        };
    }

    /// Moves the currently dragged element in normalized coordinates, returning `true` if `cfg` changed.
    pub fn on_mouse_move(&mut self, cfg: &mut AppConfig, nx: f32, ny: f32) -> bool {
        let Some(target) = self.dragging else {
            return false;
        };

        let new_x = (nx + self.drag_offset.0).clamp(COORD_MIN, COORD_MAX);
        let new_y = (ny + self.drag_offset.1).clamp(COORD_MIN, COORD_MAX);

        match target {
            EditorTarget::Joystick => {
                cfg.joystick.center_nx = new_x;
                cfg.joystick.center_ny = new_y;
            }
            EditorTarget::MouseLook => {
                cfg.mouse_look.anchor_nx = new_x;
                cfg.mouse_look.anchor_ny = new_y;
            }
            EditorTarget::LeftFire => {
                cfg.mouse_buttons.left_fire.nx = new_x;
                cfg.mouse_buttons.left_fire.ny = new_y;
            }
            EditorTarget::RightScope => {
                cfg.mouse_buttons.right_scope.nx = new_x;
                cfg.mouse_buttons.right_scope.ny = new_y;
            }
            EditorTarget::KeyBinding(idx) => {
                if let Some(binding) = cfg.key_bindings.get_mut(idx) {
                    binding.nx = new_x;
                    binding.ny = new_y;
                } else {
                    self.dragging = None;
                    return false;
                }
            }
        }

        self.dirty = true;
        true
    }

    pub fn on_left_up(&mut self) {
        self.dragging = None;
    }

    /// Marks `(nx, ny)` as a pending key-bind location for the next keypress.
    pub fn on_right_down(&mut self, nx: f32, ny: f32) {
        self.selected = None;
        self.dragging = None;
        self.pending_add_pos = Some((nx.clamp(COORD_MIN, COORD_MAX), ny.clamp(COORD_MIN, COORD_MAX)));
    }

    /// Resizes `Joystick` or `MouseLook` bounds by `±5%` per scroll step.
    pub fn on_wheel(
        &mut self,
        cfg: &mut AppConfig,
        delta_y: i32,
        hover_nx: f32,
        hover_ny: f32,
    ) -> bool {
        if delta_y == 0 {
            return false;
        }
        let target = self.selected.or_else(|| Self::hit_test(cfg, hover_nx, hover_ny));
        let scale = 1.05_f32.powi(delta_y.clamp(-5, 5));

        match target {
            Some(EditorTarget::Joystick) => {
                cfg.joystick.radius_nx = (cfg.joystick.radius_nx * scale).clamp(0.03, 0.25);
                cfg.joystick.radius_ny = (cfg.joystick.radius_ny * scale).clamp(0.03, 0.25);
                self.dirty = true;
                true
            }
            Some(EditorTarget::MouseLook) => {
                cfg.mouse_look.bound_radius_nx =
                    (cfg.mouse_look.bound_radius_nx * scale).clamp(0.05, 0.45);
                cfg.mouse_look.bound_radius_ny =
                    (cfg.mouse_look.bound_radius_ny * scale).clamp(0.05, 0.45);
                self.dirty = true;
                true
            }
            _ => false,
        }
    }

    /// Handles pending key addition or `Delete`/`Backspace` removal of the selected key binding.
    pub fn on_key_down(&mut self, cfg: &mut AppConfig, sc: Scancode) -> EditorKeyResult {
        if let Some((nx, ny)) = self.pending_add_pos {
            if sc == Scancode::Escape {
                self.pending_add_pos = None;
                return EditorKeyResult::Cancelled;
            }
            if is_reserved_scancode(sc) {
                return EditorKeyResult::Rejected("RESERVED KEY");
            }
            let Some(key_name) = scancode_to_name(sc) else {
                return EditorKeyResult::Rejected("UNSUPPORTED KEY");
            };

            self.pending_add_pos = None;
            if let Some((existing_idx, existing)) = cfg
                .key_bindings
                .iter_mut()
                .enumerate()
                .find(|(_, b)| parse_scancode(&b.key).ok() == Some(sc))
            {
                existing.nx = nx;
                existing.ny = ny;
                self.selected = Some(EditorTarget::KeyBinding(existing_idx));
                self.dirty = true;
                return EditorKeyResult::Updated(key_name.to_string());
            }

            let new_idx = cfg.key_bindings.len();
            cfg.key_bindings.push(KeyBindingConfig {
                key: key_name.to_string(),
                label: key_name.to_string(),
                nx,
                ny,
            });
            self.selected = Some(EditorTarget::KeyBinding(new_idx));
            self.dirty = true;
            return EditorKeyResult::Added(key_name.to_string());
        }

        if matches!(sc, Scancode::Delete | Scancode::Backspace) {
            if let Some(EditorTarget::KeyBinding(idx)) = self.selected {
                if idx < cfg.key_bindings.len() {
                    let removed = cfg.key_bindings.remove(idx);
                    self.selected = None;
                    self.dragging = None;
                    self.dirty = true;
                    return EditorKeyResult::Deleted(removed.key);
                }
            }
        }

        EditorKeyResult::None
    }
}

fn is_reserved_scancode(sc: Scancode) -> bool {
    matches!(
        sc,
        Scancode::F1
            | Scancode::F2
            | Scancode::F3
            | Scancode::F5
            | Scancode::F11
            | Scancode::W
            | Scancode::A
            | Scancode::S
            | Scancode::D
    )
}

fn target_center(cfg: &AppConfig, target: EditorTarget) -> (f32, f32) {
    match target {
        EditorTarget::Joystick => (cfg.joystick.center_nx, cfg.joystick.center_ny),
        EditorTarget::MouseLook => (cfg.mouse_look.anchor_nx, cfg.mouse_look.anchor_ny),
        EditorTarget::LeftFire => (
            cfg.mouse_buttons.left_fire.nx,
            cfg.mouse_buttons.left_fire.ny,
        ),
        EditorTarget::RightScope => (
            cfg.mouse_buttons.right_scope.nx,
            cfg.mouse_buttons.right_scope.ny,
        ),
        EditorTarget::KeyBinding(idx) => cfg
            .key_bindings
            .get(idx)
            .map(|b| (b.nx, b.ny))
            .unwrap_or((0.5, 0.5)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_test_prioritizes_key_bindings_over_overlapping_mouse_look() {
        let mut cfg = AppConfig::default();
        // Place a key binding directly inside MouseLook safe box
        cfg.key_bindings.push(KeyBindingConfig {
            key: "E".to_string(),
            label: "Peek".to_string(),
            nx: cfg.mouse_look.anchor_nx,
            ny: cfg.mouse_look.anchor_ny,
        });
        let last_idx = cfg.key_bindings.len() - 1;

        assert_eq!(
            HudEditor::hit_test(&cfg, cfg.mouse_look.anchor_nx, cfg.mouse_look.anchor_ny),
            Some(EditorTarget::KeyBinding(last_idx))
        );
        // Slightly off the badge but still inside MouseLook box -> MouseLook
        assert_eq!(
            HudEditor::hit_test(&cfg, cfg.mouse_look.anchor_nx - 0.08, cfg.mouse_look.anchor_ny),
            Some(EditorTarget::MouseLook)
        );
    }

    #[test]
    fn drag_preserves_offset_and_clamps_to_screen() {
        let mut cfg = AppConfig::default();
        let mut ed = HudEditor {
            active: true,
            ..Default::default()
        };

        let target_x = cfg.mouse_buttons.left_fire.nx;
        let target_y = cfg.mouse_buttons.left_fire.ny;
        ed.on_left_down(&cfg, target_x + 0.01, target_y - 0.01);
        assert_eq!(ed.selected, Some(EditorTarget::LeftFire));

        assert!(ed.on_mouse_move(&mut cfg, 0.50, 0.50));
        assert!((cfg.mouse_buttons.left_fire.nx - 0.49).abs() < 1e-4);
        assert!((cfg.mouse_buttons.left_fire.ny - 0.51).abs() < 1e-4);
        assert!(ed.dirty);

        // Clamp far past screen edges
        assert!(ed.on_mouse_move(&mut cfg, 2.0, -1.0));
        assert_eq!(cfg.mouse_buttons.left_fire.nx, COORD_MAX);
        assert_eq!(cfg.mouse_buttons.left_fire.ny, COORD_MIN);

        ed.on_left_up();
        assert!(!ed.on_mouse_move(&mut cfg, 0.2, 0.2));
    }

    #[test]
    fn right_click_add_duplicate_update_reserved_reject_and_delete() {
        let mut cfg = AppConfig::default();
        let initial_len = cfg.key_bindings.len();
        let mut ed = HudEditor {
            active: true,
            ..Default::default()
        };

        // Right click -> reserved key rejected, pending_add_pos stays active
        ed.on_right_down(0.40, 0.30);
        assert_eq!(
            ed.on_key_down(&mut cfg, Scancode::W),
            EditorKeyResult::Rejected("RESERVED KEY")
        );
        assert!(ed.pending_add_pos.is_some());

        // Press Q -> adds new binding
        assert_eq!(
            ed.on_key_down(&mut cfg, Scancode::Q),
            EditorKeyResult::Added("Q".to_string())
        );
        assert_eq!(cfg.key_bindings.len(), initial_len + 1);
        assert_eq!(ed.selected, Some(EditorTarget::KeyBinding(initial_len)));
        assert!(ed.dirty);

        // Right click elsewhere & press Q -> updates existing binding instead of duplicating
        ed.on_right_down(0.55, 0.45);
        assert_eq!(
            ed.on_key_down(&mut cfg, Scancode::Q),
            EditorKeyResult::Updated("Q".to_string())
        );
        assert_eq!(cfg.key_bindings.len(), initial_len + 1);
        assert!((cfg.key_bindings[initial_len].nx - 0.55).abs() < 1e-4);

        // Delete removes selected KeyBinding
        assert_eq!(
            ed.on_key_down(&mut cfg, Scancode::Delete),
            EditorKeyResult::Deleted("Q".to_string())
        );
        assert_eq!(cfg.key_bindings.len(), initial_len);
        assert_eq!(ed.selected, None);
    }

    #[test]
    fn wheel_resizes_joystick_and_mouse_look_with_clamping() {
        let mut cfg = AppConfig::default();
        let mut ed = HudEditor {
            active: true,
            selected: Some(EditorTarget::Joystick),
            ..Default::default()
        };

        let old_r = cfg.joystick.radius_nx;
        assert!(ed.on_wheel(&mut cfg, 1, 0.0, 0.0));
        assert!(cfg.joystick.radius_nx > old_r);

        // Huge negative wheel clamps at 0.03
        for _ in 0..20 {
            ed.on_wheel(&mut cfg, -5, 0.0, 0.0);
        }
        assert_eq!(cfg.joystick.radius_nx, 0.03);

        // MouseLook clamps at 0.45 max
        ed.selected = Some(EditorTarget::MouseLook);
        for _ in 0..20 {
            ed.on_wheel(&mut cfg, 5, 0.0, 0.0);
        }
        assert_eq!(cfg.mouse_look.bound_radius_ny, 0.45);
    }
}
