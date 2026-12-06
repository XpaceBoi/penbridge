//! PenBridge Linux host daemon entrypoint.

mod certs;
mod display;
mod input;
mod net;
mod server;
mod transport;
mod video;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use penbridge_proto::{encode_video_frame, InputKind, ServerControl, VideoFrameType};
use tokio::sync::{broadcast, mpsc};

use crate::display::portal::open_screencast;
use crate::display::randr::{query_outputs, resolve_geometry};
use crate::input::keyboard::VirtualKeyboard;
use crate::input::mouse::VirtualMouse;
use crate::input::tablet::{OutputGeometry, VirtualTablet};
use crate::net::{avahi_daemon_active, list_ipv4_interfaces, local_mdns_hostname, render_qr_terminal};
use crate::server::{
    make_mobileconfig, run_http_onboarding, run_https_server, AppState, InputEventMessage,
    StreamMetadata,
};
use crate::transport::usbmux::run_usbmux_watcher;
use crate::video::h264::AnnexBAuSplitter;
use crate::video::pipeline::{
    ffmpeg_libx264_available, gst_element_available, probe_encoder, spawn_gst_pipeline,
    EncoderKind, PipelineConfig,
};

struct CliArgs {
    demo: bool,
    doctor: bool,
    test_uinput: bool,
    output_name: Option<String>,
    ip_override: Option<Ipv4Addr>,
    bitrate_kbps: u32,
    fps: u32,
    https_port: u16,
    http_port: u16,
}

fn parse_args_from<I>(iter: I) -> Result<CliArgs, String>
where
    I: IntoIterator<Item = String>,
{
    let mut args = CliArgs {
        demo: false,
        doctor: false,
        test_uinput: false,
        output_name: None,
        ip_override: None,
        bitrate_kbps: 14_000,
        fps: 60,
        https_port: 8443,
        http_port: 8080,
    };

    let mut it = iter.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--demo" => args.demo = true,
            "--doctor" => args.doctor = true,
            "--test-uinput" => args.test_uinput = true,
            "--output" => args.output_name = it.next(),
            "--ip" => {
                let raw = it
                    .next()
                    .ok_or_else(|| "--ip requires an IPv4 address".to_string())?;
                let parsed = raw
                    .parse::<Ipv4Addr>()
                    .map_err(|_| format!("Invalid IPv4 address for --ip: {raw}"))?;
                args.ip_override = Some(parsed);
            }
            "--bitrate" => {
                if let Some(v) = it.next().and_then(|s| s.parse().ok()) {
                    args.bitrate_kbps = v;
                }
            }
            "--fps" => {
                if let Some(v) = it.next().and_then(|s| s.parse().ok()) {
                    args.fps = v;
                }
            }
            "--port" => {
                if let Some(v) = it.next().and_then(|s| s.parse().ok()) {
                    args.https_port = v;
                }
            }
            "--http-port" => {
                if let Some(v) = it.next().and_then(|s| s.parse().ok()) {
                    args.http_port = v;
                }
            }
            "-h" | "--help" => {
                println!(
                    "PenBridge Host Daemon\n\
                     Usage: penbridge-daemon [OPTIONS]\n\
                     \n\
                     Options:\n\
                       --demo              Stream a GStreamer test pattern instead of ScreenCast\n\
                       --output <NAME>     Map tablet input to a specific cosmic-randr output (e.g. Virtual-1)\n\
                       --ip <ADDR>         Force a specific host IPv4 address for QR code and TLS cert\n\
                       --bitrate <KBPS>    Target H.264 bitrate in kbps (default: 14000)\n\
                       --fps <FPS>         Target framerate (default: 60)\n\
                       --port <PORT>       HTTPS/WSS port (default: 8443)\n\
                       --http-port <PORT>  HTTP cert onboarding port (default: 8080)\n\
                       --doctor            Check PipeWire, encoders, uinput, and vkms readiness\n\
                       --test-uinput       Create virtual stylus/keyboard and exit"
                );
                std::process::exit(0);
            }
            _ => {}
        }
    }
    Ok(args)
}

fn parse_args() -> CliArgs {
    match parse_args_from(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::exit(2);
        }
    }
}

fn encoder_status(kind: EncoderKind) -> &'static str {
    if probe_encoder(kind) {
        "OK (encode probe passed)"
    } else if gst_element_available(kind.label()) {
        "installed, probe FAILED"
    } else {
        "no"
    }
}

fn run_doctor() -> i32 {
    println!("PenBridge System Doctor");
    println!("-----------------------");
    let uinput_ok = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/uinput")
        .is_ok();
    println!("/dev/uinput rw : {}", if uinput_ok { "OK" } else { "NO ACCESS" });
    println!(
        "pipewiresrc    : {}",
        if gst_element_available("pipewiresrc") {
            "OK"
        } else {
            "MISSING (install: sudo apt install gstreamer1.0-pipewire)"
        }
    );
    println!(
        "ximagesrc      : {}",
        if gst_element_available("ximagesrc") { "OK" } else { "no" }
    );
    println!(
        "h264parse      : {}",
        if gst_element_available("h264parse") { "OK" } else { "MISSING" }
    );
    println!("vah264enc      : {}", encoder_status(EncoderKind::Va));
    println!("vaapih264enc   : {}", encoder_status(EncoderKind::Vaapi));
    println!("nvh264enc      : {}", encoder_status(EncoderKind::Nvenc));
    println!("x264enc        : {}", encoder_status(EncoderKind::X264));
    println!("openh264enc    : {}", encoder_status(EncoderKind::OpenH264));
    println!(
        "ffmpeg libx264 : {}",
        if ffmpeg_libx264_available() { "OK" } else { "no" }
    );
    let wayland = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
    let x11 = std::env::var("DISPLAY").unwrap_or_default();
    println!(
        "session        : wayland={} display={}",
        if wayland.is_empty() { "<unset>" } else { &wayland },
        if x11.is_empty() { "<unset>" } else { &x11 }
    );
    println!(
        "vkms connector : {}",
        if display::has_vkms_connector() {
            "ACTIVE"
        } else {
            "not loaded (optional: run scripts/enable-virtual-display.sh for Extended mode)"
        }
    );
    println!(
        "usbmuxd socket : {}",
        if std::path::Path::new("/var/run/usbmuxd").exists() {
            "OK"
        } else {
            "not running"
        }
    );
    if uinput_ok { 0 } else { 1 }
}

#[tokio::main]
async fn main() {
    let args = parse_args();

    if args.doctor {
        std::process::exit(run_doctor());
    }

    if args.test_uinput {
        match (
            VirtualTablet::create(OutputGeometry::default()),
            VirtualKeyboard::create(),
            VirtualMouse::create(OutputGeometry::default()),
        ) {
            (Ok(_t), Ok(_k), Ok(_m)) => {
                println!("Created PenBridge Virtual Stylus, Virtual Keys, and Virtual Mouse via /dev/uinput successfully.");
                std::process::exit(0);
            }
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
                eprintln!("uinput creation failed: {e}");
                std::process::exit(1);
            }
        }
    }

    let outputs = query_outputs();
    let preferred_output = args
        .output_name
        .as_deref()
        .or_else(|| {
            if display::has_vkms_connector() {
                outputs
                    .iter()
                    .find(|o| o.name.contains("Virtual"))
                    .map(|o| o.name.as_str())
            } else {
                None
            }
        })
        .map(str::to_string);
    let geometry = resolve_geometry(&outputs, preferred_output.as_deref());

    let mut tablet = VirtualTablet::create(geometry).ok();
    let mut keyboard = VirtualKeyboard::create().ok();
    let mut mouse = VirtualMouse::create(geometry).ok();
    if tablet.is_none() || keyboard.is_none() || mouse.is_none() {
        eprintln!("Warning: /dev/uinput could not be opened; pen/shortcut/gesture injection disabled.");
    }

    // 1) Network discovery, TLS init, HTTP onboarding, HTTPS/WSS server, and QR code FIRST
    // so the iPad URL & QR code are immediately visible even while ScreenCast/encoder initializes.
    let ifaces = list_ipv4_interfaces();
    let mdns_host = local_mdns_hostname();
    let avahi_active = avahi_daemon_active();

    let mut san_hosts: Vec<String> = Vec::new();
    if let Some(ip) = args.ip_override {
        san_hosts.push(ip.to_string());
    }
    for iface in &ifaces {
        let s = iface.ip.to_string();
        if !san_hosts.contains(&s) {
            san_hosts.push(s);
        }
    }
    if let Some(ref host) = mdns_host {
        if !san_hosts.contains(host) {
            san_hosts.push(host.clone());
        }
    }

    let primary_ip = args
        .ip_override
        .map(|ip| ip.to_string())
        .or_else(|| ifaces.first().map(|i| i.ip.to_string()))
        .unwrap_or_else(|| "127.0.0.1".to_string());

    let tls = certs::load_or_create_tls(&san_hosts).expect("TLS cert initialization failed");
    let primary_https_url = format!("https://{primary_ip}:{}", args.https_port);
    let cert_url = format!("http://{primary_ip}:{}/cert", args.http_port);

    let (video_tx, _) = broadcast::channel::<Arc<Vec<u8>>>(32);
    let (control_tx, _) = broadcast::channel::<String>(16);
    let (input_tx, mut input_rx) = mpsc::channel::<InputEventMessage>(512);
    let last_idr: Arc<RwLock<Option<Arc<Vec<u8>>>>> = Arc::new(RwLock::new(None));

    let host_name = std::env::var("HOSTNAME").unwrap_or_else(|_| "linux-host".into());
    let display_name = preferred_output.clone().unwrap_or_else(|| "Primary".to_string());
    let stream_meta = Arc::new(RwLock::new(StreamMetadata {
        display_name: display_name.clone(),
        width: 1920,
        height: 1200,
        encoder_name: "initializing".to_string(),
        mode_label: if args.demo { "demo" } else { "starting" }.to_string(),
    }));

    let state = Arc::new(AppState {
        host_name: host_name.clone(),
        stream_meta: stream_meta.clone(),
        primary_https_url: primary_https_url.clone(),
        mobileconfig_xml: make_mobileconfig(&tls.ca_der),
        ca_pem: tls.ca_pem.clone(),
        video_tx: video_tx.clone(),
        control_tx: control_tx.clone(),
        last_idr: last_idr.clone(),
        input_tx: input_tx.clone(),
    });

    // HTTP cert onboarding server
    let http_addr: SocketAddr = ([0, 0, 0, 0], args.http_port).into();
    let http_state = state.clone();
    tokio::spawn(async move {
        if let Err(e) = run_http_onboarding(http_addr, http_state).await {
            eprintln!("{e}");
        }
    });

    // HTTPS + WebSocket server
    let tls_reused_ca = tls.reused_ca;
    let tls_ca_path = tls.ca_cert_path.clone();
    let https_addr: SocketAddr = ([0, 0, 0, 0], args.https_port).into();
    let https_tls = tls;
    let https_state = state.clone();
    let https_handle = tokio::spawn(async move {
        if let Err(e) = run_https_server(https_addr, &https_tls, https_state).await {
            eprintln!("{e}");
        }
    });

    // Print connection info & QR code immediately
    println!("\n=== PenBridge Ready ===");
    println!("1) First time on iPad (trust HTTPS cert): {cert_url}");
    println!("2) Open PenBridge on iPad              : {primary_https_url}");
    if let Some(ref host) = mdns_host {
        let mdns_url = format!("https://{host}:{}", args.https_port);
        if avahi_active {
            println!("   Stable mDNS URL (survives DHCP)     : {mdns_url} (avahi-daemon active)");
        } else {
            println!("   mDNS hostname (avahi-daemon inactive): {mdns_url}");
        }
    }
    if tls_reused_ca {
        println!(
            "Note    : Reusing saved Root CA ({}) — iPads that already trusted it do NOT need to reinstall the cert profile when your IP changes.",
            tls_ca_path.display()
        );
    }
    if !ifaces.is_empty() && (ifaces.len() > 1 || args.ip_override.is_some()) {
        println!("Available IPv4 interfaces (use `--ip <ADDR>` to select another):");
        for iface in &ifaces {
            let marker = if iface.ip.to_string() == primary_ip {
                " [primary]"
            } else {
                ""
            };
            println!(
                "  - {} -> https://{}:{}{marker}",
                iface.name, iface.ip, args.https_port
            );
        }
    }
    println!("\n{}\n", render_qr_terminal(&primary_https_url));
    let _ = std::io::stdout().flush();

    // Input processing task with 900ms idle watchdog so held gesture modifiers never get stuck.
    tokio::spawn(async move {
        loop {
            match tokio::time::timeout(Duration::from_millis(900), input_rx.recv()).await {
                Ok(Some(msg)) => match msg {
                    InputEventMessage::Packet(pkt) => match pkt.kind {
                        InputKind::PenMove | InputKind::PenDown | InputKind::PenUp | InputKind::PenHover => {
                            if pkt.kind == InputKind::PenDown {
                                if let Some(ref mut k) = keyboard {
                                    let _ = k.release_active_gesture(tablet.as_mut(), mouse.as_mut());
                                }
                            }
                            if let Some(ref mut t) = tablet {
                                let _ = t.handle_packet(&pkt);
                            }
                        }
                        InputKind::GestureAction => {
                            if let Some(ref mut k) = keyboard {
                                let _ = k.handle_gesture_with_devices(&pkt, tablet.as_mut(), mouse.as_mut());
                            }
                        }
                        InputKind::KeyChord => {
                            if let Some(ref mut k) = keyboard {
                                let _ = k.handle_binary_key_chord(&pkt);
                            }
                        }
                    },
                    InputEventMessage::KeyChord { keys, action } => {
                        if let Some(ref mut k) = keyboard {
                            let _ = k.handle_named_chord(&keys, &action);
                        }
                    }
                    InputEventMessage::PressureCurve { gamma, deadzone } => {
                        if let Some(ref mut t) = tablet {
                            t.set_pressure_curve(gamma, deadzone);
                        }
                    }
                    InputEventMessage::RequestKeyframe => {}
                    InputEventMessage::ReleaseAll => {
                        if let Some(ref mut k) = keyboard {
                            let _ = k.release_all_with_devices(tablet.as_mut(), mouse.as_mut());
                        } else {
                            if let Some(ref mut t) = tablet {
                                let _ = t.release_all();
                            }
                            if let Some(ref mut m) = mouse {
                                let _ = m.release_all();
                            }
                        }
                    }
                },
                Ok(None) => {
                    if let Some(ref mut k) = keyboard {
                        let _ = k.release_all_with_devices(tablet.as_mut(), mouse.as_mut());
                    }
                    break;
                }
                Err(_) => {
                    if keyboard.as_ref().is_some_and(|k| k.has_active_gesture()) {
                        if let Some(ref mut k) = keyboard {
                            let _ = k.release_active_gesture(tablet.as_mut(), mouse.as_mut());
                        }
                    }
                }
            }
        }
    });

    // Phase 2 USB usbmuxd bridge watcher
    tokio::spawn(run_usbmux_watcher(video_tx.clone(), last_idr.clone(), input_tx));

    // 2) Open capture session & spawn GStreamer encoder pipeline
    let has_pipewiresrc = gst_element_available("pipewiresrc");
    let is_wayland = std::env::var("WAYLAND_DISPLAY").is_ok_and(|v| !v.is_empty());
    let has_x11 = std::env::var("DISPLAY").is_ok_and(|v| !v.is_empty());

    let (pipewire_session, use_ximagesrc, width, height, mode_label) = if args.demo {
        (None, false, 1920u32, 1200u32, "demo".to_string())
    } else if !has_pipewiresrc {
        eprintln!(
            "Warning: GStreamer `pipewiresrc` is not installed (`sudo apt install gstreamer1.0-pipewire`)."
        );
        if !is_wayland && has_x11 && gst_element_available("ximagesrc") {
            eprintln!("Falling back to X11 `ximagesrc` screen capture.");
            let (w, h) = (
                geometry.output_width.round().max(640.0) as u32,
                geometry.output_height.round().max(480.0) as u32,
            );
            (None, true, w, h, "x11".to_string())
        } else {
            eprintln!("Falling back to --demo test stream.");
            (None, false, 1920u32, 1200u32, "demo".to_string())
        }
    } else {
        println!("[portal] Opening COSMIC ScreenCast session (approve screen share prompt within 30s if shown)...");
        let _ = std::io::stdout().flush();
        let sc_fut = open_screencast();
        tokio::pin!(sc_fut);

        let sc_res = tokio::select! {
            res = &mut sc_fut => Ok(res),
            _ = tokio::time::sleep(Duration::from_secs(3)) => {
                if let Ok(mut meta) = stream_meta.write() {
                    meta.mode_label = "awaiting ScreenCast approval".to_string();
                }
                if let Ok(json) = serde_json::to_string(&ServerControl::Error {
                    message: "Waiting for COSMIC ScreenCast approval...".to_string(),
                }) {
                    let _ = control_tx.send(json);
                }
                tokio::time::timeout(Duration::from_secs(27), &mut sc_fut).await
            }
        };

        match sc_res {
            Ok(Ok(sess)) => {
                let (w, h) = (sess.width, sess.height);
                let label = if preferred_output.as_deref().is_some_and(|n| n.contains("Virtual")) {
                    "extended"
                } else {
                    "mirror"
                };
                (Some(sess), false, w, h, label.to_string())
            }
            Ok(Err(e)) => {
                eprintln!("ScreenCast portal unavailable ({e}).");
                if !is_wayland && has_x11 && gst_element_available("ximagesrc") {
                    eprintln!("Falling back to X11 `ximagesrc` screen capture.");
                    let (w, h) = (
                        geometry.output_width.round().max(640.0) as u32,
                        geometry.output_height.round().max(480.0) as u32,
                    );
                    (None, true, w, h, "x11".to_string())
                } else {
                    eprintln!(
                        "Hint: verify xdg-desktop-portal and xdg-desktop-portal-cosmic are running; falling back to --demo stream."
                    );
                    (None, false, 1920u32, 1200u32, "demo".to_string())
                }
            }
            Err(_) => {
                eprintln!(
                    "ScreenCast portal timed out after 30s; falling back to --demo test stream."
                );
                (None, false, 1920u32, 1200u32, "demo".to_string())
            }
        }
    };

    use std::os::unix::io::AsRawFd;
    let pipe_cfg = PipelineConfig {
        bitrate_kbps: args.bitrate_kbps,
        fps: args.fps,
        pipewire_fd: pipewire_session.as_ref().map(|s| s.pipewire_fd.as_raw_fd()),
        pipewire_node_id: pipewire_session.as_ref().map(|s| s.node_id),
        use_ximagesrc,
        demo_width: width,
        demo_height: height,
        preferred_encoder: None,
    };

    let spawn_cfg = pipe_cfg.clone();
    let (gst_child, encoder_kind) = match tokio::task::spawn_blocking(move || spawn_gst_pipeline(&spawn_cfg)).await {
        Ok(Ok(res)) => res,
        Ok(Err(e)) => {
            eprintln!("Failed to start video pipeline: {e}");
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("Video pipeline task panicked: {e}");
            std::process::exit(1);
        }
    };

    println!(
        "Encoder : {} ({}x{} @ {} fps, mode={})",
        encoder_kind.label(),
        width,
        height,
        args.fps,
        mode_label
    );
    let _ = std::io::stdout().flush();

    publish_stream_meta(
        &stream_meta,
        &control_tx,
        &host_name,
        &display_name,
        width,
        height,
        encoder_kind.label(),
        &mode_label,
    );

    let active_child: Arc<Mutex<Option<std::process::Child>>> = Arc::new(Mutex::new(None));
    let supervisor_child = active_child.clone();
    let vtx = video_tx.clone();
    let idr_cache = last_idr.clone();
    let meta_ref = stream_meta.clone();
    let ctrl_ref = control_tx.clone();
    let host_ref = host_name.clone();
    let disp_ref = display_name.clone();

    std::thread::spawn(move || {
        let mut current_cfg = pipe_cfg;
        let mut current_child = gst_child;
        let mut current_enc = encoder_kind;
        let mut current_w = width;
        let mut current_h = height;
        let mut current_mode = mode_label;
        let mut tried_openh264 = current_enc == EncoderKind::OpenH264;
        let mut tried_demo = current_cfg.pipewire_fd.is_none() && !current_cfg.use_ximagesrc;

        loop {
            spawn_stderr_logger(&mut current_child);
            let mut stdout = current_child.stdout.take().expect("gst stdout piped");
            if let Ok(mut guard) = supervisor_child.lock() {
                *guard = Some(current_child);
            }

            let emitted = pump_gst_stdout(&mut stdout, current_w, current_h, &vtx, &idr_cache);
            let status_note = supervisor_child
                .lock()
                .ok()
                .and_then(|mut guard| {
                    guard.take().and_then(|mut c| {
                        c.try_wait().ok().flatten().or_else(|| {
                            let _ = c.kill();
                            c.wait().ok()
                        })
                    })
                })
                .map(|s| format!(" (exit status: {s})"))
                .unwrap_or_default();

            if emitted > 0 {
                eprintln!("[video] Encoder stdout closed after {emitted} frames{status_note}.");
                break;
            }

            eprintln!("Error: video pipeline exited before producing any H.264 frames{status_note}.");

            // Fallback 1: retry PipeWire/capture with software OpenH264 if hardware encoder failed.
            if !tried_openh264 && probe_encoder(EncoderKind::OpenH264) {
                tried_openh264 = true;
                current_cfg.preferred_encoder = Some(EncoderKind::OpenH264);
                eprintln!("[video] Retrying capture pipeline with software OpenH264 encoder...");
                match spawn_gst_pipeline(&current_cfg) {
                    Ok((child, enc)) => {
                        current_child = child;
                        current_enc = enc;
                        publish_stream_meta(
                            &meta_ref,
                            &ctrl_ref,
                            &host_ref,
                            &disp_ref,
                            current_w,
                            current_h,
                            current_enc.label(),
                            &current_mode,
                        );
                        continue;
                    }
                    Err(e) => eprintln!("[video] OpenH264 retry failed: {e}"),
                }
            }

            // Fallback 2: fall back cleanly to --demo test stream so iPad never sits blank.
            if !tried_demo {
                tried_demo = true;
                current_cfg.pipewire_fd = None;
                current_cfg.pipewire_node_id = None;
                current_cfg.use_ximagesrc = false;
                current_cfg.demo_width = 1920;
                current_cfg.demo_height = 1200;
                current_cfg.preferred_encoder = None;
                current_w = 1920;
                current_h = 1200;
                current_mode = "demo".to_string();
                eprintln!("[video] Falling back to --demo test stream (1920x1200)...");
                match spawn_gst_pipeline(&current_cfg) {
                    Ok((child, enc)) => {
                        current_child = child;
                        current_enc = enc;
                        publish_stream_meta(
                            &meta_ref,
                            &ctrl_ref,
                            &host_ref,
                            &disp_ref,
                            current_w,
                            current_h,
                            current_enc.label(),
                            &current_mode,
                        );
                        continue;
                    }
                    Err(e) => eprintln!("[video] Demo fallback failed: {e}"),
                }
            }

            break;
        }
    });

    let _ = https_handle.await;

    if let Ok(mut guard) = active_child.lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
        }
    }
    let _ = pipewire_session;
}

fn publish_stream_meta(
    stream_meta: &Arc<RwLock<StreamMetadata>>,
    control_tx: &broadcast::Sender<String>,
    host_name: &str,
    display_name: &str,
    width: u32,
    height: u32,
    encoder_name: &str,
    mode_label: &str,
) {
    if let Ok(mut meta) = stream_meta.write() {
        meta.width = width;
        meta.height = height;
        meta.encoder_name = encoder_name.to_string();
        meta.mode_label = mode_label.to_string();
    }
    let hello = ServerControl::Hello {
        host_name: host_name.to_string(),
        display_name: display_name.to_string(),
        width,
        height,
        encoder: encoder_name.to_string(),
        mode: mode_label.to_string(),
    };
    if let Ok(json) = serde_json::to_string(&hello) {
        let _ = control_tx.send(json);
    }
}

fn spawn_stderr_logger(child: &mut std::process::Child) {
    if let Some(stderr) = child.stderr.take() {
        std::thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                if !line.trim().is_empty() {
                    eprintln!("[gst] {line}");
                }
            }
        });
    }
}

fn pump_gst_stdout<R: Read>(
    stdout: &mut R,
    width: u32,
    height: u32,
    vtx: &broadcast::Sender<Arc<Vec<u8>>>,
    idr_cache: &Arc<RwLock<Option<Arc<Vec<u8>>>>>,
) -> u64 {
    let start = Instant::now();
    let mut splitter = AnnexBAuSplitter::default();
    let mut buf = [0u8; 64 * 1024];
    let mut emitted_frames: u64 = 0;
    let mut logged_first_idr = false;

    loop {
        match stdout.read(&mut buf) {
            Ok(0) | Err(_) => {
                let ts_ms = start.elapsed().as_millis() as u32;
                for au in splitter.flush() {
                    let packet = Arc::new(encode_video_frame(
                        au.frame_type,
                        width as u16,
                        height as u16,
                        ts_ms,
                        &au.data,
                    ));
                    if au.frame_type == VideoFrameType::Idr {
                        if let Ok(mut guard) = idr_cache.write() {
                            *guard = Some(packet.clone());
                        }
                    }
                    emitted_frames += 1;
                    let _ = vtx.send(packet);
                }
                break;
            }
            Ok(n) => {
                let ts_ms = start.elapsed().as_millis() as u32;
                for au in splitter.push(&buf[..n]) {
                    let packet = Arc::new(encode_video_frame(
                        au.frame_type,
                        width as u16,
                        height as u16,
                        ts_ms,
                        &au.data,
                    ));
                    if au.frame_type == VideoFrameType::Idr {
                        if !logged_first_idr {
                            logged_first_idr = true;
                            eprintln!(
                                "[video] Streaming active: first H.264 IDR frame ({} bytes)",
                                packet.len()
                            );
                        }
                        if let Ok(mut guard) = idr_cache.write() {
                            *guard = Some(packet.clone());
                        }
                    }
                    emitted_frames += 1;
                    let _ = vtx.send(packet);
                }
            }
        }
    }
    emitted_frames
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ip_override_and_rejects_invalid_ip() {
        let parsed = parse_args_from(["--demo", "--ip", "192.168.1.77", "--port", "9443"].map(String::from))
            .expect("valid args");
        assert!(parsed.demo);
        assert_eq!(parsed.ip_override, Some(Ipv4Addr::new(192, 168, 1, 77)));
        assert_eq!(parsed.https_port, 9443);

        let invalid = parse_args_from(["--ip", "not-an-ip"].map(String::from));
        assert!(invalid.is_err());
    }
}
