# Security checks

The Nakhoda security workflow uses Go's govulncheck for reachable known Go
vulnerabilities and RustSec's cargo-audit for advisories affecting the locked
crate versions. It also runs the routing fixtures. It has read-only repository
permissions, no deploy credentials, and runs on pull requests to main.
The daily schedule and automated dependency update configuration take effect
from the repository's default branch once merged and enabled.

Review findings and dependency updates before merging. Configure repository
rules to require the Go, Rust, and Worker check results after the first successful
runs. Do not treat clean scans as proof that the deployment is safe.

Report suspected weaknesses privately to the repository maintainer. Never
include secrets, customer data, or production access details in public issues.
For deployment controls and key rotation see [the rollout guide](docs/security-rollout.md).
