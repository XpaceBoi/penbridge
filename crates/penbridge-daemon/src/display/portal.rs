//! `xdg-desktop-portal` ScreenCast D-Bus integration for COSMIC Wayland.

use std::collections::HashMap;
use std::fs;
use std::os::unix::io::{AsRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use zbus::message::Type as MessageType;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, MatchRule, MessageStream, Proxy};

static TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
pub struct ScreenCastSession {
    pub pipewire_fd: OwnedFd,
    pub node_id: u32,
    pub width: u32,
    pub height: u32,
    pub _connection: Connection,
    pub _session_handle: OwnedObjectPath,
}

fn token_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| {
        PathBuf::from(h)
            .join(".config")
            .join("penbridge")
            .join("portal_token")
    })
}

fn load_restore_token() -> Option<String> {
    let p = token_path()?;
    fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn save_restore_token(token: &str) {
    if let Some(p) = token_path() {
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(p, token);
    }
}

fn clear_restore_token() {
    if let Some(p) = token_path() {
        let _ = fs::remove_file(p);
    }
}

fn unique_token(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}_{nanos}_{seq}")
}

fn expected_request_path(unique_name: &str, handle_token: &str) -> String {
    let sanitized = unique_name.trim_start_matches(':').replace('.', "_");
    format!("/org/freedesktop/portal/desktop/request/{sanitized}/{handle_token}")
}

/// Opens an `org.freedesktop.portal.ScreenCast` session and returns a PipeWire FD + node ID.
/// If a saved `restore_token` fails in `SelectSources`/`Start`, clears it and retries once.
pub async fn open_screencast() -> Result<ScreenCastSession, String> {
    let had_token = load_restore_token().is_some();
    match open_screencast_once(had_token).await {
        Ok(sess) => Ok(sess),
        Err(err) if had_token => {
            eprintln!(
                "[portal] ScreenCast failed with saved restore_token ({err}); clearing stale token and retrying..."
            );
            clear_restore_token();
            open_screencast_once(false).await
        }
        Err(err) => Err(err),
    }
}

async fn open_screencast_once(use_restore_token: bool) -> Result<ScreenCastSession, String> {
    let conn = Connection::session()
        .await
        .map_err(|e| format!("D-Bus session error: {e}"))?;

    // Subscribe to org.freedesktop.portal.Request::Response BEFORE calling any portal method
    // so fast synchronous/early Response signals (CreateSession/SelectSources/restored Start)
    // are never missed in the race between method return and AddMatch.
    let rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .interface("org.freedesktop.portal.Request")
        .map_err(|e| format!("MatchRule interface error: {e}"))?
        .member("Response")
        .map_err(|e| format!("MatchRule member error: {e}"))?
        .build();
    let mut msg_stream = MessageStream::for_match_rule(rule, &conn, Some(16))
        .await
        .map_err(|e| format!("Failed subscribing to portal Response rule: {e}"))?;
    let unique_name = conn.unique_name().map(|u| u.as_str().to_string());

    let proxy = Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.ScreenCast",
    )
    .await
    .map_err(|e| format!("ScreenCast portal proxy error: {e}"))?;

    // 1. CreateSession
    let req_token = unique_token("pb_req");
    let sess_token = unique_token("pb_sess");
    let expected_create = unique_name
        .as_deref()
        .map(|u| expected_request_path(u, &req_token));
    let mut create_opts: HashMap<&str, Value<'_>> = HashMap::new();
    create_opts.insert("handle_token", Value::from(req_token.as_str()));
    create_opts.insert("session_handle_token", Value::from(sess_token.as_str()));

    let req_path: OwnedObjectPath = proxy
        .call("CreateSession", &(create_opts,))
        .await
        .map_err(|e| format!("CreateSession failed: {e}"))?;

    let (code, results) =
        wait_request_response(&mut msg_stream, &req_path, expected_create.as_deref()).await?;
    if code != 0 {
        return Err(format!("ScreenCast CreateSession denied (code {code})"));
    }
    eprintln!("[portal] CreateSession ok");

    let session_handle_str = results
        .get("session_handle")
        .and_then(|v| <&str>::try_from(v).ok())
        .ok_or_else(|| "Missing session_handle in CreateSession response".to_string())?
        .to_string();
    let session_path = OwnedObjectPath::try_from(session_handle_str)
        .map_err(|e| format!("Invalid session_handle path: {e}"))?;

    // 2. SelectSources
    let sel_token = unique_token("pb_sel");
    let expected_sel = unique_name
        .as_deref()
        .map(|u| expected_request_path(u, &sel_token));
    let mut sel_opts: HashMap<&str, Value<'_>> = HashMap::new();
    sel_opts.insert("handle_token", Value::from(sel_token.as_str()));
    sel_opts.insert("types", Value::from(1u32 | 2u32)); // MONITOR | WINDOW
    sel_opts.insert("multiple", Value::from(false));
    sel_opts.insert("cursor_mode", Value::from(2u32)); // EMBEDDED cursor
    sel_opts.insert("persist_mode", Value::from(2u32)); // Persist until revoked
    if use_restore_token {
        if let Some(rt) = load_restore_token() {
            sel_opts.insert("restore_token", Value::from(rt));
        }
    }

    let sel_req: OwnedObjectPath = proxy
        .call("SelectSources", &(&session_path, sel_opts))
        .await
        .map_err(|e| format!("SelectSources failed: {e}"))?;
    let (code, _) =
        wait_request_response(&mut msg_stream, &sel_req, expected_sel.as_deref()).await?;
    if code != 0 {
        return Err(format!("ScreenCast SelectSources cancelled (code {code})"));
    }
    eprintln!("[portal] SelectSources ok");

    // 3. Start
    let start_token = unique_token("pb_start");
    let expected_start = unique_name
        .as_deref()
        .map(|u| expected_request_path(u, &start_token));
    let mut start_opts: HashMap<&str, Value<'_>> = HashMap::new();
    start_opts.insert("handle_token", Value::from(start_token.as_str()));

    eprintln!("[portal] Start waiting for screen share approval (if prompted)...");
    let start_req: OwnedObjectPath = proxy
        .call("Start", &(&session_path, "", start_opts))
        .await
        .map_err(|e| format!("Start failed: {e}"))?;
    let (code, start_res) =
        wait_request_response(&mut msg_stream, &start_req, expected_start.as_deref()).await?;
    if code != 0 {
        return Err(format!("ScreenCast Start cancelled (code {code})"));
    }

    if let Some(rt) = start_res
        .get("restore_token")
        .and_then(|v| <&str>::try_from(v).ok())
    {
        save_restore_token(rt);
    }

    let (node_id, width, height) = parse_streams(&start_res)?;
    eprintln!("[portal] Start ok: pipewire node_id={node_id} ({width}x{height})");

    // 4. OpenPipeWireRemote
    let empty_opts: HashMap<&str, Value<'_>> = HashMap::new();
    let zfd: zbus::zvariant::OwnedFd = proxy
        .call("OpenPipeWireRemote", &(&session_path, empty_opts))
        .await
        .map_err(|e| format!("OpenPipeWireRemote failed: {e}"))?;
    let pipewire_fd: OwnedFd = zfd.into();

    // Clear FD_CLOEXEC so the spawned gst-launch-1.0 inherits this PipeWire FD.
    unsafe {
        let flags = libc::fcntl(pipewire_fd.as_raw_fd(), libc::F_GETFD);
        if flags >= 0 {
            libc::fcntl(
                pipewire_fd.as_raw_fd(),
                libc::F_SETFD,
                flags & !libc::FD_CLOEXEC,
            );
        }
    }

    Ok(ScreenCastSession {
        pipewire_fd,
        node_id,
        width,
        height,
        _connection: conn,
        _session_handle: session_path,
    })
}

async fn wait_request_response(
    stream: &mut MessageStream,
    req_path: &OwnedObjectPath,
    expected_path: Option<&str>,
) -> Result<(u32, HashMap<String, OwnedValue>), String> {
    while let Some(item) = stream.next().await {
        let msg = item.map_err(|e| format!("Portal Response stream error: {e}"))?;
        let path_matches = msg
            .header()
            .path()
            .is_some_and(|p| p.as_str() == req_path.as_str() || expected_path == Some(p.as_str()));
        if !path_matches {
            continue;
        }
        let body = msg.body();
        let (code, results): (u32, HashMap<String, OwnedValue>) = body
            .deserialize()
            .map_err(|e| format!("Failed decoding portal Response: {e}"))?;
        return Ok((code, results));
    }
    Err("Portal Request stream ended unexpectedly".to_string())
}

fn parse_streams(results: &HashMap<String, OwnedValue>) -> Result<(u32, u32, u32), String> {
    let streams_val = results
        .get("streams")
        .ok_or_else(|| "No streams returned by ScreenCast portal".to_string())?;
    let streams: Vec<(u32, HashMap<String, OwnedValue>)> =
        Vec::try_from(streams_val.try_clone().map_err(|e| e.to_string())?)
            .map_err(|e| format!("Failed parsing streams tuple: {e}"))?;
    let (node_id, props) = streams
        .into_iter()
        .next()
        .ok_or_else(|| "Portal returned empty streams list".to_string())?;

    let (mut w, mut h) = (1920u32, 1080u32);
    if let Some(size_val) = props.get("size") {
        if let Ok((sw, sh)) =
            <(i32, i32)>::try_from(size_val.try_clone().map_err(|e| e.to_string())?)
        {
            if sw > 0 && sh > 0 {
                w = sw as u32;
                h = sh as u32;
            }
        } else if let Ok((sw, sh)) =
            <(u32, u32)>::try_from(size_val.try_clone().map_err(|e| e.to_string())?)
        {
            if sw > 0 && sh > 0 {
                w = sw;
                h = sh;
            }
        }
    }
    Ok((node_id, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_expected_request_path_from_unique_name_and_token() {
        assert_eq!(
            expected_request_path(":1.42", "pb_req_1"),
            "/org/freedesktop/portal/desktop/request/1_42/pb_req_1"
        );
        assert_eq!(
            expected_request_path("1.105", "pb_start_99"),
            "/org/freedesktop/portal/desktop/request/1_105/pb_start_99"
        );
    }
}
