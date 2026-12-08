package server

import (
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/netip"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/gorilla/websocket"
	"github.com/nuratix/nakhoda-opensourcs/control/internal/config"
	"github.com/nuratix/nakhoda-opensourcs/control/internal/geo"
	"github.com/nuratix/nakhoda-opensourcs/control/internal/registry"
	"github.com/nuratix/nakhoda-opensourcs/control/internal/router"
	"github.com/nuratix/nakhoda-opensourcs/control/internal/security"
)

// Server serves the authenticated Nakhoda control plane APIs (no public dashboard).
type Server struct {
	cfg      config.Config
	reg      *registry.Registry
	guard    *security.Guard
	upgrader websocket.Upgrader
	wsMu     sync.Mutex
	wsPeers  map[*websocket.Conn]struct{}
}

// New constructs a configured Nakhoda control server.
func New(cfg config.Config, reg *registry.Registry, guard *security.Guard) *Server {
	guard.AppendLog("INFO", "nakhoda-control", fmt.Sprintf("Control plane initialized in %s (%s)", cfg.Region, cfg.Env))
	return &Server{
		cfg:   cfg,
		reg:   reg,
		guard: guard,
		upgrader: websocket.Upgrader{
			CheckOrigin: func(r *http.Request) bool { return r.Header.Get("Origin") == "" },
		},
		wsPeers: make(map[*websocket.Conn]struct{}),
	}
}

// Handler returns the HTTP router for nakhoda-control. All ops/telemetry/route endpoints require auth.
func (s *Server) Handler() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("GET /healthz", s.handleHealth)

	// Worker route/snapshot reads require dedicated WorkerRouteSecret (or AdminSecret)
	mux.HandleFunc("GET /v1/snapshots", s.requireWorker(s.handleSnapshots))
	mux.HandleFunc("GET /v1/route", s.requireWorker(s.handleRoute))

	// Node-to-control mesh mutations require per-node HMAC signatures
	mux.HandleFunc("POST /v1/heartbeat", s.handleHeartbeat)
	mux.HandleFunc("POST /v1/security/events", s.handleSecurityEvent)

	// Admin ops & telemetry reads/mutations require AdminSecret (no public dashboard)
	mux.HandleFunc("GET /v1/nodes", s.requireAdmin(s.handleNodes))
	mux.HandleFunc("GET /v1/logs", s.requireAdmin(s.handleLogs))
	mux.HandleFunc("GET /metrics", s.requireAdmin(s.handleMetrics))
	mux.HandleFunc("GET /v1/ws/telemetry", s.requireAdmin(s.handleTelemetryWS))
	mux.HandleFunc("POST /v1/nodes/{id}/cordon", s.requireAdmin(s.handleCordon(true)))
	mux.HandleFunc("POST /v1/nodes/{id}/uncordon", s.requireAdmin(s.handleCordon(false)))
	mux.HandleFunc("POST /v1/security/ban", s.requireAdmin(s.handleBan(true)))
	mux.HandleFunc("POST /v1/security/unban", s.requireAdmin(s.handleBan(false)))

	mux.HandleFunc("/", func(w http.ResponseWriter, r *http.Request) {
		writeJSON(w, http.StatusNotFound, map[string]string{"error": "not found"})
	})
	return mux
}

func extractBearer(r *http.Request, headerName string) string {
	if v := strings.TrimSpace(r.Header.Get(headerName)); v != "" {
		return v
	}
	auth := r.Header.Get("Authorization")
	if strings.HasPrefix(auth, "Bearer ") {
		return strings.TrimSpace(strings.TrimPrefix(auth, "Bearer "))
	}
	return ""
}

func (s *Server) requireAdmin(next http.HandlerFunc) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		tok := extractBearer(r, "X-Nakhoda-Admin-Token")
		if !s.guard.VerifyAdminToken(tok) {
			s.guard.AppendLog("WARN", "auth", fmt.Sprintf("Rejected unauthorized admin request to %s from %s", r.URL.Path, r.RemoteAddr))
			writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "admin authentication required"})
			return
		}
		next(w, r)
	}
}

func (s *Server) requireWorker(next http.HandlerFunc) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		tok := extractBearer(r, "X-Nakhoda-Worker-Secret")
		if tok == "" {
			tok = extractBearer(r, "X-Nakhoda-Admin-Token")
		}
		if !s.guard.VerifyWorkerToken(tok) {
			writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "worker authentication required"})
			return
		}
		next(w, r)
	}
}

func (s *Server) handleHealth(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, map[string]any{
		"status":  "online",
		"service": "nakhoda-control",
	})
}

func (s *Server) snapshotPayload() map[string]any {
	events, bans, blocks, policyVer := s.guard.Snapshot()
	return map[string]any{
		"service":       "nakhoda-control",
		"timestamp":     time.Now().UTC(),
		"load_tie_band": s.cfg.LoadTieBand,
		"nodes":         s.reg.ListAll(),
		"security": map[string]any{
			"total_blocks":   blocks,
			"policy_version": policyVer,
			"active_bans":    bans,
			"recent_events":  events,
		},
	}
}

func (s *Server) handleNodes(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, s.snapshotPayload())
}

func (s *Server) handleLogs(w http.ResponseWriter, r *http.Request) {
	limit := 120
	if raw := r.URL.Query().Get("limit"); raw != "" {
		if n, err := strconv.Atoi(raw); err == nil && n > 0 && n <= 300 {
			limit = n
		}
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"logs": s.guard.RecentLogs(limit),
	})
}

func (s *Server) handleSnapshots(w http.ResponseWriter, r *http.Request) {
	healthy := s.reg.ListHealthy()
	type compactNode struct {
		ID            string  `json:"id"`
		Region        string  `json:"region"`
		TunnelHost    string  `json:"tunnel_host"`
		Lat           float64 `json:"lat"`
		Lon           float64 `json:"lon"`
		LoadScore     float64 `json:"load_score"`
		UpstreamRTTMs float64 `json:"upstream_rtt_ms"`
	}
	out := make([]compactNode, 0, len(healthy))
	for _, n := range healthy {
		out = append(out, compactNode{
			ID:            n.ID,
			Region:        n.Region,
			TunnelHost:    n.TunnelHost,
			Lat:           n.Lat,
			Lon:           n.Lon,
			LoadScore:     n.LoadScore,
			UpstreamRTTMs: n.UpstreamRTTMs,
		})
	}
	if len(out) == 0 {
		writeJSON(w, http.StatusServiceUnavailable, map[string]any{
			"healthy":       false,
			"load_tie_band": s.cfg.LoadTieBand,
			"nodes":         out,
			"error":         "no healthy regional PoPs available",
		})
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"healthy":       true,
		"load_tie_band": s.cfg.LoadTieBand,
		"generated_at":  time.Now().UTC(),
		"nodes":         out,
	})
}

func (s *Server) handleRoute(w http.ResponseWriter, r *http.Request) {
	q := r.URL.Query()
	latStr := q.Get("lat")
	lonStr := q.Get("lon")
	if latStr == "" {
		latStr = r.Header.Get("CF-IPLatitude")
	}
	if lonStr == "" {
		lonStr = r.Header.Get("CF-IPLongitude")
	}
	var lat, lon float64
	hasGeo := false
	if latStr != "" && lonStr != "" {
		la, err1 := strconv.ParseFloat(latStr, 64)
		lo, err2 := strconv.ParseFloat(lonStr, 64)
		if err1 == nil && err2 == nil {
			lat, lon, hasGeo = la, lo, true
		}
	}
	if !hasGeo {
		country := q.Get("country")
		if country == "" {
			country = r.Header.Get("CF-IPCountry")
		}
		if c, ok := geo.ForCountry(country); ok {
			lat, lon, hasGeo = c.Lat, c.Lon, true
		}
	}
	var exclude map[string]bool
	if ex := q.Get("exclude"); ex != "" {
		exclude = make(map[string]bool)
		for _, id := range strings.Split(ex, ",") {
			if trimmed := strings.TrimSpace(id); trimmed != "" {
				exclude[trimmed] = true
			}
		}
	}

	dec := router.SelectRoute(s.reg.ListAll(), lat, lon, hasGeo, s.cfg.LoadTieBand, exclude)
	if dec.Primary == nil {
		writeJSON(w, http.StatusServiceUnavailable, dec)
		return
	}
	writeJSON(w, http.StatusOK, dec)
}

func (s *Server) readAuthenticatedBody(w http.ResponseWriter, r *http.Request) ([]byte, string, bool) {
	id := r.Header.Get("X-Nakhoda-Node-Id")
	node, known := s.cfg.Nodes[id]
	if !known {
		writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "unknown node"})
		return nil, "", false
	}
	body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, 32<<10))
	if err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid body"})
		return nil, "", false
	}
	if !s.guard.VerifyNodeSignature(node.Secret, id, r.URL.Path, r.Header.Get("X-Nakhoda-Timestamp"), r.Header.Get("X-Nakhoda-Signature"), body) {
		writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "unauthorized node signature"})
		return nil, "", false
	}
	return body, id, true
}

func (s *Server) handleHeartbeat(w http.ResponseWriter, r *http.Request) {
	body, id, ok := s.readAuthenticatedBody(w, r)
	if !ok {
		return
	}
	var payload registry.HeartbeatPayload
	if err := json.Unmarshal(body, &payload); err != nil || payload.ID != id {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid heartbeat payload"})
		return
	}
	trusted := s.cfg.Nodes[id]
	payload.Region, payload.TunnelHost = trusted.Region, trusted.TunnelHost
	payload.Lat, payload.Lon = 0, 0
	payload.MeshEndpoint, payload.PublicEndpoint, payload.HealthURL = "", "", ""
	if trusted.TunnelHost != "" {
		payload.PublicEndpoint = "https://" + trusted.TunnelHost
		payload.HealthURL = payload.PublicEndpoint + "/_nakhoda/readyz"
	}
	snap := s.reg.UpsertHeartbeat(payload)
	bans, policyVer := s.guard.BannedIPs()
	writeJSON(w, http.StatusOK, map[string]any{
		"accepted":       true,
		"node":           snap,
		"banned_ips":     bans,
		"policy_version": policyVer,
	})
}

func (s *Server) handleSecurityEvent(w http.ResponseWriter, r *http.Request) {
	body, id, ok := s.readAuthenticatedBody(w, r)
	if !ok {
		return
	}
	var ev security.Event
	if err := json.Unmarshal(body, &ev); err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid security event"})
		return
	}
	ip, err := netip.ParseAddr(ev.ClientIP)
	if err != nil || ip.Zone() != "" {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "valid client IP required"})
		return
	}
	ev.NodeID, ev.Region, ev.ClientIP = id, s.cfg.Nodes[id].Region, ip.Unmap().String()
	s.guard.RecordEvent(ev)
	bans, ver := s.guard.BannedIPs()
	writeJSON(w, http.StatusAccepted, map[string]any{
		"recorded":       true,
		"banned_ips":     bans,
		"policy_version": ver,
	})
}

func (s *Server) handleCordon(cordon bool) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		id := r.PathValue("id")
		snap, found := s.reg.SetCordoned(id, cordon)
		if !found {
			writeJSON(w, http.StatusNotFound, map[string]string{"error": "node not found"})
			return
		}
		action := "cordoned"
		if !cordon {
			action = "uncordoned"
		}
		s.guard.AppendLog("INFO", "nakhoda-control", fmt.Sprintf("Admin %s node %s", action, id))
		writeJSON(w, http.StatusOK, snap)
	}
}

func (s *Server) handleBan(ban bool) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		var body struct {
			IP              string `json:"ip"`
			DurationSeconds int    `json:"duration_seconds"`
		}
		if err := json.NewDecoder(io.LimitReader(r.Body, 4096)).Decode(&body); err != nil || strings.TrimSpace(body.IP) == "" {
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": "ip is required"})
			return
		}
		addr, err := netip.ParseAddr(strings.TrimSpace(body.IP))
		if err != nil || addr.Zone() != "" || body.DurationSeconds < 0 || body.DurationSeconds > 86400 {
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid IP or duration"})
			return
		}
		ip := addr.Unmap().String()
		if ban {
			s.guard.BanIP(ip, time.Duration(body.DurationSeconds)*time.Second)
		} else {
			s.guard.UnbanIP(ip)
		}
		bans, ver := s.guard.BannedIPs()
		writeJSON(w, http.StatusOK, map[string]any{"banned_ips": bans, "policy_version": ver})
	}
}

func (s *Server) handleMetrics(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Content-Type", "text/plain; version=0.0.4; charset=utf-8")
	nodes := s.reg.ListAll()
	_, bans, blocks, _ := s.guard.Snapshot()
	var b strings.Builder
	b.WriteString("# TYPE nakhoda_node_healthy gauge\n")
	b.WriteString("# TYPE nakhoda_node_load_score gauge\n")
	b.WriteString("# TYPE nakhoda_node_cpu_percent gauge\n")
	b.WriteString("# TYPE nakhoda_node_mem_percent gauge\n")
	b.WriteString("# TYPE nakhoda_node_active_conns gauge\n")
	b.WriteString("# TYPE nakhoda_node_active_ws gauge\n")
	b.WriteString("# TYPE nakhoda_node_active_sse gauge\n")
	for _, n := range nodes {
		h := 0
		if n.Healthy {
			h = 1
		}
		labels := fmt.Sprintf(`id=%q,region=%q`, n.ID, n.Region)
		fmt.Fprintf(&b, "nakhoda_node_healthy{%s} %d\n", labels, h)
		fmt.Fprintf(&b, "nakhoda_node_load_score{%s} %.4f\n", labels, n.LoadScore)
		fmt.Fprintf(&b, "nakhoda_node_cpu_percent{%s} %.2f\n", labels, n.CPUPercent)
		fmt.Fprintf(&b, "nakhoda_node_mem_percent{%s} %.2f\n", labels, n.MemPercent)
		fmt.Fprintf(&b, "nakhoda_node_active_conns{%s} %d\n", labels, n.ActiveConns)
		fmt.Fprintf(&b, "nakhoda_node_active_ws{%s} %d\n", labels, n.ActiveWS)
		fmt.Fprintf(&b, "nakhoda_node_active_sse{%s} %d\n", labels, n.ActiveSSE)
	}
	fmt.Fprintf(&b, "nakhoda_security_blocks_total %d\n", blocks)
	fmt.Fprintf(&b, "nakhoda_security_quarantined_ips %d\n", len(bans))
	_, _ = w.Write([]byte(b.String()))
}

func (s *Server) handleTelemetryWS(w http.ResponseWriter, r *http.Request) {
	conn, err := s.upgrader.Upgrade(w, r, nil)
	if err != nil {
		return
	}
	defer func() {
		s.wsMu.Lock()
		delete(s.wsPeers, conn)
		s.wsMu.Unlock()
		_ = conn.Close()
	}()
	s.wsMu.Lock()
	s.wsPeers[conn] = struct{}{}
	s.wsMu.Unlock()

	ticker := time.NewTicker(1500 * time.Millisecond)
	defer ticker.Stop()
	_ = conn.WriteJSON(s.snapshotPayload())
	for {
		select {
		case <-r.Context().Done():
			return
		case <-ticker.C:
			_ = conn.SetWriteDeadline(time.Now().Add(3 * time.Second))
			if err := conn.WriteJSON(s.snapshotPayload()); err != nil {
				return
			}
		}
	}
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}
