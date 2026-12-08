use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http_body_util::{combinators::BoxBody, BodyExt, Empty};
use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode, Version};
use hyper_util::rt::TokioIo;
use sha1::{Digest, Sha1};
use std::io;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::OwnedSemaphorePermit;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::{connect_async_with_config, tungstenite::Message, WebSocketStream};

use crate::telemetry::Telemetry;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(8);
const WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const IDLE_TIMEOUT: Duration = Duration::from_secs(600);

fn socket_config() -> WebSocketConfig {
    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(2 * 1024 * 1024);
    config.max_frame_size = Some(1024 * 1024);
    config.max_write_buffer_size = 4 * 1024 * 1024;
    config
}

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

struct WsSessionGuard {
    telemetry: Arc<Telemetry>,
    _permit: OwnedSemaphorePermit,
}

impl WsSessionGuard {
    fn new(telemetry: Arc<Telemetry>, permit: OwnedSemaphorePermit) -> Self {
        telemetry.active_conns.fetch_add(1, Ordering::Relaxed);
        telemetry.active_ws.fetch_add(1, Ordering::Relaxed);
        Self {
            telemetry,
            _permit: permit,
        }
    }
}

impl Drop for WsSessionGuard {
    fn drop(&mut self) {
        self.telemetry.active_ws.fetch_sub(1, Ordering::Relaxed);
        self.telemetry.active_conns.fetch_sub(1, Ordering::Relaxed);
    }
}

pub fn is_websocket_upgrade(req: &Request<Incoming>) -> bool {
    let has_upgrade = req
        .headers()
        .get(hyper::header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.eq_ignore_ascii_case("websocket"))
        .unwrap_or(false);
    let has_conn = req
        .headers()
        .get(hyper::header::CONNECTION)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(',').any(|part| part.trim().eq_ignore_ascii_case("upgrade")))
        .unwrap_or(false);
    has_upgrade && has_conn
}

fn validated_key(req: &Request<Incoming>) -> Option<String> {
    if req.method() != Method::GET || req.version() != Version::HTTP_11 ||
       req.headers().get("sec-websocket-version")?.as_bytes() != b"13" {
        return None;
    }
    let key = req.headers().get("sec-websocket-key")?.to_str().ok()?.trim();
    if key.len() != 24 || STANDARD.decode(key).ok()?.len() != 16 {
        return None;
    }
    Some(key.to_owned())
}

pub fn accept_key(client_key: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(client_key.trim().as_bytes());
    hasher.update(WS_GUID.as_bytes());
    STANDARD.encode(hasher.finalize())
}

pub fn handle_echo_ws(
    req: Request<Incoming>,
    node_id: String,
    region: String,
    telemetry: Arc<Telemetry>,
    permit: OwnedSemaphorePermit,
) -> Response<BoxBody<Bytes, io::Error>> {
    let Some(key) = validated_key(&req) else {
        return Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .body(empty_body())
            .unwrap();
    };

    let accept = accept_key(&key);
    tokio::spawn(async move {
        let _guard = WsSessionGuard::new(telemetry, permit);
        let Ok(Ok(upgraded)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, hyper::upgrade::on(req)).await else {
            return;
        };
        let mut ws = WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, Some(socket_config())).await;
        let welcome = serde_json::json!({
            "network": "Nakhoda",
            "node_id": node_id,
            "region": region,
            "event": "connected"
        })
        .to_string();
        if !matches!(tokio::time::timeout(WRITE_TIMEOUT, ws.send(Message::Text(welcome.into()))).await, Ok(Ok(()))) {
            return;
        }
        while let Ok(Some(Ok(msg))) = tokio::time::timeout(IDLE_TIMEOUT, ws.next()).await {
            match msg {
                Message::Text(txt) => {
                    let reply = serde_json::json!({
                        "network": "Nakhoda",
                        "node_id": node_id,
                        "region": region,
                        "echo": txt.to_string()
                    })
                    .to_string();
                    if !matches!(tokio::time::timeout(WRITE_TIMEOUT, ws.send(Message::Text(reply.into()))).await, Ok(Ok(()))) {
                        break;
                    }
                }
                Message::Binary(bin) => {
                    if !matches!(tokio::time::timeout(WRITE_TIMEOUT, ws.send(Message::Binary(bin))).await, Ok(Ok(()))) {
                        break;
                    }
                }
                Message::Ping(p) => {
                    if !matches!(tokio::time::timeout(WRITE_TIMEOUT, ws.send(Message::Pong(p))).await, Ok(Ok(()))) {
                        break;
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
    });

    Response::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(hyper::header::CONNECTION, "Upgrade")
        .header(hyper::header::UPGRADE, "websocket")
        .header("sec-websocket-accept", accept)
        .header("x-nakhoda-shield", "active")
        .body(empty_body())
        .unwrap()
}

pub async fn proxy_ws(
    req: Request<Incoming>,
    upstream_http_base: &str,
    path_and_query: &str,
    node_id: String,
    region: String,
    telemetry: Arc<Telemetry>,
    permit: OwnedSemaphorePermit,
) -> Response<BoxBody<Bytes, io::Error>> {
    let Some(key) = validated_key(&req) else {
        return Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .body(empty_body())
            .unwrap();
    };

    let ws_base = if let Some(rest) = upstream_http_base.strip_prefix("https://") {
        format!("wss://{}", rest)
    } else if let Some(rest) = upstream_http_base.strip_prefix("http://") {
        format!("ws://{}", rest)
    } else {
        upstream_http_base.to_string()
    };
    let target_url = format!("{}{}", ws_base.trim_end_matches('/'), path_and_query);
    let Ok(mut upstream_req) = target_url.into_client_request() else {
        return Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(empty_body())
            .unwrap();
    };
    for name in ["cookie", "authorization", "sec-websocket-protocol", "origin"] {
        if let Some(val) = req.headers().get(name) {
            if let Ok(header_name) =
                tokio_tungstenite::tungstenite::http::HeaderName::from_bytes(name.as_bytes())
            {
                if let Ok(header_val) =
                    tokio_tungstenite::tungstenite::http::HeaderValue::from_bytes(val.as_bytes())
                {
                    upstream_req.headers_mut().insert(header_name, header_val);
                }
            }
        }
    }

    let Ok(Ok((upstream_ws, upstream_response))) = tokio::time::timeout(
        HANDSHAKE_TIMEOUT,
        connect_async_with_config(upstream_req, Some(socket_config()), false),
    ).await else {
        return Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(empty_body())
            .unwrap();
    };

    let protocol = upstream_response.headers().get("sec-websocket-protocol").cloned();
    let accept = accept_key(&key);
    tokio::spawn(async move {
        let _guard = WsSessionGuard::new(telemetry, permit);
        let Ok(Ok(upgraded)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, hyper::upgrade::on(req)).await else {
            return;
        };
        let client_ws =
            WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, Some(socket_config())).await;
        let (mut c_tx, mut c_rx) = client_ws.split();
        let (mut u_tx, mut u_rx) = upstream_ws.split();

        // Activity in either direction keeps a one-way stream open.
        let last_activity = Mutex::new(Instant::now());
        let c2u = async {
            while let Some(Ok(msg)) = c_rx.next().await {
                *last_activity.lock().expect("activity lock") = Instant::now();
                if !matches!(tokio::time::timeout(WRITE_TIMEOUT, u_tx.send(msg)).await, Ok(Ok(()))) {
                    break;
                }
            }
        };
        let u2c = async {
            while let Some(Ok(msg)) = u_rx.next().await {
                *last_activity.lock().expect("activity lock") = Instant::now();
                if !matches!(tokio::time::timeout(WRITE_TIMEOUT, c_tx.send(msg)).await, Ok(Ok(()))) {
                    break;
                }
            }
        };
        let idle = async {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                if last_activity.lock().expect("activity lock").elapsed() >= IDLE_TIMEOUT {
                    break;
                }
            }
        };
        tokio::select! {
            _ = c2u => {},
            _ = u2c => {},
            _ = idle => {},
        }
    });

    let mut response = Response::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(hyper::header::CONNECTION, "Upgrade")
        .header(hyper::header::UPGRADE, "websocket")
        .header("x-nakhoda-pop", node_id)
        .header("x-nakhoda-region", region)
        .header("x-nakhoda-shield", "active")
        .header("sec-websocket-accept", accept);
    if let Some(protocol) = protocol {
        response = response.header("sec-websocket-protocol", protocol.as_bytes());
    }
    response.body(empty_body()).unwrap()
}

pub fn empty_body() -> BoxBody<Bytes, io::Error> {
    Empty::<Bytes>::new()
        .map_err(|never| match never {})
        .boxed()
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_websocket_challenge() {
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn websocket_config_supports_regular_voice_chunks() {
        let cfg = socket_config();
        assert!(cfg.max_frame_size.unwrap() >= 64 * 1024);
        assert!(cfg.max_message_size.unwrap() >= cfg.max_frame_size.unwrap());
        assert!(cfg.max_write_buffer_size > cfg.write_buffer_size);
    }
}
