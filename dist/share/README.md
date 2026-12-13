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

Leave TCP port 8081 on the private network, reachable directly by the Rings.
It accepts signed registration and synchronization requests. Do not attach
port 8081 to the public Pangolin resource. The gateway must be able to reach
each Ring at the source address of its registration and the Ring's LAN HTTPS
port. This requires direct routing between the gateway and the Rings, with no
reverse proxy rewriting the registration source address.

Setup from Android or the local browser is unavailable until a single setup
can authorize all paired Rings. The `0.1.0` gateway expects
`BRING_SHARE_REGISTRATION_KEY`, which current HomeStack manifests do not
provide. Existing shares can be managed from the shares list.

## Runtime

The image contains a stripped glibc binary on Debian trixie-slim. It runs as
UID/GID 65534 and writes no application state. Port 8080 serves the guest
interface, health and HomeStack process telemetry. Port 8081 serves
registration. HomeStack supplies `BRING_SHARE_REGISTRATION_KEY` and
`HOMESTACK_HEARTBEAT_SECONDS`.

Local OCI preflight used Podman with a read-only root, one CPU, 64 MiB memory
and no swap. The image was approximately 86 MB unpacked. Startup telemetry
reported approximately 4.8 MB process RSS. The Rust integration test uses a
real Ring and gateway on loopback to check scoped browsing, Range downloads,
registration after restart and revocation. Proxmox and Pangolin deployment
verification is separate.
