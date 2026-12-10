<p align="center">
  <img src="assets/branding/nakhoda-cargo-logo.svg" alt="Nakhoda cargo ship logo" width="330">
</p>

# Nakhoda

<p align="center">
  <img src="assets/branding/project-badges.svg" alt="Apache 2.0 license · Go controller · Rust edge · Cloudflare Workers routing · Technical preview" width="362" height="198">
</p>

[Project website](https://www.nuratix.com/nakhoda/)

**A self-hosted, health-aware regional reverse proxy by Nuratix.**

Nakhoda gives an application one public entry point and a pool of regional
backends. A Cloudflare Worker routes requests using a short-lived view of
healthy regions. A Go controller tracks regional edges, and each Rust edge
forwards traffic to its configured application upstream.

**Status: v0.1.0 Technical Preview.** The single-edge local demo works. This is
not a production-readiness claim or a guarantee of multi-region failover.
Treat critical traffic as out of scope until you validate your own staging
deployment and rollback.

## Run a local demo

https://github.com/user-attachments/assets/d041b250-12ec-47da-b941-e0b9f969af7f

Junaid’s terminal walkthrough covers prerequisites, building the Go controller and Rust edge, and verifying a real HTTP 200 from the local proxy. It tests one local edge, not multi-region failover.

Clone this repository and follow the [local quickstart](docs/quickstart.md).
You'll run a demo upstream, the Go controller, and a single Rust edge on
loopback. The final request to `http://127.0.0.1:8443/` should return
`Hello from the Nakhoda demo`. No Cloudflare account or AWS instance is needed.

## How it works

![Routing diagram: a Cloudflare Worker routes to eligible regions while the Go controller supplies routing snapshots.](docs/images/routing-overview.svg)

| Component | What it does |
| --- | --- |
| [Cloudflare Worker](cloudflare/) | Reads routing snapshots, picks from eligible tunnel hosts, and can try another region for eligible bodyless reads. |
| [Go controller](control/) | Authenticates registered nodes, receives heartbeats, and serves routing snapshots with a separate Worker credential. |
| [Rust regional edge](edge/) | Proxies HTTP, SSE, and WebSocket traffic to a configured upstream. Reports health and applies connection and stream limits. |

The Worker only fails over bodyless `GET`, `HEAD`, and `OPTIONS` requests.
It does not retry writes or migrate an established stream between regions.
Your application still owns database replication, session placement, and
idempotency. Nakhoda uses Cloudflare for ingress; it is not a replacement for
Cloudflare, a managed CDN, or a region provisioner.

## Documentation

[Project site](https://www.nuratix.com/nakhoda/) · [Online docs](https://www.nuratix.com/nakhoda/docs/) · [Support](https://www.nuratix.com/support/)

The edge shows a compact blue ship in interactive terminals such as Termux.
To preview it without starting a service, run
`cargo run --locked -j 1 -- --banner` from `edge/`.
See the [startup output guide](docs/operations.md#startup-output).

- [Architecture and limits](docs/architecture.md): request flow, trust
  boundaries, retries, and what a single controller cannot guarantee.
- [Local quickstart](docs/quickstart.md): run the three local processes and
  verify the result.
- [Secure staging setup](docs/security-rollout.md): configure the controller,
  edge nodes, tunnels, and Worker using separate credentials.
- [Operator checklist](docs/operations.md): stage a rollout, diagnose common
  failures, and plan rollback without guessing at production behavior.

## Contributing and security

Use the [contribution guide](CONTRIBUTING.md), open an
[issue](https://github.com/nuratix/nakhoda-opensourcs/issues), or start a
[discussion](https://github.com/nuratix/nakhoda-opensourcs/discussions).
Follow [SECURITY.md](SECURITY.md) to report security issues privately. Do not
post production credentials, logs containing user data, or internal URLs.

## License and credit

Copyright 2026 Nuratix. Nakhoda is licensed under
[Apache License 2.0](LICENSE). You may use it commercially, modify it, and
self-host it without paying Nuratix or asking permission. If you redistribute
it, follow the license's requirements for copies of the license, notices, and
marking changed files. See [NOTICE](NOTICE).

If you ship an app that uses this project, we'd appreciate **Nakhoda by
Nuratix** in Settings, About, Credits, or your licenses page. In-app placement
is a request, not an additional license condition. The license does not grant
rights to use the project name or marks to imply endorsement.
