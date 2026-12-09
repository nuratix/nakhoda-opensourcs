# Operator checklist

Use a separate staging deployment, synthetic data, and test credentials.
See [secure staging setup](security-rollout.md) for bindings and
[architecture and limits](architecture.md) for retry and state behavior.

## Startup output

The controller and edge identify themselves as Nakhoda by Nuratix at startup
and print the canonical documentation link. The edge also reports its build's
package version. These links are plain text; branding does not make web requests
or add telemetry.

- Startup logs are plain text by default. In a terminal with iTerm2 inline
  image support, set `NAKHODA_BANNER=image` to display the blue ship logo at
  edge startup. The inline image is a PNG rendered from the project's SVG.
- Run `cargo run --locked -- --banner-image` from `edge/` to preview the logo
  without starting a service, or use `--banner` for text and links only.
- Redirected output never includes image control codes. If the terminal
  doesn't support inline images, open the [original SVG](https://www.nuratix.com/projects/nakhoda-logo.svg)
  in a browser.

Start with the [online docs](https://www.nuratix.com/nakhoda/docs/) or
[operator support](https://www.nuratix.com/support/). Report bugs through
[GitHub Issues](https://github.com/nuratix/nakhoda-opensourcs/issues).
For security reports, follow [SECURITY.md](../SECURITY.md) rather than filing a
public issue.

## Before accepting traffic

![Failover diagram: eligible reads can try another healthy region; writes are not retried by the Worker.](images/read-failover.svg)

- Record the Git commit, toolchain versions, and checksums for the controller
  and edge binaries. Store a known-good build and the matching configuration
  separately.
- Verify each region independently. A healthy controller is not proof that
  every configured edge can reach its application upstream.
- Test a normal read, a single write against a disposable fixture, an SSE
  response, and a WebSocket session using a supported subprotocol.
- In staging, take one region out of service. Confirm a safe read can use
  another healthy region, writes are not replayed, and clients can reconnect
  after a dropped stream. Restore the region and check recovery.
- Restart the staging controller and document what state survives and how
  long regions take to become available again.
- Alert on external unavailability, sustained 5xx errors, and a lack of
  healthy regions. Make sure someone receives a test alert.

## When something breaks

| Symptom | Check first |
| --- | --- |
| Local demo does not return the sample page | Check that the Python upstream is on port 8081, that the edge uses that upstream URL, and that the edge readiness endpoint is healthy. |
| Worker cannot route to a region | Check the active tunnel, exact hostname in the Worker allowlist, edge readiness, and credential pairing. Share only sanitized logs. |
| Connections drop after a region change | Reconnect using the application client and verify the selected region, upstream stream behavior, and subprotocol support. |
| Control-plane restart leaves no usable region | Verify the registered edges are running and successfully sending fresh heartbeats. Do not assume a previous snapshot is still valid. |

## Rollback

Keep a known-good version of all three components and their matching
configuration. If a staged release changes node identity or heartbeat format,
keep versions compatible during cutover or roll them back together. Confirm
regional readiness and an external request after restoring traffic, and
record which build is live.
