use crate::config::Config;
use hmac::{Hmac, Mac};
use hyper::HeaderMap;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::Semaphore;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SecurityEvent {
    pub node_id: String,
    pub region: String,
    pub client_ip: String,
    pub kind: String,
    pub path: String,
    pub detail: String,
}

#[derive(Clone, Debug)]
struct Bucket {
    tokens: f64,
    last: Instant,
}

pub struct SecurityEngine {
    cfg: Config,
    buckets: Mutex<(Instant, HashMap<String, Bucket>)>,
    report_slots: Arc<Semaphore>,
    banned_ips: RwLock<HashSet<String>>,
    pub waf_blocks: AtomicU64,
    pub rate_limits: AtomicU64,
    client: reqwest::Client,
}

pub enum Verdict {
    Allow,
    Reject {
        status: u16,
        kind: &'static str,
        reason: &'static str,
    },
}

impl SecurityEngine {
    pub fn new(cfg: Config, client: reqwest::Client) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            buckets: Mutex::new((Instant::now(), HashMap::new())),
            report_slots: Arc::new(Semaphore::new(32)),
            banned_ips: RwLock::new(HashSet::new()),
            waf_blocks: AtomicU64::new(0),
            rate_limits: AtomicU64::new(0),
            client,
        })
    }

    pub fn update_banned_ips(&self, ips: Vec<String>) {
        if let Ok(mut guard) = self.banned_ips.write() {
            guard.clear();
            for ip in ips {
                guard.insert(ip);
            }
        }
    }

    fn worker_authenticated(&self, headers: &HeaderMap) -> bool {
        !self.cfg.cf_edge_secret.is_empty() && headers.get("x-nakhoda-cf-secret")
            .is_some_and(|v| constant_time_eq(v.as_bytes(), self.cfg.cf_edge_secret.as_bytes()))
    }

    pub fn sign_payload(&self, path: &str, body: &[u8]) -> (String, String) {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
            .to_string();
        let mut mac = HmacSha256::new_from_slice(self.cfg.mesh_secret.as_bytes())
            .expect("HMAC accepts any key length");
        mac.update(format!("v2\n{}\n{}\n{}\n", self.cfg.node_id, path, ts).as_bytes());
        mac.update(body);
        let sig = hex::encode(mac.finalize().into_bytes());
        (ts, sig)
    }

    pub fn client_ip(&self, headers: &HeaderMap, peer_ip: IpAddr) -> String {
        if peer_ip.is_loopback() && self.cfg.enforce_cf_secret && self.worker_authenticated(headers) {
            if let Some(ip) = headers.get("x-nakhoda-client-ip")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<IpAddr>().ok()) {
                return ip.to_string();
            }
        }
        peer_ip.to_string()
    }

    pub fn inspect(
        self: &Arc<Self>,
        method: &str,
        path_and_query: &str,
        headers: &HeaderMap,
        client_ip: &str,
    ) -> Verdict {
        let is_internal_health =
            path_and_query == "/_nakhoda/healthz" || path_and_query == "/_nakhoda/readyz";
        if self.cfg.enforce_cf_secret && !is_internal_health && !self.worker_authenticated(headers) {
            self.waf_blocks.fetch_add(1, Ordering::Relaxed);
            return Verdict::Reject {
                status: 403,
                kind: "BAD_EDGE_AUTH",
                reason: "Direct origin access rejected by Nakhoda Shield.",
            };
        }

        if !is_internal_health {
            if let Ok(guard) = self.banned_ips.read() {
                if guard.contains(client_ip) {
                    self.waf_blocks.fetch_add(1, Ordering::Relaxed);
                    return Verdict::Reject {
                        status: 403,
                        kind: "GLOBAL_QUARANTINE",
                        reason: "Client IP is quarantined by Nakhoda Mesh Security.",
                    };
                }
            }
        }

        if path_and_query.len() > 8192 {
            self.waf_blocks.fetch_add(1, Ordering::Relaxed);
            self.report_async(
                client_ip,
                "WAF_URI_LIMIT",
                &path_and_query[..128.min(path_and_query.len())],
                "Oversized URI",
            );
            return Verdict::Reject {
                status: 414,
                kind: "WAF_URI_LIMIT",
                reason: "Request URI exceeds Nakhoda safety limit.",
            };
        }

        let lower = path_and_query.to_ascii_lowercase();
        let blocked_pattern = [
            "../",
            "..%2f",
            "%2e%2e",
            "/.env",
            "/.git",
            "/wp-login.php",
            "/wp-admin",
            "/phpinfo",
            "/etc/passwd",
            "<script",
            "%3cscript",
            "union%20select",
            "union+select",
            "information_schema",
            "benchmark(",
        ]
        .iter()
        .find(|pat| lower.contains(*pat));

        if let Some(pat) = blocked_pattern {
            self.waf_blocks.fetch_add(1, Ordering::Relaxed);
            self.report_async(
                client_ip,
                "WAF_BLOCK",
                path_and_query,
                &format!("Matched L7 signature: {}", pat),
            );
            return Verdict::Reject {
                status: 403,
                kind: "WAF_BLOCK",
                reason: "Request blocked by Nakhoda L7 WAF.",
            };
        }

        if !is_internal_health && !self.allow_rate(client_ip, method) {
            self.rate_limits.fetch_add(1, Ordering::Relaxed);
            self.report_async(client_ip, "RATE_LIMIT", path_and_query, "Token bucket exhausted");
            return Verdict::Reject {
                status: 429,
                kind: "RATE_LIMIT",
                reason: "Rate limit exceeded on Nakhoda Edge.",
            };
        }

        Verdict::Allow
    }

    fn allow_rate(&self, ip: &str, method: &str) -> bool {
        let cost = if method == "POST" || method == "PUT" { 1.5 } else { 1.0 };
        let now = Instant::now();
        let Ok(mut table) = self.buckets.lock() else { return false; };
        if now.duration_since(table.0).as_secs() >= 5 {
            table.1.retain(|_, bucket| now.saturating_duration_since(bucket.last).as_secs() < 60);
            table.0 = now;
        }
        if table.1.len() >= 32_768 && !table.1.contains_key(ip) { return false; }
        let entry = table.1.entry(ip.to_string()).or_insert(Bucket {
            tokens: self.cfg.rate_limit_burst,
            last: now,
        });
        let elapsed = now.saturating_duration_since(entry.last).as_secs_f64();
        entry.tokens =
            (entry.tokens + elapsed * self.cfg.rate_limit_rps).min(self.cfg.rate_limit_burst);
        entry.last = now;
        if entry.tokens >= cost {
            entry.tokens -= cost;
            true
        } else {
            false
        }
    }

    fn report_async(self: &Arc<Self>, client_ip: &str, kind: &str, path: &str, detail: &str) {
        let Ok(permit) = Arc::clone(&self.report_slots).try_acquire_owned() else { return; };
        let engine = Arc::clone(self);
        let ev = SecurityEvent {
            node_id: self.cfg.node_id.clone(),
            region: self.cfg.region.clone(),
            client_ip: client_ip.to_string(),
            kind: kind.to_string(),
            path: path.split('?').next().unwrap_or("").chars().take(180).collect(),
            detail: detail.to_string(),
        };
        tokio::spawn(async move {
            let _permit = permit;
            let Ok(body) = serde_json::to_vec(&ev) else { return };
            let (ts, sig) = engine.sign_payload("/v1/security/events", &body);
            let url = format!("{}/v1/security/events", engine.cfg.control_url);
            let _ = engine
                .client
                .post(url)
                .header("content-type", "application/json")
                .header("x-nakhoda-node-id", &engine.cfg.node_id)
                .header("x-nakhoda-timestamp", ts)
                .timeout(std::time::Duration::from_secs(3))
                .header("x-nakhoda-signature", sig)
                .body(body)
                .send()
                .await;
        });
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
