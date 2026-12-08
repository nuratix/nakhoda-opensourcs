use std::env;

#[derive(Clone)]
pub struct Config {
    pub env: String,
    pub node_id: String,
    pub region: String,
    pub listen_addr: String,
    pub control_url: String,
    pub upstream_url: String,
    pub upstream_health_path: String,
    pub require_upstream: bool,
    pub public_endpoint: String,
    pub tunnel_host: String,
    pub health_url: String,
    pub mesh_secret: String,
    pub cf_edge_secret: String,
    pub enforce_cf_secret: bool,
    pub lat: f64,
    pub lon: f64,
    pub max_conns: usize,
    pub max_body_bytes: usize,
    pub rate_limit_rps: f64,
    pub rate_limit_burst: f64,
    pub heartbeat_interval_ms: u64,
}

impl Config {
    pub fn from_env() -> Self {
        let env = env_or("NAKHODA_ENV", "production").to_ascii_lowercase();
        let region = env_or("NAKHODA_REGION", "us-east-1");
        let (default_lat, default_lon) = match region.as_str() {
            "us-east-1" => (39.0438, -77.4874),
            "eu-west-1" => (53.3498, -6.2603),
            "ap-south-1" => (19.0760, 72.8777),
            _ => (39.0438, -77.4874),
        };
        let node_id = env_or("NAKHODA_NODE_ID", &format!("nakhoda-{}", region));
        let public_endpoint = env_or("NAKHODA_PUBLIC_ENDPOINT", "");
        let tunnel_host = env_or("NAKHODA_TUNNEL_HOST", "");
        let default_health = if !tunnel_host.is_empty() {
            format!("https://{}/_nakhoda/healthz", tunnel_host)
        } else {
            String::new()
        };
        let health_url = env_or("NAKHODA_HEALTH_URL", &default_health);

        let mut mesh_secret = env::var("NAKHODA_NODE_SECRET").unwrap_or_default();
        let mut cf_edge_secret = env::var("NAKHODA_CF_SECRET").unwrap_or_default();

        if env == "dev" {
            if mesh_secret.is_empty() {
                mesh_secret = "dev-nakhoda-node-secret-local-only".to_string();
            }
            if cf_edge_secret.is_empty() {
                cf_edge_secret = "dev-nakhoda-cf-secret-local-only".to_string();
            }
        } else {
            validate_secret("NAKHODA_NODE_SECRET", &mesh_secret, &env);
            validate_secret("NAKHODA_CF_SECRET", &cf_edge_secret, &env);
            if mesh_secret == cf_edge_secret {
                panic!("fatal: NAKHODA_NODE_SECRET and NAKHODA_CF_SECRET must be distinct");
            }
        }

        let enforce_cf_secret = if env == "dev" {
            env_or("NAKHODA_ENFORCE_CF_SECRET", "true") == "true"
        } else {
            true
        };

        let control_url = env_or("NAKHODA_CONTROL_URL", "http://127.0.0.1:9090");
        let listen_addr = env_or("NAKHODA_LISTEN_ADDR", "127.0.0.1:8443");
        if env != "dev" {
            let parsed = reqwest::Url::parse(&control_url).expect("valid control URL");
            assert!(parsed.scheme() == "https" || (parsed.scheme() == "http"
                && matches!(parsed.host_str(), Some("127.0.0.1") | Some("[::1]"))),
                "remote control URL must use HTTPS");
            let bind: std::net::SocketAddr = listen_addr.parse().expect("valid edge bind");
            assert!(bind.ip().is_loopback(), "edge must bind to loopback behind its tunnel");
        }

        Self {
            env,
            node_id,
            region,
            listen_addr,
            control_url: control_url
                .trim_end_matches('/')
                .to_string(),
            upstream_url: env_or("NAKHODA_UPSTREAM_URL", "")
                .trim_end_matches('/')
                .to_string(),
            upstream_health_path: env_or("NAKHODA_UPSTREAM_HEALTH_PATH", "/api/health"),
            require_upstream: env_or("NAKHODA_REQUIRE_UPSTREAM", "true") == "true",
            public_endpoint,
            tunnel_host,
            health_url,
            mesh_secret,
            cf_edge_secret,
            enforce_cf_secret,
            lat: env_f64("NAKHODA_LAT", default_lat),
            lon: env_f64("NAKHODA_LON", default_lon),
            max_conns: env_i64("NAKHODA_MAX_CONNS", 1000).max(16) as usize,
            max_body_bytes: env_i64("NAKHODA_MAX_BODY_BYTES", 10 * 1024 * 1024).max(1024) as usize,
            rate_limit_rps: env_f64("NAKHODA_RATE_LIMIT_RPS", 40.0),
            rate_limit_burst: env_f64("NAKHODA_RATE_LIMIT_BURST", 80.0),
            heartbeat_interval_ms: env_i64("NAKHODA_HEARTBEAT_MS", 2000).max(500) as u64,
        }
    }
}

fn validate_secret(name: &str, val: &str, env_name: &str) {
    if val.len() < 16 || val.starts_with("dev-") || val.contains("change-me") {
        panic!(
            "fatal: {} is missing, insecure, or too short for {} mode",
            name, env_name
        );
    }
}

fn env_or(key: &str, default: &str) -> String {
    env::var(key)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn env_f64(key: &str, default: f64) -> f64 {
    env::var(key)
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(default)
}

fn env_i64(key: &str, default: i64) -> i64 {
    env::var(key)
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(default)
}
