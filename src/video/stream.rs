//! Async scrcpy H.264 video stream packet reader.

use std::time::Duration;

use crossbeam_channel::{Sender, TrySendError};
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio::task::JoinHandle;
use tracing::{error, info, warn};

use crate::adb::protocol::{FRAME_HEADER_SIZE, FrameHeader};

/// Guard limit for a single encoded scrcpy video packet (16 MiB).
pub const MAX_VIDEO_PACKET_SIZE: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct EncodedPacket {
    pub header: FrameHeader,
    pub data: Vec<u8>,
}

/// Spawns an async task reading framed H.264 packets from `video_stream` into `tx`.
pub fn spawn_video_reader(
    mut video_stream: TcpStream,
    tx: Sender<EncodedPacket>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut hdr_buf = [0u8; FRAME_HEADER_SIZE];

        loop {
            match video_stream.read_exact(&mut hdr_buf).await {
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                    info!("video stream reached EOF");
                    break;
                }
                Err(err) => {
                    warn!(%err, "failed to read video frame header");
                    break;
                }
            }

            let header = FrameHeader::parse(&hdr_buf);
            let packet_size = header.packet_size as usize;

            if packet_size == 0 {
                continue;
            }
            if packet_size > MAX_VIDEO_PACKET_SIZE {
                error!(
                    packet_size,
                    max = MAX_VIDEO_PACKET_SIZE,
                    "video packet exceeds maximum allowed size"
                );
                break;
            }

            let mut data = vec![0u8; packet_size];
            if let Err(err) = video_stream.read_exact(&mut data).await {
                if err.kind() == std::io::ErrorKind::UnexpectedEof {
                    info!(packet_size, "video stream reached EOF mid-packet");
                } else {
                    warn!(%err, packet_size, "failed to read video packet payload");
                }
                break;
            }

            let mut pending = EncodedPacket { header, data };
            loop {
                match tx.try_send(pending) {
                    Ok(()) => break,
                    Err(TrySendError::Disconnected(_)) => {
                        info!("video decoder channel disconnected; stopping reader");
                        return;
                    }
                    Err(TrySendError::Full(pkt)) => {
                        pending = pkt;
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adb::protocol::{PACKET_FLAG_CONFIG, PACKET_FLAG_KEY_FRAME};
    use crossbeam_channel::bounded;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn video_reader_parses_config_and_frame_packets_until_eof() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let accept_fut = listener.accept();
        let connect_fut = TcpStream::connect(addr);
        let (accepted, connected) = tokio::join!(accept_fut, connect_fut);
        let (mut server_stream, _) = accepted.unwrap();
        let client_stream = connected.unwrap();

        let (tx, rx) = bounded(8);
        let reader_task = spawn_video_reader(client_stream, tx);

        // Config packet (SPS/PPS)
        let cfg_payload = b"\x00\x00\x00\x01\x67\x42\x00\x1e";
        server_stream.write_u64(PACKET_FLAG_CONFIG).await.unwrap();
        server_stream
            .write_u32(cfg_payload.len() as u32)
            .await
            .unwrap();
        server_stream.write_all(cfg_payload).await.unwrap();

        // Keyframe packet
        let idr_payload = b"\x00\x00\x00\x01\x65\x88\x84";
        let pts = 16_666u64;
        server_stream
            .write_u64(PACKET_FLAG_KEY_FRAME | pts)
            .await
            .unwrap();
        server_stream
            .write_u32(idr_payload.len() as u32)
            .await
            .unwrap();
        server_stream.write_all(idr_payload).await.unwrap();
        server_stream.flush().await.unwrap();
        drop(server_stream);

        reader_task.await.unwrap();

        let pkt1 = rx.recv().unwrap();
        assert!(pkt1.header.is_config);
        assert!(!pkt1.header.is_key_frame);
        assert_eq!(pkt1.data, cfg_payload);

        let pkt2 = rx.recv().unwrap();
        assert!(!pkt2.header.is_config);
        assert!(pkt2.header.is_key_frame);
        assert_eq!(pkt2.header.pts_us, pts);
        assert_eq!(pkt2.data, idr_payload);

        assert!(rx.try_recv().is_err());
    }
}
