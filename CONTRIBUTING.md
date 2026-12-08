# Contributing to Nakhoda

Bug fixes, tests, docs, and routing improvements are welcome. You don't need
permission to fork it or open a pull request. By submitting a contribution,
you agree to license it under the project's [Apache License 2.0](LICENSE).

- Pick a [good first issue](https://github.com/nuratix/nakhoda-opensourcs/labels/good%20first%20issue) or a [help wanted issue](https://github.com/nuratix/nakhoda-opensourcs/labels/help%20wanted).
- Start a [Discussion](https://github.com/nuratix/nakhoda-opensourcs/discussions)
  for design ideas or questions. Check for duplicates before opening an issue.
- Include the affected component, toolchain versions, expected behavior, and a
  small **local, sanitized** example. Report vulnerabilities privately instead
  of opening a public issue.

## Set up and test

Use the versions pinned in the GitHub Actions workflow. From the repository root:

    (cd control && go test -mod=readonly ./... && go vet -mod=readonly ./...)
    (cd edge && cargo test --locked)
    node --test cloudflare/nakhoda-edge-worker.test.mjs

## Open a pull request

1. Branch from main and keep the change focused.
2. Add a test or update documentation for behavior changes.
3. Summarize what changed and which checks you ran.
4. Never include production credentials, operational traces, real user data, or
   internal topology. Use local or example fixtures.
