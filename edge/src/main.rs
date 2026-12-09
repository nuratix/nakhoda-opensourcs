mod banner;
mod config;
mod proxy;
mod security;
mod telemetry;
mod ws;

use config::Config;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use proxy::{handle_request, EdgeState};
use security::SecurityEngine;
use std::io::IsTerminal;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use telemetry::Telemetry;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tracing::{error, info};

#[tokio::main]
async fn main() {
    let mut args = std::env::args_os().skip(1);
    let banner_image = match args.next().as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("--banner") => Some(false),
        Some("--banner-image") => Some(true),
        _ => None,
    };
    if let Some(image) = banner_image.filter(|_| args.next().is_none()) {
        let stdout = std::io::stdout();
        if let Err(err) = banner::preview(image, stdout.is_terminal(), &mut stdout.lock()) {
            if err.kind() != std::io::ErrorKind::BrokenPipe {
                eprintln!("Nakhoda Edge: could not write banner: {err}");
                std::process::exit(1);
            }
        }
        return;
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "nakhoda_edge=info".into()),
        )
        .init();

    let cfg = Config::from_env();
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(32)
        .build()
        .expect("reqwest client");

    let security = SecurityEngine::new(cfg.clone(), client.clone());
    let telemetry = Telemetry::new(cfg.require_upstream, !cfg.upstream_url.is_empty());
    telemetry.spawn_upstream_prober(cfg.clone(), client.clone());
    telemetry.spawn_reporter(cfg.clone(), Arc::clone(&security), client.clone());

    let state = Arc::new(EdgeState {
        conn_limiter: Arc::new(Semaphore::new(cfg.max_conns)),
        cfg: cfg.clone(),
        client,
        security,
        telemetry,
    });

    let addr: SocketAddr = cfg
        .listen_addr
        .parse()
        .expect("valid NAKHODA_LISTEN_ADDR");
    let listener = TcpListener::bind(addr).await.expect("bind listener");
    banner::show_startup_image();
    info!(
        product = banner::PRODUCT,
        version = env!("CARGO_PKG_VERSION"),
        docs = banner::DOCS,
        node_id = %cfg.node_id,
        region = %cfg.region,
        env = %cfg.env,
        listen = %cfg.listen_addr,
        "nakhoda-edge data plane online"
    );

    // Request permits do not cover idle or incomplete connections.
    let socket_slots = Arc::new(Semaphore::new(cfg.max_conns));
    loop {
        let slot = Arc::clone(&socket_slots).acquire_owned().await.expect("socket limiter open");
        let (stream, peer_addr) = match listener.accept().await {
            Ok(v) => v,
            Err(err) => {
                error!(error = %err, "accept failed");
                drop(slot);
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            let _socket_slot = slot;
            let io = TokioIo::new(stream);
            let svc = service_fn(move |req| handle_request(req, peer_addr, Arc::clone(&state)));
            let mut builder = Builder::new(TokioExecutor::new());
            builder.http1()
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(10))
                .max_headers(96)
                .max_buf_size(32 * 1024);
            builder.http2()
                .timer(TokioTimer::new())
                .max_concurrent_streams(32)
                .max_header_list_size(32 * 1024)
                .keep_alive_interval(Some(Duration::from_secs(30)))
                .keep_alive_timeout(Duration::from_secs(10));
            if let Err(err) = builder.serve_connection_with_upgrades(io, svc)
                .await
            {
                let msg = err.to_string();
                if !msg.contains("connection closed") && !msg.contains("reset by peer") {
                    tracing::debug!(error = %msg, "connection ended");
                }
            }
        });
    }
}
