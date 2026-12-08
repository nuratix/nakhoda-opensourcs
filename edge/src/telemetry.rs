use crate::config::Config;
use crate::security::SecurityEngine;
use serde::{Deserialize, Serialize};
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Serialize)]
struct HeartbeatPayload<'a> {
    id: &'a str,
    region: &'a str,
    public_endpoint: &'a str,
    tunnel_host: &'a str,
    health_url: &'a str,
    lat: f64,
    lon: f64,
    cpu_percent: f64,
    mem_percent: f64,
    active_conns: i64,
    max_conns: i64,
    active_ws: i64,
    active_sse: i64,
    upstream_rtt_ms: f64,
    upstream_healthy: bool,
    error_rate: f64,
    waf_blocks: u64,
    rate_limits: u64,
    version: &'a str,
    uptime_seconds: u64,
}

#[derive(Deserialize)]
struct HeartbeatResponse {
    #[serde(default)]
    banned_ips: Vec<String>,
}

pub struct Telemetry {
    pub active_conns: AtomicI64,
    pub active_ws: AtomicI64,
    pub active_sse: AtomicI64,
    pub upstream_healthy: AtomicBool,
    pub total_requests: AtomicU64,
    pub failed_requests: AtomicU64,
    pub upstream_rtt_x100: AtomicU64,
    pub cpu_x100: AtomicU64,
    pub mem_x100: AtomicU64,
    pub started: Instant,
}

impl Telemetry {
    pub fn new(require_upstream: bool, has_upstream: bool) -> Arc<Self> {
        Arc::new(Self {
            active_conns: AtomicI64::new(0),
            active_ws: AtomicI64::new(0),
            active_sse: AtomicI64::new(0),
            upstream_healthy: AtomicBool::new(if require_upstream { false } else { has_upstream }),
            total_requests: AtomicU64::new(0),
            failed_requests: AtomicU64::new(0),
            upstream_rtt_x100: AtomicU64::new(0),
            cpu_x100: AtomicU64::new(0),
            mem_x100: AtomicU64::new(0),
            started: Instant::now(),
        })
    }

    pub fn record_request(&self, failed: bool, rtt_ms: f64) {
        self.total_requests.fetch_add(1, Ordering::Relaxed);
        if failed {
            self.failed_requests.fetch_add(1, Ordering::Relaxed);
        }
        let val = (rtt_ms.max(0.0) * 100.0) as u64;
        self.upstream_rtt_x100.store(val, Ordering::Relaxed);
    }

    pub fn spawn_upstream_prober(self: &Arc<Self>, cfg: Config, client: reqwest::Client) {
        let tel = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                if cfg.upstream_url.is_empty() {
                    tel.upstream_healthy.store(!cfg.require_upstream, Ordering::Relaxed);
                } else {
                    let probe_url = format!(
                        "{}{}",
                        cfg.upstream_url,
                        if cfg.upstream_health_path.starts_with('/') {
                            cfg.upstream_health_path.clone()
                        } else {
                            format!("/{}", cfg.upstream_health_path)
                        }
                    );
                    let ok = match client
                        .get(&probe_url)
                        .timeout(Duration::from_secs(3))
                        .send()
                        .await
                    {
                        Ok(resp) => resp.status().is_success(),
                        Err(_) => false,
                    };
                    tel.upstream_healthy.store(ok, Ordering::Relaxed);
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });
    }

    pub fn spawn_reporter(
        self: &Arc<Self>,
        cfg: Config,
        security: Arc<SecurityEngine>,
        client: reqwest::Client,
    ) {
        let tel = Arc::clone(self);
        tokio::spawn(async move {
            let mut prev_cpu = read_proc_cpu();
            let interval = Duration::from_millis(cfg.heartbeat_interval_ms);
            loop {
                tokio::time::sleep(interval).await;
                let curr_cpu = read_proc_cpu();
                let cpu_pct = match (prev_cpu, curr_cpu) {
                    (Some((t1, i1)), Some((t2, i2))) if t2 > t1 => {
                        let dt = (t2 - t1) as f64;
                        let di = (i2.saturating_sub(i1)) as f64;
                        ((dt - di) / dt * 100.0).clamp(0.0, 100.0)
                    }
                    _ => 0.0,
                };
                prev_cpu = curr_cpu;
                let mem_pct = read_proc_mem_percent();
                tel.cpu_x100.store((cpu_pct * 100.0) as u64, Ordering::Relaxed);
                tel.mem_x100.store((mem_pct * 100.0) as u64, Ordering::Relaxed);

                let total = tel.total_requests.load(Ordering::Relaxed);
                let failed = tel.failed_requests.load(Ordering::Relaxed);
                let err_rate = if total > 0 {
                    failed as f64 / total as f64
                } else {
                    0.0
                };

                let payload = HeartbeatPayload {
                    id: &cfg.node_id,
                    region: &cfg.region,
                    public_endpoint: &cfg.public_endpoint,
                    tunnel_host: &cfg.tunnel_host,
                    health_url: &cfg.health_url,
                    lat: cfg.lat,
                    lon: cfg.lon,
                    cpu_percent: (cpu_pct * 100.0).round() / 100.0,
                    mem_percent: (mem_pct * 100.0).round() / 100.0,
                    active_conns: tel.active_conns.load(Ordering::Relaxed),
                    max_conns: cfg.max_conns as i64,
                    active_ws: tel.active_ws.load(Ordering::Relaxed),
                    active_sse: tel.active_sse.load(Ordering::Relaxed),
                    upstream_rtt_ms: tel.upstream_rtt_x100.load(Ordering::Relaxed) as f64 / 100.0,
                    upstream_healthy: tel.upstream_healthy.load(Ordering::Relaxed),
                    error_rate: err_rate,
                    waf_blocks: security.waf_blocks.load(Ordering::Relaxed),
                    rate_limits: security.rate_limits.load(Ordering::Relaxed),
                    version: env!("CARGO_PKG_VERSION"),
                    uptime_seconds: tel.started.elapsed().as_secs(),
                };

                let Ok(body) = serde_json::to_vec(&payload) else {
                    continue;
                };
                let (ts, sig) = security.sign_payload("/v1/heartbeat", &body);
                let url = format!("{}/v1/heartbeat", cfg.control_url);
                match client
                    .post(&url)
                    .header("content-type", "application/json")
                    .header("x-nakhoda-node-id", &cfg.node_id)
                    .header("x-nakhoda-timestamp", ts)
                    .timeout(Duration::from_secs(3))
                    .header("x-nakhoda-signature", sig)
                    .body(body)
                    .send()
                    .await
                {
                    Ok(resp) if resp.status().is_success() => {
                        if let Ok(hb) = resp.json::<HeartbeatResponse>().await {
                            security.update_banned_ips(hb.banned_ips);
                        }
                    }
                    Ok(resp) => {
                        tracing::warn!(status = %resp.status(), "heartbeat rejected");
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "heartbeat failed");
                    }
                }
            }
        });
    }
}

fn read_proc_cpu() -> Option<(u64, u64)> {
    let text = fs::read_to_string("/proc/stat").ok()?;
    let line = text.lines().next()?;
    let mut parts = line.split_whitespace();
    if parts.next()? != "cpu" {
        return None;
    }
    let vals: Vec<u64> = parts.filter_map(|s| s.parse::<u64>().ok()).collect();
    if vals.len() < 4 {
        return None;
    }
    let idle = vals[3] + vals.get(4).copied().unwrap_or(0);
    let total: u64 = vals.iter().sum();
    Some((total, idle))
}

fn read_proc_mem_percent() -> f64 {
    let Ok(text) = fs::read_to_string("/proc/meminfo") else {
        return 0.0;
    };
    let mut total_kb = 0.0f64;
    let mut avail_kb = 0.0f64;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
        }
    }
    if total_kb <= 0.0 {
        return 0.0;
    }
    ((total_kb - avail_kb) / total_kb * 100.0).clamp(0.0, 100.0)
}
