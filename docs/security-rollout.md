# Secure staging setup

Use separately provisioned test infrastructure and a different set of secrets
from production. Bind control and Rust edge listeners to loopback behind their
HTTPS tunnels. Don't open regional edge ports on the public Internet.

## Configure

- **Go control:** configure **NAKHODA_NODES_JSON** as an object keyed by node ID.
  Each value has **region**, **tunnel_host** (an exact DNS name), and a unique
  strong **secret**. Set separate **NAKHODA_ADMIN_SECRET** and
  **NAKHODA_WORKER_ROUTE_SECRET** values. Do not commit the populated JSON.
- **Rust edge:** use the registered **NAKHODA_NODE_ID**, **NAKHODA_REGION**, and
  **NAKHODA_NODE_SECRET**. Set **NAKHODA_CONTROL_URL**, **NAKHODA_UPSTREAM_URL**,
  **NAKHODA_UPSTREAM_HEALTH_PATH**, and **NAKHODA_CF_SECRET**. Use HTTPS for
  remote hops. The worker-to-edge secret is not a node or admin credential.
- **Cloudflare Worker:** set **CONTROL_ORIGIN** to a bare HTTPS origin and
  **POP_HOST_ALLOWLIST** to the comma-separated exact tunnel hostnames. Set
  **WORKER_ROUTE_SECRET** to match the controller's Worker credential and
  **CF_EDGE_SECRET** to match the Rust edges. Store both as secret bindings.

## Validate before switching traffic

Verify readiness in each region and use normal staging requests to validate
read failover, write handling, long responses, SSE reconnects, and supported
WebSocket subprotocols. Exercise controller restart and record what policy state
is lost. Keep administrative endpoints private; the public Worker is not an
admin console. Configure least-privilege credentials, monitoring, health
alerts, and a rollback before exposing any service to users.
