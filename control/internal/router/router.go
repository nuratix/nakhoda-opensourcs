package router

import (
	"math"
	"sort"

	"github.com/nuratix/nakhoda-opensourcs/control/internal/geo"
	"github.com/nuratix/nakhoda-opensourcs/control/internal/registry"
)

// Candidate represents a scored regional PoP in routing priority order.
type Candidate struct {
	ID             string  `json:"id"`
	Region         string  `json:"region"`
	PublicEndpoint string  `json:"public_endpoint"`
	MeshEndpoint   string  `json:"mesh_endpoint"`
	TunnelHost     string  `json:"tunnel_host"`
	Lat            float64 `json:"lat"`
	Lon            float64 `json:"lon"`
	LoadScore      float64 `json:"load_score"`
	CPUPercent     float64 `json:"cpu_percent"`
	MemPercent     float64 `json:"mem_percent"`
	ActiveConns    int64   `json:"active_conns"`
	ActiveWS       int64   `json:"active_ws"`
	DistanceKm     float64 `json:"distance_km"`
	UpstreamRTTMs  float64 `json:"upstream_rtt_ms"`
}

// Decision is the control-plane route selection result.
type Decision struct {
	Algorithm     string      `json:"algorithm"`
	LoadTieBand   float64     `json:"load_tie_band"`
	HasClientGeo  bool        `json:"has_client_geo"`
	ClientLat     float64     `json:"client_lat"`
	ClientLon     float64     `json:"client_lon"`
	Primary       *Candidate  `json:"primary"`
	FailoverChain []Candidate `json:"failover_chain"`
}

// SelectRoute chooses the optimal regional PoP with a transitive total order:
// 1. Partition healthy nodes into Tier 1 (within loadTieBand of minimum load) and Tier 2 (all others).
// 2. Sort Tier 1 strictly by nearest distance to user first (then lowest load, lowest RTT, ID).
// 3. Sort Tier 2 strictly by lowest load first (then nearest distance, lowest RTT, ID).
func SelectRoute(nodes []registry.NodeSnapshot, clientLat, clientLon float64, hasClientGeo bool, loadTieBand float64, exclude map[string]bool) Decision {
	eligible := make([]Candidate, 0, len(nodes))
	minLoad := math.Inf(1)

	for _, n := range nodes {
		if !n.Healthy || n.Cordoned || n.CircuitState == "open" {
			continue
		}
		if exclude != nil && exclude[n.ID] {
			continue
		}
		dist := 0.0
		if hasClientGeo {
			dist = math.Round(geo.DistanceKm(clientLat, clientLon, n.Lat, n.Lon)*10) / 10
		}
		if n.LoadScore < minLoad {
			minLoad = n.LoadScore
		}
		eligible = append(eligible, Candidate{
			ID:             n.ID,
			Region:         n.Region,
			PublicEndpoint: n.PublicEndpoint,
			MeshEndpoint:   n.MeshEndpoint,
			TunnelHost:     n.TunnelHost,
			Lat:            n.Lat,
			Lon:            n.Lon,
			LoadScore:      n.LoadScore,
			CPUPercent:     n.CPUPercent,
			MemPercent:     n.MemPercent,
			ActiveConns:    n.ActiveConns,
			ActiveWS:       n.ActiveWS,
			DistanceKm:     dist,
			UpstreamRTTMs:  n.UpstreamRTTMs,
		})
	}

	var tier1, tier2 []Candidate
	threshold := minLoad + loadTieBand
	for _, c := range eligible {
		if c.LoadScore <= threshold+1e-9 {
			tier1 = append(tier1, c)
		} else {
			tier2 = append(tier2, c)
		}
	}

	sort.SliceStable(tier1, func(i, j int) bool {
		a, b := tier1[i], tier1[j]
		if hasClientGeo && math.Abs(a.DistanceKm-b.DistanceKm) > 1.0 {
			return a.DistanceKm < b.DistanceKm
		}
		if math.Abs(a.LoadScore-b.LoadScore) > 1e-6 {
			return a.LoadScore < b.LoadScore
		}
		if math.Abs(a.UpstreamRTTMs-b.UpstreamRTTMs) > 0.5 {
			return a.UpstreamRTTMs < b.UpstreamRTTMs
		}
		return a.ID < b.ID
	})

	sort.SliceStable(tier2, func(i, j int) bool {
		a, b := tier2[i], tier2[j]
		if math.Abs(a.LoadScore-b.LoadScore) > 1e-6 {
			return a.LoadScore < b.LoadScore
		}
		if hasClientGeo && math.Abs(a.DistanceKm-b.DistanceKm) > 1.0 {
			return a.DistanceKm < b.DistanceKm
		}
		if math.Abs(a.UpstreamRTTMs-b.UpstreamRTTMs) > 0.5 {
			return a.UpstreamRTTMs < b.UpstreamRTTMs
		}
		return a.ID < b.ID
	})

	candidates := append(tier1, tier2...)
	dec := Decision{
		Algorithm:     "nakhoda-two-tier-load-band-geo-v2",
		LoadTieBand:   loadTieBand,
		HasClientGeo:  hasClientGeo,
		ClientLat:     clientLat,
		ClientLon:     clientLon,
		FailoverChain: candidates,
	}
	if len(candidates) > 0 {
		first := candidates[0]
		dec.Primary = &first
	}
	return dec
}
