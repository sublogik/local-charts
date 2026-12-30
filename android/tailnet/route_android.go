package main

import "tailscale.com/net/netmon"

// setRoute tells Tailscale the interface and gateway in use, which it cannot ask Android for.
func setRoute(main, gateway string) {
	netmon.UpdateLastKnownDefaultRouteInterface(main)
	netmon.UpdateLastKnownDefaultGateway(gateway)
}
