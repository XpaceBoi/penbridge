//! Shared wire protocol for PenBridge (Linux host <-> iPad PWA / native client).

use serde::{Deserialize, Serialize};

pub const PEN_PACKET_LEN: usize = 24;
pub const VIDEO_HEADER_LEN: usize = 16;
pub const VIDEO_MAGIC: [u8; 4] = *b"PBV1";

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    PenMove = 1,
    PenDown = 2,
    PenUp = 3,
    PenHover = 4,
    KeyChord = 5,
    GestureAction = 6,
}

impl InputKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::PenMove),
            2 => Some(Self::PenDown),
            3 => Some(Self::PenUp),
            4 => Some(Self::PenHover),
            5 => Some(Self::KeyChord),
            6 => Some(Self::GestureAction),
            _ => None,
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PenTool {
    Pen = 0,
    Eraser = 1,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GestureKind {
    Zoom = 1,
    Pan = 2,
    Undo = 3,
    Redo = 4,
    Rotate = 5,
    GestureEnd = 6,
    TapClick = 7,
    DoubleClick = 8,
    RightClick = 9,
    CursorMove = 10,
}

impl GestureKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Zoom),
            2 => Some(Self::Pan),
            3 => Some(Self::Undo),
            4 => Some(Self::Redo),
            5 => Some(Self::Rotate),
            6 => Some(Self::GestureEnd),
            7 => Some(Self::TapClick),
            8 => Some(Self::DoubleClick),
            9 => Some(Self::RightClick),
            10 => Some(Self::CursorMove),
            _ => None,
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    Tap = 0,
    Down = 1,
    Up = 2,
}

impl KeyAction {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Tap),
            1 => Some(Self::Down),
            2 => Some(Self::Up),
            _ => None,
        }
    }
}

/// 24-byte fixed little-endian input packet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PenPacket {
    pub kind: InputKind,
    pub tool: PenTool,
    pub buttons: u8,
    pub flags: u8,
    pub x_norm: f32,
    pub y_norm: f32,
    pub pressure: f32,
    pub tilt_x: i16,
    pub tilt_y: i16,
    pub seq: u32,
}

impl PenPacket {
    pub fn encode(&self) -> [u8; PEN_PACKET_LEN] {
        let mut buf = [0u8; PEN_PACKET_LEN];
        buf[0] = self.kind as u8;
        buf[1] = self.tool as u8;
        buf[2] = self.buttons;
        buf[3] = self.flags;
        buf[4..8].copy_from_slice(&self.x_norm.to_le_bytes());
        buf[8..12].copy_from_slice(&self.y_norm.to_le_bytes());
        buf[12..16].copy_from_slice(&self.pressure.to_le_bytes());
        buf[16..18].copy_from_slice(&self.tilt_x.to_le_bytes());
        buf[18..20].copy_from_slice(&self.tilt_y.to_le_bytes());
        buf[20..24].copy_from_slice(&self.seq.to_le_bytes());
        buf
    }

    pub fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() < PEN_PACKET_LEN {
            return None;
        }
        let kind = InputKind::from_u8(buf[0])?;
        let tool = if buf[1] == 1 {
            PenTool::Eraser
        } else {
            PenTool::Pen
        };
        Some(Self {
            kind,
            tool,
            buttons: buf[2],
            flags: buf[3],
            x_norm: f32::from_le_bytes(buf[4..8].try_into().ok()?),
            y_norm: f32::from_le_bytes(buf[8..12].try_into().ok()?),
            pressure: f32::from_le_bytes(buf[12..16].try_into().ok()?),
            tilt_x: i16::from_le_bytes(buf[16..18].try_into().ok()?),
            tilt_y: i16::from_le_bytes(buf[18..20].try_into().ok()?),
            seq: u32::from_le_bytes(buf[20..24].try_into().ok()?),
        })
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoFrameType {
    Idr = 1,
    Delta = 2,
    Config = 3,
}

/// Encodes a 16-byte header + Annex-B H.264 access unit into a reusable vector.
pub fn encode_video_frame(
    frame_type: VideoFrameType,
    width: u16,
    height: u16,
    timestamp_ms: u32,
    payload: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(VIDEO_HEADER_LEN + payload.len());
    out.extend_from_slice(&VIDEO_MAGIC);
    out.push(frame_type as u8);
    out.push(1); // H.264 Annex-B
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&timestamp_ms.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientControl {
    Ping { t_ms: u64 },
    RequestKeyframe,
    KeyChord { keys: Vec<String>, action: String },
    SetPressureCurve { gamma: f32, deadzone: f32 },
    SetStreamSettings { bitrate_kbps: u32, fps: u32 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerControl {
    Hello {
        host_name: String,
        display_name: String,
        width: u32,
        height: u32,
        encoder: String,
        mode: String,
    },
    Pong { t_ms: u64 },
    Stats {
        fps: f32,
        bitrate_kbps: u32,
        dropped_frames: u64,
    },
    Error { message: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pen_packet_roundtrip() {
        let pkt = PenPacket {
            kind: InputKind::PenMove,
            tool: PenTool::Pen,
            buttons: 0b001,
            flags: 0,
            x_norm: 0.425,
            y_norm: 0.875,
            pressure: 0.65,
            tilt_x: -18,
            tilt_y: 27,
            seq: 123456,
        };
        let encoded = pkt.encode();
        let decoded = PenPacket::decode(&encoded).expect("decode should succeed");
        assert_eq!(pkt, decoded);
    }

    #[test]
    fn pen_packet_rejects_short_or_invalid() {
        assert!(PenPacket::decode(&[0u8; 10]).is_none());
        let mut bad = [0u8; PEN_PACKET_LEN];
        bad[0] = 99;
        assert!(PenPacket::decode(&bad).is_none());
    }

    #[test]
    fn gesture_kind_parses_rotate_and_gesture_end() {
        assert_eq!(GestureKind::from_u8(5), Some(GestureKind::Rotate));
        assert_eq!(GestureKind::from_u8(6), Some(GestureKind::GestureEnd));
        assert_eq!(GestureKind::from_u8(7), Some(GestureKind::TapClick));
        assert_eq!(GestureKind::from_u8(8), Some(GestureKind::DoubleClick));
        assert_eq!(GestureKind::from_u8(9), Some(GestureKind::RightClick));
        assert_eq!(GestureKind::from_u8(10), Some(GestureKind::CursorMove));
        assert_eq!(GestureKind::from_u8(99), None);
    }

    #[test]
    fn video_frame_header_layout() {
        let frame = encode_video_frame(VideoFrameType::Idr, 2048, 1536, 42, &[0, 0, 0, 1, 0x65]);
        assert_eq!(&frame[0..4], &VIDEO_MAGIC);
        assert_eq!(frame[4], VideoFrameType::Idr as u8);
        assert_eq!(u16::from_le_bytes([frame[6], frame[7]]), 2048);
        assert_eq!(u16::from_le_bytes([frame[8], frame[9]]), 1536);
        assert_eq!(u32::from_le_bytes([frame[12], frame[13], frame[14], frame[15]]), 42);
        assert_eq!(&frame[16..], &[0, 0, 0, 1, 0x65]);
    }
}
