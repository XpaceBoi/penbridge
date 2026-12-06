//! Phase 2 `usbmuxd` USB cable bridge for native iPadOS clients.
//!
//! Speaks the standard `/var/run/usbmuxd` binary+plist protocol directly over Unix domain sockets
//! so no `libusbmuxd-dev` C headers are required.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use penbridge_proto::{PenPacket, VideoFrameType, PEN_PACKET_LEN};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::{broadcast, mpsc};

use crate::server::InputEventMessage;

const USBMUXD_SOCKET: &str = "/var/run/usbmuxd";
const USBMUX_PROTO_PLIST: u32 = 1;
const USBMUX_MSG_PLIST: u32 = 8;
const IPAD_NATIVE_PORT: u16 = 9473;

pub async fn run_usbmux_watcher(
    video_tx: broadcast::Sender<Arc<Vec<u8>>>,
    last_idr: Arc<RwLock<Option<Arc<Vec<u8>>>>>,
    input_tx: mpsc::Sender<InputEventMessage>,
) {
    let mut seq = 1u32;
    loop {
        if let Err(err) = poll_once(&mut seq, &video_tx, &last_idr, &input_tx).await {
            tracing::debug!("usbmuxd watcher idle: {err}");
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

async fn poll_once(
    seq: &mut u32,
    video_tx: &broadcast::Sender<Arc<Vec<u8>>>,
    last_idr: &Arc<RwLock<Option<Arc<Vec<u8>>>>>,
    input_tx: &mpsc::Sender<InputEventMessage>,
) -> Result<(), String> {
    let mut stream = UnixStream::connect(USBMUXD_SOCKET)
        .await
        .map_err(|e| format!("cannot connect to {USBMUXD_SOCKET}: {e}"))?;

    *seq += 1;
    let list_req = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>MessageType</key><string>ListDevices</string>
<key>ClientVersionString</key><string>PenBridge</string>
<key>ProgName</key><string>penbridge-daemon</string>
</dict></plist>"#;

    send_usbmux_plist(&mut stream, *seq, list_req).await?;
    let reply = recv_usbmux_plist(&mut stream).await?;
    let Some(device_id) = extract_first_usb_device_id(&reply) else {
        return Ok(());
    };

    // Open a dedicated connection to tunnel TCP port 9473 on the attached iPad.
    let mut tunnel = UnixStream::connect(USBMUXD_SOCKET)
        .await
        .map_err(|e| format!("usbmuxd tunnel connect error: {e}"))?;
    *seq += 1;
    let port_be = IPAD_NATIVE_PORT.to_be();
    let connect_req = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>MessageType</key><string>Connect</string>
<key>DeviceID</key><integer>{device_id}</integer>
<key>PortNumber</key><integer>{port_be}</integer>
<key>ClientVersionString</key><string>PenBridge</string>
<key>ProgName</key><string>penbridge-daemon</string>
</dict></plist>"#
    );
    send_usbmux_plist(&mut tunnel, *seq, &connect_req).await?;
    let conn_reply = recv_usbmux_plist(&mut tunnel).await?;
    if !conn_reply.contains("<integer>0</integer>") {
        return Err("iPad native app not listening on USB port 9473".into());
    }

    println!("[usb] Connected to iPad USB device_id={device_id} via usbmuxd");
    let (mut reader, mut writer) = tunnel.into_split();
    let mut rx = video_tx.subscribe();
    let cached_idr = last_idr.read().ok().and_then(|g| g.clone());

    let writer_task = tokio::spawn(async move {
        if let Some(idr) = cached_idr {
            let len = (idr.len() as u32).to_le_bytes();
            if writer.write_all(&len).await.is_err() || writer.write_all(&idr).await.is_err() {
                return;
            }
        }
        let mut waiting_for_idr = false;
        loop {
            match rx.recv().await {
                Ok(first) => {
                    let batch = drain_coalesced_frames(first, &mut rx, &mut waiting_for_idr);
                    for frame in batch {
                        let len = (frame.len() as u32).to_le_bytes();
                        if writer.write_all(&len).await.is_err()
                            || writer.write_all(&frame).await.is_err()
                        {
                            return;
                        }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    waiting_for_idr = true;
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let mut pkt_buf = [0u8; PEN_PACKET_LEN];
    loop {
        if reader.read_exact(&mut pkt_buf).await.is_err() {
            break;
        }
        if let Some(pkt) = PenPacket::decode(&pkt_buf) {
            let _ = input_tx.send(InputEventMessage::Packet(pkt)).await;
        }
    }
    let _ = input_tx.send(InputEventMessage::ReleaseAll).await;
    writer_task.abort();
    println!("[usb] Disconnected from iPad USB device_id={device_id}");
    Ok(())
}

async fn send_usbmux_plist(stream: &mut UnixStream, tag: u32, xml: &str) -> Result<(), String> {
    let body = xml.as_bytes();
    let total_len = (16 + body.len()) as u32;
    let mut hdr = [0u8; 16];
    hdr[0..4].copy_from_slice(&total_len.to_le_bytes());
    hdr[4..8].copy_from_slice(&USBMUX_PROTO_PLIST.to_le_bytes());
    hdr[8..12].copy_from_slice(&USBMUX_MSG_PLIST.to_le_bytes());
    hdr[12..16].copy_from_slice(&tag.to_le_bytes());
    stream.write_all(&hdr).await.map_err(|e| e.to_string())?;
    stream.write_all(body).await.map_err(|e| e.to_string())?;
    Ok(())
}

async fn recv_usbmux_plist(stream: &mut UnixStream) -> Result<String, String> {
    let mut hdr = [0u8; 16];
    stream.read_exact(&mut hdr).await.map_err(|e| e.to_string())?;
    let total_len = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
    if total_len < 16 || total_len > 1024 * 1024 {
        return Err("invalid usbmuxd packet length".into());
    }
    let mut body = vec![0u8; total_len - 16];
    stream.read_exact(&mut body).await.map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

fn is_idr_frame(frame: &[u8]) -> bool {
    frame.len() > 4 && frame[4] == VideoFrameType::Idr as u8
}

/// Drains any newer queued frames from `rx` and jumps straight to the latest IDR frame if
/// one is queued, preventing USB backlog buildup while never emitting post-lag orphan deltas.
fn drain_coalesced_frames(
    first: Arc<Vec<u8>>,
    rx: &mut broadcast::Receiver<Arc<Vec<u8>>>,
    waiting_for_idr: &mut bool,
) -> Vec<Arc<Vec<u8>>> {
    let mut queued = vec![first];
    loop {
        match rx.try_recv() {
            Ok(newer) => queued.push(newer),
            Err(broadcast::error::TryRecvError::Lagged(_)) => {
                *waiting_for_idr = true;
                queued.clear();
            }
            Err(broadcast::error::TryRecvError::Empty)
            | Err(broadcast::error::TryRecvError::Closed) => break,
        }
    }

    if let Some(last_idr_idx) = queued.iter().rposition(|f| is_idr_frame(f)) {
        *waiting_for_idr = false;
        return queued.split_off(last_idr_idx);
    }

    if *waiting_for_idr {
        Vec::new()
    } else {
        queued
    }
}

fn extract_first_usb_device_id(plist_xml: &str) -> Option<u32> {
    let entries = split_device_list_dicts(plist_xml);
    if entries.is_empty() {
        return extract_tag_u32(plist_xml, "DeviceID");
    }

    let mut fallback_without_type: Option<u32> = None;
    for entry in entries {
        let Some(id) = extract_tag_u32(entry, "DeviceID") else {
            continue;
        };
        match extract_tag_string(entry, "ConnectionType").as_deref() {
            Some("USB") => return Some(id),
            Some(_) => continue,
            None => {
                if fallback_without_type.is_none() {
                    fallback_without_type = Some(id);
                }
            }
        }
    }
    fallback_without_type
}

fn split_device_list_dicts(plist_xml: &str) -> Vec<&str> {
    let Some(marker_idx) = plist_xml.find("<key>DeviceList</key>") else {
        return Vec::new();
    };
    let rest = &plist_xml[marker_idx..];
    let Some(arr_start) = rest.find("<array>") else {
        return Vec::new();
    };
    let arr_slice = &rest[arr_start + "<array>".len()..];

    let mut entries = Vec::new();
    let mut pos = 0usize;
    let mut depth = 0usize;
    let mut entry_start = None;

    while pos < arr_slice.len() {
        let rem = &arr_slice[pos..];
        if rem.starts_with("<dict>") {
            if depth == 0 {
                entry_start = Some(pos);
            }
            depth += 1;
            pos += "<dict>".len();
        } else if rem.starts_with("</dict>") {
            if depth > 0 {
                depth -= 1;
                pos += "</dict>".len();
                if depth == 0 {
                    if let Some(start) = entry_start.take() {
                        entries.push(&arr_slice[start..pos]);
                    }
                }
            } else {
                pos += "</dict>".len();
            }
        } else if depth == 0 && rem.starts_with("</array>") {
            break;
        } else {
            let next_char = rem.chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            pos += next_char;
        }
    }
    entries
}

fn extract_tag_u32(xml: &str, key: &str) -> Option<u32> {
    let marker = format!("<key>{key}</key>");
    let idx = xml.find(&marker)?;
    let rest = &xml[idx + marker.len()..];
    let start = rest.find("<integer>")? + "<integer>".len();
    let end = rest[start..].find("</integer>")?;
    rest[start..start + end].trim().parse::<u32>().ok()
}

fn extract_tag_string(xml: &str, key: &str) -> Option<String> {
    let marker = format!("<key>{key}</key>");
    let idx = xml.find(&marker)?;
    let rest = &xml[idx + marker.len()..];
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")?;
    Some(rest[start..start + end].trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_device_id_from_usbmux_plist() {
        let xml = r#"<plist><dict><key>DeviceList</key><array><dict><key>DeviceID</key><integer>7</integer></dict></array></dict></plist>"#;
        assert_eq!(extract_first_usb_device_id(xml), Some(7));
    }

    #[test]
    fn prefers_usb_connection_type_over_network_in_mixed_plist() {
        let mixed = r#"<plist><dict><key>DeviceList</key><array>
            <dict>
                <key>DeviceID</key><integer>3</integer>
                <key>Properties</key><dict>
                    <key>ConnectionType</key><string>Network</string>
                </dict>
            </dict>
            <dict>
                <key>DeviceID</key><integer>9</integer>
                <key>Properties</key><dict>
                    <key>ConnectionType</key><string>USB</string>
                </dict>
            </dict>
        </array></dict></plist>"#;
        assert_eq!(extract_first_usb_device_id(mixed), Some(9));

        let network_only = r#"<plist><dict><key>DeviceList</key><array>
            <dict>
                <key>DeviceID</key><integer>3</integer>
                <key>Properties</key><dict>
                    <key>ConnectionType</key><string>Network</string>
                </dict>
            </dict>
        </array></dict></plist>"#;
        assert_eq!(extract_first_usb_device_id(network_only), None);
    }

    #[test]
    fn coalesces_queued_frames_to_latest_idr_and_gates_after_lag() {
        let (tx, mut rx) = broadcast::channel::<Arc<Vec<u8>>>(16);
        let mk = |ft: VideoFrameType, tag: u8| {
            Arc::new(penbridge_proto::encode_video_frame(ft, 1920, 1200, tag as u32, &[tag]))
        };

        // Case 1: backlog has Delta1, Delta2, IDR3, Delta4 -> jumps to IDR3 + Delta4
        let first = mk(VideoFrameType::Delta, 1);
        let _ = tx.send(mk(VideoFrameType::Delta, 2));
        let _ = tx.send(mk(VideoFrameType::Idr, 3));
        let _ = tx.send(mk(VideoFrameType::Delta, 4));
        let mut waiting = false;
        let out = drain_coalesced_frames(first, &mut rx, &mut waiting);
        assert!(!waiting);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0][16], 3);
        assert_eq!(out[1][16], 4);

        // Case 2: waiting_for_idr drops deltas until an IDR arrives
        let _ = tx.send(mk(VideoFrameType::Delta, 5));
        let mut waiting = true;
        let out_dropped = drain_coalesced_frames(mk(VideoFrameType::Delta, 4), &mut rx, &mut waiting);
        assert!(waiting);
        assert!(out_dropped.is_empty());

        let _ = tx.send(mk(VideoFrameType::Idr, 6));
        let out_resumed = drain_coalesced_frames(mk(VideoFrameType::Delta, 5), &mut rx, &mut waiting);
        assert!(!waiting);
        assert_eq!(out_resumed.len(), 1);
        assert_eq!(out_resumed[0][16], 6);
    }
}
