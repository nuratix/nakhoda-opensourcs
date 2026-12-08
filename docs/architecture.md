# Architecture and limits

## Request flow

![Routing diagram: a Cloudflare Worker routes to eligible regions while the Go controller supplies routing snapshots.](images/routing-overview.svg)

1. The Cloudflare Worker reads a routing snapshot from the Go controller. The
   snapshot provides region, health, and load information for registered edges.
2. The Worker checks the destination against its exact tunnel-host allowlist
   and forwards to an eligible region. The route can depend on proximity and
   available capacity; do not assume the same region is picked every time.
3. The regional tunnel delivers the request to a Rust edge listening locally.
   The edge forwards it to its configured application upstream.
4. Each edge reports its health to the controller using its own node secret.
   The controller uses that information to keep routing snapshots current.

## Trust boundaries

- The controller's node registry is operator configuration. A heartbeat must
  not become a way for a node to register an arbitrary new destination.
- Node, Worker read, Worker-to-edge, and administrator credentials serve
  different purposes. Keep them separate and keep administration off the
  public application path.
- Regional edge and control listeners belong behind their intended tunnels.
  A successful local demo does not verify tunnel or public ingress rules.

## What happens when a region fails?

![Failover diagram: eligible reads can try another healthy region; writes are not retried by the Worker.](images/read-failover.svg)

Only bodyless GET, HEAD, and OPTIONS can be tried in another region by the
Worker. Keep those application endpoints read-only. A write is sent once by
the Worker; if a connection drops after a write, the client may not know
whether the upstream processed it. Use application-level idempotency if you
need safe client retries.

An established SSE or WebSocket connection stays in its selected region. If
it drops, reconnect and recover application state using your app's protocol;
Nakhoda does not move that stream to another region.

## What survives a controller restart?

The controller is designed for a single active instance. Policy state such
as bans and replay tracking is held in memory. Plan for a warm-up period as
edges report again. Do not run multiple controllers and assume they share
state, or advertise controller high availability based on edge redundancy.

See [secure staging setup](security-rollout.md) and the
[operator checklist](operations.md) before exposing live traffic.
