//! Multi-touch pointer manager, WASD virtual joystick, and Shooting/Cursor mode input mapper.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use sdl2::keyboard::Scancode;
use sdl2::mouse::MouseButton;
use tracing::{trace, warn};

use crate::adb::protocol::{TouchAction, TouchEvent};
use crate::config::{AppConfig, ConfigError, NormalizedPoint, parse_scancode};
use crate::input::mouse_look::MouseLookController;

#[allow(unused_imports)]
pub use crate::input::mouse_look::POINTER_ID_MOUSE_LOOK;

pub const POINTER_ID_DIRECT_MOUSE: i64 = 100;
pub const POINTER_ID_JOYSTICK: i64 = 101;
pub const POINTER_ID_FIRE: i64 = 103;
pub const POINTER_ID_SCOPE: i64 = 104;
pub const POINTER_ID_KEY_BASE: i64 = 200;
pub const MAX_ACTIVE_POINTERS: usize = 10;

pub struct InputManager {
    config: AppConfig,
    toggle_scancodes: HashSet<Scancode>,
    key_map: HashMap<Scancode, usize>,
    shooting_mode: bool,
    screen_width: u16,
    screen_height: u16,
    w_down: bool,
    a_down: bool,
    s_down: bool,
    d_down: bool,
    last_horiz: Option<i8>,
    last_vert: Option<i8>,
    lshift_down: bool,
    joystick_active: Option<(i32, i32)>,
    active_keys: HashSet<usize>,
    fire_active: Option<(f32, f32)>,
    fire_smooth_dx: f32,
    fire_smooth_dy: f32,
    scope_active: Option<(i32, i32)>,
    direct_mouse_active: Option<(i32, i32)>,
    mouse_look: MouseLookController,
}

impl InputManager {
    pub fn new(config: AppConfig, screen_width: u16, screen_height: u16) -> Result<Self, ConfigError> {
        let mut toggle_scancodes = HashSet::new();
        for key in &config.toggle_keys {
            toggle_scancodes.insert(parse_scancode(key)?);
        }

        let mut key_map = HashMap::new();
        for (idx, binding) in config.key_bindings.iter().enumerate() {
            let sc = parse_scancode(&binding.key)?;
            trace!(key = %binding.key, label = %binding.label, idx, "registered key binding");
            key_map.insert(sc, idx);
        }

        let w = screen_width.max(1);
        let h = screen_height.max(1);
        let mouse_look = MouseLookController::new(config.mouse_look, w, h);

        Ok(Self {
            config,
            toggle_scancodes,
            key_map,
            shooting_mode: false,
            screen_width: w,
            screen_height: h,
            w_down: false,
            a_down: false,
            s_down: false,
            d_down: false,
            last_horiz: None,
            last_vert: None,
            lshift_down: false,
            joystick_active: None,
            active_keys: HashSet::new(),
            fire_active: None,
            fire_smooth_dx: 0.0,
            fire_smooth_dy: 0.0,
            scope_active: None,
            direct_mouse_active: None,
            mouse_look,
        })
    }

    pub fn shooting_mode(&self) -> bool {
        self.shooting_mode
    }

    pub fn screen_size(&self) -> (u16, u16) {
        (self.screen_width, self.screen_height)
    }

    pub fn is_toggle_key(&self, sc: Scancode) -> bool {
        self.toggle_scancodes.contains(&sc)
    }

    /// Toggles Shooting Mode, releasing all active pointers from the previous mode.
    pub fn toggle_shooting_mode(&mut self) -> (bool, Vec<TouchEvent>) {
        let events = self.release_active_touches();
        self.shooting_mode = !self.shooting_mode;
        (self.shooting_mode, events)
    }

    /// Exits Shooting Mode if currently active, releasing any active pointers.
    pub fn exit_shooting_mode(&mut self) -> Vec<TouchEvent> {
        if !self.shooting_mode {
            return Vec::new();
        }
        let events = self.release_active_touches();
        self.shooting_mode = false;
        events
    }

    /// Updates Android stream dimensions (e.g. portrait -> landscape rotation), releasing active touches.
    pub fn set_screen_size(&mut self, width: u16, height: u16) -> Vec<TouchEvent> {
        let w = width.max(1);
        let h = height.max(1);
        if self.screen_width == w && self.screen_height == h {
            return Vec::new();
        }
        let mut events = self.release_active_touches();
        self.screen_width = w;
        self.screen_height = h;
        events.extend(self.mouse_look.set_screen_size(w, h));
        events
    }

    /// Releases every active pointer (e.g. on FocusLost or shutdown) and exits Shooting Mode.
    pub fn release_all(&mut self) -> Vec<TouchEvent> {
        let events = self.release_active_touches();
        self.shooting_mode = false;
        events
    }

    /// Hot-reloads keymap configuration, releasing any currently held pointers while preserving mode/size.
    pub fn reload_config(&mut self, new_cfg: AppConfig) -> Vec<TouchEvent> {
        let mut events = self.release_active_touches();
        self.fire_smooth_dx = 0.0;
        self.fire_smooth_dy = 0.0;

        self.toggle_scancodes.clear();
        for key in &new_cfg.toggle_keys {
            if let Ok(sc) = parse_scancode(key) {
                self.toggle_scancodes.insert(sc);
            }
        }

        self.key_map.clear();
        for (idx, binding) in new_cfg.key_bindings.iter().enumerate() {
            if let Ok(sc) = parse_scancode(&binding.key) {
                trace!(key = %binding.key, label = %binding.label, idx, "reloaded key binding");
                self.key_map.insert(sc, idx);
            }
        }

        events.extend(self.mouse_look.update_config(new_cfg.mouse_look));
        self.config = new_cfg;
        events
    }

    pub fn on_key_down(&mut self, sc: Scancode) -> Vec<TouchEvent> {
        if !self.shooting_mode {
            return Vec::new();
        }

        if self.set_wasd_key(sc, true) {
            return self.update_joystick();
        }

        if let Some(&idx) = self.key_map.get(&sc) {
            if self.active_keys.contains(&idx) {
                return Vec::new();
            }
            if self.active_pointer_count() >= MAX_ACTIVE_POINTERS {
                warn!(
                    max = MAX_ACTIVE_POINTERS,
                    "max simultaneous touch pointers reached; ignoring key down"
                );
                return Vec::new();
            }
            self.active_keys.insert(idx);
            let (x, y) = self.config.key_bindings[idx]
                .point()
                .to_pixels(self.screen_width, self.screen_height);
            return vec![TouchEvent {
                action: TouchAction::Down,
                pointer_id: POINTER_ID_KEY_BASE + idx as i64,
                x,
                y,
                pressure: 1.0,
            }];
        }

        Vec::new()
    }

    pub fn on_key_up(&mut self, sc: Scancode) -> Vec<TouchEvent> {
        if !self.shooting_mode {
            return Vec::new();
        }

        if self.set_wasd_key(sc, false) {
            return self.update_joystick();
        }

        if let Some(&idx) = self.key_map.get(&sc) {
            if self.active_keys.remove(&idx) {
                let (x, y) = self.config.key_bindings[idx]
                    .point()
                    .to_pixels(self.screen_width, self.screen_height);
                return vec![TouchEvent {
                    action: TouchAction::Up,
                    pointer_id: POINTER_ID_KEY_BASE + idx as i64,
                    x,
                    y,
                    pressure: 0.0,
                }];
            }
        }

        Vec::new()
    }

    pub fn on_mouse_motion_relative(
        &mut self,
        raw_dx: i32,
        raw_dy: i32,
        now: Instant,
    ) -> Vec<TouchEvent> {
        if !self.shooting_mode {
            return Vec::new();
        }
        if self.config.mouse_buttons.fire_drag
            && let Some((ref mut fx, ref mut fy)) = self.fire_active
        {
            if raw_dx == 0 && raw_dy == 0 {
                return Vec::new();
            }
            let sens_x = self
                .config
                .mouse_buttons
                .fire_sensitivity_x
                .unwrap_or(self.config.mouse_look.sensitivity_x);
            let sens_y = self
                .config
                .mouse_buttons
                .fire_sensitivity_y
                .unwrap_or(self.config.mouse_look.sensitivity_y);
            let scaled_dx = raw_dx as f32 * sens_x;
            let scaled_dy = raw_dy as f32 * sens_y;

            let s = self.config.mouse_buttons.fire_smoothing.clamp(0.0, 0.85);
            let (move_dx, move_dy) = if s > 0.0 {
                let alpha = 1.0 - s;
                self.fire_smooth_dx = alpha * scaled_dx + s * self.fire_smooth_dx;
                self.fire_smooth_dy = alpha * scaled_dy + s * self.fire_smooth_dy;
                (self.fire_smooth_dx, self.fire_smooth_dy)
            } else {
                (scaled_dx, scaled_dy)
            };

            let max_x = self.screen_width.saturating_sub(2).max(1) as f32;
            let max_y = self.screen_height.saturating_sub(2).max(1) as f32;
            *fx = (*fx + move_dx).clamp(1.0, max_x);
            *fy = (*fy + move_dy).clamp(1.0, max_y);
            return vec![TouchEvent {
                action: TouchAction::Move,
                pointer_id: POINTER_ID_FIRE,
                x: fx.round() as i32,
                y: fy.round() as i32,
                pressure: 1.0,
            }];
        }
        self.mouse_look.on_motion(raw_dx, raw_dy, now)
    }

    pub fn on_mouse_button_shooting(&mut self, btn: MouseButton, down: bool) -> Vec<TouchEvent> {
        if !self.shooting_mode {
            return Vec::new();
        }

        match btn {
            MouseButton::Left => {
                if down {
                    if self.fire_active.is_some() {
                        return Vec::new();
                    }
                    self.fire_smooth_dx = 0.0;
                    self.fire_smooth_dy = 0.0;
                    let mut events = Vec::new();
                    if self.config.mouse_buttons.fire_drag {
                        events.extend(self.mouse_look.release());
                    }
                    if self.active_pointer_count() >= MAX_ACTIVE_POINTERS {
                        warn!(
                            max = MAX_ACTIVE_POINTERS,
                            "max simultaneous touch pointers reached; ignoring fire button"
                        );
                        return events;
                    }
                    let (x, y) = self
                        .config
                        .mouse_buttons
                        .left_fire
                        .to_pixels(self.screen_width, self.screen_height);
                    self.fire_active = Some((x as f32, y as f32));
                    events.push(TouchEvent {
                        action: TouchAction::Down,
                        pointer_id: POINTER_ID_FIRE,
                        x,
                        y,
                        pressure: 1.0,
                    });
                    events
                } else {
                    self.fire_smooth_dx = 0.0;
                    self.fire_smooth_dy = 0.0;
                    if let Some((fx, fy)) = self.fire_active.take() {
                        vec![TouchEvent {
                            action: TouchAction::Up,
                            pointer_id: POINTER_ID_FIRE,
                            x: fx.round() as i32,
                            y: fy.round() as i32,
                            pressure: 0.0,
                        }]
                    } else {
                        Vec::new()
                    }
                }
            }
            MouseButton::Right => {
                let pointer_count = self.active_pointer_count();
                if down {
                    if self.scope_active.is_some() {
                        return Vec::new();
                    }
                    if pointer_count >= MAX_ACTIVE_POINTERS {
                        warn!(
                            max = MAX_ACTIVE_POINTERS,
                            "max simultaneous touch pointers reached; ignoring mouse button"
                        );
                        return Vec::new();
                    }
                    let (x, y) = self
                        .config
                        .mouse_buttons
                        .right_scope
                        .to_pixels(self.screen_width, self.screen_height);
                    self.scope_active = Some((x, y));
                    vec![TouchEvent {
                        action: TouchAction::Down,
                        pointer_id: POINTER_ID_SCOPE,
                        x,
                        y,
                        pressure: 1.0,
                    }]
                } else if let Some((x, y)) = self.scope_active.take() {
                    vec![TouchEvent {
                        action: TouchAction::Up,
                        pointer_id: POINTER_ID_SCOPE,
                        x,
                        y,
                        pressure: 0.0,
                    }]
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        }
    }

    pub fn on_direct_mouse_down(&mut self, video_x: i32, video_y: i32) -> Vec<TouchEvent> {
        if self.shooting_mode || self.direct_mouse_active.is_some() {
            return Vec::new();
        }
        self.direct_mouse_active = Some((video_x, video_y));
        vec![TouchEvent {
            action: TouchAction::Down,
            pointer_id: POINTER_ID_DIRECT_MOUSE,
            x: video_x,
            y: video_y,
            pressure: 1.0,
        }]
    }

    pub fn on_direct_mouse_move(&mut self, video_x: i32, video_y: i32) -> Vec<TouchEvent> {
        if self.shooting_mode || self.direct_mouse_active.is_none() {
            return Vec::new();
        }
        self.direct_mouse_active = Some((video_x, video_y));
        vec![TouchEvent {
            action: TouchAction::Move,
            pointer_id: POINTER_ID_DIRECT_MOUSE,
            x: video_x,
            y: video_y,
            pressure: 1.0,
        }]
    }

    pub fn on_direct_mouse_up(&mut self, video_pos: Option<(i32, i32)>) -> Vec<TouchEvent> {
        if self.shooting_mode {
            return Vec::new();
        }
        let Some((prev_x, prev_y)) = self.direct_mouse_active.take() else {
            return Vec::new();
        };
        let (x, y) = video_pos.unwrap_or((prev_x, prev_y));
        vec![TouchEvent {
            action: TouchAction::Up,
            pointer_id: POINTER_ID_DIRECT_MOUSE,
            x,
            y,
            pressure: 0.0,
        }]
    }

    pub fn tick(&mut self, now: Instant) -> Vec<TouchEvent> {
        if !self.shooting_mode {
            return Vec::new();
        }
        self.mouse_look.tick(now)
    }

    fn set_wasd_key(&mut self, sc: Scancode, down: bool) -> bool {
        match sc {
            Scancode::W => {
                self.w_down = down;
                self.last_vert = if down {
                    Some(-1)
                } else if self.s_down {
                    Some(1)
                } else {
                    None
                };
            }
            Scancode::S => {
                self.s_down = down;
                self.last_vert = if down {
                    Some(1)
                } else if self.w_down {
                    Some(-1)
                } else {
                    None
                };
            }
            Scancode::A => {
                self.a_down = down;
                self.last_horiz = if down {
                    Some(-1)
                } else if self.d_down {
                    Some(1)
                } else {
                    None
                };
            }
            Scancode::D => {
                self.d_down = down;
                self.last_horiz = if down {
                    Some(1)
                } else if self.a_down {
                    Some(-1)
                } else {
                    None
                };
            }
            Scancode::LShift => self.lshift_down = down,
            _ => return false,
        }
        true
    }

    fn update_joystick(&mut self) -> Vec<TouchEvent> {
        let raw_vx = self.last_horiz.unwrap_or(0) as f32;
        let raw_vy = self.last_vert.unwrap_or(0) as f32;

        if raw_vx == 0.0 && raw_vy == 0.0 {
            if let Some((last_x, last_y)) = self.joystick_active.take() {
                return vec![TouchEvent {
                    action: TouchAction::Up,
                    pointer_id: POINTER_ID_JOYSTICK,
                    x: last_x,
                    y: last_y,
                    pressure: 0.0,
                }];
            }
            return Vec::new();
        }

        let len = (raw_vx * raw_vx + raw_vy * raw_vy).sqrt();
        let vx = raw_vx / len;
        let vy = raw_vy / len;

        let mult = if raw_vy < 0.0 && self.lshift_down {
            self.config.joystick.sprint_multiplier.max(1.0)
        } else {
            1.0
        };

        let w = self.screen_width as f32;
        let h = self.screen_height as f32;
        let (cx, cy) = NormalizedPoint {
            nx: self.config.joystick.center_nx,
            ny: self.config.joystick.center_ny,
        }
        .to_pixels(self.screen_width, self.screen_height);

        let target_x = (self.config.joystick.center_nx * w
            + vx * self.config.joystick.radius_nx * w * mult)
            .round()
            .clamp(0.0, self.screen_width.saturating_sub(1) as f32) as i32;
        let target_y = (self.config.joystick.center_ny * h
            + vy * self.config.joystick.radius_ny * h * mult)
            .round()
            .clamp(0.0, self.screen_height.saturating_sub(1) as f32) as i32;

        match self.joystick_active {
            None => {
                if self.active_pointer_count() >= MAX_ACTIVE_POINTERS {
                    warn!(
                        max = MAX_ACTIVE_POINTERS,
                        "max simultaneous touch pointers reached; ignoring joystick start"
                    );
                    return Vec::new();
                }
                self.joystick_active = Some((target_x, target_y));
                vec![
                    TouchEvent {
                        action: TouchAction::Down,
                        pointer_id: POINTER_ID_JOYSTICK,
                        x: cx,
                        y: cy,
                        pressure: 1.0,
                    },
                    TouchEvent {
                        action: TouchAction::Move,
                        pointer_id: POINTER_ID_JOYSTICK,
                        x: target_x,
                        y: target_y,
                        pressure: 1.0,
                    },
                ]
            }
            Some((prev_x, prev_y)) => {
                if prev_x == target_x && prev_y == target_y {
                    return Vec::new();
                }
                self.joystick_active = Some((target_x, target_y));
                vec![TouchEvent {
                    action: TouchAction::Move,
                    pointer_id: POINTER_ID_JOYSTICK,
                    x: target_x,
                    y: target_y,
                    pressure: 1.0,
                }]
            }
        }
    }

    fn release_active_touches(&mut self) -> Vec<TouchEvent> {
        let mut events = Vec::new();

        if let Some((x, y)) = self.direct_mouse_active.take() {
            events.push(TouchEvent {
                action: TouchAction::Up,
                pointer_id: POINTER_ID_DIRECT_MOUSE,
                x,
                y,
                pressure: 0.0,
            });
        }

        if let Some((x, y)) = self.joystick_active.take() {
            events.push(TouchEvent {
                action: TouchAction::Up,
                pointer_id: POINTER_ID_JOYSTICK,
                x,
                y,
                pressure: 0.0,
            });
        }

        events.extend(self.mouse_look.release());

        self.fire_smooth_dx = 0.0;
        self.fire_smooth_dy = 0.0;
        if let Some((fx, fy)) = self.fire_active.take() {
            events.push(TouchEvent {
                action: TouchAction::Up,
                pointer_id: POINTER_ID_FIRE,
                x: fx.round() as i32,
                y: fy.round() as i32,
                pressure: 0.0,
            });
        }

        if let Some((x, y)) = self.scope_active.take() {
            events.push(TouchEvent {
                action: TouchAction::Up,
                pointer_id: POINTER_ID_SCOPE,
                x,
                y,
                pressure: 0.0,
            });
        }

        let mut key_indices: Vec<usize> = self.active_keys.drain().collect();
        key_indices.sort_unstable();
        for idx in key_indices {
            let (x, y) = self.config.key_bindings[idx]
                .point()
                .to_pixels(self.screen_width, self.screen_height);
            events.push(TouchEvent {
                action: TouchAction::Up,
                pointer_id: POINTER_ID_KEY_BASE + idx as i64,
                x,
                y,
                pressure: 0.0,
            });
        }

        self.w_down = false;
        self.a_down = false;
        self.s_down = false;
        self.d_down = false;
        self.last_horiz = None;
        self.last_vert = None;
        self.lshift_down = false;

        events
    }

    fn active_pointer_count(&self) -> usize {
        self.direct_mouse_active.is_some() as usize
            + self.joystick_active.is_some() as usize
            + self.mouse_look.is_dragging() as usize
            + self.fire_active.is_some() as usize
            + self.scope_active.is_some() as usize
            + self.active_keys.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasd_diagonal_normalization_and_sprint_multiplier() {
        let mut cfg = AppConfig::default();
        cfg.joystick.center_nx = 0.2;
        cfg.joystick.center_ny = 0.5;
        cfg.joystick.radius_nx = 0.1; // 100 px at 1000x1000
        cfg.joystick.radius_ny = 0.1; // 100 px at 1000x1000
        cfg.joystick.sprint_multiplier = 1.5;

        let mut mgr = InputManager::new(cfg, 1000, 1000).unwrap();
        let (shooting, _) = mgr.toggle_shooting_mode();
        assert!(shooting);

        // Press W -> Down at (200, 500), Move to (200, 400)
        let ev_w = mgr.on_key_down(Scancode::W);
        assert_eq!(ev_w.len(), 2);
        assert_eq!(ev_w[0].action, TouchAction::Down);
        assert_eq!(ev_w[0].pointer_id, POINTER_ID_JOYSTICK);
        assert_eq!((ev_w[0].x, ev_w[0].y), (200, 500));
        assert_eq!(ev_w[1].action, TouchAction::Move);
        assert_eq!((ev_w[1].x, ev_w[1].y), (200, 400));

        // Press D while W held -> normalized diagonal (+71, -71) => (271, 429)
        let ev_wd = mgr.on_key_down(Scancode::D);
        assert_eq!(ev_wd.len(), 1);
        assert_eq!(ev_wd[0].action, TouchAction::Move);
        assert_eq!((ev_wd[0].x, ev_wd[0].y), (271, 429));

        // Release D, hold LShift with W -> sprint_multiplier 1.5 => (200, 350)
        let _ = mgr.on_key_up(Scancode::D);
        let ev_sprint = mgr.on_key_down(Scancode::LShift);
        assert_eq!(ev_sprint.len(), 1);
        assert_eq!((ev_sprint[0].x, ev_sprint[0].y), (200, 350));

        // Release W -> Up at last target (200, 350)
        let ev_up = mgr.on_key_up(Scancode::W);
        assert_eq!(ev_up.len(), 1);
        assert_eq!(ev_up[0].action, TouchAction::Up);
        assert_eq!((ev_up[0].x, ev_up[0].y), (200, 350));
    }

    #[test]
    fn toggle_and_release_all_clear_every_active_pointer() {
        let mut cfg = AppConfig::default();
        cfg.mouse_buttons.fire_drag = false;
        let mut mgr = InputManager::new(cfg, 1280, 576).unwrap();

        // Cursor mode direct touch
        let dm = mgr.on_direct_mouse_down(400, 300);
        assert_eq!(dm.len(), 1);
        assert_eq!(dm[0].pointer_id, POINTER_ID_DIRECT_MOUSE);

        // Toggle into shooting mode -> releases direct mouse
        let (shooting, rel) = mgr.toggle_shooting_mode();
        assert!(shooting);
        assert_eq!(rel.len(), 1);
        assert_eq!(rel[0].action, TouchAction::Up);
        assert_eq!(rel[0].pointer_id, POINTER_ID_DIRECT_MOUSE);

        // Activate joystick, mouse_look, LMB fire, RMB scope, and Space key
        let _ = mgr.on_key_down(Scancode::W);
        let _ = mgr.on_mouse_motion_relative(15, 0, Instant::now());
        let _ = mgr.on_mouse_button_shooting(MouseButton::Left, true);
        let _ = mgr.on_mouse_button_shooting(MouseButton::Right, true);
        let _ = mgr.on_key_down(Scancode::Space);

        // release_all emits Up for all 5 pointers and exits shooting mode
        let released = mgr.release_all();
        assert!(!mgr.shooting_mode());
        assert_eq!(released.len(), 5);
        assert!(released.iter().all(|e| e.action == TouchAction::Up));
        let ids: HashSet<i64> = released.iter().map(|e| e.pointer_id).collect();
        assert!(ids.contains(&POINTER_ID_JOYSTICK));
        assert!(ids.contains(&POINTER_ID_MOUSE_LOOK));
        assert!(ids.contains(&POINTER_ID_FIRE));
        assert!(ids.contains(&POINTER_ID_SCOPE));
        assert!(ids.contains(&POINTER_ID_KEY_BASE));

        // Second release_all is a no-op
        assert!(mgr.release_all().is_empty());
    }

    #[test]
    fn normal_mode_direct_mouse_passthrough() {
        let mut mgr = InputManager::new(AppConfig::default(), 1280, 576).unwrap();
        assert!(!mgr.shooting_mode());

        let d = mgr.on_direct_mouse_down(100, 200);
        assert_eq!(d[0].action, TouchAction::Down);
        assert_eq!((d[0].x, d[0].y), (100, 200));

        let m = mgr.on_direct_mouse_move(150, 250);
        assert_eq!(m[0].action, TouchAction::Move);
        assert_eq!((m[0].x, m[0].y), (150, 250));

        let u = mgr.on_direct_mouse_up(None);
        assert_eq!(u[0].action, TouchAction::Up);
        assert_eq!((u[0].x, u[0].y), (150, 250));
    }

    #[test]
    fn reload_config_releases_held_pointers_and_applies_new_coordinates() {
        let mut mgr = InputManager::new(AppConfig::default(), 1000, 1000).unwrap();
        let (shooting, _) = mgr.toggle_shooting_mode();
        assert!(shooting);

        // Hold joystick + Space
        let _ = mgr.on_key_down(Scancode::W);
        let space_before = mgr.on_key_down(Scancode::Space);
        assert_eq!(space_before.len(), 1);
        assert_eq!((space_before[0].x, space_before[0].y), (910, 650));

        // Build updated config moving Space to (0.50, 0.25)
        let mut updated = AppConfig::default();
        for b in &mut updated.key_bindings {
            if b.key == "Space" {
                b.nx = 0.50;
                b.ny = 0.25;
            }
        }

        let rel = mgr.reload_config(updated);
        assert!(mgr.shooting_mode());
        assert_eq!(mgr.screen_size(), (1000, 1000));
        assert_eq!(rel.len(), 2);
        assert!(rel.iter().all(|e| e.action == TouchAction::Up));

        // Next Space press immediately uses new coordinates
        let space_after = mgr.on_key_down(Scancode::Space);
        assert_eq!(space_after.len(), 1);
        assert_eq!(space_after[0].action, TouchAction::Down);
        assert_eq!((space_after[0].x, space_after[0].y), (500, 250));
    }

    #[test]
    fn wasd_socd_switches_direction_without_lifting_finger() {
        let mut cfg = AppConfig::default();
        cfg.joystick.center_nx = 0.2;
        cfg.joystick.center_ny = 0.5;
        cfg.joystick.radius_nx = 0.1;
        cfg.joystick.radius_ny = 0.1;

        let mut mgr = InputManager::new(cfg, 1000, 1000).unwrap();
        mgr.toggle_shooting_mode();

        // A down -> Down(200, 500), Move(100, 500)
        let ev_a = mgr.on_key_down(Scancode::A);
        assert_eq!(ev_a.len(), 2);
        assert_eq!(ev_a[1].x, 100);

        // D down while A held -> Move(300, 500) with zero TouchAction::Up
        let ev_d = mgr.on_key_down(Scancode::D);
        assert_eq!(ev_d.len(), 1);
        assert_eq!(ev_d[0].action, TouchAction::Move);
        assert_eq!(ev_d[0].x, 300);

        // D up while A still held -> reverts to Move(100, 500)
        let ev_d_up = mgr.on_key_up(Scancode::D);
        assert_eq!(ev_d_up.len(), 1);
        assert_eq!(ev_d_up[0].action, TouchAction::Move);
        assert_eq!(ev_d_up[0].x, 100);

        // A up -> Up(100, 500)
        let ev_a_up = mgr.on_key_up(Scancode::A);
        assert_eq!(ev_a_up.len(), 1);
        assert_eq!(ev_a_up[0].action, TouchAction::Up);
    }

    #[test]
    fn fire_drag_releases_mouse_look_drags_fire_pointer_and_resumes_mouse_look() {
        let mut cfg = AppConfig::default();
        cfg.mouse_buttons.fire_drag = true;
        cfg.mouse_buttons.fire_smoothing = 0.0;
        cfg.mouse_buttons.left_fire = NormalizedPoint { nx: 0.8, ny: 0.7 };
        cfg.mouse_look.sensitivity_x = 1.25;
        cfg.mouse_look.sensitivity_y = 1.5;

        let mut mgr = InputManager::new(cfg, 1000, 1000).unwrap();
        let (shooting, _) = mgr.toggle_shooting_mode();
        assert!(shooting);

        let t0 = Instant::now();
        let look_start = mgr.on_mouse_motion_relative(10, 0, t0);
        assert!(look_start.iter().any(|e| e.pointer_id == POINTER_ID_MOUSE_LOOK && e.action == TouchAction::Down));

        // LMB down releases MouseLook (102) before pressing Fire (103) at (800, 700)
        let fire_down = mgr.on_mouse_button_shooting(MouseButton::Left, true);
        assert_eq!(fire_down.len(), 2);
        assert_eq!(fire_down[0].pointer_id, POINTER_ID_MOUSE_LOOK);
        assert_eq!(fire_down[0].action, TouchAction::Up);
        assert_eq!(fire_down[1].pointer_id, POINTER_ID_FIRE);
        assert_eq!(fire_down[1].action, TouchAction::Down);
        assert_eq!((fire_down[1].x, fire_down[1].y), (800, 700));

        // Drag while LMB held moves POINTER_ID_FIRE with sensitivity scaling, zero 102 events
        let t1 = t0 + std::time::Duration::from_millis(5);
        let drag_ev = mgr.on_mouse_motion_relative(4, -10, t1);
        assert_eq!(drag_ev.len(), 1);
        assert_eq!(drag_ev[0].pointer_id, POINTER_ID_FIRE);
        assert_eq!(drag_ev[0].action, TouchAction::Move);
        assert_eq!((drag_ev[0].x, drag_ev[0].y), (805, 685));
        assert!(mgr.tick(t1 + std::time::Duration::from_millis(10)).is_empty());

        // Extreme motion clamps inside [1..w-2, 1..h-2] without auto-lifting
        let t2 = t1 + std::time::Duration::from_millis(15);
        let clamped_ev = mgr.on_mouse_motion_relative(2000, -2000, t2);
        assert_eq!(clamped_ev.len(), 1);
        assert_eq!(clamped_ev[0].pointer_id, POINTER_ID_FIRE);
        assert_eq!(clamped_ev[0].action, TouchAction::Move);
        assert_eq!((clamped_ev[0].x, clamped_ev[0].y), (998, 1));

        // LMB up lifts POINTER_ID_FIRE at final dragged coordinates
        let fire_up = mgr.on_mouse_button_shooting(MouseButton::Left, false);
        assert_eq!(fire_up.len(), 1);
        assert_eq!(fire_up[0].pointer_id, POINTER_ID_FIRE);
        assert_eq!(fire_up[0].action, TouchAction::Up);
        assert_eq!((fire_up[0].x, fire_up[0].y), (998, 1));

        // Next motion resumes MouseLook (102)
        let t3 = t2 + std::time::Duration::from_millis(2);
        let resumed = mgr.on_mouse_motion_relative(12, 0, t3);
        assert!(resumed.iter().any(|e| e.pointer_id == POINTER_ID_MOUSE_LOOK && e.action == TouchAction::Down));
    }

    #[test]
    fn fire_drag_concurrent_with_rmb_scope_without_conflict() {
        let mut cfg = AppConfig::default();
        cfg.mouse_buttons.fire_drag = true;
        cfg.mouse_buttons.fire_smoothing = 0.0;
        cfg.mouse_buttons.left_fire = NormalizedPoint { nx: 0.8, ny: 0.7 };
        cfg.mouse_buttons.right_scope = NormalizedPoint { nx: 0.9, ny: 0.4 };
        cfg.mouse_look.sensitivity_x = 1.0;
        cfg.mouse_look.sensitivity_y = 1.0;

        let mut mgr = InputManager::new(cfg, 1000, 1000).unwrap();
        mgr.toggle_shooting_mode();

        let scope_down = mgr.on_mouse_button_shooting(MouseButton::Right, true);
        assert_eq!(scope_down.len(), 1);
        assert_eq!(scope_down[0].pointer_id, POINTER_ID_SCOPE);
        assert_eq!(scope_down[0].action, TouchAction::Down);
        assert_eq!((scope_down[0].x, scope_down[0].y), (900, 400));

        let fire_down = mgr.on_mouse_button_shooting(MouseButton::Left, true);
        assert_eq!(fire_down.len(), 1);
        assert_eq!(fire_down[0].pointer_id, POINTER_ID_FIRE);
        assert_eq!(fire_down[0].action, TouchAction::Down);

        let drag = mgr.on_mouse_motion_relative(15, -25, Instant::now());
        assert_eq!(drag.len(), 1);
        assert_eq!(drag[0].pointer_id, POINTER_ID_FIRE);
        assert_eq!(drag[0].action, TouchAction::Move);
        assert_eq!((drag[0].x, drag[0].y), (815, 675));

        let fire_up = mgr.on_mouse_button_shooting(MouseButton::Left, false);
        assert_eq!(fire_up.len(), 1);
        assert_eq!(fire_up[0].pointer_id, POINTER_ID_FIRE);
        assert_eq!(fire_up[0].action, TouchAction::Up);
        assert_eq!((fire_up[0].x, fire_up[0].y), (815, 675));

        let scope_up = mgr.on_mouse_button_shooting(MouseButton::Right, false);
        assert_eq!(scope_up.len(), 1);
        assert_eq!(scope_up[0].pointer_id, POINTER_ID_SCOPE);
        assert_eq!(scope_up[0].action, TouchAction::Up);
        assert_eq!((scope_up[0].x, scope_up[0].y), (900, 400));
    }

    #[test]
    fn fire_drag_disabled_preserves_legacy_static_fire_behavior() {
        let mut cfg = AppConfig::default();
        cfg.mouse_buttons.fire_drag = false;
        cfg.mouse_buttons.left_fire = NormalizedPoint { nx: 0.8, ny: 0.7 };

        let mut mgr = InputManager::new(cfg, 1000, 1000).unwrap();
        mgr.toggle_shooting_mode();

        let t0 = Instant::now();
        let look_start = mgr.on_mouse_motion_relative(10, 0, t0);
        assert!(look_start.iter().any(|e| e.pointer_id == POINTER_ID_MOUSE_LOOK && e.action == TouchAction::Down));

        let fire_down = mgr.on_mouse_button_shooting(MouseButton::Left, true);
        assert_eq!(fire_down.len(), 1);
        assert_eq!(fire_down[0].pointer_id, POINTER_ID_FIRE);
        assert_eq!(fire_down[0].action, TouchAction::Down);
        assert_eq!((fire_down[0].x, fire_down[0].y), (800, 700));

        let motion = mgr.on_mouse_motion_relative(10, 5, t0 + std::time::Duration::from_millis(5));
        assert!(!motion.is_empty());
        assert!(motion.iter().all(|e| e.pointer_id == POINTER_ID_MOUSE_LOOK));

        let fire_up = mgr.on_mouse_button_shooting(MouseButton::Left, false);
        assert_eq!(fire_up.len(), 1);
        assert_eq!(fire_up[0].pointer_id, POINTER_ID_FIRE);
        assert_eq!(fire_up[0].action, TouchAction::Up);
        assert_eq!((fire_up[0].x, fire_up[0].y), (800, 700));
    }

    #[test]
    fn fire_drag_uses_dedicated_sensitivity_and_falls_back_when_none() {
        let mut cfg = AppConfig::default();
        cfg.mouse_buttons.fire_drag = true;
        cfg.mouse_buttons.left_fire = NormalizedPoint { nx: 0.5, ny: 0.5 };
        cfg.mouse_look.sensitivity_x = 2.0;
        cfg.mouse_look.sensitivity_y = 2.0;
        cfg.mouse_buttons.fire_sensitivity_x = Some(0.5);
        cfg.mouse_buttons.fire_sensitivity_y = Some(1.5);
        cfg.mouse_buttons.fire_smoothing = 0.0;

        let mut mgr = InputManager::new(cfg, 1000, 1000).unwrap();
        mgr.toggle_shooting_mode();

        let fire_down = mgr.on_mouse_button_shooting(MouseButton::Left, true);
        assert_eq!(fire_down.len(), 1);
        assert_eq!((fire_down[0].x, fire_down[0].y), (500, 500));

        let t0 = Instant::now();
        let drag = mgr.on_mouse_motion_relative(20, -10, t0);
        assert_eq!(drag.len(), 1);
        assert_eq!(drag[0].pointer_id, POINTER_ID_FIRE);
        assert_eq!(drag[0].action, TouchAction::Move);
        assert_eq!((drag[0].x, drag[0].y), (510, 485));

        let mut fallback_cfg = AppConfig::default();
        fallback_cfg.mouse_buttons.fire_drag = true;
        fallback_cfg.mouse_buttons.left_fire = NormalizedPoint { nx: 0.5, ny: 0.5 };
        fallback_cfg.mouse_buttons.fire_sensitivity_x = None;
        fallback_cfg.mouse_buttons.fire_sensitivity_y = None;
        fallback_cfg.mouse_buttons.fire_smoothing = 0.0;
        fallback_cfg.mouse_look.sensitivity_x = 1.25;
        fallback_cfg.mouse_look.sensitivity_y = 1.5;

        let rel = mgr.reload_config(fallback_cfg);
        assert_eq!(rel.len(), 1);
        assert_eq!(rel[0].action, TouchAction::Up);

        let fire_down2 = mgr.on_mouse_button_shooting(MouseButton::Left, true);
        assert_eq!((fire_down2[0].x, fire_down2[0].y), (500, 500));

        let drag_fallback = mgr.on_mouse_motion_relative(8, -10, t0 + std::time::Duration::from_millis(5));
        assert_eq!(drag_fallback.len(), 1);
        assert_eq!(drag_fallback[0].pointer_id, POINTER_ID_FIRE);
        assert_eq!(drag_fallback[0].action, TouchAction::Move);
        assert_eq!((drag_fallback[0].x, drag_fallback[0].y), (510, 485));
    }

    #[test]
    fn fire_smoothing_dampens_horizontal_jitter_and_resets_on_release() {
        let mut raw_cfg = AppConfig::default();
        raw_cfg.mouse_buttons.fire_drag = true;
        raw_cfg.mouse_buttons.left_fire = NormalizedPoint { nx: 0.5, ny: 0.5 };
        raw_cfg.mouse_look.sensitivity_x = 1.0;
        raw_cfg.mouse_look.sensitivity_y = 1.0;
        raw_cfg.mouse_buttons.fire_sensitivity_x = None;
        raw_cfg.mouse_buttons.fire_sensitivity_y = None;
        raw_cfg.mouse_buttons.fire_smoothing = 0.0;

        let mut smooth_cfg = raw_cfg.clone();
        smooth_cfg.mouse_buttons.fire_smoothing = 0.5;

        let mut mgr_raw = InputManager::new(raw_cfg, 1000, 1000).unwrap();
        let mut mgr_smooth = InputManager::new(smooth_cfg.clone(), 1000, 1000).unwrap();
        mgr_raw.toggle_shooting_mode();
        mgr_smooth.toggle_shooting_mode();

        let _ = mgr_raw.on_mouse_button_shooting(MouseButton::Left, true);
        let _ = mgr_smooth.on_mouse_button_shooting(MouseButton::Left, true);

        let jitter = [(10, -10), (-10, -10), (10, -10), (-10, -10)];
        let t0 = Instant::now();
        let mut raw_prev_x = 500;
        let mut smooth_prev_x = 500;
        let mut raw_travel = 0;
        let mut smooth_travel = 0;
        let mut raw_max_excursion = 0;
        let mut smooth_max_excursion = 0;

        for (idx, (dx, dy)) in jitter.into_iter().enumerate() {
            let now = t0 + std::time::Duration::from_millis((idx as u64 + 1) * 4);
            let raw_ev = mgr_raw.on_mouse_motion_relative(dx, dy, now);
            let smooth_ev = mgr_smooth.on_mouse_motion_relative(dx, dy, now);
            let rx = raw_ev[0].x;
            let sx = smooth_ev[0].x;
            raw_travel += (rx - raw_prev_x).abs();
            smooth_travel += (sx - smooth_prev_x).abs();
            raw_max_excursion = raw_max_excursion.max((rx - 500).abs());
            smooth_max_excursion = smooth_max_excursion.max((sx - 500).abs());
            raw_prev_x = rx;
            smooth_prev_x = sx;
        }

        assert!(smooth_travel < raw_travel);
        assert!(smooth_max_excursion < raw_max_excursion);

        // Push strong rightward EMA state, then release LMB and verify clean reset
        let _ = mgr_smooth.on_mouse_motion_relative(40, 0, t0 + std::time::Duration::from_millis(20));
        let up = mgr_smooth.on_mouse_button_shooting(MouseButton::Left, false);
        assert_eq!(up.len(), 1);
        assert_eq!(up[0].action, TouchAction::Up);
        assert_eq!(mgr_smooth.fire_smooth_dx, 0.0);
        assert_eq!(mgr_smooth.fire_smooth_dy, 0.0);

        // Fresh press starts with zero residual EMA state
        let _ = mgr_smooth.on_mouse_button_shooting(MouseButton::Left, true);
        let fresh_drag = mgr_smooth.on_mouse_motion_relative(-10, 0, t0 + std::time::Duration::from_millis(25));
        assert_eq!(fresh_drag[0].x, 495);

        // Out-of-range smoothing (> 0.85) is clamped safely to 0.85 (alpha = 0.15)
        let mut clamped_cfg = smooth_cfg;
        clamped_cfg.mouse_buttons.fire_smoothing = 2.0;
        let _ = mgr_smooth.reload_config(clamped_cfg);
        let _ = mgr_smooth.on_mouse_button_shooting(MouseButton::Left, true);
        let clamped_drag = mgr_smooth.on_mouse_motion_relative(100, 0, t0 + std::time::Duration::from_millis(30));
        assert_eq!(clamped_drag[0].x, 515);
    }
}
