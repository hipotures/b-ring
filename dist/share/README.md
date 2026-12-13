# B-Ring Share

B-Ring Share is the read-only, browser-facing gateway for shares on one or
more Rings. Each Ring keeps the files, share tokens, expiry times and scope in
its own SQLite database. The gateway holds the routing table in memory and
streams downloads over the Ring's pinned LAN HTTPS connection. It needs no
persistent volume.

## HomeStack

Publish the OCI image at `ghcr.io/hipotures/b-ring-share` with an immutable
`b-ring-share-X.Y.Z` release tag. The [HomeStack manifest](../../.homestack/services/b-ring-share/service.yaml)
selects that image and publishes only HTTP port 8080. The GHCR package must
allow anonymous pulls by HomeStack. Select `armum.eu` in
HomeStack and confirm the editable `share` subdomain. Keep the public
resource's Pangolin authentication enabled. HomeStack applies the path rule
for `/s/*` on this resource. Recipients use the URL created by B-Ring,
which starts with `https://share.armum.eu/s/`. Treat these URLs as credentials
and keep them out of Pangolin request logs.

HomeStack also manages one native Pangolin Shareable Link for the gateway's
public HTTPS resource. In deployment settings, **Pangolin Shareable Link →
Reconcile** creates or preserves it, and **Replace** issues a new URL. The
native URL is a gateway-wide Pangolin credential. It grants no file access
without a B-Ring share token. Recipients need only their B-Ring URL. Enable
the Shareable Links permissions on the HomeStack Integration API key before
deploying.

Use **Settings → Sharing** in Android or the local browser and enter the
public HTTPS address once. A Pangolin Shareable Link can also be pasted
there. The app resolves it to the resource's public address and discards
the Pangolin token. It verifies the gateway during discovery, saves the
setting, and uses the existing paired sessions to apply it to every
Ring. Unreachable Rings receive it on their next sync. Newly paired
Rings receive it at pairing. No extra registration key is required.

Keep TCP and UDP port 8081 on the trusted private network. TCP receives
announcements with the Ring's TLS fingerprint, HTTPS port, a short-lived
callback nonce and its catalog revision. UDP is used once for discovery
from the local app. Pangolin publishes port 8080 only. The gateway
fetches changed catalogs from the announcement's source address over
pinned Ring HTTPS. The Ring serves the catalog only on its direct HTTPS
listener and returns link hashes and ownership proofs. File paths and
link tokens are absent from registration. The Ring performs the scope,
expiry and revocation checks when recipients request files.

Discovery broadcasts stay on the local IPv4 network. For routed LANs
that block broadcasts, an administrator can give the app a single
address with the LAN origin appended as a fragment, for example
`https://share.example.org#lan=http://share.internal:8081`. The app
uses the fragment locally. Keep a stable LAN address for the gateway.

## Runtime

The image contains a stripped glibc binary on Debian trixie-slim. It runs as
UID/GID 65534 and writes no application state. Port 8080 serves the guest
interface, health and HomeStack process telemetry. Port 8081 serves
LAN announcements and discovery. HomeStack supplies
`HOMESTACK_HEARTBEAT_SECONDS`.

Local OCI preflight used Podman with a read-only root, one CPU, 64 MiB memory
and no swap. The image was approximately 86 MB unpacked. Startup telemetry
reported approximately 4.8 MB process RSS. The Rust integration test uses a
real Ring and gateway on loopback to check scoped browsing, Range downloads,
registration after restart and revocation. Proxmox and Pangolin deployment
verification is separate.
