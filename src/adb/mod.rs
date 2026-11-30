// Phase 2 public ADB/protocol APIs are wired into main.rs in Phases 3–4.
#![allow(dead_code)]

//! ADB automation and scrcpy-server v3.3.4 bootstrap.

pub mod control;
pub mod protocol;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tracing::{debug, info, warn};

use protocol::{
    CODEC_ID_H264, CODEC_META_SIZE, CodecMeta, DEVICE_META_SIZE, DeviceMeta,
    SCRCPY_SERVER_REMOTE_PATH,
};

const CONNECT_MAX_ATTEMPTS: usize = 30;
const CONNECT_RETRY_DELAY: Duration = Duration::from_millis(100);
const DUMMY_BYTE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct AdbConfig {
    pub adb_port: u16,
    pub max_size: u16,
    pub max_fps: u16,
    pub bit_rate: u32,
    pub codec_options: Option<String>,
    pub server_jar_path: PathBuf,
    pub server_version: String,
}

impl Default for AdbConfig {
    fn default() -> Self {
        Self {
            adb_port: 27183,
            max_size: 1920,
            max_fps: 0,
            bit_rate: 16_000_000,
            codec_options: Some("low-latency:int=1,priority:int=0".to_string()),
            server_jar_path: PathBuf::from("assets/scrcpy-server"),
            server_version: "3.3.4".to_string(),
        }
    }
}

/// Formats the `app_process` command string launched on Android via `adb shell`.
pub fn build_server_command(cfg: &AdbConfig) -> String {
    let mut cmd = format!(
        "CLASSPATH={SCRCPY_SERVER_REMOTE_PATH} app_process / com.genymobile.scrcpy.Server {} \
         tunnel_forward=true audio=false video=true control=true video_codec=h264 \
         max_size={} video_bit_rate={} \
         send_device_meta=true send_codec_meta=true send_frame_meta=true send_dummy_byte=true",
        cfg.server_version, cfg.max_size, cfg.bit_rate
    );
    if cfg.max_fps > 0 {
        cmd.push_str(&format!(" max_fps={}", cfg.max_fps));
    }
    if let Some(opts) = cfg
        .codec_options
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        cmd.push_str(&format!(" video_codec_options={opts}"));
    }
    cmd
}

pub struct AdbSession {
    pub video_stream: TcpStream,
    pub control_stream: TcpStream,
    pub device_meta: DeviceMeta,
    pub codec_meta: CodecMeta,
    server_child: Child,
    adb_port: u16,
}

/// Owns the ADB server process and port forward after splitting [`AdbSession`].
pub struct AdbGuard {
    server_child: Child,
    adb_port: u16,
}

impl AdbGuard {
    /// Terminates the remote/local scrcpy-server process and removes the ADB port forward.
    pub async fn shutdown(mut self) {
        cleanup_failed_session(&mut self.server_child, self.adb_port).await;
    }
}

/// Pushes `scrcpy-server`, sets up `adb forward`, starts the server, and opens video + control sockets.
pub async fn connect(cfg: &AdbConfig) -> Result<AdbSession> {
    if !cfg.server_jar_path.exists() {
        bail!(
            "scrcpy-server jar not found at {}",
            cfg.server_jar_path.display()
        );
    }

    let jar_path_str = cfg
        .server_jar_path
        .to_str()
        .context("server_jar_path is not valid UTF-8")?;

    run_adb(&["push", jar_path_str, SCRCPY_SERVER_REMOTE_PATH])
        .await
        .context("failed to push scrcpy-server to device")?;

    let forward_spec = format!("tcp:{}", cfg.adb_port);
    let _ = run_adb(&["forward", "--remove", &forward_spec]).await;
    run_adb(&["forward", &forward_spec, "localabstract:scrcpy"])
        .await
        .context("failed to set up adb forward")?;

    let shell_cmd = build_server_command(cfg);

    info!(port = cfg.adb_port, version = %cfg.server_version, "launching scrcpy-server");
    let mut server_child = Command::new("adb")
        .args(["shell", &shell_cmd])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("failed to spawn adb shell scrcpy-server")?;

    let recent_stderr = Arc::new(Mutex::new(VecDeque::with_capacity(10)));
    spawn_server_pipe_drainers(&mut server_child, &recent_stderr);

    match establish_sockets(cfg.adb_port, &mut server_child, &recent_stderr).await {
        Ok((video_stream, control_stream, device_meta, codec_meta)) => Ok(AdbSession {
            video_stream,
            control_stream,
            device_meta,
            codec_meta,
            server_child,
            adb_port: cfg.adb_port,
        }),
        Err(err) => {
            cleanup_failed_session(&mut server_child, cfg.adb_port).await;
            Err(err)
        }
    }
}

fn spawn_server_pipe_drainers(
    server_child: &mut Child,
    recent_stderr: &Arc<Mutex<VecDeque<String>>>,
) {
    if let Some(stdout) = server_child.stdout.take() {
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                debug!("scrcpy-server: {line}");
            }
        });
    }

    if let Some(stderr) = server_child.stderr.take() {
        let stderr_ring = Arc::clone(recent_stderr);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                warn!("scrcpy-server stderr: {line}");
                if let Ok(mut guard) = stderr_ring.lock() {
                    if guard.len() >= 10 {
                        guard.pop_front();
                    }
                    guard.push_back(line);
                }
            }
        });
    }
}

fn format_recent_stderr(recent_stderr: &Arc<Mutex<VecDeque<String>>>) -> String {
    let Ok(guard) = recent_stderr.lock() else {
        return String::new();
    };
    if guard.is_empty() {
        String::new()
    } else {
        guard.iter().cloned().collect::<Vec<_>>().join(" | ")
    }
}

async fn establish_sockets(
    adb_port: u16,
    server_child: &mut Child,
    recent_stderr: &Arc<Mutex<VecDeque<String>>>,
) -> Result<(TcpStream, TcpStream, DeviceMeta, CodecMeta)> {
    let addr = format!("127.0.0.1:{adb_port}");
    let mut video_stream = connect_video_with_dummy(&addr, server_child, recent_stderr).await?;
    video_stream
        .set_nodelay(true)
        .context("failed to set TCP_NODELAY on video_stream")?;

    // In scrcpy v3.3.4 tunnel_forward=true mode, DesktopConnection.open() synchronously accepts
    // controlSocket before returning and writing DeviceMeta/CodecMeta onto videoSocket.
    let control_stream = TcpStream::connect(&addr)
        .await
        .context("failed to connect control socket")?;
    control_stream
        .set_nodelay(true)
        .context("failed to set TCP_NODELAY on control_stream")?;

    let mut device_buf = [0u8; DEVICE_META_SIZE];
    video_stream
        .read_exact(&mut device_buf)
        .await
        .context("failed to read 64-byte DeviceMeta")?;
    let device_meta = DeviceMeta::parse(&device_buf);

    let mut codec_buf = [0u8; CODEC_META_SIZE];
    video_stream
        .read_exact(&mut codec_buf)
        .await
        .context("failed to read 12-byte CodecMeta")?;
    let codec_meta = CodecMeta::parse(&codec_buf);

    if codec_meta.codec_id != CODEC_ID_H264 {
        bail!(
            "unexpected codec_id 0x{:08x} (expected H.264 0x{:08x})",
            codec_meta.codec_id,
            CODEC_ID_H264
        );
    }

    info!(
        device = %device_meta.name,
        width = codec_meta.width,
        height = codec_meta.height,
        "scrcpy session established"
    );

    Ok((video_stream, control_stream, device_meta, codec_meta))
}

async fn connect_video_with_dummy(
    addr: &str,
    server_child: &mut Child,
    recent_stderr: &Arc<Mutex<VecDeque<String>>>,
) -> Result<TcpStream> {
    let mut last_err = None;

    for attempt in 1..=CONNECT_MAX_ATTEMPTS {
        if let Some(status) = server_child
            .try_wait()
            .context("failed to poll scrcpy-server process")?
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let stderr_tail = format_recent_stderr(recent_stderr);
            if stderr_tail.is_empty() {
                bail!("scrcpy-server exited prematurely with status {status}");
            } else {
                bail!("scrcpy-server exited prematurely with status {status}: {stderr_tail}");
            }
        }

        match TcpStream::connect(addr).await {
            Ok(mut stream) => {
                let mut dummy = [0u8; 1];
                match tokio::time::timeout(DUMMY_BYTE_TIMEOUT, stream.read_exact(&mut dummy)).await
                {
                    Ok(Ok(_)) => {
                        debug!(attempt, "received scrcpy dummy byte on video socket");
                        return Ok(stream);
                    }
                    Ok(Err(err)) => {
                        debug!(attempt, %err, "video socket dummy byte failed; retrying");
                        last_err = Some(anyhow::Error::new(err));
                    }
                    Err(_) => {
                        debug!(attempt, "video socket dummy byte timed out; retrying");
                        last_err = Some(anyhow::anyhow!("timed out waiting for dummy byte"));
                    }
                }
            }
            Err(err) => {
                debug!(attempt, %err, "video socket TCP connect failed; retrying");
                last_err = Some(anyhow::Error::new(err));
            }
        }

        if attempt < CONNECT_MAX_ATTEMPTS {
            tokio::time::sleep(CONNECT_RETRY_DELAY).await;
        }
    }

    tokio::time::sleep(Duration::from_millis(50)).await;
    let stderr_tail = format_recent_stderr(recent_stderr);
    let base_err = last_err.unwrap_or_else(|| anyhow::anyhow!("failed to connect to {addr}"));
    if stderr_tail.is_empty() {
        Err(base_err).context("exhausted retries waiting for scrcpy video socket dummy byte")
    } else {
        Err(base_err).with_context(|| {
            format!("exhausted retries waiting for scrcpy video socket dummy byte (stderr: {stderr_tail})")
        })
    }
}

impl AdbSession {
    /// Splits the session into its raw streams, metadata, and shutdown guard.
    pub fn into_parts(self) -> (TcpStream, TcpStream, DeviceMeta, CodecMeta, AdbGuard) {
        (
            self.video_stream,
            self.control_stream,
            self.device_meta,
            self.codec_meta,
            AdbGuard {
                server_child: self.server_child,
                adb_port: self.adb_port,
            },
        )
    }

    /// Terminates the remote/local scrcpy-server process and removes the ADB port forward.
    pub async fn shutdown(mut self) {
        cleanup_failed_session(&mut self.server_child, self.adb_port).await;
    }
}

async fn cleanup_failed_session(server_child: &mut Child, adb_port: u16) {
    if let Err(err) = server_child.kill().await {
        warn!(%err, "failed to kill scrcpy-server child process");
    }
    let _ = server_child.wait().await;

    let forward_spec = format!("tcp:{adb_port}");
    if let Err(err) = run_adb(&["forward", "--remove", &forward_spec]).await {
        warn!(%err, port = adb_port, "failed to remove adb forward");
    }
}

async fn run_adb(args: &[&str]) -> Result<()> {
    let output = Command::new("adb")
        .args(args)
        .output()
        .await
        .with_context(|| format!("failed to execute adb {:?}", args))?;

    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "adb {:?} failed ({}): stdout={} stderr={}",
            args,
            output.status,
            stdout.trim(),
            stderr.trim()
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_server_command_defaults_omit_max_fps_and_include_codec_options() {
        let cmd = build_server_command(&AdbConfig::default());
        assert!(cmd.contains("max_size=1920"));
        assert!(cmd.contains("video_bit_rate=16000000"));
        assert!(!cmd.contains("max_fps="));
        assert!(cmd.contains("video_codec_options=low-latency:int=1,priority:int=0"));
    }

    #[test]
    fn build_server_command_respects_fps_cap_and_no_codec_opts() {
        let cfg = AdbConfig {
            max_size: 1280,
            max_fps: 90,
            bit_rate: 12_000_000,
            codec_options: None,
            ..AdbConfig::default()
        };
        let cmd = build_server_command(&cfg);
        assert!(cmd.contains("max_size=1280"));
        assert!(cmd.contains("video_bit_rate=12000000"));
        assert!(cmd.contains("max_fps=90"));
        assert!(!cmd.contains("video_codec_options="));
    }
}
