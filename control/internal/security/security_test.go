package security

import (
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"strconv"
	"testing"
	"time"
)

func TestFreshAuthenticatedHeartbeats(t *testing.T) {
	guard := NewGuard("admin-fixture", "worker-fixture", time.Minute)
	for _, node := range []string{"local-west", "local-east"} {
		secret := node + "-fixture-key"
		path := "/v1/heartbeat"
		body := []byte("{}")
		ts := strconv.FormatInt(time.Now().UnixNano(), 10)
		signer := hmac.New(sha256.New, []byte(secret))
		fmt.Fprintf(signer, "v2\n%s\n%s\n%s\n", node, path, ts)
		signer.Write(body)
		if !guard.VerifyNodeSignature(secret, node, path, ts, hex.EncodeToString(signer.Sum(nil)), body) {
			t.Fatalf("fresh signed heartbeat rejected for %s", node)
		}
	}
}
