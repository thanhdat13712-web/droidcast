//! Async TCP control socket loop for scrcpy v3.3.4.

use bytes::BytesMut;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::{debug, error, warn};

use super::protocol::{
    ControlMessage, DEVICE_MSG_TYPE_ACK_CLIPBOARD, DEVICE_MSG_TYPE_CLIPBOARD,
    DEVICE_MSG_TYPE_UHID_OUTPUT, TOUCH_MSG_SIZE, TouchAction, TouchEvent,
};

const MAX_CLIPBOARD_LEN: usize = 1024 * 1024;
const MAX_BATCH_BYTES: usize = 512;

/// Handle for pushing [`ControlMessage`]s to the background control socket task.
pub struct ControlHandle {
    tx: mpsc::Sender<ControlMessage>,
    task: JoinHandle<()>,
}

impl ControlHandle {
    /// Creates a bounded channel of `capacity` and spawns [`spawn_control_loop`].
    pub fn spawn(stream: TcpStream, capacity: usize) -> Self {
        let (tx, rx) = mpsc::channel(capacity);
        let task = spawn_control_loop(stream, rx);
        Self { tx, task }
    }

    /// Non-blocking send intended for the low-latency input thread.
    /// Sheds redundant `TouchAction::Move` events when channel headroom drops below 32 slots
    /// so critical `Down`/`Up` transitions are never dropped.
    pub fn try_send(&self, msg: ControlMessage) -> Result<(), mpsc::error::TrySendError<ControlMessage>> {
        let is_move = matches!(
            msg,
            ControlMessage::Touch {
                event: TouchEvent {
                    action: TouchAction::Move,
                    ..
                },
                ..
            }
        );
        let reserve = 32usize.min(self.tx.max_capacity() / 2);
        if is_move && self.tx.capacity() < reserve {
            debug!(
                remaining = self.tx.capacity(),
                reserve,
                "control channel low headroom; dropping redundant Move"
            );
            return Ok(());
        }
        self.tx.try_send(msg)
    }

    /// Async send for lifecycle/control actions.
    pub async fn send(&self, msg: ControlMessage) -> Result<(), mpsc::error::SendError<ControlMessage>> {
        self.tx.send(msg).await
    }

    /// Closes the channel and waits for the control loop task to finish.
    pub async fn shutdown(self) {
        drop(self.tx);
        let _ = self.task.await;
    }
}

/// Spawns the async control writer and device-message drainer on `stream`.
pub fn spawn_control_loop(stream: TcpStream, mut rx: mpsc::Receiver<ControlMessage>) -> JoinHandle<()> {
    tokio::spawn(async move {
        if let Err(err) = stream.set_nodelay(true) {
            error!(%err, "failed to set TCP_NODELAY on control stream");
            return;
        }

        let (read_half, mut write_half) = stream.into_split();
        let reader_task = tokio::spawn(drain_device_messages(read_half));

        let mut buf = BytesMut::with_capacity(1024);
        while let Some(msg) = rx.recv().await {
            buf.clear();
            msg.serialize(&mut buf);

            while buf.len() + TOUCH_MSG_SIZE <= MAX_BATCH_BYTES {
                match rx.try_recv() {
                    Ok(next) => next.serialize(&mut buf),
                    Err(_) => break,
                }
            }

            if let Err(err) = write_half.write_all(&buf).await {
                warn!(%err, "control socket write_all failed");
                break;
            }
            if let Err(err) = write_half.flush().await {
                warn!(%err, "control socket flush failed");
                break;
            }
        }

        reader_task.abort();
    })
}

async fn drain_device_messages<R: AsyncRead + Unpin>(mut reader: R) {
    let mut scratch = [0u8; 4096];

    loop {
        let msg_type = match reader.read_u8().await {
            Ok(t) => t,
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                debug!("control socket device reader reached EOF");
                break;
            }
            Err(err) => {
                warn!(%err, "control socket device reader failed");
                break;
            }
        };

        match msg_type {
            DEVICE_MSG_TYPE_CLIPBOARD => {
                let len = match reader.read_u32().await {
                    Ok(n) => n as usize,
                    Err(err) => {
                        warn!(%err, "failed to read clipboard length");
                        break;
                    }
                };
                if len > MAX_CLIPBOARD_LEN {
                    warn!(len, max = MAX_CLIPBOARD_LEN, "clipboard message exceeds max size");
                    break;
                }
                if let Err(err) = drain_exact(&mut reader, len, &mut scratch).await {
                    warn!(%err, len, "failed to drain clipboard payload");
                    break;
                }
            }
            DEVICE_MSG_TYPE_ACK_CLIPBOARD => {
                if let Err(err) = reader.read_u64().await {
                    warn!(%err, "failed to read clipboard ack sequence");
                    break;
                }
            }
            DEVICE_MSG_TYPE_UHID_OUTPUT => {
                let _id = match reader.read_u16().await {
                    Ok(id) => id,
                    Err(err) => {
                        warn!(%err, "failed to read UHID output id");
                        break;
                    }
                };
                let size = match reader.read_u16().await {
                    Ok(sz) => sz as usize,
                    Err(err) => {
                        warn!(%err, "failed to read UHID output size");
                        break;
                    }
                };
                if let Err(err) = drain_exact(&mut reader, size, &mut scratch).await {
                    warn!(%err, size, "failed to drain UHID output payload");
                    break;
                }
            }
            unknown => {
                warn!(msg_type = unknown, "unknown scrcpy device message type");
                break;
            }
        }
    }
}

async fn drain_exact<R: AsyncRead + Unpin>(
    reader: &mut R,
    mut remaining: usize,
    scratch: &mut [u8],
) -> std::io::Result<()> {
    while remaining > 0 {
        let to_read = remaining.min(scratch.len());
        reader.read_exact(&mut scratch[..to_read]).await?;
        remaining -= to_read;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adb::protocol::{
        BACK_OR_SCREEN_ON_MSG_SIZE, MSG_TYPE_BACK_OR_SCREEN_ON, MSG_TYPE_INJECT_TOUCH_EVENT,
        TouchAction, TouchEvent,
    };
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn control_handle_writes_batched_messages_to_peer() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let accept_fut = listener.accept();
        let connect_fut = TcpStream::connect(addr);
        let (accepted, connected) = tokio::join!(accept_fut, connect_fut);
        let (mut peer, _) = accepted.unwrap();
        let client = connected.unwrap();

        let handle = ControlHandle::spawn(client, 16);

        let touch = ControlMessage::Touch {
            event: TouchEvent {
                action: TouchAction::Down,
                pointer_id: 7,
                x: 100,
                y: 200,
                pressure: 1.0,
            },
            screen_width: 1260,
            screen_height: 2800,
        };
        handle.try_send(touch).unwrap();
        handle
            .send(ControlMessage::BackOrScreenOn { action: 1 })
            .await
            .unwrap();

        let mut received = [0u8; TOUCH_MSG_SIZE + BACK_OR_SCREEN_ON_MSG_SIZE];
        peer.read_exact(&mut received).await.unwrap();

        assert_eq!(received[0], MSG_TYPE_INJECT_TOUCH_EVENT);
        assert_eq!(received[TOUCH_MSG_SIZE], MSG_TYPE_BACK_OR_SCREEN_ON);
        assert_eq!(received[TOUCH_MSG_SIZE + 1], 1);

        handle.shutdown().await;
    }

    #[tokio::test]
    async fn device_message_drainer_consumes_valid_frames_and_stops_on_unknown() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let accept_fut = listener.accept();
        let connect_fut = TcpStream::connect(addr);
        let (accepted, connected) = tokio::join!(accept_fut, connect_fut);
        let (mut peer, _) = accepted.unwrap();
        let client = connected.unwrap();

        let drainer = tokio::spawn(drain_device_messages(client));

        // CLIPBOARD (len = 5)
        peer.write_u8(DEVICE_MSG_TYPE_CLIPBOARD).await.unwrap();
        peer.write_u32(5).await.unwrap();
        peer.write_all(b"hello").await.unwrap();

        // ACK_CLIPBOARD (seq = 42)
        peer.write_u8(DEVICE_MSG_TYPE_ACK_CLIPBOARD).await.unwrap();
        peer.write_u64(42).await.unwrap();

        // UHID_OUTPUT (id = 3, size = 4)
        peer.write_u8(DEVICE_MSG_TYPE_UHID_OUTPUT).await.unwrap();
        peer.write_u16(3).await.unwrap();
        peer.write_u16(4).await.unwrap();
        peer.write_all(&[1, 2, 3, 4]).await.unwrap();

        // Unknown type -> terminates drainer cleanly
        peer.write_u8(99).await.unwrap();
        peer.flush().await.unwrap();

        drainer.await.unwrap();
    }

    #[tokio::test]
    async fn try_send_sheds_move_when_headroom_low_but_preserves_up() {
        let (tx, mut rx) = mpsc::channel::<ControlMessage>(64);
        let task = tokio::spawn(async {});
        let handle = ControlHandle { tx, task };

        let mk_touch = |action: TouchAction| ControlMessage::Touch {
            event: TouchEvent {
                action,
                pointer_id: 102,
                x: 500,
                y: 500,
                pressure: if action == TouchAction::Up { 0.0 } else { 1.0 },
            },
            screen_width: 1280,
            screen_height: 576,
        };

        // Fill 33 of 64 slots -> remaining capacity = 31 (< reserve 32)
        for _ in 0..33 {
            handle.try_send(mk_touch(TouchAction::Down)).unwrap();
        }
        assert_eq!(handle.tx.capacity(), 31);

        // Move should be dropped silently without consuming remaining 31 slots
        handle.try_send(mk_touch(TouchAction::Move)).unwrap();
        assert_eq!(handle.tx.capacity(), 31);

        // Up must still be enqueued
        handle.try_send(mk_touch(TouchAction::Up)).unwrap();
        assert_eq!(handle.tx.capacity(), 30);

        let mut ups = 0;
        let mut moves = 0;
        while let Ok(msg) = rx.try_recv() {
            if let ControlMessage::Touch { event, .. } = msg {
                match event.action {
                    TouchAction::Up => ups += 1,
                    TouchAction::Move => moves += 1,
                    TouchAction::Down => {}
                }
            }
        }
        assert_eq!(moves, 0);
        assert_eq!(ups, 1);

        handle.shutdown().await;
    }
}
