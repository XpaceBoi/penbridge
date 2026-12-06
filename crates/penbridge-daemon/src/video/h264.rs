//! Annex-B H.264 Access Unit splitter and SPS/PPS parameter cache.

use penbridge_proto::VideoFrameType;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessUnit {
    pub frame_type: VideoFrameType,
    pub data: Vec<u8>,
}

/// Splits an arbitrary Annex-B byte stream into complete H.264 Access Units (frames).
#[derive(Default)]
pub struct AnnexBAuSplitter {
    buf: Vec<u8>,
    current_au: Vec<u8>,
    has_vcl: bool,
    is_idr: bool,
    last_sps: Option<Vec<u8>>,
    last_pps: Option<Vec<u8>>,
}

impl AnnexBAuSplitter {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<AccessUnit> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();

        loop {
            let Some(first_sc) = find_start_code(&self.buf, 0) else {
                // Keep trailing up to 3 bytes in case a start code spans chunks.
                if self.buf.len() > 3 {
                    let drop_len = self.buf.len() - 3;
                    self.buf.drain(..drop_len);
                }
                break;
            };

            let nal_start = first_sc.0 + first_sc.1;
            let Some(next_sc) = find_start_code(&self.buf, nal_start) else {
                if first_sc.0 > 0 {
                    self.buf.drain(..first_sc.0);
                }
                break;
            };

            let nal_with_sc = self.buf[first_sc.0..next_sc.0].to_vec();
            if let Some(au) = self.consume_nal(&nal_with_sc, &nal_with_sc[first_sc.1..]) {
                out.push(au);
            }
            self.buf.drain(..next_sc.0);
        }

        out
    }

    pub fn flush(&mut self) -> Vec<AccessUnit> {
        let mut out = Vec::new();
        if let Some(sc) = find_start_code(&self.buf, 0) {
            let nal_start = sc.0 + sc.1;
            if nal_start < self.buf.len() {
                let nal_with_sc = self.buf[sc.0..].to_vec();
                let nal_body = nal_with_sc[sc.1..].to_vec();
                self.buf.clear();
                if let Some(au) = self.consume_nal(&nal_with_sc, &nal_body) {
                    out.push(au);
                }
            }
        }
        if let Some(au) = self.emit_current_au() {
            out.push(au);
        }
        out
    }

    pub fn cached_config(&self) -> Option<Vec<u8>> {
        match (&self.last_sps, &self.last_pps) {
            (Some(sps), Some(pps)) => {
                let mut v = Vec::with_capacity(sps.len() + pps.len());
                v.extend_from_slice(sps);
                v.extend_from_slice(pps);
                Some(v)
            }
            _ => None,
        }
    }

    fn consume_nal(&mut self, nal_with_sc: &[u8], nal_body: &[u8]) -> Option<AccessUnit> {
        if nal_body.is_empty() {
            return None;
        }
        let nal_type = nal_body[0] & 0x1F;
        let is_vcl = matches!(nal_type, 1..=5);
        let first_mb_zero = nal_body.len() > 1 && (nal_body[1] & 0x80) != 0;

        let starts_new_au = match nal_type {
            9 | 7 | 8 | 6 if self.has_vcl => true,
            _ if is_vcl && self.has_vcl && first_mb_zero => true,
            _ => false,
        };

        let emitted = if starts_new_au {
            self.emit_current_au()
        } else {
            None
        };

        if nal_type == 7 {
            self.last_sps = Some(normalize_start_code(nal_with_sc));
        } else if nal_type == 8 {
            self.last_pps = Some(normalize_start_code(nal_with_sc));
        } else if nal_type == 5 {
            self.is_idr = true;
        }

        if is_vcl {
            self.has_vcl = true;
        }

        // Skip AUD (type 9) so WebCodecs/VideoToolbox receives clean SPS/PPS/Slice data.
        if nal_type != 9 {
            self.current_au.extend_from_slice(&normalize_start_code(nal_with_sc));
        }

        emitted
    }

    fn emit_current_au(&mut self) -> Option<AccessUnit> {
        if !self.has_vcl || self.current_au.is_empty() {
            return None;
        }
        let frame_type = if self.is_idr {
            VideoFrameType::Idr
        } else {
            VideoFrameType::Delta
        };
        let mut data = std::mem::take(&mut self.current_au);
        self.has_vcl = false;
        self.is_idr = false;

        // Ensure IDR frames always start with SPS+PPS if cached and not already included.
        if frame_type == VideoFrameType::Idr && !contains_nal_type(&data, 7) {
            if let Some(cfg) = self.cached_config() {
                let mut with_cfg = Vec::with_capacity(cfg.len() + data.len());
                with_cfg.extend_from_slice(&cfg);
                with_cfg.extend_from_slice(&data);
                data = with_cfg;
            }
        }

        Some(AccessUnit { frame_type, data })
    }
}

fn normalize_start_code(nal_with_sc: &[u8]) -> Vec<u8> {
    if nal_with_sc.starts_with(&[0, 0, 0, 1]) {
        nal_with_sc.to_vec()
    } else if nal_with_sc.starts_with(&[0, 0, 1]) {
        let mut v = Vec::with_capacity(nal_with_sc.len() + 1);
        v.push(0);
        v.extend_from_slice(nal_with_sc);
        v
    } else {
        nal_with_sc.to_vec()
    }
}

fn contains_nal_type(buf: &[u8], target: u8) -> bool {
    let mut pos = 0;
    while let Some((idx, sc_len)) = find_start_code(buf, pos) {
        let body_idx = idx + sc_len;
        if body_idx < buf.len() && (buf[body_idx] & 0x1F) == target {
            return true;
        }
        pos = body_idx;
    }
    false
}

/// Returns `(start_index, start_code_len)` where `start_code_len` is 3 or 4.
fn find_start_code(buf: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while i + 3 <= buf.len() {
        if i + 4 <= buf.len() && buf[i] == 0 && buf[i + 1] == 0 && buf[i + 2] == 0 && buf[i + 3] == 1
        {
            return Some((i, 4));
        }
        if buf[i] == 0 && buf[i + 1] == 0 && buf[i + 2] == 1 {
            return Some((i, 3));
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_sps_pps_idr_and_delta_across_chunks() {
        let mut stream = Vec::new();
        // Frame 1: SPS + PPS + IDR (first_mb_in_slice=0 -> 0x80)
        stream.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x42, 0xe0, 0x1f]);
        stream.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80]);
        stream.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x88, 0x84, 0x21]);
        // Frame 2: Delta P-frame (first_mb_in_slice=0 -> 0x80)
        stream.extend_from_slice(&[0, 0, 1, 0x41, 0x9a, 0x22, 0x11]);
        // Frame 3: Delta P-frame
        stream.extend_from_slice(&[0, 0, 0, 1, 0x41, 0x9b, 0x33, 0x44]);

        let mut splitter = AnnexBAuSplitter::default();
        let mut aus = Vec::new();
        // Feed in tiny 5-byte chunks to stress boundary handling
        for chunk in stream.chunks(5) {
            aus.extend(splitter.push(chunk));
        }
        aus.extend(splitter.flush());

        assert_eq!(aus.len(), 3);
        assert_eq!(aus[0].frame_type, VideoFrameType::Idr);
        assert_eq!(aus[1].frame_type, VideoFrameType::Delta);
        assert_eq!(aus[2].frame_type, VideoFrameType::Delta);
        assert!(splitter.cached_config().is_some());
    }

    #[test]
    fn splits_on_sei_and_prepends_cached_sps_pps_to_idr() {
        let mut splitter = AnnexBAuSplitter::default();
        let mut stream = Vec::new();
        // AU 1: SPS + PPS + IDR
        stream.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x32]);
        stream.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80]);
        stream.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x88, 0x84, 0x21]);
        // AU 2: SEI + bare IDR (no SPS/PPS inline)
        stream.extend_from_slice(&[0, 0, 0, 1, 0x06, 0x05, 0x01, 0x80]);
        stream.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x99, 0x11, 0x22]);

        let mut aus = splitter.push(&stream);
        aus.extend(splitter.flush());

        assert_eq!(aus.len(), 2);
        assert_eq!(aus[0].frame_type, VideoFrameType::Idr);
        assert_eq!(aus[1].frame_type, VideoFrameType::Idr);
        // Bare IDR must have cached SPS+PPS prepended
        assert!(contains_nal_type(&aus[1].data, 7));
        assert!(contains_nal_type(&aus[1].data, 8));
        assert!(contains_nal_type(&aus[1].data, 5));
    }
}
