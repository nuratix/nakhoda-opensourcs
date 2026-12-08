package router

import (
	"testing"

	"github.com/nuratix/nakhoda-opensourcs/control/internal/registry"
)

func TestSelectRouteLowestLoadFirstThenNearest(t *testing.T) {
	nodes := []registry.NodeSnapshot{
		{
			ID: "nakhoda-ap-south-1", Region: "ap-south-1",
			Lat: 19.0760, Lon: 72.8777, LoadScore: 0.42, Healthy: true, UpstreamHealthy: true, CircuitState: "closed",
		},
		{
			ID: "nakhoda-eu-west-1", Region: "eu-west-1",
			Lat: 53.3498, Lon: -6.2603, LoadScore: 0.08, Healthy: true, UpstreamHealthy: true, CircuitState: "closed",
		},
		{
			ID: "nakhoda-us-east-1", Region: "us-east-1",
			Lat: 39.0438, Lon: -77.4874, LoadScore: 0.09, Healthy: true, UpstreamHealthy: true, CircuitState: "closed",
		},
	}

	dec := SelectRoute(nodes, 19.0760, 72.8777, true, 0.015, nil)
	if dec.Primary == nil || dec.Primary.ID != "nakhoda-eu-west-1" {
		t.Fatalf("expected nakhoda-eu-west-1, got %+v", dec.Primary)
	}

	nodes[0].LoadScore = 0.08
	dec2 := SelectRoute(nodes, 19.0760, 72.8777, true, 0.015, nil)
	if dec2.Primary == nil || dec2.Primary.ID != "nakhoda-ap-south-1" {
		t.Fatalf("expected nearest node nakhoda-ap-south-1 on load tie, got %+v", dec2.Primary)
	}

	nodes[0].Cordoned = true
	dec3 := SelectRoute(nodes, 19.0760, 72.8777, true, 0.015, nil)
	if dec3.Primary == nil || dec3.Primary.ID == "nakhoda-ap-south-1" {
		t.Fatalf("cordoned node must not be selected")
	}
}

func TestSelectRouteTransitivityAcrossThreePoPs(t *testing.T) {
	// Input permutations where pairwise tie-band comparison used to break transitivity:
	// A=0.10 (far), B=0.11 (near), C=0.12 (mid). With tie band 0.015 around minLoad=0.10,
	// Tier 1 = {A, B} sorted by distance -> B first, then A; Tier 2 = {C} sorted by load.
	makeNodes := func(order ...int) []registry.NodeSnapshot {
		base := []registry.NodeSnapshot{
			{ID: "A-far", Region: "us-east-1", Lat: 39.0438, Lon: -77.4874, LoadScore: 0.10, Healthy: true, CircuitState: "closed"},
			{ID: "B-near", Region: "ap-south-1", Lat: 19.0760, Lon: 72.8777, LoadScore: 0.11, Healthy: true, CircuitState: "closed"},
			{ID: "C-mid", Region: "eu-west-1", Lat: 53.3498, Lon: -6.2603, LoadScore: 0.12, Healthy: true, CircuitState: "closed"},
		}
		out := make([]registry.NodeSnapshot, 0, len(order))
		for _, idx := range order {
			out = append(out, base[idx])
		}
		return out
	}

	for _, perm := range [][]int{{0, 1, 2}, {2, 1, 0}, {1, 2, 0}, {2, 0, 1}} {
		dec := SelectRoute(makeNodes(perm...), 19.0760, 72.8777, true, 0.015, nil)
		if len(dec.FailoverChain) != 3 {
			t.Fatalf("expected 3 candidates")
		}
		if dec.FailoverChain[0].ID != "B-near" || dec.FailoverChain[1].ID != "A-far" || dec.FailoverChain[2].ID != "C-mid" {
			t.Fatalf("permutation %v produced inconsistent order: %v", perm, dec.FailoverChain)
		}
	}
}

func TestSelectRouteNoHealthyNodesReturnsNilPrimary(t *testing.T) {
	nodes := []registry.NodeSnapshot{
		{ID: "n1", Healthy: false, CircuitState: "open"},
	}
	dec := SelectRoute(nodes, 0, 0, false, 0.015, nil)
	if dec.Primary != nil || len(dec.FailoverChain) != 0 {
		t.Fatalf("expected nil primary and empty chain when no nodes healthy")
	}
}
