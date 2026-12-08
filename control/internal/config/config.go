package config

import (
	"encoding/json"
	"log"
	"os"
	"regexp"
	"strconv"
	"strings"
	"time"
)

// Config holds runtime settings for nakhoda-control.
type NodeConfig struct {
	Secret     string `json:"secret"`
	TunnelHost string `json:"tunnel_host"`
	Region     string `json:"region"`
}

type Config struct {
	Env               string
	ListenAddr        string
	Nodes             map[string]NodeConfig
	AdminSecret       string
	WorkerRouteSecret string
	Region            string
	HeartbeatTTL      time.Duration
	ProbeInterval     time.Duration
	LoadTieBand       float64

	BanDuration time.Duration
}

// Load reads configuration from environment variables and fails closed on missing secrets in non-dev mode.
func Load() Config {
	env := strings.ToLower(envOr("NAKHODA_ENV", "production"))
	cfg := Config{
		Env:               env,
		ListenAddr:        envOr("NAKHODA_CONTROL_ADDR", "127.0.0.1:9090"),
		Nodes:             make(map[string]NodeConfig),
		AdminSecret:       os.Getenv("NAKHODA_ADMIN_SECRET"),
		WorkerRouteSecret: os.Getenv("NAKHODA_WORKER_ROUTE_SECRET"),
		Region:            envOr("NAKHODA_REGION", "us-east-1"),
		HeartbeatTTL:      time.Duration(envInt("NAKHODA_HEARTBEAT_TTL_SEC", 15)) * time.Second,
		ProbeInterval:     time.Duration(envInt("NAKHODA_PROBE_INTERVAL_SEC", 5)) * time.Second,
		LoadTieBand:       envFloat("NAKHODA_LOAD_TIE_BAND", 0.015),

		BanDuration: time.Duration(envInt("NAKHODA_BAN_DURATION_SEC", 600)) * time.Second,
	}

	raw := os.Getenv("NAKHODA_NODES_JSON")
	if env == "dev" && raw == "" {
		raw = `{"nakhoda-us-east-1":{"secret":"dev-nakhoda-node-secret-local-only","tunnel_host":"","region":"us-east-1"}}`
	}
	if json.Unmarshal([]byte(raw), &cfg.Nodes) != nil || len(cfg.Nodes) == 0 || len(cfg.Nodes) > 100 {
		log.Fatal("fatal: configure 1–100 trusted nodes in NAKHODA_NODES_JSON")
	}
	if env == "dev" {
		if cfg.AdminSecret == "" {
			cfg.AdminSecret = "dev-nakhoda-admin-secret-local-only"
		}
		if cfg.WorkerRouteSecret == "" {
			cfg.WorkerRouteSecret = "dev-nakhoda-worker-secret-local-only"
		}
	} else {
		validateSecret("NAKHODA_ADMIN_SECRET", cfg.AdminSecret)
		validateSecret("NAKHODA_WORKER_ROUTE_SECRET", cfg.WorkerRouteSecret)
	}
	if cfg.WorkerRouteSecret == cfg.AdminSecret {
		log.Fatal("fatal: admin and Worker credentials must be distinct")
	}
	nodeID := regexp.MustCompile(`^[a-z0-9][a-z0-9-]{0,62}$`)
	hostname := regexp.MustCompile(`^[a-z0-9-]+(\.[a-z0-9-]+)+$`)
	seen := map[string]bool{cfg.AdminSecret: true, cfg.WorkerRouteSecret: true}
	for id, node := range cfg.Nodes {
		if !nodeID.MatchString(id) || !nodeID.MatchString(node.Region) ||
			(!hostname.MatchString(node.TunnelHost) && !(env == "dev" && node.TunnelHost == "")) {
			log.Fatal("fatal: invalid trusted node ID, region, or tunnel hostname")
		}
		if env != "dev" {
			validateSecret("node credential", node.Secret)
		}
		if node.Secret == "" || seen[node.Secret] {
			log.Fatal("fatal: node credentials must be distinct")
		}
		seen[node.Secret] = true
	}
	return cfg
}

func validateSecret(name, val string) {
	if len(val) < 16 || strings.HasPrefix(val, "dev-") || strings.Contains(val, "change-me") {
		log.Fatalf("fatal: %s is missing, insecure, or too short for %s mode", name, os.Getenv("NAKHODA_ENV"))
	}
}

func envOr(key, fallback string) string {
	if v := os.Getenv(key); v != "" {
		return v
	}
	return fallback
}

func envInt(key string, fallback int) int {
	if v := os.Getenv(key); v != "" {
		if n, err := strconv.Atoi(v); err == nil && n > 0 {
			return n
		}
	}
	return fallback
}

func envFloat(key string, fallback float64) float64 {
	if v := os.Getenv(key); v != "" {
		if f, err := strconv.ParseFloat(v, 64); err == nil && f >= 0 {
			return f
		}
	}
	return fallback
}
