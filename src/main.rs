mod adb;
mod config;
mod input;
mod video;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use crossbeam_channel::{Sender, TryRecvError};
use sdl2::event::{Event, WindowEvent};
use sdl2::keyboard::{Mod, Scancode};
use sdl2::mouse::{MouseButton, MouseWheelDirection};
use tracing::{Level, debug, error, info, warn};

use adb::AdbConfig;
use adb::control::ControlHandle;
use adb::protocol::{ControlMessage, TouchEvent};
use config::AppConfig;
use input::editor::{EditorKeyResult, HudEditor};
use input::mapper::InputManager;
use video::decoder::{DecoderStats, YuvFrame};
use video::overlay::OverlayStatus;
use video::renderer::Renderer;
use video::stream::EncodedPacket;

const DEFAULT_PROFILE_PATH: &str = "profiles/free_fire.toml";
const TITLE_CURSOR: &str = "droidcast-rs [CURSOR - F1 for Shooting]";
const TITLE_SHOOTING: &str = "droidcast-rs [SHOOTING - F1 to unlock]";
const TITLE_EDIT_HUD: &str = "droidcast-rs [EDIT HUD - CTRL+S to save, F3 to finish]";

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliOptions {
    config_path: String,
    max_size: u16,
    bitrate_mbps: u32,
    max_fps: u16,
    vsync: bool,
    no_codec_opts: bool,
    fullscreen: bool,
    help: bool,
}

impl Default for CliOptions {
    fn default() -> Self {
        Self {
            config_path: DEFAULT_PROFILE_PATH.to_string(),
            max_size: 1920,
            bitrate_mbps: 16,
            max_fps: 0,
            vsync: false,
            no_codec_opts: false,
            fullscreen: true,
            help: false,
        }
    }
}

fn format_window_title(shooting: bool, hud_enabled: bool, edit_active: bool) -> String {
    if edit_active {
        return TITLE_EDIT_HUD.to_string();
    }
    let base = if shooting { TITLE_SHOOTING } else { TITLE_CURSOR };
    if hud_enabled {
        format!("{base} [HUD]")
    } else {
        base.to_string()
    }
}

fn parse_cli_args<I, S>(args: I) -> Result<CliOptions>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut opts = CliOptions::default();
    let mut iter = args.into_iter().skip(1);

    while let Some(raw) = iter.next() {
        let arg = raw.as_ref();
        match arg {
            "-h" | "--help" => {
                opts.help = true;
                return Ok(opts);
            }
            "--vsync" => opts.vsync = true,
            "--no-codec-opts" => opts.no_codec_opts = true,
            "-w" | "--windowed" => opts.fullscreen = false,
            "-f" | "--fullscreen" => opts.fullscreen = true,
            "--config" => {
                let val = iter
                    .next()
                    .context("missing value for --config <path>")?;
                let path = val.as_ref().trim();
                if path.is_empty() {
                    bail!("--config path cannot be empty");
                }
                opts.config_path = path.to_string();
            }
            "--max-size" => {
                let val = iter
                    .next()
                    .context("missing value for --max-size <u16>")?;
                opts.max_size = val
                    .as_ref()
                    .parse::<u16>()
                    .with_context(|| format!("invalid --max-size '{}'", val.as_ref()))?;
            }
            "--bitrate-mbps" => {
                let val = iter
                    .next()
                    .context("missing value for --bitrate-mbps <u32>")?;
                opts.bitrate_mbps = val
                    .as_ref()
                    .parse::<u32>()
                    .with_context(|| format!("invalid --bitrate-mbps '{}'", val.as_ref()))?;
            }
            "--max-fps" => {
                let val = iter
                    .next()
                    .context("missing value for --max-fps <u16>")?;
                opts.max_fps = val
                    .as_ref()
                    .parse::<u16>()
                    .with_context(|| format!("invalid --max-fps '{}'", val.as_ref()))?;
            }
            _ if arg.starts_with("--config=") => {
                let val = arg["--config=".len()..].trim();
                if val.is_empty() {
                    bail!("--config path cannot be empty");
                }
                opts.config_path = val.to_string();
            }
            _ if arg.starts_with("--max-size=") => {
                let val = &arg["--max-size=".len()..];
                opts.max_size = val
                    .parse::<u16>()
                    .with_context(|| format!("invalid --max-size '{val}'"))?;
            }
            _ if arg.starts_with("--bitrate-mbps=") => {
                let val = &arg["--bitrate-mbps=".len()..];
                opts.bitrate_mbps = val
                    .parse::<u32>()
                    .with_context(|| format!("invalid --bitrate-mbps '{val}'"))?;
            }
            _ if arg.starts_with("--max-fps=") => {
                let val = &arg["--max-fps=".len()..];
                opts.max_fps = val
                    .parse::<u16>()
                    .with_context(|| format!("invalid --max-fps '{val}'"))?;
            }
            unknown => bail!("unknown argument '{unknown}' (run with --help for usage)"),
        }
    }

    Ok(opts)
}

fn print_help() {
    println!(
        "droidcast-rs - Low-latency Android-to-Linux USB screen mirror & keymapper\n\
         \n\
         USAGE:\n\
         \tdroidcast-rs [OPTIONS]\n\
         \n\
         OPTIONS:\n\
         \t--config <path>        Path to TOML keymap profile [default: profiles/free_fire.toml]\n\
         \t--max-size <u16>       Maximum stream dimension in pixels [default: 1920]\n\
         \t--bitrate-mbps <u32>   H.264 video bit rate in Mbps [default: 16]\n\
         \t--max-fps <u16>        Cap scrcpy capture FPS (0 = uncapped) [default: 0]\n\
         \t-f, --fullscreen       Start in borderless desktop fullscreen [default: true]\n\
         \t-w, --windowed         Start in a fitted desktop window instead of fullscreen\n\
         \t--vsync                Enable SDL2 Wayland VSync pacing [default: false]\n\
         \t--no-codec-opts        Disable MediaCodec low-latency options\n\
         \t-h, --help             Show this help message\n\
         \n\
         HOTKEYS:\n\
         \tF1 / RCtrl             Toggle Shooting Mode (relative mouse + keymap)\n\
         \tF2                     Toggle translucent HUD keymap overlay\n\
         \tF3                     Toggle Visual HUD Editor (drag, R-click add, Del, wheel resize)\n\
         \tF5                     Hot-reload keymap TOML profile\n\
         \tF11                    Toggle borderless desktop fullscreen\n\
         \tCtrl+S                 Save keymap profile to TOML (in Edit or Cursor Mode)\n\
         \tEsc                    Exit Shooting Mode or cancel/exit Edit Mode\n\
         \tCtrl+Q                 Quit (in Cursor or Edit Mode)"
    );
}

fn parse_rust_log_level() -> Level {
    let Ok(val) = std::env::var("RUST_LOG") else {
        return Level::INFO;
    };
    let token = val
        .rsplit(',')
        .next()
        .unwrap_or("")
        .rsplit('=')
        .next()
        .unwrap_or("")
        .trim();

    match token.to_ascii_lowercase().as_str() {
        "trace" => Level::TRACE,
        "debug" => Level::DEBUG,
        "info" => Level::INFO,
        "warn" | "warning" => Level::WARN,
        "error" => Level::ERROR,
        _ => Level::INFO,
    }
}

fn init_tracing() {
    let level = parse_rust_log_level();
    tracing_subscriber::fmt().with_max_level(level).init();
}

fn send_touch_events(
    control_handle: &ControlHandle,
    screen_width: u16,
    screen_height: u16,
    events: Vec<TouchEvent>,
) {
    for event in events {
        let msg = ControlMessage::Touch {
            event,
            screen_width,
            screen_height,
        };
        if let Err(err) = control_handle.try_send(msg) {
            warn!(%err, pointer_id = event.pointer_id, "control channel full or closed; dropping touch event");
        }
    }
}

fn main() -> Result<()> {
    // SAFETY: Executed at process startup while single-threaded, before Tokio or SDL2 threads exist.
    unsafe {
        std::env::remove_var("SDL_IM_MODULE");
    }

    let cli = parse_cli_args(std::env::args())?;
    if cli.help {
        print_help();
        return Ok(());
    }

    init_tracing();

    let app_cfg = AppConfig::load_or_default(&cli.config_path)
        .context("failed to load keymap configuration")?;

    let mut adb_cfg = AdbConfig::default();
    adb_cfg.max_size = cli.max_size;
    adb_cfg.bit_rate = cli.bitrate_mbps.saturating_mul(1_000_000);
    adb_cfg.max_fps = cli.max_fps;
    if cli.no_codec_opts {
        adb_cfg.codec_options = None;
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to build Tokio runtime")?;

    let session = rt
        .block_on(async {
            tokio::select! {
                res = adb::connect(&adb_cfg) => res,
                _ = tokio::signal::ctrl_c() => bail!("interrupted by SIGINT during ADB connect"),
            }
        })
        .context("failed to connect ADB scrcpy session")?;

    let (video_stream, control_stream, device_meta, codec_meta, adb_guard) = session.into_parts();
    info!(
        device = %device_meta.name,
        width = codec_meta.width,
        height = codec_meta.height,
        bitrate_mbps = cli.bitrate_mbps,
        max_fps = cli.max_fps,
        vsync = cli.vsync,
        fullscreen = cli.fullscreen,
        profile = %cli.config_path,
        "starting mirror + keymapper pipeline"
    );

    let input = InputManager::new(
        app_cfg.clone(),
        codec_meta.width.clamp(1, u16::MAX as u32) as u16,
        codec_meta.height.clamp(1, u16::MAX as u32) as u16,
    )
    .context("failed to initialize input mapper")?;

    let (packet_tx, packet_rx) = crossbeam_channel::bounded::<EncodedPacket>(64);
    let (frame_tx, frame_rx) = crossbeam_channel::bounded::<YuvFrame>(2);
    let frame_rx_drain = frame_rx.clone();
    let (recycle_tx, recycle_rx) = crossbeam_channel::bounded::<YuvFrame>(3);

    let stats = Arc::new(DecoderStats::default());
    let stop = Arc::new(AtomicBool::new(false));
    let stop_sig = Arc::clone(&stop);
    let sigint_task = rt.spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            info!("received SIGINT; shutting down cleanly");
            stop_sig.store(true, Ordering::Relaxed);
        }
    });

    let (control_handle, video_reader_task) = {
        let _rt_guard = rt.enter();
        let control = ControlHandle::spawn(control_stream, 256);
        let reader = video::stream::spawn_video_reader(video_stream, packet_tx);
        (control, reader)
    };

    let decoder_thread = video::decoder::spawn_decoder_thread(
        packet_rx,
        frame_tx,
        frame_rx_drain,
        recycle_rx,
        recycle_tx.clone(),
        Arc::clone(&stats),
        Arc::clone(&stop),
    )?;

    let sdl = video::renderer::create_window(
        TITLE_CURSOR,
        codec_meta.width.max(1),
        codec_meta.height.max(1),
        cli.vsync,
        cli.fullscreen,
    )?;

    let loop_result = run_sdl_loop(
        sdl,
        &frame_rx,
        &recycle_tx,
        &control_handle,
        input,
        app_cfg,
        &cli.config_path,
        &stats,
        &stop,
    );

    stop.store(true, Ordering::Relaxed);
    sigint_task.abort();
    video_reader_task.abort();
    let _ = rt.block_on(video_reader_task);

    drop(frame_rx);
    if let Err(err) = decoder_thread.join() {
        warn!(?err, "decoder thread panicked during shutdown");
    }

    rt.block_on(control_handle.shutdown());
    rt.block_on(adb_guard.shutdown());

    loop_result
}

fn flush_coalesced_mouse(
    acc_xrel: &mut i32,
    acc_yrel: &mut i32,
    input: &mut InputManager,
    control_handle: &ControlHandle,
) {
    if *acc_xrel != 0 || *acc_yrel != 0 {
        let dx = std::mem::take(acc_xrel);
        let dy = std::mem::take(acc_yrel);
        let (sw, sh) = input.screen_size();
        let ev = input.on_mouse_motion_relative(dx, dy, Instant::now());
        send_touch_events(control_handle, sw, sh, ev);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_sdl_loop(
    sdl: video::renderer::SdlWindow,
    frame_rx: &crossbeam_channel::Receiver<YuvFrame>,
    recycle_tx: &Sender<YuvFrame>,
    control_handle: &ControlHandle,
    mut input: InputManager,
    mut app_cfg: AppConfig,
    config_path: &str,
    stats: &DecoderStats,
    stop: &AtomicBool,
) -> Result<()> {
    let mut sdl = sdl;
    let mut renderer = Renderer::new(sdl.canvas, &sdl.texture_creator, sdl.max_bounds);
    let mut overlay_status = OverlayStatus::default();
    let mut hud_editor = HudEditor::default();
    let mut last_mouse_win: (i32, i32) = (0, 0);
    let mut rendered_frames: u64 = 0;
    let mut render_dropped: u64 = 0;
    let mut present_max_us: u64 = 0;
    let mut gap_max_us: u64 = 0;
    let mut queue_max_us: u64 = 0;
    let mut last_presented_at: Option<Instant> = None;
    let mut last_log = Instant::now();

    'main_loop: while !stop.load(Ordering::Relaxed) {
        let mut had_activity = false;
        let mut acc_xrel: i32 = 0;
        let mut acc_yrel: i32 = 0;

        for event in sdl.event_pump.poll_iter() {
            had_activity = true;
            match event {
                Event::Quit { .. } => {
                    flush_coalesced_mouse(&mut acc_xrel, &mut acc_yrel, &mut input, control_handle);
                    break 'main_loop;
                }
                Event::Window {
                    win_event: WindowEvent::FocusGained,
                    ..
                } => {
                    sdl.video.text_input().stop();
                }
                Event::Window {
                    win_event: WindowEvent::FocusLost,
                    ..
                } => {
                    flush_coalesced_mouse(&mut acc_xrel, &mut acc_yrel, &mut input, control_handle);
                    hud_editor.on_left_up();
                    let (sw, sh) = input.screen_size();
                    let rel = input.release_all();
                    send_touch_events(control_handle, sw, sh, rel);
                    sdl.sdl_context.mouse().set_relative_mouse_mode(false);
                    renderer.set_title(&format_window_title(
                        false,
                        overlay_status.enabled,
                        hud_editor.active,
                    ));
                }
                Event::Window {
                    win_event:
                        WindowEvent::Resized(_, _)
                        | WindowEvent::SizeChanged(_, _)
                        | WindowEvent::Exposed,
                    ..
                } => {
                    let _ = renderer.redraw_current(&app_cfg, &overlay_status, &hud_editor)?;
                }
                Event::TextInput { text, .. } => {
                    debug!(text = %text, "SDL TextInput event");
                }
                Event::TextEditing {
                    text,
                    start,
                    length,
                    ..
                } => {
                    debug!(text = %text, start, length, "SDL TextEditing event");
                }
                Event::KeyDown {
                    repeat,
                    scancode,
                    keycode,
                    keymod,
                    ..
                } => {
                    debug!(
                        ?scancode,
                        ?keycode,
                        repeat,
                        shooting = input.shooting_mode(),
                        edit = hud_editor.active,
                        "SDL KeyDown"
                    );
                    if repeat {
                        continue;
                    }
                    let Some(sc) = scancode else {
                        continue;
                    };
                    flush_coalesced_mouse(&mut acc_xrel, &mut acc_yrel, &mut input, control_handle);
                    let ctrl_held = keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD);
                    if sc == Scancode::F3 {
                        hud_editor.active = !hud_editor.active;
                        hud_editor.reset_selection();
                        if hud_editor.active {
                            if input.shooting_mode() {
                                let (sw, sh) = input.screen_size();
                                let rel = input.release_all();
                                send_touch_events(control_handle, sw, sh, rel);
                                sdl.sdl_context.mouse().set_relative_mouse_mode(false);
                            }
                            overlay_status.enabled = true;
                            sdl.video.text_input().stop();
                        }
                        renderer.set_title(&format_window_title(
                            input.shooting_mode(),
                            overlay_status.enabled,
                            hud_editor.active,
                        ));
                        let _ = renderer.redraw_current(&app_cfg, &overlay_status, &hud_editor)?;
                        info!(edit_mode = hud_editor.active, "toggled visual HUD editor");
                    } else if sc == Scancode::F2 {
                        if hud_editor.active {
                            debug!("ignoring F2 while HUD editor is active");
                        } else {
                            overlay_status.enabled = !overlay_status.enabled;
                            renderer.set_title(&format_window_title(
                                input.shooting_mode(),
                                overlay_status.enabled,
                                hud_editor.active,
                            ));
                            let _ = renderer.redraw_current(&app_cfg, &overlay_status, &hud_editor)?;
                            info!(hud = overlay_status.enabled, "toggled HUD keymap overlay");
                        }
                    } else if sc == Scancode::F5 {
                        match AppConfig::load(config_path) {
                            Ok(new_cfg) => {
                                let (sw, sh) = input.screen_size();
                                let rel = input.reload_config(new_cfg.clone());
                                send_touch_events(control_handle, sw, sh, rel);
                                app_cfg = new_cfg;
                                hud_editor.dirty = false;
                                hud_editor.reset_selection();
                                overlay_status.set_toast("CONFIG RELOADED", true, Instant::now());
                                info!(
                                    path = %config_path,
                                    bindings = app_cfg.key_bindings.len(),
                                    "hot-reloaded keymap config"
                                );
                                let _ =
                                    renderer.redraw_current(&app_cfg, &overlay_status, &hud_editor)?;
                            }
                            Err(e) => {
                                error!("Failed to reload config: {e}");
                                overlay_status.set_toast("RELOAD ERROR", false, Instant::now());
                                let _ =
                                    renderer.redraw_current(&app_cfg, &overlay_status, &hud_editor)?;
                            }
                        }
                    } else if sc == Scancode::F11 {
                        if input.shooting_mode() {
                            let (sw, sh) = input.screen_size();
                            let rel = input.exit_shooting_mode();
                            send_touch_events(control_handle, sw, sh, rel);
                            sdl.sdl_context.mouse().set_relative_mouse_mode(false);
                            renderer.set_title(&format_window_title(
                                false,
                                overlay_status.enabled,
                                hud_editor.active,
                            ));
                        }
                        match renderer.toggle_fullscreen() {
                            Ok(is_fs) => {
                                sdl.video.text_input().stop();
                                let _ = renderer.redraw_current(&app_cfg, &overlay_status, &hud_editor)?;
                                info!(fullscreen = is_fs, "toggled fullscreen mode");
                            }
                            Err(err) => {
                                warn!(%err, "failed to toggle fullscreen mode");
                            }
                        }
                    } else if ctrl_held && sc == Scancode::S && (hud_editor.active || !input.shooting_mode()) {
                        match app_cfg.save_to_path(Path::new(config_path)) {
                            Ok(()) => {
                                hud_editor.dirty = false;
                                overlay_status.set_toast("SAVED PROFILE", true, Instant::now());
                                info!(path = %config_path, "saved keymap profile to disk");
                            }
                            Err(e) => {
                                error!(path = %config_path, "failed to save keymap profile: {e}");
                                overlay_status.set_toast("SAVE ERROR", false, Instant::now());
                            }
                        }
                        let _ = renderer.redraw_current(&app_cfg, &overlay_status, &hud_editor)?;
                    } else if ctrl_held && sc == Scancode::Q && (hud_editor.active || !input.shooting_mode()) {
                        break 'main_loop;
                    } else if hud_editor.active {
                        match hud_editor.on_key_down(&mut app_cfg, sc) {
                            EditorKeyResult::Added(key) => {
                                let (sw, sh) = input.screen_size();
                                let rel = input.reload_config(app_cfg.clone());
                                send_touch_events(control_handle, sw, sh, rel);
                                overlay_status.set_toast(format!("BOUND {key}"), true, Instant::now());
                            }
                            EditorKeyResult::Updated(key) => {
                                let (sw, sh) = input.screen_size();
                                let rel = input.reload_config(app_cfg.clone());
                                send_touch_events(control_handle, sw, sh, rel);
                                overlay_status.set_toast(format!("MOVED {key}"), true, Instant::now());
                            }
                            EditorKeyResult::Deleted(key) => {
                                let (sw, sh) = input.screen_size();
                                let rel = input.reload_config(app_cfg.clone());
                                send_touch_events(control_handle, sw, sh, rel);
                                overlay_status.set_toast(format!("DELETED {key}"), true, Instant::now());
                            }
                            EditorKeyResult::Rejected(reason) => {
                                overlay_status.set_toast(reason, false, Instant::now());
                            }
                            EditorKeyResult::Cancelled => {}
                            EditorKeyResult::None => {
                                if sc == Scancode::Escape {
                                    hud_editor.active = false;
                                    hud_editor.reset_selection();
                                    renderer.set_title(&format_window_title(
                                        input.shooting_mode(),
                                        overlay_status.enabled,
                                        false,
                                    ));
                                }
                            }
                        }
                        let _ = renderer.redraw_current(&app_cfg, &overlay_status, &hud_editor)?;
                    } else if input.is_toggle_key(sc) {
                        let (sw, sh) = input.screen_size();
                        let (shooting, rel) = input.toggle_shooting_mode();
                        send_touch_events(control_handle, sw, sh, rel);
                        sdl.sdl_context.mouse().set_relative_mouse_mode(shooting);
                        if shooting {
                            sdl.video.text_input().stop();
                        }
                        renderer.set_title(&format_window_title(
                            shooting,
                            overlay_status.enabled,
                            false,
                        ));
                    } else if sc == Scancode::Escape {
                        if input.shooting_mode() {
                            let (sw, sh) = input.screen_size();
                            let rel = input.exit_shooting_mode();
                            send_touch_events(control_handle, sw, sh, rel);
                            sdl.sdl_context.mouse().set_relative_mouse_mode(false);
                            renderer.set_title(&format_window_title(
                                false,
                                overlay_status.enabled,
                                false,
                            ));
                        }
                    } else {
                        let (sw, sh) = input.screen_size();
                        let ev = input.on_key_down(sc);
                        send_touch_events(control_handle, sw, sh, ev);
                    }
                }
                Event::KeyUp {
                    scancode,
                    keycode,
                    ..
                } => {
                    debug!(
                        ?scancode,
                        ?keycode,
                        shooting = input.shooting_mode(),
                        edit = hud_editor.active,
                        "SDL KeyUp"
                    );
                    if let Some(sc) = scancode {
                        flush_coalesced_mouse(
                            &mut acc_xrel,
                            &mut acc_yrel,
                            &mut input,
                            control_handle,
                        );
                        if !hud_editor.active
                            && !matches!(sc, Scancode::F2 | Scancode::F3 | Scancode::F5 | Scancode::F11)
                        {
                            let (sw, sh) = input.screen_size();
                            let ev = input.on_key_up(sc);
                            send_touch_events(control_handle, sw, sh, ev);
                        }
                    }
                }
                Event::MouseMotion {
                    x, y, xrel, yrel, ..
                } => {
                    last_mouse_win = (x, y);
                    if hud_editor.active {
                        if let Some((nx, ny)) = renderer.map_window_to_normalized(x, y) {
                            if hud_editor.on_mouse_move(&mut app_cfg, nx, ny) {
                                let (sw, sh) = input.screen_size();
                                let rel = input.reload_config(app_cfg.clone());
                                send_touch_events(control_handle, sw, sh, rel);
                                let _ =
                                    renderer.redraw_current(&app_cfg, &overlay_status, &hud_editor)?;
                            }
                        }
                    } else if input.shooting_mode() {
                        acc_xrel = acc_xrel.saturating_add(xrel);
                        acc_yrel = acc_yrel.saturating_add(yrel);
                    } else if let Some((vx, vy)) = renderer.map_window_to_video(x, y) {
                        let (sw, sh) = input.screen_size();
                        let ev = input.on_direct_mouse_move(vx, vy);
                        send_touch_events(control_handle, sw, sh, ev);
                    }
                }
                Event::MouseButtonDown {
                    mouse_btn, x, y, ..
                } => {
                    last_mouse_win = (x, y);
                    if hud_editor.active {
                        if let Some((nx, ny)) = renderer.map_window_to_normalized(x, y) {
                            match mouse_btn {
                                MouseButton::Left => {
                                    hud_editor.on_left_down(&app_cfg, nx, ny);
                                    let _ = renderer.redraw_current(
                                        &app_cfg,
                                        &overlay_status,
                                        &hud_editor,
                                    )?;
                                }
                                MouseButton::Right => {
                                    hud_editor.on_right_down(nx, ny);
                                    let _ = renderer.redraw_current(
                                        &app_cfg,
                                        &overlay_status,
                                        &hud_editor,
                                    )?;
                                }
                                _ => {}
                            }
                        }
                    } else {
                        flush_coalesced_mouse(
                            &mut acc_xrel,
                            &mut acc_yrel,
                            &mut input,
                            control_handle,
                        );
                        let (sw, sh) = input.screen_size();
                        if input.shooting_mode() {
                            let ev = input.on_mouse_button_shooting(mouse_btn, true);
                            send_touch_events(control_handle, sw, sh, ev);
                        } else if mouse_btn == MouseButton::Left {
                            if let Some((vx, vy)) = renderer.map_window_to_video(x, y) {
                                let ev = input.on_direct_mouse_down(vx, vy);
                                send_touch_events(control_handle, sw, sh, ev);
                            }
                        }
                    }
                }
                Event::MouseButtonUp {
                    mouse_btn, x, y, ..
                } => {
                    last_mouse_win = (x, y);
                    if hud_editor.active {
                        if mouse_btn == MouseButton::Left {
                            hud_editor.on_left_up();
                            let _ =
                                renderer.redraw_current(&app_cfg, &overlay_status, &hud_editor)?;
                        }
                    } else {
                        flush_coalesced_mouse(
                            &mut acc_xrel,
                            &mut acc_yrel,
                            &mut input,
                            control_handle,
                        );
                        let (sw, sh) = input.screen_size();
                        if input.shooting_mode() {
                            let ev = input.on_mouse_button_shooting(mouse_btn, false);
                            send_touch_events(control_handle, sw, sh, ev);
                        } else if mouse_btn == MouseButton::Left {
                            let pos = renderer.map_window_to_video(x, y);
                            let ev = input.on_direct_mouse_up(pos);
                            send_touch_events(control_handle, sw, sh, ev);
                        }
                    }
                }
                Event::MouseWheel {
                    y,
                    direction,
                    mouse_x,
                    mouse_y,
                    ..
                } => {
                    if hud_editor.active && y != 0 {
                        let delta_y = match direction {
                            MouseWheelDirection::Flipped => -y,
                            _ => y,
                        };
                        let (mx, my) = if mouse_x == 0 && mouse_y == 0 {
                            last_mouse_win
                        } else {
                            (mouse_x, mouse_y)
                        };
                        let (hx, hy) = renderer
                            .map_window_to_normalized(mx, my)
                            .unwrap_or((-1.0, -1.0));
                        if hud_editor.on_wheel(&mut app_cfg, delta_y, hx, hy) {
                            let (sw, sh) = input.screen_size();
                            let rel = input.reload_config(app_cfg.clone());
                            send_touch_events(control_handle, sw, sh, rel);
                            let _ =
                                renderer.redraw_current(&app_cfg, &overlay_status, &hud_editor)?;
                        }
                    }
                }
                _ => {}
            }
        }

        flush_coalesced_mouse(&mut acc_xrel, &mut acc_yrel, &mut input, control_handle);

        let now = Instant::now();
        let tick_ev = input.tick(now);
        if !tick_ev.is_empty() {
            had_activity = true;
            let (sw, sh) = input.screen_size();
            send_touch_events(control_handle, sw, sh, tick_ev);
        }

        let toast_expired = overlay_status.expire_toast(now);

        let mut latest_frame: Option<YuvFrame> = None;
        let mut channel_closed = false;
        loop {
            match frame_rx.try_recv() {
                Ok(frame) => {
                    if let Some(skipped) = latest_frame.replace(frame) {
                        let _ = recycle_tx.try_send(skipped);
                        render_dropped += 1;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    channel_closed = true;
                    break;
                }
            }
        }

        if let Some(frame) = latest_frame {
            had_activity = true;
            queue_max_us = queue_max_us.max(frame.decoded_at.elapsed().as_micros() as u64);

            let (old_w, old_h) = input.screen_size();
            let new_w = frame.width.clamp(1, u16::MAX as u32) as u16;
            let new_h = frame.height.clamp(1, u16::MAX as u32) as u16;
            if (old_w, old_h) != (new_w, new_h) {
                let rel = input.set_screen_size(new_w, new_h);
                send_touch_events(control_handle, old_w, old_h, rel);
            }

            let t_present = Instant::now();
            renderer.present_frame(&frame, &app_cfg, &overlay_status, &hud_editor)?;
            present_max_us = present_max_us.max(t_present.elapsed().as_micros() as u64);

            let presented_at = Instant::now();
            if let Some(prev_at) = last_presented_at {
                gap_max_us = gap_max_us.max(presented_at.duration_since(prev_at).as_micros() as u64);
            }
            last_presented_at = Some(presented_at);

            let _ = recycle_tx.try_send(frame);
            rendered_frames += 1;
        } else if channel_closed {
            info!("decoded frame channel disconnected; exiting render loop");
            break 'main_loop;
        } else if toast_expired {
            had_activity = true;
            let _ = renderer.redraw_current(&app_cfg, &overlay_status, &hud_editor)?;
        }

        let elapsed = last_log.elapsed();
        if elapsed >= Duration::from_secs(5) {
            let secs = elapsed.as_secs_f64();
            let (decoded, total_decode_us, max_decode_us, decode_dropped) = stats.take_snapshot();
            let render_fps = rendered_frames as f64 / secs;
            let decode_avg_ms = if decoded > 0 {
                (total_decode_us as f64 / decoded as f64) / 1000.0
            } else {
                0.0
            };
            let decode_max_ms = max_decode_us as f64 / 1000.0;
            let present_max_ms = present_max_us as f64 / 1000.0;
            let gap_max_ms = gap_max_us as f64 / 1000.0;
            let total_dropped = decode_dropped + render_dropped;

            debug!(
                queue_max_ms = format_args!("{:.2}", queue_max_us as f64 / 1000.0),
                "frame queue latency"
            );
            info!(
                "stats: render_fps={render_fps:.1} decode_avg={decode_avg_ms:.2}ms decode_max={decode_max_ms:.2}ms present_max={present_max_ms:.2}ms gap_max={gap_max_ms:.2}ms dropped={total_dropped}"
            );

            rendered_frames = 0;
            render_dropped = 0;
            present_max_us = 0;
            gap_max_us = 0;
            queue_max_us = 0;
            last_log = Instant::now();
        }

        if !had_activity {
            std::thread::sleep(Duration::from_micros(500));
        }
    }

    let (sw, sh) = input.screen_size();
    let rel = input.release_all();
    send_touch_events(control_handle, sw, sh, rel);
    sdl.sdl_context.mouse().set_relative_mouse_mode(false);

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_defaults_and_overrides() {
        let def = parse_cli_args(["droidcast-rs"]).unwrap();
        assert_eq!(def, CliOptions::default());

        let custom = parse_cli_args([
            "droidcast-rs",
            "--config",
            "profiles/custom.toml",
            "--max-size",
            "1280",
            "--bitrate-mbps=20",
            "--max-fps",
            "120",
            "--vsync",
            "--no-codec-opts",
        ])
        .unwrap();
        assert_eq!(custom.config_path, "profiles/custom.toml");
        assert_eq!(custom.max_size, 1280);
        assert_eq!(custom.bitrate_mbps, 20);
        assert_eq!(custom.max_fps, 120);
        assert!(custom.vsync);
        assert!(custom.no_codec_opts);
        assert!(!custom.help);
    }

    #[test]
    fn cli_config_eq_and_help_and_unknown_flag() {
        let eq = parse_cli_args(["droidcast-rs", "--config=/tmp/test.toml"]).unwrap();
        assert_eq!(eq.config_path, "/tmp/test.toml");

        let help = parse_cli_args(["droidcast-rs", "--help"]).unwrap();
        assert!(help.help);

        assert!(parse_cli_args(["droidcast-rs", "--bogus"]).is_err());
        assert!(parse_cli_args(["droidcast-rs", "--config="]).is_err());
    }

    #[test]
    fn cli_parses_fullscreen_default_and_windowed_overrides() {
        let def = parse_cli_args(["droidcast-rs"]).unwrap();
        assert!(def.fullscreen);

        let windowed_long = parse_cli_args(["droidcast-rs", "--windowed"]).unwrap();
        assert!(!windowed_long.fullscreen);

        let windowed_short = parse_cli_args(["droidcast-rs", "-w"]).unwrap();
        assert!(!windowed_short.fullscreen);

        let fs_long = parse_cli_args(["droidcast-rs", "-w", "--fullscreen"]).unwrap();
        assert!(fs_long.fullscreen);

        let fs_short = parse_cli_args(["droidcast-rs", "--windowed", "-f"]).unwrap();
        assert!(fs_short.fullscreen);

        let last_wins = parse_cli_args(["droidcast-rs", "-f", "-w"]).unwrap();
        assert!(!last_wins.fullscreen);
    }

    #[test]
    fn window_title_includes_edit_and_hud_states() {
        assert_eq!(format_window_title(false, false, false), TITLE_CURSOR);
        assert_eq!(
            format_window_title(false, true, false),
            format!("{TITLE_CURSOR} [HUD]")
        );
        assert_eq!(
            format_window_title(true, true, false),
            format!("{TITLE_SHOOTING} [HUD]")
        );
        assert_eq!(format_window_title(false, true, true), TITLE_EDIT_HUD);
    }
}
