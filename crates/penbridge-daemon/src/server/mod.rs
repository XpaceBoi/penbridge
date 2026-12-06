//! Dual HTTP (onboarding) + HTTPS/WSS (PWA + streaming + input) server.

pub mod assets;

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http::{header, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use penbridge_proto::{ClientControl, PenPacket, ServerControl};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc};
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

use crate::certs::{build_ios_mobileconfig, TlsMaterial};

use self::assets::{cert_onboarding_html, static_asset};

#[derive(Debug, Clone)]
pub enum InputEventMessage {
    Packet(PenPacket),
    KeyChord { keys: Vec<String>, action: String },
    PressureCurve { gamma: f32, deadzone: f32 },
    RequestKeyframe,
    ReleaseAll,
}

#[derive(Debug, Clone)]
pub struct StreamMetadata {
    pub display_name: String,
    pub width: u32,
    pub height: u32,
    pub encoder_name: String,
    pub mode_label: String,
}

#[derive(Clone)]
pub struct AppState {
    pub host_name: String,
    pub stream_meta: Arc<RwLock<StreamMetadata>>,
    pub primary_https_url: String,
    pub mobileconfig_xml: String,
    pub ca_pem: String,
    pub video_tx: broadcast::Sender<Arc<Vec<u8>>>,
    pub control_tx: broadcast::Sender<String>,
    pub last_idr: Arc<RwLock<Option<Arc<Vec<u8>>>>>,
    pub input_tx: mpsc::Sender<InputEventMessage>,
}

pub async fn run_http_onboarding(addr: SocketAddr, state: Arc<AppState>) -> Result<(), String> {
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("Failed binding HTTP onboarding on {addr}: {e}"))?;

    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let state = state.clone();
        tokio::spawn(async move {
            let io = TokioIo::new(stream);
            let svc = service_fn(move |req: Request<Incoming>| {
                let state = state.clone();
                async move { Ok::<_, Infallible>(handle_onboarding_req(req.uri().path(), &state)) }
            });
            let _ = http1::Builder::new().serve_connection(io, svc).await;
        });
    }
}

fn handle_onboarding_req(path: &str, state: &AppState) -> Response<Full<Bytes>> {
    match path {
        "/penbridge-ca.mobileconfig" => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/x-apple-aspen-config")
            .header(
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"PenBridge-CA.mobileconfig\"",
            )
            .body(Full::new(Bytes::from(state.mobileconfig_xml.clone())))
            .unwrap(),
        "/penbridge-ca.crt" => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/x-pem-file")
            .body(Full::new(Bytes::from(state.ca_pem.clone())))
            .unwrap(),
        _ => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
            .body(Full::new(Bytes::from(cert_onboarding_html(
                &state.primary_https_url,
            ))))
            .unwrap(),
    }
}

pub async fn run_https_server(
    addr: SocketAddr,
    tls: &TlsMaterial,
    state: Arc<AppState>,
) -> Result<(), String> {
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("Failed binding HTTPS server on {addr}: {e}"))?;
    let acceptor = TlsAcceptor::from(tls.server_config.clone());

    loop {
        let Ok((tcp_stream, _)) = listener.accept().await else {
            continue;
        };
        let _ = tcp_stream.set_nodelay(true);
        let acceptor = acceptor.clone();
        let state = state.clone();

        tokio::spawn(async move {
            let Ok(tls_stream) = acceptor.accept(tcp_stream).await else {
                return;
            };
            let io = TokioIo::new(tls_stream);
            let svc = service_fn(move |req: Request<Incoming>| {
                let state = state.clone();
                async move { Ok::<_, Infallible>(handle_https_request(req, state)) }
            });
            let _ = http1::Builder::new()
                .serve_connection(io, svc)
                .with_upgrades()
                .await;
        });
    }
}

fn handle_https_request(
    mut req: Request<Incoming>,
    state: Arc<AppState>,
) -> Response<Full<Bytes>> {
    let path = req.uri().path().to_string();

    if path == "/ws" {
        let key = req
            .headers()
            .get("sec-websocket-key")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let Some(ws_key) = key else {
            return Response::builder()
                .status(StatusCode::BAD_REQUEST)
                .body(Full::new(Bytes::from_static(b"Missing Sec-WebSocket-Key")))
                .unwrap();
        };

        let accept_key = derive_accept_key(ws_key.as_bytes());
        tokio::spawn(async move {
            match hyper::upgrade::on(&mut req).await {
                Ok(upgraded) => {
                    let ws = WebSocketStream::from_raw_socket(
                        TokioIo::new(upgraded),
                        Role::Server,
                        None,
                    )
                    .await;
                    handle_ws_client(ws, state).await;
                }
                Err(e) => tracing::warn!("WebSocket upgrade failed: {e}"),
            }
        });

        return Response::builder()
            .status(StatusCode::SWITCHING_PROTOCOLS)
            .header(header::UPGRADE, "websocket")
            .header(header::CONNECTION, "Upgrade")
            .header("Sec-WebSocket-Accept", accept_key)
            .body(Full::new(Bytes::new()))
            .unwrap();
    }

    if path == "/cert" || path == "/penbridge-ca.mobileconfig" || path == "/penbridge-ca.crt" {
        return handle_onboarding_req(&path, &state);
    }

    if let Some((mime, bytes)) = static_asset(&path) {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, mime)
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Full::new(Bytes::from_static(bytes)))
            .unwrap();
    }

    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .body(Full::new(Bytes::from_static(b"Not found")))
        .unwrap()
}

async fn handle_ws_client<S>(ws: WebSocketStream<S>, state: Arc<AppState>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (mut ws_tx, mut ws_rx) = ws.split();
    let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<Message>(64);

    // Send initial Hello handshake from live stream metadata
    let hello = {
        let meta = state.stream_meta.read().expect("stream_meta lock poisoned");
        ServerControl::Hello {
            host_name: state.host_name.clone(),
            display_name: meta.display_name.clone(),
            width: meta.width,
            height: meta.height,
            encoder: meta.encoder_name.clone(),
            mode: meta.mode_label.clone(),
        }
    };
    if let Ok(json) = serde_json::to_string(&hello) {
        let _ = ctrl_tx.send(Message::Text(json.into())).await;
    }

    // Send most recent IDR frame so new clients paint immediately
    let cached_idr = state.last_idr.read().ok().and_then(|g| g.clone());
    if let Some(idr) = cached_idr {
        let _ = ctrl_tx
            .send(Message::Binary(Bytes::from(idr.as_ref().clone())))
            .await;
    }

    let mut video_rx = state.video_tx.subscribe();
    let mut control_rx = state.control_tx.subscribe();
    let writer = tokio::spawn(async move {
        loop {
            tokio::select! {
                Some(msg) = ctrl_rx.recv() => {
                    if ws_tx.send(msg).await.is_err() {
                        break;
                    }
                }
                res = control_rx.recv() => {
                    match res {
                        Ok(json) => {
                            if ws_tx.send(Message::Text(json.into())).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                res = video_rx.recv() => {
                    match res {
                        Ok(frame) => {
                            if ws_tx.send(Message::Binary(Bytes::from(frame.as_ref().clone()))).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });

    while let Some(Ok(msg)) = ws_rx.next().await {
        match msg {
            Message::Binary(data) => {
                if let Some(pkt) = PenPacket::decode(&data) {
                    let _ = state.input_tx.send(InputEventMessage::Packet(pkt)).await;
                }
            }
            Message::Text(txt) => {
                if let Ok(ctrl) = serde_json::from_str::<ClientControl>(&txt) {
                    match ctrl {
                        ClientControl::Ping { t_ms } => {
                            if let Ok(pong) = serde_json::to_string(&ServerControl::Pong { t_ms }) {
                                let _ = ctrl_tx.try_send(Message::Text(pong.into()));
                            }
                        }
                        ClientControl::KeyChord { keys, action } => {
                            let _ = state
                                .input_tx
                                .send(InputEventMessage::KeyChord { keys, action })
                                .await;
                        }
                        ClientControl::SetPressureCurve { gamma, deadzone } => {
                            let _ = state
                                .input_tx
                                .send(InputEventMessage::PressureCurve { gamma, deadzone })
                                .await;
                        }
                        ClientControl::RequestKeyframe => {
                            let cached_idr = state.last_idr.read().ok().and_then(|g| g.clone());
                            if let Some(idr) = cached_idr {
                                let _ = ctrl_tx
                                    .try_send(Message::Binary(Bytes::from(idr.as_ref().clone())));
                            }
                            let _ = state.input_tx.send(InputEventMessage::RequestKeyframe).await;
                        }
                        ClientControl::SetStreamSettings { .. } => {}
                    }
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    let _ = state.input_tx.send(InputEventMessage::ReleaseAll).await;
    writer.abort();
}

pub fn make_mobileconfig(ca_der: &[u8]) -> String {
    build_ios_mobileconfig(ca_der)
}
