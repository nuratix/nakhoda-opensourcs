package registry

import (
	"context"
	"net/http"
	"sort"
	"sync"
	"time"

	"github.com/nuratix/nakhoda-opensourcs/control/internal/geo"
)

// HeartbeatPayload is sent periodically by each nakhoda-edge Rust PoP.
type HeartbeatPayload struct {
	ID              string  `json:"id"`
	Region          string  `json:"region"`
	PublicEndpoint  string  `json:"public_endpoint"`
	MeshEndpoint    string  `json:"mesh_endpoint"`
	TunnelHost      string  `json:"tunnel_host"`
	HealthURL       string  `json:"health_url"`
	Lat             float64 `json:"lat"`
	Lon             float64 `json:"lon"`
	CPUPercent      float64 `json:"cpu_percent"`
	MemPercent      float64 `json:"mem_percent"`
	ActiveConns     int64   `json:"active_conns"`
	MaxConns        int64   `json:"max_conns"`
	ActiveWS        int64   `json:"active_ws"`
	ActiveSSE       int64   `json:"active_sse"`
	UpstreamRTTMs   float64 `json:"upstream_rtt_ms"`
	UpstreamHealthy bool    `json:"upstream_healthy"`
	ErrorRate       float64 `json:"error_rate"`
	WAFBlocks       uint64  `json:"waf_blocks"`
	RateLimits      uint64  `json:"rate_limits"`
	Version         string  `json:"version"`
	UptimeSeconds   uint64  `json:"uptime_seconds"`
}

// NodeSnapshot is the control-plane view of a regional Nakhoda PoP.
type NodeSnapshot struct {
	ID              string    `json:"id"`
	Region          string    `json:"region"`
	PublicEndpoint  string    `json:"public_endpoint"`
	MeshEndpoint    string    `json:"mesh_endpoint"`
	TunnelHost      string    `json:"tunnel_host"`
	HealthURL       string    `json:"health_url"`
	Lat             float64   `json:"lat"`
	Lon             float64   `json:"lon"`
	CPUPercent      float64   `json:"cpu_percent"`
	MemPercent      float64   `json:"mem_percent"`
	ActiveConns     int64     `json:"active_conns"`
	MaxConns        int64     `json:"max_conns"`
	ActiveWS        int64     `json:"active_ws"`
	ActiveSSE       int64     `json:"active_sse"`
	UpstreamRTTMs   float64   `json:"upstream_rtt_ms"`
	UpstreamHealthy bool      `json:"upstream_healthy"`
	ErrorRate       float64   `json:"error_rate"`
	WAFBlocks       uint64    `json:"waf_blocks"`
	RateLimits      uint64    `json:"rate_limits"`
	LoadScore       float64   `json:"load_score"`
	Healthy         bool      `json:"healthy"`
	Cordoned        bool      `json:"cordoned"`
	CircuitState    string    `json:"circuit_state"`
	ProbeFailures   int       `json:"probe_failures"`
	ProbeLatencyMs  float64   `json:"probe_latency_ms"`
	LastHeartbeat   time.Time `json:"last_heartbeat"`
	LastProbe       time.Time `json:"last_probe"`
	Version         string    `json:"version"`
	UptimeSeconds   uint64    `json:"uptime_seconds"`
}

// Registry maintains live node health, telemetry, and circuit breakers.
type Registry struct {
	mu           sync.RWMutex
	nodes        map[string]*NodeSnapshot
	heartbeatTTL time.Duration
	client       *http.Client
}

// New creates an empty PoP registry.
func New(heartbeatTTL time.Duration) *Registry {
	return &Registry{
		nodes:        make(map[string]*NodeSnapshot),
		heartbeatTTL: heartbeatTTL,
		client: &http.Client{Timeout: 3 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error {
			return http.ErrUseLastResponse
		}},
	}
}

// ComputeLoadScore computes normalized [0.0..1.0+] load using CPU, RAM, connections, and error rate.
func ComputeLoadScore(cpuPct, memPct float64, activeConns, maxConns int64, errorRate float64) float64 {
	if maxConns <= 0 {
		maxConns = 1000
	}
	connRatio := float64(activeConns) / float64(maxConns)
	if connRatio > 1.0 {
		connRatio = 1.0
	}
	if connRatio < 0 {
		connRatio = 0
	}
	errPenalty := errorRate * 10.0
	if errPenalty > 1.0 {
		errPenalty = 1.0
	}
	score := 0.45*clamp01(cpuPct/100.0) + 0.30*clamp01(memPct/100.0) + 0.25*connRatio + 0.15*errPenalty
	return float64(int(score*10000+0.5)) / 10000.0
}

func clamp01(v float64) float64 {
	if v < 0 {
		return 0
	}
	if v > 1 {
		return 1
	}
	return v
}

// UpsertHeartbeat updates or inserts a node snapshot from a PoP heartbeat.
func (r *Registry) UpsertHeartbeat(p HeartbeatPayload) NodeSnapshot {
	r.mu.Lock()
	defer r.mu.Unlock()

	now := time.Now().UTC()
	existing, exists := r.nodes[p.ID]
	if !exists {
		existing = &NodeSnapshot{
			ID:           p.ID,
			CircuitState: "closed",
		}
		r.nodes[p.ID] = existing
	}

	lat, lon := p.Lat, p.Lon
	if lat == 0 && lon == 0 {
		if c, ok := geo.ForRegion(p.Region); ok {
			lat, lon = c.Lat, c.Lon
		}
	}
	maxConns := p.MaxConns
	if maxConns <= 0 {
		maxConns = 1000
	}

	existing.Region = p.Region
	existing.PublicEndpoint = p.PublicEndpoint
	existing.MeshEndpoint = p.MeshEndpoint
	existing.TunnelHost = p.TunnelHost
	existing.HealthURL = p.HealthURL
	existing.Lat = lat
	existing.Lon = lon
	existing.CPUPercent = p.CPUPercent
	existing.MemPercent = p.MemPercent
	existing.ActiveConns = p.ActiveConns
	existing.MaxConns = maxConns
	existing.ActiveWS = p.ActiveWS
	existing.ActiveSSE = p.ActiveSSE
	existing.UpstreamRTTMs = p.UpstreamRTTMs
	existing.UpstreamHealthy = p.UpstreamHealthy
	existing.ErrorRate = p.ErrorRate
	existing.WAFBlocks = p.WAFBlocks
	existing.RateLimits = p.RateLimits
	existing.Version = p.Version
	existing.UptimeSeconds = p.UptimeSeconds
	existing.LastHeartbeat = now
	existing.LoadScore = ComputeLoadScore(p.CPUPercent, p.MemPercent, p.ActiveConns, maxConns, p.ErrorRate)
	if existing.CircuitState == "" {
		existing.CircuitState = "closed"
	}
	existing.Healthy = existing.CircuitState != "open" && !existing.Cordoned && existing.UpstreamHealthy
	return *existing
}

// SetCordoned drains or restores a node by ID.
func (r *Registry) SetCordoned(id string, cordoned bool) (NodeSnapshot, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	n, ok := r.nodes[id]
	if !ok {
		return NodeSnapshot{}, false
	}
	n.Cordoned = cordoned
	n.Healthy = !cordoned && n.CircuitState != "open" && n.UpstreamHealthy && time.Since(n.LastHeartbeat) <= r.heartbeatTTL
	return *n, true
}

// ListAll returns a sorted snapshot of all registered PoPs, updating staleness dynamically.
func (r *Registry) ListAll() []NodeSnapshot {
	r.mu.RLock()
	defer r.mu.RUnlock()
	now := time.Now().UTC()
	out := make([]NodeSnapshot, 0, len(r.nodes))
	for _, n := range r.nodes {
		cp := *n
		stale := now.Sub(cp.LastHeartbeat) > r.heartbeatTTL
		cp.Healthy = !stale && !cp.Cordoned && cp.CircuitState != "open" && cp.UpstreamHealthy
		out = append(out, cp)
	}
	sort.Slice(out, func(i, j int) bool {
		return out[i].ID < out[j].ID
	})
	return out
}

// ListHealthy returns only active, uncordoned, upstream-ready, closed-circuit nodes.
func (r *Registry) ListHealthy() []NodeSnapshot {
	all := r.ListAll()
	out := make([]NodeSnapshot, 0, len(all))
	for _, n := range all {
		if n.Healthy {
			out = append(out, n)
		}
	}
	return out
}

// StartProber runs periodic active HTTP health checks against registered PoPs.
func (r *Registry) StartProber(ctx context.Context, interval time.Duration) {
	ticker := time.NewTicker(interval)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
			r.probeOnce(ctx)
		}
	}
}

func (r *Registry) probeOnce(ctx context.Context) {
	nodes := r.ListAll()
	var wg sync.WaitGroup
	for _, node := range nodes {
		target := node.HealthURL
		if target == "" {
			continue
		}
		wg.Add(1)
		go func(id, url string) {
			defer wg.Done()
			start := time.Now()
			req, err := http.NewRequestWithContext(ctx, http.MethodGet, url, nil)
			if err != nil {
				return
			}
			resp, err := r.client.Do(req)
			latMs := float64(time.Since(start).Microseconds()) / 1000.0
			healthy := false
			if err == nil {
				_ = resp.Body.Close()
				if resp.StatusCode >= 200 && resp.StatusCode < 300 {
					healthy = true
				}
			}
			r.recordProbe(id, healthy, latMs)
		}(node.ID, target)
	}
	wg.Wait()
}

func (r *Registry) recordProbe(id string, ok bool, latencyMs float64) {
	r.mu.Lock()
	defer r.mu.Unlock()
	n, exists := r.nodes[id]
	if !exists {
		return
	}
	n.LastProbe = time.Now().UTC()
	n.ProbeLatencyMs = float64(int(latencyMs*100+0.5)) / 100.0
	if ok {
		n.ProbeFailures = 0
		n.CircuitState = "closed"
		if !n.Cordoned && n.UpstreamHealthy && time.Since(n.LastHeartbeat) <= r.heartbeatTTL {
			n.Healthy = true
		}
		return
	}
	n.ProbeFailures++
	if n.ProbeFailures >= 3 {
		n.CircuitState = "open"
		n.Healthy = false
	}
}
