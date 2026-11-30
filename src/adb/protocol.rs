//! scrcpy v3.3.4 Big-Endian binary wire protocol types and codecs.

use bytes::{BufMut, BytesMut};

pub const SCRCPY_SERVER_REMOTE_PATH: &str = "/data/local/tmp/scrcpy-server.jar";

pub const MSG_TYPE_INJECT_TOUCH_EVENT: u8 = 2;
pub const MSG_TYPE_BACK_OR_SCREEN_ON: u8 = 4;

/// FourCC `"h264"` in Big-Endian (`0x68323634`).
pub const CODEC_ID_H264: u32 = 0x6832_3634;

pub const PACKET_FLAG_CONFIG: u64 = 1 << 63;
pub const PACKET_FLAG_KEY_FRAME: u64 = 1 << 62;
pub const PACKET_PTS_MASK: u64 = !(PACKET_FLAG_CONFIG | PACKET_FLAG_KEY_FRAME);

pub const DEVICE_META_SIZE: usize = 64;
pub const CODEC_META_SIZE: usize = 12;
pub const FRAME_HEADER_SIZE: usize = 12;
pub const TOUCH_MSG_SIZE: usize = 32;
pub const BACK_OR_SCREEN_ON_MSG_SIZE: usize = 2;

pub const DEVICE_MSG_TYPE_CLIPBOARD: u8 = 0;
pub const DEVICE_MSG_TYPE_ACK_CLIPBOARD: u8 = 1;
pub const DEVICE_MSG_TYPE_UHID_OUTPUT: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TouchAction {
    Down = 0,
    Up = 1,
    Move = 2,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TouchEvent {
    pub action: TouchAction,
    pub pointer_id: i64,
    pub x: i32,
    pub y: i32,
    pub pressure: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ControlMessage {
    Touch {
        event: TouchEvent,
        screen_width: u16,
        screen_height: u16,
    },
    BackOrScreenOn {
        action: u8,
    },
}

impl ControlMessage {
    /// Serializes this control message in Big-Endian directly into `buf` without extra heap allocations.
    pub fn serialize(&self, buf: &mut BytesMut) {
        match *self {
            ControlMessage::Touch {
                event,
                screen_width,
                screen_height,
            } => {
                buf.reserve(TOUCH_MSG_SIZE);
                let pressure_u16 = (event.pressure.clamp(0.0, 1.0) * 65535.0).round() as u16;
                buf.put_u8(MSG_TYPE_INJECT_TOUCH_EVENT);
                buf.put_u8(event.action as u8);
                buf.put_i64(event.pointer_id);
                buf.put_i32(event.x);
                buf.put_i32(event.y);
                buf.put_u16(screen_width);
                buf.put_u16(screen_height);
                buf.put_u16(pressure_u16);
                buf.put_i32(0); // action_button
                buf.put_i32(0); // buttons
            }
            ControlMessage::BackOrScreenOn { action } => {
                buf.reserve(BACK_OR_SCREEN_ON_MSG_SIZE);
                buf.put_u8(MSG_TYPE_BACK_OR_SCREEN_ON);
                buf.put_u8(action);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceMeta {
    pub name: String,
}

impl DeviceMeta {
    /// Parses the 64-byte null-padded UTF-8 device name header.
    pub fn parse(bytes: &[u8; DEVICE_META_SIZE]) -> Self {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(DEVICE_META_SIZE);
        Self {
            name: String::from_utf8_lossy(&bytes[..end]).into_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodecMeta {
    pub codec_id: u32,
    pub width: u32,
    pub height: u32,
}

impl CodecMeta {
    /// Parses the 12-byte Big-Endian codec metadata header (`codec_id`, `width`, `height`).
    pub fn parse(bytes: &[u8; CODEC_META_SIZE]) -> Self {
        Self {
            codec_id: u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            width: u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
            height: u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub is_config: bool,
    pub is_key_frame: bool,
    pub pts_us: u64,
    pub packet_size: u32,
}

impl FrameHeader {
    /// Parses the 12-byte Big-Endian scrcpy frame header (`pts_and_flags` + `packet_size`).
    pub fn parse(bytes: &[u8; FRAME_HEADER_SIZE]) -> Self {
        let pts_and_flags = u64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]);
        let packet_size = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        Self {
            is_config: (pts_and_flags & PACKET_FLAG_CONFIG) != 0,
            is_key_frame: (pts_and_flags & PACKET_FLAG_KEY_FRAME) != 0,
            pts_us: pts_and_flags & PACKET_PTS_MASK,
            packet_size,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialize_touch_message_exact_32_bytes_be() {
        let mut buf = BytesMut::with_capacity(64);
        let msg = ControlMessage::Touch {
            event: TouchEvent {
                action: TouchAction::Move,
                pointer_id: -2,
                x: 630,
                y: 1400,
                pressure: 1.0,
            },
            screen_width: 1260,
            screen_height: 2800,
        };
        msg.serialize(&mut buf);

        assert_eq!(buf.len(), TOUCH_MSG_SIZE);
        assert_eq!(buf[0], MSG_TYPE_INJECT_TOUCH_EVENT);
        assert_eq!(buf[1], TouchAction::Move as u8);
        assert_eq!(&buf[2..10], &(-2i64).to_be_bytes());
        assert_eq!(&buf[10..14], &630i32.to_be_bytes());
        assert_eq!(&buf[14..18], &1400i32.to_be_bytes());
        assert_eq!(&buf[18..20], &1260u16.to_be_bytes());
        assert_eq!(&buf[20..22], &2800u16.to_be_bytes());
        assert_eq!(&buf[22..24], &65535u16.to_be_bytes());
        assert_eq!(&buf[24..28], &0i32.to_be_bytes());
        assert_eq!(&buf[28..32], &0i32.to_be_bytes());
    }

    #[test]
    fn serialize_touch_pressure_clamping() {
        let cases = [(-0.5f32, 0u16), (0.5f32, 32768u16), (1.5f32, 65535u16)];
        let mut buf = BytesMut::with_capacity(TOUCH_MSG_SIZE);

        for (pressure, expected) in cases {
            buf.clear();
            let msg = ControlMessage::Touch {
                event: TouchEvent {
                    action: TouchAction::Down,
                    pointer_id: 1,
                    x: 10,
                    y: 20,
                    pressure,
                },
                screen_width: 1260,
                screen_height: 2800,
            };
            msg.serialize(&mut buf);
            assert_eq!(buf.len(), TOUCH_MSG_SIZE);
            assert_eq!(&buf[22..24], &expected.to_be_bytes());
        }
    }

    #[test]
    fn serialize_back_or_screen_on_exact_2_bytes() {
        let mut buf = BytesMut::with_capacity(8);
        ControlMessage::BackOrScreenOn { action: 0 }.serialize(&mut buf);
        assert_eq!(buf.len(), BACK_OR_SCREEN_ON_MSG_SIZE);
        assert_eq!(&buf[..], &[MSG_TYPE_BACK_OR_SCREEN_ON, 0]);
    }

    #[test]
    fn parse_device_meta_variants() {
        let mut padded = [0u8; DEVICE_META_SIZE];
        padded[..8].copy_from_slice(b"Pixel_10");
        assert_eq!(DeviceMeta::parse(&padded).name, "Pixel_10");

        let zeros = [0u8; DEVICE_META_SIZE];
        assert_eq!(DeviceMeta::parse(&zeros).name, "");

        let full = [b'A'; DEVICE_META_SIZE];
        assert_eq!(DeviceMeta::parse(&full).name, "A".repeat(DEVICE_META_SIZE));
    }

    #[test]
    fn parse_codec_meta_12_bytes_be() {
        let mut raw = [0u8; CODEC_META_SIZE];
        raw[0..4].copy_from_slice(&CODEC_ID_H264.to_be_bytes());
        raw[4..8].copy_from_slice(&1260u32.to_be_bytes());
        raw[8..12].copy_from_slice(&2800u32.to_be_bytes());

        let meta = CodecMeta::parse(&raw);
        assert_eq!(meta.codec_id, CODEC_ID_H264);
        assert_eq!(meta.width, 1260);
        assert_eq!(meta.height, 2800);
    }

    #[test]
    fn parse_frame_header_12_bytes_be() {
        let mut raw = [0u8; FRAME_HEADER_SIZE];

        // Config packet (PTS ignored/0)
        raw[0..8].copy_from_slice(&PACKET_FLAG_CONFIG.to_be_bytes());
        raw[8..12].copy_from_slice(&42u32.to_be_bytes());
        let cfg = FrameHeader::parse(&raw);
        assert!(cfg.is_config);
        assert!(!cfg.is_key_frame);
        assert_eq!(cfg.pts_us, 0);
        assert_eq!(cfg.packet_size, 42);

        // Keyframe with PTS
        let pts = 123_456_789u64;
        raw[0..8].copy_from_slice(&(PACKET_FLAG_KEY_FRAME | pts).to_be_bytes());
        raw[8..12].copy_from_slice(&8192u32.to_be_bytes());
        let kf = FrameHeader::parse(&raw);
        assert!(!kf.is_config);
        assert!(kf.is_key_frame);
        assert_eq!(kf.pts_us, pts);
        assert_eq!(kf.packet_size, 8192);

        // Regular delta frame
        raw[0..8].copy_from_slice(&999u64.to_be_bytes());
        raw[8..12].copy_from_slice(&512u32.to_be_bytes());
        let delta = FrameHeader::parse(&raw);
        assert!(!delta.is_config);
        assert!(!delta.is_key_frame);
        assert_eq!(delta.pts_us, 999);
        assert_eq!(delta.packet_size, 512);
    }
}
