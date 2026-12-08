# Nakhoda

Nakhoda is a self-hosted **multi-region reverse proxy and routing control
plane**. It sends requests to healthy regions based on current load and
distance, and can fail over safe reads when a region is unavailable.

- **Cloudflare Worker:** public entry point, short-lived routing snapshots,
  explicit destination allowlist, and failover for bodyless GET, HEAD, and
  OPTIONS. It does not retry writes.
- **Rust edge:** regional HTTP, SSE, and WebSocket forwarding with request,
  connection, and stream limits.
- **Go control plane:** authenticated per-node heartbeats, upstream health
  probes, and separate operator and Worker credentials.

Nakhoda uses Cloudflare as the ingress layer; it does not replace Cloudflare,
provide a managed global network, or automatically deploy PoPs.

## Status

**Technical preview.** Test on staging before putting critical traffic on it.
The controller is designed for one active instance; bans and replay tracking
are in memory. No production topology, deployment credentials, or admin UI
are shipped in this repository.

## Try it

Follow the [local quickstart](docs/quickstart.md) to run the controller and
one Rust edge against a local demo service. No Cloudflare account is needed for
that demo. The [deployment guide](docs/security-rollout.md) documents Worker
bindings and staged setup.

## Contribute

See [CONTRIBUTING.md](CONTRIBUTING.md). Use Issues for specific changes and
Discussions for questions and design ideas. Report suspected vulnerabilities
privately as described in [SECURITY.md](SECURITY.md).

Released under the [MIT License](LICENSE).
