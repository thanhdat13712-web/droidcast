//! Translucent SDL2 HUD keymap overlay, edit-mode highlights, and 5x7 bitmap font renderer.

use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use sdl2::pixels::Color;
use sdl2::rect::{Point, Rect};
use sdl2::render::{BlendMode, WindowCanvas};

use crate::config::AppConfig;
use crate::input::editor::{EditorTarget, HudEditor};

const TOAST_DURATION: Duration = Duration::from_secs(2);
const ELLIPSE_SEGMENTS: usize = 32;
const FONT_SCALE_DEFAULT: i32 = 2;

#[derive(Debug, Default)]
pub struct OverlayStatus {
    pub enabled: bool,
    pub toast: Option<(String, bool, Instant)>,
}

impl OverlayStatus {
    pub fn set_toast(&mut self, message: impl Into<String>, is_ok: bool, now: Instant) {
        self.toast = Some((message.into(), is_ok, now));
    }

    pub fn has_active_toast(&self, now: Instant) -> bool {
        matches!(
            self.toast,
            Some((_, _, created_at)) if now.saturating_duration_since(created_at) < TOAST_DURATION
        )
    }

    /// Clears an expired toast, returning `true` once when transitioning from active to expired.
    pub fn expire_toast(&mut self, now: Instant) -> bool {
        if let Some((_, _, created_at)) = self.toast {
            if now.saturating_duration_since(created_at) >= TOAST_DURATION {
                self.toast = None;
                return true;
            }
        }
        false
    }

    pub fn is_visible(&self, now: Instant) -> bool {
        self.enabled || self.has_active_toast(now)
    }
}

/// Maps normalized `[0.0, 1.0]` coordinates strictly inside `video_rect`.
pub fn map_norm_to_rect(nx: f32, ny: f32, video_rect: Rect) -> (i32, i32) {
    let x = video_rect.x() + (nx.clamp(0.0, 1.0) * video_rect.width() as f32).round() as i32;
    let y = video_rect.y() + (ny.clamp(0.0, 1.0) * video_rect.height() as f32).round() as i32;
    (x, y)
}

/// Shortens SDL key names into compact uppercase HUD badge labels.
pub fn shorten_key_label(key: &str) -> String {
    let trimmed = key.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "space" | "spacebar" => "SPC".to_string(),
        "tab" => "TAB".to_string(),
        "escape" | "esc" => "ESC".to_string(),
        "lshift" | "leftshift" | "left shift" | "shift" => "SHF".to_string(),
        "rshift" | "rightshift" | "right shift" => "RSH".to_string(),
        "lctrl" | "leftctrl" | "left ctrl" | "ctrl" => "CTL".to_string(),
        "rctrl" | "rightctrl" | "right ctrl" => "RCT".to_string(),
        "lalt" | "leftalt" | "left alt" | "alt" => "ALT".to_string(),
        "ralt" | "rightalt" | "right alt" => "RAL".to_string(),
        "return" | "enter" => "ENT".to_string(),
        "backspace" => "BSP".to_string(),
        "grave" | "tilde" => "`".to_string(),
        "minus" => "-".to_string(),
        "equals" => "+".to_string(),
        "leftbracket" | "left_bracket" => "[".to_string(),
        "rightbracket" | "right_bracket" => "]".to_string(),
        "period" => ".".to_string(),
        "slash" => "/".to_string(),
        "capslock" | "caps_lock" => "CAP".to_string(),
        _ => trimmed.to_ascii_uppercase().chars().take(4).collect(),
    }
}

/// Draws the translucent keymap HUD, edit-mode highlights, and/or toast banner over `video_rect`.
pub fn draw_overlay(
    canvas: &mut WindowCanvas,
    video_rect: Rect,
    cfg: &AppConfig,
    status: &OverlayStatus,
    editor: &HudEditor,
) -> Result<()> {
    if video_rect.width() == 0 || video_rect.height() == 0 {
        return Ok(());
    }

    canvas.set_blend_mode(BlendMode::BLEND);

    let active_target = if editor.active {
        editor.dragging.or(editor.selected)
    } else {
        None
    };

    if status.enabled || editor.active {
        draw_joystick(
            canvas,
            video_rect,
            cfg,
            active_target == Some(EditorTarget::Joystick),
        )?;
        draw_mouse_look(
            canvas,
            video_rect,
            cfg,
            active_target == Some(EditorTarget::MouseLook),
        )?;
        draw_mouse_buttons(canvas, video_rect, cfg, active_target)?;
        draw_key_bindings(canvas, video_rect, cfg, active_target)?;
    }

    let mut toast_top_offset = 12;
    if editor.active {
        let bar_h = draw_edit_top_bar(canvas, video_rect, editor.dirty)?;
        toast_top_offset = bar_h + 10;

        if let Some((nx, ny)) = editor.pending_add_pos {
            draw_pending_add_marker(canvas, video_rect, nx, ny)?;
        }
    }

    let now = Instant::now();
    if let Some((ref msg, is_ok, created_at)) = status.toast {
        if now.saturating_duration_since(created_at) < TOAST_DURATION {
            draw_toast(canvas, video_rect, toast_top_offset, msg, is_ok)?;
        }
    }

    canvas.set_blend_mode(BlendMode::NONE);
    Ok(())
}

fn draw_joystick(
    canvas: &mut WindowCanvas,
    video_rect: Rect,
    cfg: &AppConfig,
    highlighted: bool,
) -> Result<()> {
    let (cx, cy) = map_norm_to_rect(cfg.joystick.center_nx, cfg.joystick.center_ny, video_rect);
    let rx = (cfg.joystick.radius_nx.max(0.01) * video_rect.width() as f32).round();
    let ry = (cfg.joystick.radius_ny.max(0.01) * video_rect.height() as f32).round();

    let sprint_mult = cfg.joystick.sprint_multiplier.max(1.0);
    if sprint_mult > 1.01 {
        draw_ellipse_outline(
            canvas,
            cx,
            cy,
            rx * sprint_mult,
            ry * sprint_mult,
            Color::RGBA(0, 220, 255, 90),
        )?;
    }
    draw_ellipse_outline(canvas, cx, cy, rx, ry, Color::RGBA(0, 235, 255, 200))?;
    if highlighted {
        draw_ellipse_outline(
            canvas,
            cx,
            cy,
            rx + 2.0,
            ry + 2.0,
            Color::RGBA(255, 235, 60, 255),
        )?;
        draw_ellipse_outline(
            canvas,
            cx,
            cy,
            rx + 4.0,
            ry + 4.0,
            Color::RGBA(255, 255, 255, 230),
        )?;
    }
    draw_crosshair(canvas, cx, cy, 8, Color::RGBA(0, 235, 255, 220))?;

    let scale = font_scale_for_rect(video_rect);
    let label = "WASD";
    let lw = text_pixel_width(label, scale);
    draw_text(
        canvas,
        label,
        cx - lw / 2,
        cy - (ry as i32) - (7 * scale) - 4,
        scale,
        Color::RGBA(0, 245, 255, 230),
    )?;
    Ok(())
}

fn draw_mouse_look(
    canvas: &mut WindowCanvas,
    video_rect: Rect,
    cfg: &AppConfig,
    highlighted: bool,
) -> Result<()> {
    let (ax, ay) = map_norm_to_rect(cfg.mouse_look.anchor_nx, cfg.mouse_look.anchor_ny, video_rect);
    let brx = (cfg.mouse_look.bound_radius_nx.max(0.01) * video_rect.width() as f32).round() as i32;
    let bry = (cfg.mouse_look.bound_radius_ny.max(0.01) * video_rect.height() as f32).round() as i32;

    let box_rect = Rect::new(
        ax - brx,
        ay - bry,
        (brx * 2).max(4) as u32,
        (bry * 2).max(4) as u32,
    );

    canvas.set_draw_color(Color::RGBA(255, 185, 0, if highlighted { 45 } else { 28 }));
    canvas
        .fill_rect(box_rect)
        .map_err(|e| anyhow!("fill mouse_look rect failed: {e}"))?;
    canvas.set_draw_color(Color::RGBA(255, 195, 30, 185));
    canvas
        .draw_rect(box_rect)
        .map_err(|e| anyhow!("draw mouse_look rect failed: {e}"))?;

    if highlighted {
        draw_highlight_border(canvas, box_rect)?;
    }

    draw_crosshair(canvas, ax, ay, 8, Color::RGBA(255, 210, 60, 230))?;

    let scale = font_scale_for_rect(video_rect);
    draw_text(
        canvas,
        "LOOK",
        box_rect.x() + 6,
        box_rect.y() + 6,
        scale,
        Color::RGBA(255, 220, 90, 235),
    )?;
    Ok(())
}

fn draw_mouse_buttons(
    canvas: &mut WindowCanvas,
    video_rect: Rect,
    cfg: &AppConfig,
    active_target: Option<EditorTarget>,
) -> Result<()> {
    let scale = font_scale_for_rect(video_rect);
    let badge_h = ((28.0 * video_rect.height() as f32) / 576.0).round().clamp(22.0, 52.0) as u32;

    let (lx, ly) = map_norm_to_rect(
        cfg.mouse_buttons.left_fire.nx,
        cfg.mouse_buttons.left_fire.ny,
        video_rect,
    );
    draw_badge(
        canvas,
        lx,
        ly,
        badge_h,
        "LMB",
        scale,
        Color::RGBA(230, 45, 45, 70),
        Color::RGBA(255, 85, 85, 225),
        Color::RGBA(255, 240, 240, 245),
        active_target == Some(EditorTarget::LeftFire),
    )?;

    let (rx, ry) = map_norm_to_rect(
        cfg.mouse_buttons.right_scope.nx,
        cfg.mouse_buttons.right_scope.ny,
        video_rect,
    );
    draw_badge(
        canvas,
        rx,
        ry,
        badge_h,
        "RMB",
        scale,
        Color::RGBA(30, 145, 245, 70),
        Color::RGBA(85, 200, 255, 225),
        Color::RGBA(235, 250, 255, 245),
        active_target == Some(EditorTarget::RightScope),
    )?;
    Ok(())
}

fn draw_key_bindings(
    canvas: &mut WindowCanvas,
    video_rect: Rect,
    cfg: &AppConfig,
    active_target: Option<EditorTarget>,
) -> Result<()> {
    let scale = font_scale_for_rect(video_rect);
    let badge_h = ((28.0 * video_rect.height() as f32) / 576.0).round().clamp(22.0, 52.0) as u32;

    for (idx, binding) in cfg.key_bindings.iter().enumerate() {
        let (cx, cy) = map_norm_to_rect(binding.nx, binding.ny, video_rect);
        let label = shorten_key_label(&binding.key);
        draw_badge(
            canvas,
            cx,
            cy,
            badge_h,
            &label,
            scale,
            Color::RGBA(35, 195, 85, 65),
            Color::RGBA(85, 245, 130, 220),
            Color::RGBA(240, 255, 245, 245),
            active_target == Some(EditorTarget::KeyBinding(idx)),
        )?;
    }
    Ok(())
}

fn draw_pending_add_marker(
    canvas: &mut WindowCanvas,
    video_rect: Rect,
    nx: f32,
    ny: f32,
) -> Result<()> {
    let (cx, cy) = map_norm_to_rect(nx, ny, video_rect);
    draw_crosshair(canvas, cx, cy, 14, Color::RGBA(255, 70, 235, 245))?;
    let scale = font_scale_for_rect(video_rect);
    let badge_h = ((28.0 * video_rect.height() as f32) / 576.0).round().clamp(22.0, 52.0) as u32;
    draw_badge(
        canvas,
        cx,
        cy,
        badge_h,
        "KEY?",
        scale,
        Color::RGBA(190, 35, 175, 185),
        Color::RGBA(255, 235, 70, 255),
        Color::RGBA(255, 255, 255, 255),
        true,
    )
}

fn draw_edit_top_bar(canvas: &mut WindowCanvas, video_rect: Rect, dirty: bool) -> Result<i32> {
    let text = if dirty {
        "EDIT HUD | DRAG:MOVE  R-CLICK:ADD  DEL:REMOVE  WHEEL:SIZE  CTRL+S:SAVE  F3:DONE [UNSAVED]"
    } else {
        "EDIT HUD | DRAG:MOVE  R-CLICK:ADD  DEL:REMOVE  WHEEL:SIZE  CTRL+S:SAVE  F3:DONE"
    };

    let mut scale = font_scale_for_rect(video_rect);
    if text_pixel_width(text, scale) + 20 > video_rect.width() as i32 {
        scale = 1;
    }

    let pad_y = 6 * scale;
    let bar_h = (7 * scale + pad_y * 2) as u32;
    let bar = Rect::new(video_rect.x(), video_rect.y(), video_rect.width(), bar_h);

    canvas.set_draw_color(Color::RGBA(15, 18, 28, 210));
    canvas
        .fill_rect(bar)
        .map_err(|e| anyhow!("fill edit top bar failed: {e}"))?;
    canvas.set_draw_color(Color::RGBA(255, 215, 60, 220));
    canvas
        .draw_line(
            Point::new(bar.x(), bar.y() + bar_h as i32 - 1),
            Point::new(bar.x() + bar.width() as i32, bar.y() + bar_h as i32 - 1),
        )
        .map_err(|e| anyhow!("draw edit bar divider failed: {e}"))?;

    let tw = text_pixel_width(text, scale);
    let tx = bar.x() + ((bar.width() as i32 - tw).max(12)) / 2;
    let ty = bar.y() + pad_y;
    draw_text(
        canvas,
        text,
        tx,
        ty,
        scale,
        Color::RGBA(255, 235, 130, 255),
    )?;
    Ok(bar_h as i32)
}

fn draw_toast(
    canvas: &mut WindowCanvas,
    video_rect: Rect,
    top_offset: i32,
    message: &str,
    is_ok: bool,
) -> Result<()> {
    let scale = font_scale_for_rect(video_rect);
    let pad_x = 8 * scale;
    let pad_y = 5 * scale;
    let tw = text_pixel_width(message, scale).max(1);
    let th = 7 * scale;

    let banner = Rect::new(
        video_rect.x() + 12,
        video_rect.y() + top_offset,
        (tw + pad_x * 2) as u32,
        (th + pad_y * 2) as u32,
    );

    let (fill, border) = if is_ok {
        (Color::RGBA(20, 145, 60, 215), Color::RGBA(110, 255, 150, 245))
    } else {
        (Color::RGBA(175, 30, 30, 220), Color::RGBA(255, 110, 110, 245))
    };

    canvas.set_draw_color(fill);
    canvas
        .fill_rect(banner)
        .map_err(|e| anyhow!("fill toast banner failed: {e}"))?;
    canvas.set_draw_color(border);
    canvas
        .draw_rect(banner)
        .map_err(|e| anyhow!("draw toast border failed: {e}"))?;

    draw_text(
        canvas,
        message,
        banner.x() + pad_x,
        banner.y() + pad_y,
        scale,
        Color::RGBA(255, 255, 255, 255),
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_badge(
    canvas: &mut WindowCanvas,
    cx: i32,
    cy: i32,
    badge_h: u32,
    label: &str,
    scale: i32,
    fill: Color,
    border: Color,
    text_color: Color,
    highlighted: bool,
) -> Result<()> {
    let tw = text_pixel_width(label, scale);
    let th = 7 * scale;
    let badge_w = badge_h.max((tw + 8 * scale).max(1) as u32);
    let rect = Rect::new(
        cx - (badge_w as i32) / 2,
        cy - (badge_h as i32) / 2,
        badge_w,
        badge_h,
    );

    canvas.set_draw_color(fill);
    canvas
        .fill_rect(rect)
        .map_err(|e| anyhow!("fill badge rect failed: {e}"))?;
    canvas.set_draw_color(border);
    canvas
        .draw_rect(rect)
        .map_err(|e| anyhow!("draw badge rect failed: {e}"))?;

    if highlighted {
        draw_highlight_border(canvas, rect)?;
    }

    let tx = cx - tw / 2;
    let ty = cy - th / 2;
    draw_text(canvas, label, tx, ty, scale, text_color)?;
    Ok(())
}

fn draw_highlight_border(canvas: &mut WindowCanvas, rect: Rect) -> Result<()> {
    let outer_yellow = Rect::new(
        rect.x() - 2,
        rect.y() - 2,
        rect.width() + 4,
        rect.height() + 4,
    );
    let outer_white = Rect::new(
        rect.x() - 3,
        rect.y() - 3,
        rect.width() + 6,
        rect.height() + 6,
    );
    canvas.set_draw_color(Color::RGBA(255, 235, 60, 255));
    canvas
        .draw_rect(outer_yellow)
        .map_err(|e| anyhow!("draw yellow highlight border failed: {e}"))?;
    canvas.set_draw_color(Color::RGBA(255, 255, 255, 235));
    canvas
        .draw_rect(outer_white)
        .map_err(|e| anyhow!("draw white highlight border failed: {e}"))?;
    Ok(())
}

fn draw_ellipse_outline(
    canvas: &mut WindowCanvas,
    cx: i32,
    cy: i32,
    rx: f32,
    ry: f32,
    color: Color,
) -> Result<()> {
    let mut pts = Vec::with_capacity(ELLIPSE_SEGMENTS + 1);
    for i in 0..=ELLIPSE_SEGMENTS {
        let angle = (i as f32 / ELLIPSE_SEGMENTS as f32) * TAU;
        let px = cx + (angle.cos() * rx).round() as i32;
        let py = cy + (angle.sin() * ry).round() as i32;
        pts.push(Point::new(px, py));
    }
    canvas.set_draw_color(color);
    canvas
        .draw_lines(&pts[..])
        .map_err(|e| anyhow!("draw_lines ellipse failed: {e}"))?;
    Ok(())
}

fn draw_crosshair(
    canvas: &mut WindowCanvas,
    cx: i32,
    cy: i32,
    arm: i32,
    color: Color,
) -> Result<()> {
    canvas.set_draw_color(color);
    canvas
        .draw_line(Point::new(cx - arm, cy), Point::new(cx + arm, cy))
        .map_err(|e| anyhow!("draw horizontal crosshair failed: {e}"))?;
    canvas
        .draw_line(Point::new(cx, cy - arm), Point::new(cx, cy + arm))
        .map_err(|e| anyhow!("draw vertical crosshair failed: {e}"))?;
    Ok(())
}

fn font_scale_for_rect(video_rect: Rect) -> i32 {
    if video_rect.height() >= 800 {
        FONT_SCALE_DEFAULT
    } else {
        1.max((video_rect.height() as i32 / 420).min(FONT_SCALE_DEFAULT))
    }
}

fn text_pixel_width(text: &str, scale: i32) -> i32 {
    let count = text.chars().count() as i32;
    if count <= 0 {
        0
    } else {
        (count * 6 - 1) * scale
    }
}

fn draw_text(
    canvas: &mut WindowCanvas,
    text: &str,
    start_x: i32,
    start_y: i32,
    scale: i32,
    color: Color,
) -> Result<()> {
    let scale = scale.max(1);
    let mut rects = Vec::with_capacity(text.len() * 16);
    let mut cursor_x = start_x;

    for ch in text.chars() {
        let rows = glyph_5x7(ch.to_ascii_uppercase());
        for (row_idx, bits) in rows.iter().enumerate() {
            for col in 0..5 {
                if (bits & (1 << (4 - col))) != 0 {
                    rects.push(Rect::new(
                        cursor_x + col * scale,
                        start_y + (row_idx as i32) * scale,
                        scale as u32,
                        scale as u32,
                    ));
                }
            }
        }
        cursor_x += 6 * scale;
    }

    if !rects.is_empty() {
        canvas.set_draw_color(color);
        canvas
            .fill_rects(&rects)
            .map_err(|e| anyhow!("fill_rects bitmap text failed: {e}"))?;
    }
    Ok(())
}

/// Returns a 5-bit-wide × 7-row bitmap glyph (`bit 4` is leftmost pixel).
pub fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        ' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06],
        ':' => [0x00, 0x06, 0x06, 0x00, 0x06, 0x06, 0x00],
        '?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
        _ => [0x1F, 0x11, 0x15, 0x11, 0x15, 0x11, 0x1F],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_norm_to_rect_respects_letterbox_offsets() {
        let video_rect = Rect::new(200, 100, 1000, 500);
        assert_eq!(map_norm_to_rect(0.0, 0.0, video_rect), (200, 100));
        assert_eq!(map_norm_to_rect(0.5, 0.5, video_rect), (700, 350));
        assert_eq!(map_norm_to_rect(1.0, 1.0, video_rect), (1200, 600));
        assert_eq!(map_norm_to_rect(-0.5, 1.5, video_rect), (200, 600));
    }

    #[test]
    fn bitmap_font_glyphs_and_short_labels() {
        assert_eq!(glyph_5x7(' '), [0; 7]);
        assert_ne!(glyph_5x7('A'), glyph_5x7('B'));
        assert_ne!(glyph_5x7('0'), [0; 7]);
        assert_ne!(glyph_5x7(':'), [0; 7]);
        assert_ne!(glyph_5x7('?'), glyph_5x7('@'));
        assert_eq!(glyph_5x7('@'), [0x1F, 0x11, 0x15, 0x11, 0x15, 0x11, 0x1F]);

        assert_eq!(shorten_key_label("Space"), "SPC");
        assert_eq!(shorten_key_label("Tab"), "TAB");
        assert_eq!(shorten_key_label("1"), "1");
        assert_eq!(shorten_key_label("RCtrl"), "RCT");
    }

    #[test]
    fn toast_expires_after_two_seconds() {
        let t0 = Instant::now();
        let mut status = OverlayStatus::default();
        assert!(!status.is_visible(t0));

        status.set_toast("CONFIG RELOADED", true, t0);
        assert!(status.is_visible(t0 + Duration::from_millis(500)));
        assert!(!status.expire_toast(t0 + Duration::from_millis(1999)));

        assert!(status.expire_toast(t0 + Duration::from_secs(2)));
        assert!(!status.is_visible(t0 + Duration::from_secs(2)));
        assert!(!status.expire_toast(t0 + Duration::from_secs(3)));
    }
}
