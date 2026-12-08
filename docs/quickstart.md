# Local quickstart

![Local demo diagram: the client calls a Rust edge, which forwards to the Python demo server and reports health to the Go controller.](images/local-demo.svg)

Use the Go and Rust versions pinned in the security workflow, plus Python 3
and curl. Run the following from this repository. The development defaults
are only for loopback; never use them on an Internet-facing listener.

In terminal 1, start a demo upstream from an empty temporary directory:

    demo_dir="$(mktemp -d)"
    printf 'Hello from the Nakhoda demo\n' > "$demo_dir/index.html"
    python3 -m http.server 8081 --bind 127.0.0.1 --directory "$demo_dir"

In terminal 2, start the controller:

    cd control
    NAKHODA_ENV=dev go run ./cmd/nakhoda-control

In terminal 3, start the edge. It reports readiness to the controller:

    cd edge
    NAKHODA_ENV=dev NAKHODA_ENFORCE_CF_SECRET=false \
      NAKHODA_UPSTREAM_URL=http://127.0.0.1:8081 \
      NAKHODA_UPSTREAM_HEALTH_PATH=/ cargo run --locked

After the services start, make a normal request through the proxy:

    curl --fail http://127.0.0.1:8443/_nakhoda/readyz
    curl --fail http://127.0.0.1:8443/

The second request prints the demo page. This verifies one local edge, not
multi-region failover. Stop with Ctrl-C in each terminal.
