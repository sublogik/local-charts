#!/usr/bin/env bash
# build.sh FILE   builds the lab's tailnet, from a copy of Tailscale that listens on 127.0.0.1 only.
# The original would open ports on every network: UDP for WireGuard, and TCP for its peer API, which the tags leave
# out. main.go compiles only without both. Windows adds firewall rules for a program the moment it does that.
set -euo pipefail
out="${1:?where the program goes}"
cd "$(dirname "$0")"
export GOFLAGS=-mod=mod GOWORK=off
rm -rf .tailscale
from="$(cd ../../tailnet && GOFLAGS= go mod download -json tailscale.com | sed -n 's/.*"Dir": "\(.*\)".*/\1/p' | tr -s '\\' '/')"
mkdir .tailscale
(cd "$from" && tar cf - --exclude=./tool --exclude=./cmd .) | tar xf - -C .tailscale
chmod -R u+w .tailscale
cp loopback.go.txt .tailscale/wgengine/magicsock/loopback.go
sed -i 's/c.testOnlyPacketListener = opts.TestOnlyPacketListener/c.testOnlyPacketListener = loopback{}/' .tailscale/wgengine/magicsock/magicsock.go
grep -q 'loopback{}' .tailscale/wgengine/magicsock/magicsock.go
CGO_ENABLED=0 go build -trimpath -tags ts_omit_peerapiserver,ts_omit_portmapper,ts_omit_captiveportal -o "$out" .
rm -rf .tailscale
