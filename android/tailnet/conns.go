package main

import (
	"context"
	"errors"
	"net"
	"net/netip"
	"strings"
	"sync"
	"syscall"
	"time"

	"tailscale.com/ipn"
	"tailscale.com/ipn/ipnstate"
)

// What an open returns when it fails, and start. The app's Fault has the same meanings.
const (
	failed   = -1
	refused  = -2
	silent   = -3
	stranger = -4 // no such address in this tailnet
	offline  = -5
	unsigned = -6 // not signed in
	locked   = -7
	busy     = -8
)

var (
	streams   = map[int64]net.Conn{}
	streamsMu sync.Mutex
	lastID    int64
)

var tailnets = []netip.Prefix{netip.MustParsePrefix("100.64.0.0/10"), netip.MustParsePrefix("fd7a:115c:a1e0::/48")}

// target takes a Tailscale address and nothing else: no name to look up, no other network.
func target(ip string, port int) (netip.AddrPort, bool) {
	addr, err := netip.ParseAddr(ip)
	if err != nil || addr.Zone() != "" || port < 1024 || port > 65535 {
		return netip.AddrPort{}, false
	}
	for _, p := range tailnets {
		if p.Contains(addr) {
			return netip.AddrPortFrom(addr, uint16(port)), true
		}
	}
	return netip.AddrPort{}, false
}

// open connects to the PC and returns a handle above zero, or why not.
func open(ip string, port, ms int) int64 {
	to, ok := target(ip, port)
	n := running()
	if !ok || n == nil {
		return failed
	}
	ctx, cancel := context.WithTimeout(context.Background(), time.Duration(ms)*time.Millisecond)
	defer cancel()
	go func() {
		select {
		case <-n.ended:
			cancel()
		case <-ctx.Done():
		}
	}()
	client, err := n.server.LocalClient()
	if err != nil {
		return failed
	}
	// First until the node runs, so that the time for the connection itself is known.
	var status *ipnstate.Status
	for {
		if status, err = client.Status(ctx); err != nil {
			return silent
		}
		if status.BackendState == ipn.Running.String() {
			break
		}
		if status.BackendState == ipn.NeedsMachineAuth.String() || status.BackendState == ipn.Stopped.String() {
			return unsigned
		}
		select {
		case <-ctx.Done():
			return unsigned
		case <-time.After(100 * time.Millisecond):
		}
	}
	peer := find(status, to.Addr())
	if peer == nil {
		return stranger
	}
	wait := 10 * time.Second
	if !peer.Online {
		// Tailscale can be a little behind, so it is tried all the same.
		wait = 4 * time.Second
	}
	dialing, stop := context.WithTimeout(ctx, wait)
	defer stop()
	conn, err := n.server.Dial(dialing, "tcp", to.String())
	if err != nil {
		if errors.Is(err, syscall.ECONNREFUSED) || strings.Contains(err.Error(), "refused") {
			return refused
		}
		if status, err := client.Status(ctx); err == nil {
			peer = find(status, to.Addr())
		}
		if peer != nil && !peer.Online {
			return offline
		}
		return silent
	}
	streamsMu.Lock()
	defer streamsMu.Unlock()
	lastID++
	streams[lastID] = conn
	return lastID
}

func find(status *ipnstate.Status, addr netip.Addr) *ipnstate.PeerStatus {
	for _, peer := range status.Peer {
		for _, ip := range peer.TailscaleIPs {
			if ip == addr {
				return peer
			}
		}
	}
	return nil
}

func stream(id int64) net.Conn {
	streamsMu.Lock()
	defer streamsMu.Unlock()
	return streams[id]
}

func closeStream(id int64) {
	streamsMu.Lock()
	conn := streams[id]
	delete(streams, id)
	streamsMu.Unlock()
	if conn != nil {
		conn.Close()
	}
}

// dropStreams ends what was opened on a network that is gone. It would only be noticed minutes later.
func dropStreams() {
	streamsMu.Lock()
	old := streams
	streams = map[int64]net.Conn{}
	streamsMu.Unlock()
	for _, conn := range old {
		conn.Close()
	}
}
