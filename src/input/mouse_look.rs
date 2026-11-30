//! Anti-stutter 3-state virtual-touch mouse look controller.

use std::time::{Duration, Instant};

use crate::adb::protocol::{TouchAction, TouchEvent};
use crate::config::MouseLookConfig;

/// Fixed positive pointer ID reserved for mouse-look camera swipe.
pub const POINTER_ID_MOUSE_LOOK: i64 = 102;

#[derive(Debug, Clone, Copy)]
enum LookState {
    Idle,
    Dragging {
        cur_x: f32,
        cur_y: f32,
    },
    Resetting {
        lifted_at: Instant,
        pending_dx: f32,
        pending_dy: f32,
    },
}

pub struct MouseLookController {
    cfg: MouseLookConfig,
    screen_width: u16,
    screen_height: u16,
    anchor_x: f32,
    anchor_y: f32,
    bound_rx: f32,
    bound_ry: f32,
    state: LookState,
    rng_state: u64,
}

impl MouseLookController {
    pub fn new(cfg: MouseLookConfig, screen_width: u16, screen_height: u16) -> Self {
        let mut ctrl = Self {
            cfg,
            screen_width: 0,
            screen_height: 0,
            anchor_x: 0.0,
            anchor_y: 0.0,
            bound_rx: 0.0,
            bound_ry: 0.0,
            state: LookState::Idle,
            rng_state: 0x9e37_79b9_7f4a_7c15,
        };
        ctrl.recompute_geometry(screen_width, screen_height);
        ctrl
    }

    pub fn is_dragging(&self) -> bool {
        matches!(self.state, LookState::Dragging { .. })
    }

    /// Updates pixel anchor & bounds when video orientation/resolution changes.
    pub fn set_screen_size(&mut self, width: u16, height: u16) -> Vec<TouchEvent> {
        if self.screen_width == width && self.screen_height == height {
            return Vec::new();
        }
        let released = self.release();
        self.recompute_geometry(width, height);
        released
    }

    /// Applies hot-reloaded mouse look configuration, releasing any active drag first.
    pub fn update_config(&mut self, cfg: MouseLookConfig) -> Vec<TouchEvent> {
        let released = self.release();
        self.cfg = cfg;
        self.recompute_geometry(self.screen_width, self.screen_height);
        released
    }

    /// Processes relative mouse motion and emits touch events for Android camera look.
    pub fn on_motion(&mut self, raw_dx: i32, raw_dy: i32, now: Instant) -> Vec<TouchEvent> {
        let mut out = Vec::with_capacity(3);
        let dx = raw_dx as f32 * self.cfg.sensitivity_x;
        let dy = raw_dy as f32 * self.cfg.sensitivity_y;

        match self.state {
            LookState::Idle => {
                if raw_dx == 0 && raw_dy == 0 {
                    return out;
                }
                self.emit_anchor_stroke(dx, dy, now, &mut out);
            }
            LookState::Dragging { cur_x, cur_y } => {
                if raw_dx == 0 && raw_dy == 0 {
                    return out;
                }
                let next_x = cur_x + dx;
                let next_y = cur_y + dy;
                if self.exceeds_bounds(next_x, next_y) {
                    out.push(touch(TouchAction::Up, cur_x, cur_y, 0.0));
                    self.state = LookState::Resetting {
                        lifted_at: now,
                        pending_dx: dx,
                        pending_dy: dy,
                    };
                    if self.cfg.reset_delay_us == 0 {
                        self.complete_reset(now, &mut out);
                    }
                } else {
                    out.push(touch(TouchAction::Move, next_x, next_y, 1.0));
                    self.state = LookState::Dragging {
                        cur_x: next_x,
                        cur_y: next_y,
                    };
                }
            }
            LookState::Resetting {
                lifted_at,
                pending_dx,
                pending_dy,
            } => {
                let total_dx = pending_dx + dx;
                let total_dy = pending_dy + dy;
                self.state = LookState::Resetting {
                    lifted_at,
                    pending_dx: total_dx,
                    pending_dy: total_dy,
                };
                if now.saturating_duration_since(lifted_at)
                    >= Duration::from_micros(self.cfg.reset_delay_us)
                {
                    self.complete_reset(now, &mut out);
                }
            }
        }

        out
    }

    /// Completes any pending anchor reset once `reset_delay_us` has elapsed.
    pub fn tick(&mut self, now: Instant) -> Vec<TouchEvent> {
        let mut out = Vec::with_capacity(3);
        if let LookState::Resetting { lifted_at, .. } = self.state {
            if now.saturating_duration_since(lifted_at)
                >= Duration::from_micros(self.cfg.reset_delay_us)
            {
                self.complete_reset(now, &mut out);
            }
        }
        out
    }

    /// Releases any active drag pointer and returns to `Idle`.
    pub fn release(&mut self) -> Vec<TouchEvent> {
        let mut out = Vec::new();
        if let LookState::Dragging { cur_x, cur_y } = self.state {
            out.push(touch(TouchAction::Up, cur_x, cur_y, 0.0));
        }
        self.state = LookState::Idle;
        out
    }

    fn complete_reset(&mut self, now: Instant, out: &mut Vec<TouchEvent>) {
        if let LookState::Resetting {
            pending_dx,
            pending_dy,
            ..
        } = self.state
        {
            self.emit_anchor_stroke(pending_dx, pending_dy, now, out);
        }
    }

    fn emit_anchor_stroke(
        &mut self,
        dx: f32,
        dy: f32,
        now: Instant,
        out: &mut Vec<TouchEvent>,
    ) {
        let (ax, ay) = self.jittered_anchor();
        out.push(touch(TouchAction::Down, ax, ay, 1.0));
        let raw_nx = ax + dx;
        let raw_ny = ay + dy;
        let (nx, ny) = self.clamp_safe_box(raw_nx, raw_ny);
        out.push(touch(TouchAction::Move, nx, ny, 1.0));

        if raw_nx != nx || raw_ny != ny {
            out.push(touch(TouchAction::Up, nx, ny, 0.0));
            self.state = LookState::Resetting {
                lifted_at: now,
                pending_dx: raw_nx - nx,
                pending_dy: raw_ny - ny,
            };
        } else {
            self.state = LookState::Dragging {
                cur_x: nx,
                cur_y: ny,
            };
        }
    }

    fn recompute_geometry(&mut self, width: u16, height: u16) {
        self.screen_width = width.max(1);
        self.screen_height = height.max(1);
        let w = self.screen_width as f32;
        let h = self.screen_height as f32;
        self.anchor_x = (self.cfg.anchor_nx.clamp(0.0, 1.0) * w)
            .clamp(0.0, self.screen_width.saturating_sub(1) as f32);
        self.anchor_y = (self.cfg.anchor_ny.clamp(0.0, 1.0) * h)
            .clamp(0.0, self.screen_height.saturating_sub(1) as f32);
        self.bound_rx = (self.cfg.bound_radius_nx.max(0.02) * w).max(8.0);
        self.bound_ry = (self.cfg.bound_radius_ny.max(0.02) * h).max(8.0);
    }

    fn safe_box_bounds(&self) -> (f32, f32, f32, f32) {
        let screen_min_x = if self.screen_width > 2 { 1.0 } else { 0.0 };
        let screen_max_x = if self.screen_width > 2 {
            (self.screen_width - 2) as f32
        } else {
            self.screen_width.saturating_sub(1) as f32
        };
        let screen_min_y = if self.screen_height > 2 { 1.0 } else { 0.0 };
        let screen_max_y = if self.screen_height > 2 {
            (self.screen_height - 2) as f32
        } else {
            self.screen_height.saturating_sub(1) as f32
        };

        let min_x = (self.anchor_x - self.bound_rx)
            .max(screen_min_x)
            .min(screen_max_x);
        let max_x = (self.anchor_x + self.bound_rx)
            .min(screen_max_x)
            .max(min_x);
        let min_y = (self.anchor_y - self.bound_ry)
            .max(screen_min_y)
            .min(screen_max_y);
        let max_y = (self.anchor_y + self.bound_ry)
            .min(screen_max_y)
            .max(min_y);
        (min_x, max_x, min_y, max_y)
    }

    fn exceeds_bounds(&self, x: f32, y: f32) -> bool {
        let (min_x, max_x, min_y, max_y) = self.safe_box_bounds();
        x < min_x || x > max_x || y < min_y || y > max_y
    }

    fn clamp_safe_box(&self, x: f32, y: f32) -> (f32, f32) {
        let (min_x, max_x, min_y, max_y) = self.safe_box_bounds();
        (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
    }

    fn jittered_anchor(&mut self) -> (f32, f32) {
        let jitter = self.cfg.anchor_jitter_px as i64;
        if jitter == 0 {
            return self.clamp_safe_box(self.anchor_x, self.anchor_y);
        }
        let span = (jitter * 2 + 1) as u64;
        let jx = (self.next_u64() % span) as i64 - jitter;
        let jy = (self.next_u64() % span) as i64 - jitter;
        self.clamp_safe_box(self.anchor_x + jx as f32, self.anchor_y + jy as f32)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        x
    }
}

fn touch(action: TouchAction, x: f32, y: f32, pressure: f32) -> TouchEvent {
    TouchEvent {
        action,
        pointer_id: POINTER_ID_MOUSE_LOOK,
        x: x.round() as i32,
        y: y.round() as i32,
        pressure,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_cfg() -> MouseLookConfig {
        MouseLookConfig {
            anchor_nx: 0.5,
            anchor_ny: 0.5,
            bound_radius_nx: 0.1, // 100 px at 1000x1000
            bound_radius_ny: 0.1,
            sensitivity_x: 1.0,
            sensitivity_y: 1.0,
            reset_delay_us: 2500,
            anchor_jitter_px: 0,
        }
    }

    #[test]
    fn idle_to_dragging_and_release() {
        let t0 = Instant::now();
        let mut ml = MouseLookController::new(test_cfg(), 1000, 1000);
        assert!(!ml.is_dragging());

        let ev = ml.on_motion(15, -10, t0);
        assert_eq!(ev.len(), 2);
        assert_eq!(ev[0].action, TouchAction::Down);
        assert_eq!((ev[0].x, ev[0].y), (500, 500));
        assert_eq!(ev[1].action, TouchAction::Move);
        assert_eq!((ev[1].x, ev[1].y), (515, 490));
        assert!(ml.is_dragging());

        let rel = ml.release();
        assert_eq!(rel.len(), 1);
        assert_eq!(rel[0].action, TouchAction::Up);
        assert_eq!((rel[0].x, rel[0].y), (515, 490));
        assert!(!ml.is_dragging());
    }

    #[test]
    fn boundary_triggers_lift_accumulates_pending_and_resets_via_tick() {
        let t0 = Instant::now();
        let mut ml = MouseLookController::new(test_cfg(), 1000, 1000);

        let _ = ml.on_motion(90, 0, t0); // cur_x = 590 (within 500 +- 100)
        // Cross boundary by +20 -> cur_x would be 610 (> 600)
        let ev_lift = ml.on_motion(20, 5, t0 + Duration::from_micros(500));
        assert_eq!(ev_lift.len(), 1);
        assert_eq!(ev_lift[0].action, TouchAction::Up);
        assert_eq!((ev_lift[0].x, ev_lift[0].y), (590, 500));
        assert!(!ml.is_dragging());

        // Motion while still inside reset_delay_us accumulates pending delta
        let ev_wait = ml.on_motion(10, -2, t0 + Duration::from_micros(1500));
        assert!(ev_wait.is_empty());

        // Tick before delay expires -> still empty
        assert!(ml.tick(t0 + Duration::from_micros(2999)).is_empty());

        // Tick after 2500us from lift (t0 + 500us + 2500us = t0 + 3000us) -> Down at anchor + Move with 20+10=30, 5-2=3
        let ev_done = ml.tick(t0 + Duration::from_micros(3000));
        assert_eq!(ev_done.len(), 2);
        assert_eq!(ev_done[0].action, TouchAction::Down);
        assert_eq!((ev_done[0].x, ev_done[0].y), (500, 500));
        assert_eq!(ev_done[1].action, TouchAction::Move);
        assert_eq!((ev_done[1].x, ev_done[1].y), (530, 503));
        assert!(ml.is_dragging());
    }

    #[test]
    fn screen_size_change_releases_active_drag() {
        let t0 = Instant::now();
        let mut ml = MouseLookController::new(test_cfg(), 1000, 1000);
        let _ = ml.on_motion(10, 0, t0);
        let ev = ml.set_screen_size(1280, 576);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].action, TouchAction::Up);
        assert!(!ml.is_dragging());
    }

    #[test]
    fn huge_flick_from_idle_and_reset_never_leaves_safe_box() {
        let t0 = Instant::now();
        let mut ml = MouseLookController::new(test_cfg(), 1000, 1000);

        // Huge flick dx = 2000 from Idle must clamp Move at safe box right edge (600) and immediately Up -> Resetting
        let ev_idle = ml.on_motion(2000, 0, t0);
        assert_eq!(ev_idle.len(), 3);
        assert_eq!(ev_idle[0].action, TouchAction::Down);
        assert_eq!(ev_idle[1].action, TouchAction::Move);
        assert_eq!((ev_idle[1].x, ev_idle[1].y), (600, 500));
        assert_eq!(ev_idle[2].action, TouchAction::Up);
        assert!(!ml.is_dragging());

        // Complete reset after delay still stays strictly inside [400..600, 400..600]
        let ev_reset = ml.tick(t0 + Duration::from_micros(2500));
        assert_eq!(ev_reset.len(), 3);
        assert!(ev_reset.iter().all(|e| e.x >= 400 && e.x <= 600 && e.y >= 400 && e.y <= 600));
    }
}
