package security

import (
	"crypto/hmac"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/hex"
	"fmt"
	"strconv"
	"sync"
	"time"
)

// Event represents a security violation observed at a regional Rust edge PoP.
type Event struct {
	Timestamp time.Time `json:"timestamp"`
	NodeID    string    `json:"node_id"`
	Region    string    `json:"region"`
	ClientIP  string    `json:"client_ip"`
	Kind      string    `json:"kind"`
	Path      string    `json:"path"`
	Detail    string    `json:"detail"`
}

// LogEntry records an authenticated control-plane operational event.
type LogEntry struct {
	Timestamp time.Time `json:"timestamp"`
	Level     string    `json:"level"`
	Source    string    `json:"source"`
	Message   string    `json:"message"`
}

// Guard manages mesh HMAC verification, separate admin/worker identities, logs, and global IP quarantine.
type Guard struct {
	mu        sync.RWMutex
	seen      map[[32]byte]time.Time
	lastPrune time.Time

	adminHash  [32]byte
	workerHash [32]byte
	events     []Event
	logs       []LogEntry

	bannedUntil map[string]time.Time

	banDuration time.Duration
	policyVer   uint64
	totalBlocks uint64
}

// NewGuard creates a mesh security guard with distinct secrets for mesh, admin, and worker route reads.
func NewGuard(adminSecret, workerSecret string, banDuration time.Duration) *Guard {
	return &Guard{
		seen:       make(map[[32]byte]time.Time),
		adminHash:  sha256.Sum256([]byte(adminSecret)),
		workerHash: sha256.Sum256([]byte(workerSecret)),
		events:     make([]Event, 0, 200),
		logs:       make([]LogEntry, 0, 300),

		bannedUntil: make(map[string]time.Time),

		banDuration: banDuration,
		policyVer:   1,
	}
}

// VerifyAdminToken performs constant-time verification against the admin secret hash.
func (g *Guard) VerifyAdminToken(token string) bool {
	if token == "" {
		return false
	}
	h := sha256.Sum256([]byte(token))
	return subtle.ConstantTimeCompare(h[:], g.adminHash[:]) == 1
}

// VerifyWorkerToken checks the dedicated worker snapshot/route secret.
func (g *Guard) VerifyWorkerToken(token string) bool {
	if token == "" {
		return false
	}
	h := sha256.Sum256([]byte(token))
	return subtle.ConstantTimeCompare(h[:], g.workerHash[:]) == 1 || subtle.ConstantTimeCompare(h[:], g.adminHash[:]) == 1
}

// VerifyNodeSignature authenticates one node, one endpoint and one body. It rejects replays.
func (g *Guard) VerifyNodeSignature(secret, node, path, timestamp, sigHex string, body []byte) bool {
	if secret == "" || node == "" || len(sigHex) != 64 {
		return false
	}
	ns, err := strconv.ParseInt(timestamp, 10, 64)
	if err != nil || strconv.FormatInt(ns, 10) != timestamp {
		return false
	}
	now, signedAt := time.Now(), time.Unix(0, ns)
	if signedAt.Before(now.Add(-30*time.Second)) || signedAt.After(now.Add(10*time.Second)) {
		return false
	}
	mac := hmac.New(sha256.New, []byte(secret))
	fmt.Fprintf(mac, "v2\n%s\n%s\n%s\n", node, path, timestamp)
	mac.Write(body)
	got, err := hex.DecodeString(sigHex)
	if err != nil || !hmac.Equal(mac.Sum(nil), got) {
		return false
	}

	var key [32]byte
	copy(key[:], got)
	g.mu.Lock()
	defer g.mu.Unlock()
	if now.Sub(g.lastPrune) >= time.Second {
		for k, until := range g.seen {
			if !until.After(now) {
				delete(g.seen, k)
			}
		}
		g.lastPrune = now
	}
	if _, exists := g.seen[key]; exists || len(g.seen) >= 32768 {
		return false
	}
	g.seen[key] = signedAt.Add(30 * time.Second)
	return true
}

// AppendLog appends an operational log line to the in-memory ring buffer.
func (g *Guard) AppendLog(level, source, message string) {
	g.mu.Lock()
	defer g.mu.Unlock()
	g.logs = append(g.logs, LogEntry{
		Timestamp: time.Now().UTC(),
		Level:     level,
		Source:    source,
		Message:   message,
	})
	if len(g.logs) > 300 {
		g.logs = g.logs[len(g.logs)-300:]
	}
}

// RecentLogs returns up to limit recent log entries.
func (g *Guard) RecentLogs(limit int) []LogEntry {
	g.mu.RLock()
	defer g.mu.RUnlock()
	if limit <= 0 || limit > len(g.logs) {
		limit = len(g.logs)
	}
	start := len(g.logs) - limit
	out := make([]LogEntry, limit)
	copy(out, g.logs[start:])
	return out
}

// BanIP manually quarantines an IP across the mesh.
func (g *Guard) BanIP(ip string, duration time.Duration) {
	if ip == "" {
		return
	}
	g.mu.Lock()
	defer g.mu.Unlock()
	if duration <= 0 {
		duration = g.banDuration
	}
	g.bannedUntil[ip] = time.Now().UTC().Add(duration)
	g.policyVer++
	g.logs = append(g.logs, LogEntry{
		Timestamp: time.Now().UTC(),
		Level:     "WARN",
		Source:    "nakhoda-security",
		Message:   fmt.Sprintf("Admin quarantined IP %s for %s", ip, duration),
	})
}

// UnbanIP removes an IP from mesh quarantine.
func (g *Guard) UnbanIP(ip string) {
	g.mu.Lock()
	defer g.mu.Unlock()
	delete(g.bannedUntil, ip)
	g.policyVer++
}

// RecordEvent records a security event without allowing a reporter to change global bans.
func (g *Guard) RecordEvent(ev Event) {
	g.mu.Lock()
	defer g.mu.Unlock()

	now := time.Now().UTC()
	if ev.Timestamp.IsZero() {
		ev.Timestamp = now
	}
	g.totalBlocks++
	g.events = append(g.events, ev)
	if len(g.events) > 200 {
		g.events = g.events[len(g.events)-200:]
	}
	g.logs = append(g.logs, LogEntry{
		Timestamp: now,
		Level:     "WARN",
		Source:    ev.NodeID,
		Message:   fmt.Sprintf("%s from %s on %s (%s)", ev.Kind, ev.ClientIP, ev.Path, ev.Detail),
	})
	if len(g.logs) > 300 {
		g.logs = g.logs[len(g.logs)-300:]
	}

}

// BannedIPs returns active global quarantine IPs and current policy version.
func (g *Guard) BannedIPs() ([]string, uint64) {
	g.mu.Lock()
	defer g.mu.Unlock()
	now := time.Now().UTC()
	out := make([]string, 0, len(g.bannedUntil))
	for ip, until := range g.bannedUntil {
		if now.After(until) {
			delete(g.bannedUntil, ip)
			continue
		}
		out = append(out, ip)
	}
	return out, g.policyVer
}

// Snapshot returns recent security events, active quarantine IPs, and total blocks.
func (g *Guard) Snapshot() (recent []Event, activeBans []string, totalBlocks uint64, policyVer uint64) {
	g.mu.Lock()
	defer g.mu.Unlock()
	now := time.Now().UTC()
	activeBans = make([]string, 0, len(g.bannedUntil))
	for ip, until := range g.bannedUntil {
		if now.After(until) {
			delete(g.bannedUntil, ip)
			continue
		}
		activeBans = append(activeBans, ip)
	}
	start := 0
	if len(g.events) > 50 {
		start = len(g.events) - 50
	}
	recent = make([]Event, len(g.events[start:]))
	copy(recent, g.events[start:])
	return recent, activeBans, g.totalBlocks, g.policyVer
}
