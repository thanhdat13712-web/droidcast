//! SDL2 Wayland hardware-accelerated YUV420P (IYUV) renderer.

use anyhow::{Context, Result, anyhow};
use sdl2::pixels::{Color, PixelFormatEnum};
use sdl2::rect::Rect;
use sdl2::render::{Texture, TextureCreator, WindowCanvas};
use sdl2::video::{FullscreenType, WindowContext};
use tracing::{info, warn};

use crate::config::AppConfig;
use crate::input::editor::HudEditor;

use super::decoder::YuvFrame;
use super::overlay::{self, OverlayStatus};

const DEFAULT_MAX_WIDTH: u32 = 1400;
const DEFAULT_MAX_HEIGHT: u32 = 900;

pub struct SdlWindow {
    pub sdl_context: sdl2::Sdl,
    pub video: sdl2::VideoSubsystem,
    pub event_pump: sdl2::EventPump,
    pub canvas: WindowCanvas,
    pub texture_creator: TextureCreator<WindowContext>,
    pub max_bounds: (u32, u32),
}

impl SdlWindow {
    /// Disables SDL2 text input / IME composition so printable keys deliver raw `KeyDown` events.
    #[allow(dead_code)]
    pub fn stop_text_input(&self) {
        self.video.text_input().stop();
    }
}

/// Initializes SDL2 with Wayland/linear-scaling/no-IME hints and creates a resizable accelerated window.
pub fn create_window(
    title: &str,
    init_width: u32,
    init_height: u32,
    vsync: bool,
    fullscreen: bool,
) -> Result<SdlWindow> {
    sdl2::hint::set("SDL_RENDER_SCALE_QUALITY", "1");
    sdl2::hint::set("SDL_VIDEO_WAYLAND_ALLOW_LIBDECOR", "1");
    sdl2::hint::set("SDL_IME_SHOW_UI", "0");

    let sdl_context = sdl2::init().map_err(|e| anyhow!("sdl2::init failed: {e}"))?;
    let video = sdl_context
        .video()
        .map_err(|e| anyhow!("sdl2 video subsystem init failed: {e}"))?;

    let max_bounds = match video.display_usable_bounds(0) {
        Ok(rect) if rect.width() > 0 && rect.height() > 0 => (
            ((rect.width() as f32) * 0.85).round().max(320.0) as u32,
            ((rect.height() as f32) * 0.85).round().max(240.0) as u32,
        ),
        Ok(_) | Err(_) => (DEFAULT_MAX_WIDTH, DEFAULT_MAX_HEIGHT),
    };

    let (win_w, win_h) = compute_fit_window_size(init_width, init_height, max_bounds.0, max_bounds.1);

    let mut window_builder = video.window(title, win_w, win_h);
    window_builder.position_centered().resizable().allow_highdpi();
    if fullscreen {
        window_builder.fullscreen_desktop();
    }
    let window = window_builder
        .build()
        .context("failed to build SDL2 window")?;

    let mut canvas_builder = window.into_canvas().accelerated();
    if vsync {
        canvas_builder = canvas_builder.present_vsync();
    }

    let mut canvas = canvas_builder
        .build()
        .context("failed to build accelerated SDL2 canvas")?;
    canvas.set_draw_color(Color::RGB(0, 0, 0));
    canvas.clear();
    canvas.present();

    video.text_input().stop();

    let logical_size = canvas.window().size();
    let drawable_size = canvas.output_size().unwrap_or(logical_size);
    let texture_creator = canvas.texture_creator();
    let event_pump = sdl_context
        .event_pump()
        .map_err(|e| anyhow!("sdl2 event_pump init failed: {e}"))?;

    info!(
        logical_w = logical_size.0,
        logical_h = logical_size.1,
        drawable_w = drawable_size.0,
        drawable_h = drawable_size.1,
        vsync,
        fullscreen,
        driver = %video.current_video_driver(),
        "SDL2 window initialized"
    );

    Ok(SdlWindow {
        sdl_context,
        video,
        event_pump,
        canvas,
        texture_creator,
        max_bounds,
    })
}

pub struct Renderer<'r> {
    canvas: WindowCanvas,
    texture_creator: &'r TextureCreator<WindowContext>,
    texture: Option<(Texture<'r>, u32, u32)>,
    max_bounds: (u32, u32),
    last_dst_rect: Option<Rect>,
    video_size: Option<(u32, u32)>,
}

impl<'r> Renderer<'r> {
    pub fn new(
        canvas: WindowCanvas,
        texture_creator: &'r TextureCreator<WindowContext>,
        max_bounds: (u32, u32),
    ) -> Self {
        Self {
            canvas,
            texture_creator,
            texture: None,
            max_bounds,
            last_dst_rect: None,
            video_size: None,
        }
    }

    pub fn set_title(&mut self, title: &str) {
        if let Err(err) = self.canvas.window_mut().set_title(title) {
            warn!(%err, "failed to update SDL2 window title");
        }
    }

    /// Toggles between borderless desktop fullscreen and windowed mode, returning `true` if now fullscreen.
    pub fn toggle_fullscreen(&mut self) -> Result<bool> {
        let currently_fs = self.canvas.window().fullscreen_state() != FullscreenType::Off;
        let next_mode = if currently_fs {
            FullscreenType::Off
        } else {
            FullscreenType::Desktop
        };
        self.canvas
            .window_mut()
            .set_fullscreen(next_mode)
            .map_err(|e| anyhow!("failed to toggle SDL2 fullscreen: {e}"))?;
        let now_fs = !currently_fs;
        if !now_fs {
            let known_size = self
                .video_size
                .or_else(|| self.texture.as_ref().map(|(_, w, h)| (*w, *h)));
            if let Some((vw, vh)) = known_size
                && vw > 0
                && vh > 0
            {
                let (win_w, win_h) =
                    compute_fit_window_size(vw, vh, self.max_bounds.0, self.max_bounds.1);
                if let Err(err) = self.canvas.window_mut().set_size(win_w, win_h) {
                    warn!(%err, win_w, win_h, "failed to resize SDL2 window on exit fullscreen");
                }
            }
        }
        Ok(now_fs)
    }

    /// Maps logical window mouse coordinates `(win_x, win_y)` into Android video pixel coordinates.
    /// Returns `None` if no frame has been rendered yet or the point falls inside letterbox black bars.
    pub fn map_window_to_video(&self, win_x: i32, win_y: i32) -> Option<(i32, i32)> {
        let dst = self.last_dst_rect?;
        let (video_w, video_h) = self.video_size?;
        let logical_size = self.canvas.window().size();
        let drawable_size = self.canvas.output_size().unwrap_or(logical_size);
        map_logical_to_video(
            win_x,
            win_y,
            logical_size,
            drawable_size,
            dst,
            video_w,
            video_h,
        )
    }

    /// Maps logical window mouse coordinates `(win_x, win_y)` into normalized `[0.0, 1.0]` video coords.
    /// Returns `None` if no frame has been rendered yet or the point falls outside `dest_rect`.
    pub fn map_window_to_normalized(&self, win_x: i32, win_y: i32) -> Option<(f32, f32)> {
        let dst = self.last_dst_rect?;
        let logical_size = self.canvas.window().size();
        let drawable_size = self.canvas.output_size().unwrap_or(logical_size);
        map_logical_to_normalized(win_x, win_y, logical_size, drawable_size, dst)
    }

    /// Uploads planar YUV420P data to the GPU texture and presents it aspect-fitted with overlay.
    pub fn present_frame(
        &mut self,
        frame: &YuvFrame,
        cfg: &AppConfig,
        status: &OverlayStatus,
        editor: &HudEditor,
    ) -> Result<()> {
        if frame.width == 0 || frame.height == 0 {
            return Ok(());
        }

        let needs_recreate = match self.texture.as_ref() {
            Some((_, w, h)) => *w != frame.width || *h != frame.height,
            None => true,
        };

        if needs_recreate {
            let (win_w, win_h) = compute_fit_window_size(
                frame.width,
                frame.height,
                self.max_bounds.0,
                self.max_bounds.1,
            );
            if self.canvas.window().fullscreen_state() == FullscreenType::Off {
                if let Err(err) = self.canvas.window_mut().set_size(win_w, win_h) {
                    warn!(%err, win_w, win_h, "failed to resize SDL2 window on video dimension change");
                }
            }
            let tex = self
                .texture_creator
                .create_texture_streaming(PixelFormatEnum::IYUV, frame.width, frame.height)
                .context("failed to create IYUV streaming texture")?;
            info!(
                video_w = frame.width,
                video_h = frame.height,
                win_w,
                win_h,
                "created IYUV texture for video stream dimensions"
            );
            self.texture = Some((tex, frame.width, frame.height));
        }

        let (tex, tex_w, tex_h) = self.texture.as_mut().expect("texture initialized");
        tex.update_yuv(
            None,
            &frame.y_plane,
            frame.y_stride,
            &frame.u_plane,
            frame.u_stride,
            &frame.v_plane,
            frame.v_stride,
        )
        .map_err(|e| anyhow!("SDL update_yuv failed: {e}"))?;

        let (tex_w, tex_h) = (*tex_w, *tex_h);
        self.render_current_texture(tex_w, tex_h, cfg, status, editor)
    }

    /// Re-presents the cached GPU texture and current HUD overlay without waiting for a new frame.
    pub fn redraw_current(
        &mut self,
        cfg: &AppConfig,
        status: &OverlayStatus,
        editor: &HudEditor,
    ) -> Result<bool> {
        if let Some((_, tex_w, tex_h)) = self.texture.as_ref() {
            let (tex_w, tex_h) = (*tex_w, *tex_h);
            self.render_current_texture(tex_w, tex_h, cfg, status, editor)?;
            Ok(true)
        } else {
            self.canvas.set_draw_color(Color::RGB(0, 0, 0));
            self.canvas.clear();
            self.canvas.present();
            Ok(false)
        }
    }

    fn render_current_texture(
        &mut self,
        tex_w: u32,
        tex_h: u32,
        cfg: &AppConfig,
        status: &OverlayStatus,
        editor: &HudEditor,
    ) -> Result<()> {
        let (out_w, out_h) = self
            .canvas
            .output_size()
            .map_err(|e| anyhow!("canvas output_size failed: {e}"))?;
        let dst = compute_letterbox_rect(tex_w, tex_h, out_w, out_h);
        self.last_dst_rect = Some(dst);
        self.video_size = Some((tex_w, tex_h));

        self.canvas.set_draw_color(Color::RGB(0, 0, 0));
        self.canvas.clear();
        if let Some((tex, _, _)) = self.texture.as_ref() {
            self.canvas
                .copy(tex, None, Some(dst))
                .map_err(|e| anyhow!("canvas copy failed: {e}"))?;
        }
        if status.is_visible(std::time::Instant::now()) || editor.active {
            overlay::draw_overlay(&mut self.canvas, dst, cfg, status, editor)?;
        }
        self.canvas.present();
        Ok(())
    }
}

/// Converts logical window coordinates into normalized `[0.0, 1.0]` coordinates inside `dst`.
pub fn map_logical_to_normalized(
    win_x: i32,
    win_y: i32,
    logical_size: (u32, u32),
    drawable_size: (u32, u32),
    dst: Rect,
) -> Option<(f32, f32)> {
    if dst.width() == 0 || dst.height() == 0 {
        return None;
    }
    let scale_x = if logical_size.0 > 0 {
        drawable_size.0 as f64 / logical_size.0 as f64
    } else {
        1.0
    };
    let scale_y = if logical_size.1 > 0 {
        drawable_size.1 as f64 / logical_size.1 as f64
    } else {
        1.0
    };
    let rx = win_x as f64 * scale_x - dst.x() as f64;
    let ry = win_y as f64 * scale_y - dst.y() as f64;
    if rx < 0.0 || ry < 0.0 || rx >= dst.width() as f64 || ry >= dst.height() as f64 {
        return None;
    }
    let nx = (rx / dst.width() as f64).clamp(0.0, 1.0) as f32;
    let ny = (ry / dst.height() as f64).clamp(0.0, 1.0) as f32;
    Some((nx, ny))
}

/// Converts logical window coordinates into drawable pixel coordinates using HiDPI scale,
/// then maps into clamped Android video coordinates `[0..video_w-1, 0..video_h-1]`.
pub fn map_logical_to_video(
    win_x: i32,
    win_y: i32,
    logical_size: (u32, u32),
    drawable_size: (u32, u32),
    dst: Rect,
    video_w: u32,
    video_h: u32,
) -> Option<(i32, i32)> {
    let scale_x = if logical_size.0 > 0 {
        drawable_size.0 as f64 / logical_size.0 as f64
    } else {
        1.0
    };
    let scale_y = if logical_size.1 > 0 {
        drawable_size.1 as f64 / logical_size.1 as f64
    } else {
        1.0
    };
    map_point_to_video(
        win_x as f64 * scale_x,
        win_y as f64 * scale_y,
        dst,
        video_w,
        video_h,
    )
}

/// Maps a point in canvas output pixel space into clamped video pixel coordinates `[0..video_w-1, 0..video_h-1]`.
pub fn map_point_to_video(
    px: f64,
    py: f64,
    dst: Rect,
    video_w: u32,
    video_h: u32,
) -> Option<(i32, i32)> {
    if video_w == 0 || video_h == 0 || dst.width() == 0 || dst.height() == 0 {
        return None;
    }
    let rx = px - dst.x() as f64;
    let ry = py - dst.y() as f64;
    if rx < 0.0 || ry < 0.0 || rx >= dst.width() as f64 || ry >= dst.height() as f64 {
        return None;
    }
    let vx = ((rx / dst.width() as f64) * video_w as f64)
        .floor()
        .clamp(0.0, (video_w - 1) as f64) as i32;
    let vy = ((ry / dst.height() as f64) * video_h as f64)
        .floor()
        .clamp(0.0, (video_h - 1) as f64) as i32;
    Some((vx, vy))
}

/// Computes an initial/resized window size preserving `video_w:video_h` within `(max_w, max_h)`.
pub fn compute_fit_window_size(
    video_w: u32,
    video_h: u32,
    max_w: u32,
    max_h: u32,
) -> (u32, u32) {
    let vw = video_w.max(1) as f64;
    let vh = video_h.max(1) as f64;
    let mw = max_w.max(1) as f64;
    let mh = max_h.max(1) as f64;

    let scale = (mw / vw).min(mh / vh).min(1.0);
    let w = (vw * scale).round().max(1.0) as u32;
    let h = (vh * scale).round().max(1.0) as u32;
    (w, h)
}

/// Computes a centered aspect-fit destination rectangle inside `(canvas_w, canvas_h)`.
pub fn compute_letterbox_rect(video_w: u32, video_h: u32, canvas_w: u32, canvas_h: u32) -> Rect {
    let vw = video_w.max(1) as f64;
    let vh = video_h.max(1) as f64;
    let cw = canvas_w.max(1) as f64;
    let ch = canvas_h.max(1) as f64;

    let scale = (cw / vw).min(ch / vh);
    let dst_w = (vw * scale).round().max(1.0) as u32;
    let dst_h = (vh * scale).round().max(1.0) as u32;
    let dst_x = ((canvas_w.saturating_sub(dst_w)) / 2) as i32;
    let dst_y = ((canvas_h.saturating_sub(dst_h)) / 2) as i32;

    Rect::new(dst_x, dst_y, dst_w, dst_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_window_size_handles_portrait_and_landscape_orientation_switch() {
        // Portrait 576x1280 within 1400x900 scales down by height
        let (pw, ph) = compute_fit_window_size(576, 1280, 1400, 900);
        assert_eq!((pw, ph), (405, 900));

        // Landscape 1280x576 within 1400x900 fits 1:1
        let (lw, lh) = compute_fit_window_size(1280, 576, 1400, 900);
        assert_eq!((lw, lh), (1280, 576));
    }

    #[test]
    fn letterbox_rect_preserves_aspect_ratio_and_centers() {
        // Portrait video in square canvas -> pillarboxed horizontally
        let r1 = compute_letterbox_rect(576, 1280, 1000, 1000);
        assert_eq!(r1.height(), 1000);
        assert_eq!(r1.width(), 450);
        assert_eq!(r1.x(), 275);
        assert_eq!(r1.y(), 0);

        // Landscape video in square canvas -> letterboxed vertically
        let r2 = compute_letterbox_rect(1280, 576, 1000, 1000);
        assert_eq!(r2.width(), 1000);
        assert_eq!(r2.height(), 450);
        assert_eq!(r2.x(), 0);
        assert_eq!(r2.y(), 275);
    }

    #[test]
    fn map_point_to_video_rejects_letterbox_bars_and_scales_inside() {
        let dst = Rect::new(275, 0, 450, 1000);
        assert_eq!(map_point_to_video(100.0, 500.0, dst, 576, 1280), None);
        assert_eq!(map_point_to_video(725.0, 500.0, dst, 576, 1280), None);
        assert_eq!(map_point_to_video(275.0, 0.0, dst, 576, 1280), Some((0, 0)));
        assert_eq!(
            map_point_to_video(500.0, 500.0, dst, 576, 1280),
            Some((288, 640))
        );
        assert_eq!(
            map_point_to_video(724.9, 999.9, dst, 576, 1280),
            Some((575, 1279))
        );
    }

    #[test]
    fn map_logical_to_video_accounts_for_hidpi_scale() {
        // Logical window 500x500 at 2x HiDPI => drawable 1000x1000, letterboxed portrait dst
        let dst = Rect::new(275, 0, 450, 1000);
        // Logical (250, 250) -> drawable (500, 500) -> center of 576x1280
        assert_eq!(
            map_logical_to_video(250, 250, (500, 500), (1000, 1000), dst, 576, 1280),
            Some((288, 640))
        );
        // Logical (50, 250) -> drawable (100, 500) -> in left letterbox bar
        assert_eq!(
            map_logical_to_video(50, 250, (500, 500), (1000, 1000), dst, 576, 1280),
            None
        );
    }

    #[test]
    fn map_logical_to_normalized_accounts_for_hidpi_and_letterbox() {
        let dst = Rect::new(200, 100, 600, 800);
        // Logical (250, 250) at 2x HiDPI => drawable (500, 500) => (300/600, 400/800) = (0.5, 0.5)
        let (nx, ny) = map_logical_to_normalized(250, 250, (500, 500), (1000, 1000), dst).unwrap();
        assert!((nx - 0.5).abs() < 1e-4);
        assert!((ny - 0.5).abs() < 1e-4);

        // Outside letterbox dst -> None
        assert_eq!(
            map_logical_to_normalized(50, 250, (500, 500), (1000, 1000), dst),
            None
        );
    }
}
