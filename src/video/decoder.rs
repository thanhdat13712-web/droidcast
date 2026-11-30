//! Zero-latency H.264 FFmpeg decoder with a lock-free YUV420P frame recycling pool.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender, TrySendError};
use ffmpeg_next::codec::{self, Flags, threading};
use ffmpeg_next::format::Pixel;
use ffmpeg_next::software::scaling;
use ffmpeg_next::{Error as FfmpegError, Packet, decoder, frame};
use tracing::{error, info, warn};

use super::stream::EncodedPacket;

#[derive(Debug, Clone)]
pub struct YuvFrame {
    pub width: u32,
    pub height: u32,
    pub y_plane: Vec<u8>,
    pub u_plane: Vec<u8>,
    pub v_plane: Vec<u8>,
    pub y_stride: usize,
    pub u_stride: usize,
    pub v_stride: usize,
    pub decoded_at: Instant,
    pub decode_us: u64,
}

impl YuvFrame {
    pub fn empty() -> Self {
        Self {
            width: 0,
            height: 0,
            y_plane: Vec::new(),
            u_plane: Vec::new(),
            v_plane: Vec::new(),
            y_stride: 0,
            u_stride: 0,
            v_stride: 0,
            decoded_at: Instant::now(),
            decode_us: 0,
        }
    }
}

#[derive(Default)]
pub struct DecoderStats {
    pub frames_decoded: AtomicU64,
    pub total_decode_us: AtomicU64,
    pub max_decode_us: AtomicU64,
    pub frames_dropped: AtomicU64,
}

impl DecoderStats {
    /// Atomically reads and resets `(frames_decoded, total_decode_us, max_decode_us, frames_dropped)`.
    pub fn take_snapshot(&self) -> (u64, u64, u64, u64) {
        (
            self.frames_decoded.swap(0, Ordering::Relaxed),
            self.total_decode_us.swap(0, Ordering::Relaxed),
            self.max_decode_us.swap(0, Ordering::Relaxed),
            self.frames_dropped.swap(0, Ordering::Relaxed),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendOutcome {
    Sent,
    ReplacedOldest,
    Disconnected,
}

/// Sends `value` into a bounded channel, recycling any dropped stale item back to `recycle_tx`.
pub fn send_drop_oldest<T>(
    tx: &Sender<T>,
    rx: &Receiver<T>,
    recycle_tx: &Sender<T>,
    value: T,
) -> SendOutcome {
    match tx.try_send(value) {
        Ok(()) => SendOutcome::Sent,
        Err(TrySendError::Disconnected(_)) => SendOutcome::Disconnected,
        Err(TrySendError::Full(newest)) => {
            if let Ok(stale) = rx.try_recv() {
                let _ = recycle_tx.try_send(stale);
            }
            match tx.try_send(newest) {
                Ok(()) => SendOutcome::ReplacedOldest,
                Err(TrySendError::Disconnected(_)) => SendOutcome::Disconnected,
                Err(TrySendError::Full(unplaced)) => {
                    let _ = recycle_tx.try_send(unplaced);
                    SendOutcome::ReplacedOldest
                }
            }
        }
    }
}

pub struct H264Decoder {
    decoder: decoder::Video,
    pending_config: Option<Vec<u8>>,
    sws: Option<(scaling::Context, Pixel, u32, u32)>,
    decoded_frame: frame::Video,
    converted_frame: frame::Video,
}

impl H264Decoder {
    /// Creates an H.264 decoder configured for minimum-latency slice-only decoding.
    pub fn new() -> Result<Self> {
        ffmpeg_next::init().context("failed to initialize ffmpeg")?;

        let codec = decoder::find(codec::Id::H264).context("H.264 decoder not found")?;
        let mut ctx = codec::Context::new_with_codec(codec);
        ctx.set_flags(Flags::LOW_DELAY);

        let mut threading_cfg = threading::Config::kind(threading::Type::Slice);
        threading_cfg.count = 1;
        ctx.set_threading(threading_cfg);

        let decoder = ctx
            .decoder()
            .open_as(codec)
            .context("failed to open H.264 decoder")?
            .video()
            .context("opened H.264 codec is not a video decoder")?;

        Ok(Self {
            decoder,
            pending_config: None,
            sws: None,
            decoded_frame: frame::Video::empty(),
            converted_frame: frame::Video::empty(),
        })
    }

    /// Feeds one scrcpy packet to FFmpeg, filling recycled [`YuvFrame`] buffers into `out`.
    pub fn decode_packet(
        &mut self,
        pkt: EncodedPacket,
        recycle_rx: &Receiver<YuvFrame>,
        out: &mut Vec<YuvFrame>,
    ) -> Result<()> {
        if pkt.header.is_config {
            self.pending_config = Some(pkt.data);
            return Ok(());
        }

        let t0 = Instant::now();
        let mut ff_pkt = if let Some(mut cfg) = self.pending_config.take() {
            cfg.extend_from_slice(&pkt.data);
            Packet::copy(&cfg)
        } else {
            Packet::copy(&pkt.data)
        };
        ff_pkt.set_pts(Some(pkt.header.pts_us as i64));

        self.decoder
            .send_packet(&ff_pkt)
            .context("H.264 send_packet failed")?;

        loop {
            match self.decoder.receive_frame(&mut self.decoded_frame) {
                Ok(()) => {
                    let mut yuv = recycle_rx.try_recv().unwrap_or_else(|_| YuvFrame::empty());
                    self.fill_extracted_yuv420p(&mut yuv, 0, t0)?;
                    yuv.decode_us = t0.elapsed().as_micros() as u64;
                    yuv.decoded_at = Instant::now();
                    out.push(yuv);
                }
                Err(FfmpegError::Other { errno }) if errno == ffmpeg_next::error::EAGAIN => break,
                Err(FfmpegError::Eof) => break,
                Err(err) => return Err(err).context("H.264 receive_frame failed"),
            }
        }

        Ok(())
    }

    fn fill_extracted_yuv420p(
        &mut self,
        target: &mut YuvFrame,
        decode_us: u64,
        decoded_at: Instant,
    ) -> Result<()> {
        let fmt = self.decoded_frame.format();
        let width = self.decoded_frame.width();
        let height = self.decoded_frame.height();

        if matches!(fmt, Pixel::YUV420P | Pixel::YUVJ420P) {
            fill_yuv420_planes(
                target,
                &self.decoded_frame,
                width,
                height,
                decode_us,
                decoded_at,
            );
            return Ok(());
        }

        let needs_new_sws = match self.sws.as_ref() {
            Some((_, prev_fmt, prev_w, prev_h)) => {
                *prev_fmt != fmt || *prev_w != width || *prev_h != height
            }
            None => true,
        };

        if needs_new_sws {
            let sws = scaling::Context::get(
                fmt,
                width,
                height,
                Pixel::YUV420P,
                width,
                height,
                scaling::Flags::BILINEAR,
            )
            .context("failed to create swscale YUV420P conversion context")?;
            self.sws = Some((sws, fmt, width, height));
        }

        if self.converted_frame.width() != width
            || self.converted_frame.height() != height
            || self.converted_frame.format() != Pixel::YUV420P
        {
            self.converted_frame = frame::Video::new(Pixel::YUV420P, width, height);
        }

        let (sws, _, _, _) = self.sws.as_mut().expect("swscale context initialized");
        sws.run(&self.decoded_frame, &mut self.converted_frame)
            .context("swscale conversion to YUV420P failed")?;

        fill_yuv420_planes(
            target,
            &self.converted_frame,
            width,
            height,
            decode_us,
            decoded_at,
        );
        Ok(())
    }
}

/// Copies Y/U/V planes into `target` reusing existing `Vec` capacity (zero heap allocation after warmup).
pub fn fill_yuv420_planes(
    target: &mut YuvFrame,
    frame: &frame::Video,
    width: u32,
    height: u32,
    decode_us: u64,
    decoded_at: Instant,
) {
    target.width = width;
    target.height = height;
    target.y_stride = frame.stride(0);
    target.u_stride = frame.stride(1);
    target.v_stride = frame.stride(2);
    target.decoded_at = decoded_at;
    target.decode_us = decode_us;

    copy_plane_into(&mut target.y_plane, frame.data(0));
    copy_plane_into(&mut target.u_plane, frame.data(1));
    copy_plane_into(&mut target.v_plane, frame.data(2));
}

fn copy_plane_into(dst: &mut Vec<u8>, src: &[u8]) {
    dst.clear();
    dst.extend_from_slice(src);
}

/// Spawns a dedicated OS thread decoding H.264 packets with drop-oldest pooled frame delivery.
pub fn spawn_decoder_thread(
    packet_rx: Receiver<EncodedPacket>,
    frame_tx: Sender<YuvFrame>,
    frame_rx_drain: Receiver<YuvFrame>,
    recycle_rx: Receiver<YuvFrame>,
    recycle_tx: Sender<YuvFrame>,
    stats: Arc<DecoderStats>,
    stop: Arc<AtomicBool>,
) -> Result<std::thread::JoinHandle<()>> {
    ffmpeg_next::init().context("failed to initialize ffmpeg")?;

    let (init_tx, init_rx) = crossbeam_channel::bounded::<Result<()>>(1);
    let handle = std::thread::Builder::new()
        .name("h264-decoder".to_string())
        .spawn(move || {
            let mut decoder = match H264Decoder::new() {
                Ok(dec) => {
                    let _ = init_tx.send(Ok(()));
                    dec
                }
                Err(err) => {
                    let _ = init_tx.send(Err(err));
                    return;
                }
            };

            let mut decoded_batch = Vec::with_capacity(2);
            while !stop.load(Ordering::Relaxed) {
                let pkt = match packet_rx.recv() {
                    Ok(pkt) => pkt,
                    Err(_) => {
                        info!("video packet channel closed; stopping decoder thread");
                        break;
                    }
                };

                if stop.load(Ordering::Relaxed) {
                    break;
                }

                decoded_batch.clear();
                if let Err(err) = decoder.decode_packet(pkt, &recycle_rx, &mut decoded_batch) {
                    warn!(%err, "H.264 decode error");
                    continue;
                }

                for yuv in decoded_batch.drain(..) {
                    stats.frames_decoded.fetch_add(1, Ordering::Relaxed);
                    stats
                        .total_decode_us
                        .fetch_add(yuv.decode_us, Ordering::Relaxed);
                    stats
                        .max_decode_us
                        .fetch_max(yuv.decode_us, Ordering::Relaxed);

                    match send_drop_oldest(&frame_tx, &frame_rx_drain, &recycle_tx, yuv) {
                        SendOutcome::Sent => {}
                        SendOutcome::ReplacedOldest => {
                            stats.frames_dropped.fetch_add(1, Ordering::Relaxed);
                        }
                        SendOutcome::Disconnected => {
                            info!("frame render channel disconnected; stopping decoder thread");
                            return;
                        }
                    }
                }
            }
        })
        .context("failed to spawn h264-decoder OS thread")?;

    match init_rx.recv() {
        Ok(Ok(())) => Ok(handle),
        Ok(Err(err)) => {
            let _ = handle.join();
            Err(err)
        }
        Err(err) => {
            error!(%err, "decoder thread exited before reporting initialization");
            let _ = handle.join();
            Err(err).context("decoder thread failed during startup")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h264_decoder_initializes_low_delay() {
        let dec = H264Decoder::new().unwrap();
        drop(dec);
    }

    #[test]
    fn send_drop_oldest_keeps_newest_and_recycles_stale_frame() {
        let (tx, rx) = crossbeam_channel::bounded::<u32>(2);
        let (recycle_tx, recycle_rx) = crossbeam_channel::bounded::<u32>(3);

        assert_eq!(send_drop_oldest(&tx, &rx, &recycle_tx, 1), SendOutcome::Sent);
        assert_eq!(send_drop_oldest(&tx, &rx, &recycle_tx, 2), SendOutcome::Sent);
        assert_eq!(
            send_drop_oldest(&tx, &rx, &recycle_tx, 3),
            SendOutcome::ReplacedOldest
        );
        assert_eq!(rx.recv().unwrap(), 2);
        assert_eq!(rx.recv().unwrap(), 3);
        assert_eq!(recycle_rx.recv().unwrap(), 1);
    }

    #[test]
    fn yuv_frame_plane_reuse_avoids_reallocation() {
        let mut buf = Vec::with_capacity(4096);
        let src_a = vec![0xAAu8; 4096];
        let src_b = vec![0x55u8; 4096];

        copy_plane_into(&mut buf, &src_a);
        let ptr_after_first = buf.as_ptr();
        let cap_after_first = buf.capacity();

        copy_plane_into(&mut buf, &src_b);
        assert_eq!(buf.as_ptr(), ptr_after_first);
        assert_eq!(buf.capacity(), cap_after_first);
        assert_eq!(buf[0], 0x55);
    }
}
