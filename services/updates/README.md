# Windows release notices

**Live** in Local Charts → Settings → About listens for the latest stable Windows version. The optional connection goes to `wss://local-charts-updates.sublogik.workers.dev/v1/windows/stable`. The only application message on that connection is a three-part version such as `1.8.0`.

A notice wakes the ordinary GitHub release check in [the Windows client](../../src/service/update/desktop/notices.rs). The client ignores duplicate, old, malformed and candidate versions. It can also check every five minutes without the socket. GitHub serves the metadata and files. The listener cannot specify a URL, checksum or installation policy.

## Run the tests locally

Use Node.js 22.23 or a later compatible version. From this folder, run

```sh
npm ci
npm run check
npm test
```

The test uses Wrangler's local runtime and an ephemeral P-256 key pair. Each run starts with empty storage on a random loopback port. It verifies initial and subsequent messages, checks two connected clients, suppresses duplicates, refuses rollbacks and rejects a version signed for a different release. No Cloudflare account or release key is required.

## What is stored

One SQLite-backed Durable Object stores the latest version. It uses the [WebSocket Hibernation API](https://developers.cloudflare.com/durable-objects/best-practices/websockets/) for idle listeners. Application logging is off. Cloudflare processes ordinary connection metadata such as source IP addresses. The Worker uses the source address transiently at the edge for rate limiting. It passes no address to the Durable Object and stores no client records.

The Worker refuses bodies, browser origins, queries and unexpected paths. It limits connection starts to 12 and publisher attempts to eight per minute per source address at each location. The channel admits up to 512 sockets. These are best-effort [edge limits](https://developers.cloudflare.com/workers/runtime-apis/bindings/rate-limit/), not a global traffic guarantee. If a [free-tier quota](https://developers.cloudflare.com/durable-objects/platform/pricing/) is exhausted or the host is unavailable, the Windows GitHub checks continue independently.

## Publishing

The maintainer first verifies a stable Windows release and its installer on GitHub. The PowerShell publisher checks the repository, version, asset URL and SHA-256 against that public release. It signs only the version and channel, using a non-exportable local Windows CNG key. The Worker verifies the signature with the public key in `src/publisher.ts` before notifying the channel. The announcement signature makes no claim about the Windows binary.

A fork needs its own publisher key, Worker name and endpoints, repository names, and rate-limit namespaces. Keep signing keys outside the checkout. Building Local Charts does not require Node.js, a Worker, or a publisher key.
