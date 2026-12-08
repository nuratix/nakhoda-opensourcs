use crate::config::Config;
use crate::security::{SecurityEngine, Verdict};
use crate::telemetry::Telemetry;
use crate::ws;
use bytes::Bytes;
use futures_util::TryStreamExt;
use http_body_util::{combinators::BoxBody, BodyDataStream, BodyExt, Full, Limited, StreamBody};
use hyper::body::{Body, Frame, Incoming};
use hyper::header::{HeaderName, HeaderValue};
use hyper::{Request, Response, StatusCode};
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub struct EdgeState {
    pub cfg: Config,
    pub client: reqwest::Client,
    pub security: Arc<SecurityEngine>,
    pub telemetry: Arc<Telemetry>,
    pub conn_limiter: Arc<Semaphore>,
}

/// RAII body wrapper that keeps active_conns (and active_sse for SSE streams) incremented until body finishes/drops.
pub struct TrackedBody {
    inner: BoxBody<Bytes, io::Error>,
    telemetry: Arc<Telemetry>,
    is_sse: bool,
    _permit: Option<OwnedSemaphorePermit>,
}

impl TrackedBody {
    fn wrap(
        inner: BoxBody<Bytes, io::Error>,
        telemetry: Arc<Telemetry>,
        is_sse: bool,
        permit: OwnedSemaphorePermit,
    ) -> BoxBody<Bytes, io::Error> {
        telemetry.active_conns.fetch_add(1, Ordering::Relaxed);
        if is_sse {
            telemetry.active_sse.fetch_add(1, Ordering::Relaxed);
        }
        TrackedBody {
            inner,
            telemetry,
            is_sse,
            _permit: Some(permit),
        }
        .boxed()
    }
}

impl Drop for TrackedBody {
    fn drop(&mut self) {
        if self.is_sse {
            self.telemetry.active_sse.fetch_sub(1, Ordering::Relaxed);
        }
        self.telemetry.active_conns.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Body for TrackedBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        Pin::new(&mut self.inner).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        self.inner.size_hint()
    }
}

pub async fn handle_request(
    req: Request<Incoming>,
    peer_addr: SocketAddr,
    state: Arc<EdgeState>,
) -> Result<Response<BoxBody<Bytes, io::Error>>, hyper::Error> {
    let Ok(permit) = Arc::clone(&state.conn_limiter).try_acquire_owned() else {
        return Ok(json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({
                "network": "Nakhoda",
                "error": "Edge connection capacity reached"
            }),
            &state.cfg,
        ));
    };

    let started = Instant::now();
    let res = dispatch(req, peer_addr, &state, permit).await;
    let rtt_ms = started.elapsed().as_secs_f64() * 1000.0;
    let failed = res.status().is_server_error();
    state.telemetry.record_request(failed, rtt_ms);
    Ok(res)
}

async fn dispatch(
    req: Request<Incoming>,
    peer_addr: SocketAddr,
    state: &Arc<EdgeState>,
    permit: OwnedSemaphorePermit,
) -> Response<BoxBody<Bytes, io::Error>> {
    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/")
        .to_string();
    let path = req.uri().path().to_string();
    let method_str = req.method().as_str().to_string();
    let client_ip = state.security.client_ip(req.headers(), peer_addr.ip());

    if let Verdict::Reject {
        status,
        kind,
        reason,
    } = state
        .security
        .inspect(&method_str, &path_and_query, req.headers(), &client_ip)
    {
        return json_response(
            StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN),
            serde_json::json!({
                "network": "Nakhoda",
                "node_id": state.cfg.node_id,
                "region": state.cfg.region,
                "blocked": true,
                "kind": kind,
                "error": reason
            }),
            &state.cfg,
        );
    }

    if path == "/_nakhoda/healthz" || path == "/_nakhoda/readyz" {
        let upstream_ok = state.telemetry.upstream_healthy.load(Ordering::Relaxed);
        let ready = if path == "/_nakhoda/readyz" {
            upstream_ok && !state.cfg.upstream_url.is_empty()
        } else {
            !state.cfg.require_upstream || upstream_ok
        };
        let status = if ready {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        };
        return json_response(
            status,
            serde_json::json!({
                "status": if ready { "online" } else { "degraded" },
                "network": "Nakhoda",
                "node_id": state.cfg.node_id,
                "region": state.cfg.region
            }),
            &state.cfg,
        );
    }

    if path == "/_nakhoda/whoami" {
        let colo = req
            .headers()
            .get("cf-ray")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split('-').nth(1))
            .unwrap_or("direct");
        let country = req
            .headers()
            .get("cf-ipcountry")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("ZZ");
        return json_response(
            StatusCode::OK,
            serde_json::json!({
                "network": "Nakhoda",
                "node_id": state.cfg.node_id,
                "region": state.cfg.region,
                "cf_colo": colo,
                "cf_country": country,
                "shield": "active"
            }),
            &state.cfg,
        );
    }

    if path == "/_nakhoda/sse" {
        let node_id = state.cfg.node_id.clone();
        let region = state.cfg.region.clone();
        let stream = futures_util::stream::unfold(0u64, move |seq| {
            let node_id = node_id.clone();
            let region = region.clone();
            async move {
                if seq >= 5 {
                    return None;
                }
                if seq > 0 {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                let line = format!(
                    "data: {}\n\n",
                    serde_json::json!({
                        "network": "Nakhoda",
                        "node_id": node_id,
                        "region": region,
                        "seq": seq
                    })
                );
                Some((
                    Ok::<Frame<Bytes>, io::Error>(Frame::data(Bytes::from(line))),
                    seq + 1,
                ))
            }
        });
        let tracked = TrackedBody::wrap(
            StreamBody::new(stream).boxed(),
            Arc::clone(&state.telemetry),
            true,
            permit,
        );
        return Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .header("cache-control", "no-cache")
            .header("x-nakhoda-pop", &state.cfg.node_id)
            .header("x-nakhoda-region", &state.cfg.region)
            .header("x-nakhoda-shield", "active")
            .body(tracked)
            .unwrap();
    }

    if path == "/_nakhoda/ws" && ws::is_websocket_upgrade(&req) {
        return ws::handle_echo_ws(
            req,
            state.cfg.node_id.clone(),
            state.cfg.region.clone(),
            Arc::clone(&state.telemetry),
            permit,
        );
    }

    // Fail closed with 503 if no upstream app is configured (never return fake 200 JSON)
    if state.cfg.upstream_url.is_empty() {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({
                "network": "Nakhoda",
                "node_id": state.cfg.node_id,
                "region": state.cfg.region,
                "error": "No upstream application configured on this PoP"
            }),
            &state.cfg,
        );
    }

    if ws::is_websocket_upgrade(&req) {
        return ws::proxy_ws(
            req,
            &state.cfg.upstream_url,
            &path_and_query,
            state.cfg.node_id.clone(),
            state.cfg.region.clone(),
            Arc::clone(&state.telemetry),
            permit,
        )
        .await;
    }

    // Reject oversized request bodies upfront when Content-Length is present
    if let Some(cl) = req
        .headers()
        .get(hyper::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<usize>().ok())
    {
        if cl > state.cfg.max_body_bytes {
            return json_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                serde_json::json!({
                    "network": "Nakhoda",
                    "error": "Request body exceeds Nakhoda size limit"
                }),
                &state.cfg,
            );
        }
    }

    forward_http(req, &state.cfg.upstream_url, &path_and_query, state, permit).await
}

async fn forward_http(
    req: Request<Incoming>,
    base_url: &str,
    path_and_query: &str,
    state: &Arc<EdgeState>,
    permit: OwnedSemaphorePermit,
) -> Response<BoxBody<Bytes, io::Error>> {
    let method = reqwest::Method::from_bytes(req.method().as_str().as_bytes())
        .unwrap_or(reqwest::Method::GET);
    let orig_headers = req.headers().clone();

    // Forward client bodies exactly once; regional retries belong to the Worker.
    let has_body = !req.body().is_end_stream();

    let req_body = if has_body {
        let limited = Limited::new(req.into_body(), state.cfg.max_body_bytes);
        let stream = BodyDataStream::new(limited).map_err(|err| {
            io::Error::new(io::ErrorKind::InvalidData, format!("body stream error: {}", err))
        });
        Some(reqwest::Body::wrap_stream(stream))
    } else {
        drop(req);
        None
    };

    if let Some(resp) = send_once(
        &state.client,
        method.clone(),
        base_url,
        path_and_query,
        &orig_headers,
        req_body,
        &state.cfg,
    )
    .await
    {
        let (parts, inner) = resp.into_parts();
        let is_sse = parts.headers.get(hyper::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.contains("text/event-stream"));
        let tracked = TrackedBody::wrap(inner, Arc::clone(&state.telemetry), is_sse, permit);
        return Response::from_parts(parts, tracked);
    }

    json_response(
        StatusCode::BAD_GATEWAY,
        serde_json::json!({
            "network": "Nakhoda",
            "node_id": state.cfg.node_id,
            "error": "Upstream request failed on Nakhoda Edge"
        }),
        &state.cfg,
    )
}

#[allow(clippy::too_many_arguments)]
async fn send_once(
    client: &reqwest::Client,
    method: reqwest::Method,
    base_url: &str,
    path_and_query: &str,
    orig_headers: &hyper::HeaderMap,
    body: Option<reqwest::Body>,
    cfg: &Config,
) -> Option<Response<BoxBody<Bytes, io::Error>>> {
    let target = format!("{}{}", base_url.trim_end_matches('/'), path_and_query);
    let mut builder = client.request(method, &target);
    for (k, v) in orig_headers.iter() {
        let name = k.as_str();
        if name.starts_with("x-nakhoda-") || matches!(
            name,
            "host" | "connection" | "transfer-encoding" | "x-nakhoda-cf-secret"
        ) {
            continue;
        }
        if let Ok(val) = v.to_str() {
            builder = builder.header(name, val);
        }
    }
    if let Some(b) = body {
        builder = builder.body(b);
    }
    // Bound the wait for upstream headers without timing out the streaming body.
    let resp = tokio::time::timeout(Duration::from_secs(60), builder.send())
        .await.ok()?.ok()?;
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut out = Response::builder().status(status);
    for (k, v) in resp.headers().iter() {
        let name = k.as_str();
        if matches!(name, "transfer-encoding" | "connection") {
            continue;
        }
        if let (Ok(hk), Ok(hv)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_bytes(v.as_bytes()),
        ) {
            out = out.header(hk, hv);
        }
    }
    out = out
        .header("x-nakhoda-pop", &cfg.node_id)
        .header("x-nakhoda-region", &cfg.region)
        .header("x-nakhoda-shield", "active");

    let stream = resp
        .bytes_stream()
        .map_ok(Frame::data)
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e));
    let boxed = StreamBody::new(stream).boxed();
    out.body(boxed).ok()
}

fn json_response(
    status: StatusCode,
    value: serde_json::Value,
    cfg: &Config,
) -> Response<BoxBody<Bytes, io::Error>> {
    let bytes = Bytes::from(serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec()));
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .header("cache-control", "no-store")
        .header("x-nakhoda-pop", &cfg.node_id)
        .header("x-nakhoda-region", &cfg.region)
        .header("x-nakhoda-shield", "active")
        .header("x-content-type-options", "nosniff")
        .body(
            Full::new(bytes)
                .map_err(|never| match never {})
                .boxed(),
        )
        .unwrap()
}
