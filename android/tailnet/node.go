// Package main is the part of Tailscale that Local Charts carries on Android: one node of the user's own
// tailnet inside the app, with ordinary sockets. There is no VpnService and nothing is bound to a network,
// so another VPN can stay on.
//
// Nothing here writes a log. What goes wrong crosses to the app as a number.
package main

import (
	"context"
	"encoding/json"
	"io"
	"log"
	"net"
	"net/netip"
	"os"
	"path/filepath"
	"runtime/debug"
	"strconv"
	"sync"
	"time"

	"tailscale.com/envknob"
	"tailscale.com/ipn"
	"tailscale.com/net/netmon"
	"tailscale.com/tsnet"
)

type iface struct {
	Name  string   `json:"name"`
	Index int      `json:"index"`
	MTU   int      `json:"mtu"`
	Up    bool     `json:"up"`
	Loop  bool     `json:"loop"`
	P2P   bool     `json:"p2p"`
	Multi bool     `json:"multi"`
	Addrs []string `json:"addrs"`
}

// node is one run, from start to stop.
type node struct {
	server *tsnet.Server
	cancel context.CancelFunc
	events chan string
	ended  chan struct{}
}

var (
	mu         sync.Mutex
	current    *node
	interfaces []netmon.Interface
	quiet      sync.Once
)

func init() {
	log.SetOutput(io.Discard)
	// Android does not let an app list its interfaces from native code. The app tells them.
	netmon.RegisterInterfaceGetter(func() ([]netmon.Interface, error) {
		mu.Lock()
		defer mu.Unlock()
		return interfaces, nil
	})
}

func running() *node {
	mu.Lock()
	defer mu.Unlock()
	return current
}

func setNetwork(list, main, gateway string) {
	var in []iface
	if json.Unmarshal([]byte(list), &in) != nil {
		return
	}
	out := make([]netmon.Interface, 0, len(in))
	for _, i := range in {
		var flags net.Flags
		if i.Up {
			flags |= net.FlagUp | net.FlagRunning
		}
		if i.Loop {
			flags |= net.FlagLoopback
		}
		if i.P2P {
			flags |= net.FlagPointToPoint
		}
		if i.Multi {
			flags |= net.FlagMulticast
		}
		one := netmon.Interface{
			Interface: &net.Interface{Index: i.Index, MTU: i.MTU, Name: i.Name, Flags: flags},
			AltAddrs:  []net.Addr{},
		}
		for _, a := range i.Addrs {
			if p, err := netip.ParsePrefix(a); err == nil {
				one.AltAddrs = append(one.AltAddrs, &net.IPNet{
					IP: p.Addr().AsSlice(), Mask: net.CIDRMask(p.Bits(), p.Addr().BitLen()),
				})
			}
		}
		out = append(out, one)
	}
	setRoute(main, gateway)
	mu.Lock()
	interfaces = out
	n := current
	mu.Unlock()
	if n == nil || n.server.Sys() == nil {
		return
	}
	if m, ok := n.server.Sys().NetMon.GetOK(); ok {
		m.InjectEvent()
	}
}

// start brings the node up. control is empty for Tailscale's own server. A node without a sign-in asks for
// one at once, so the app starts it only when the user wants that.
func start(control, dir, host string, key []byte) int {
	quiet.Do(envknob.SetNoLogsNoSupport)
	if os.MkdirAll(dir, 0o700) != nil {
		return failed
	}
	// Tailscale asks for a folder for logs even though it writes none.
	os.Setenv("TS_LOGS_DIR", dir)
	store, err := openStore(filepath.Join(dir, "node.bin"), key)
	if err != nil {
		return locked
	}
	silent := func(string, ...any) {}
	ctx, cancel := context.WithCancel(context.Background())
	n := &node{
		server: &tsnet.Server{
			ControlURL: control, Dir: dir, Hostname: host, Store: store, Logf: silent, UserLogf: silent,
		},
		cancel: cancel, events: make(chan string, 64), ended: make(chan struct{}),
	}
	mu.Lock()
	if current != nil {
		mu.Unlock()
		cancel()
		return busy
	}
	current = n
	mu.Unlock()
	if n.server.Start() != nil {
		stop()
		return failed
	}
	client, err := n.server.LocalClient()
	if err != nil {
		stop()
		return failed
	}
	// The phone only calls out. Nothing in the tailnet can open a connection to it.
	shut := &ipn.MaskedPrefs{Prefs: ipn.Prefs{ShieldsUp: true}, ShieldsUpSet: true}
	if _, err := client.EditPrefs(ctx, shut); err != nil {
		stop()
		return failed
	}
	go n.watch(ctx)
	return 0
}

func (n *node) emit(event string) {
	select {
	case n.events <- event:
	case <-n.ended:
	}
}

// watch tells the app of the state and of the page to sign in on.
func (n *node) watch(ctx context.Context) {
	client, err := n.server.LocalClient()
	if err != nil {
		return
	}
	for ctx.Err() == nil {
		bus, err := client.WatchIPNBus(ctx, ipn.NotifyInitialState)
		if err == nil {
			for {
				note, err := bus.Next()
				if err != nil {
					break
				}
				if note.State != nil {
					n.emit("state " + strconv.Itoa(int(*note.State)))
				}
				if note.BrowseToURL != nil && *note.BrowseToURL != "" {
					n.emit("login " + *note.BrowseToURL)
				}
			}
			bus.Close()
		}
		select {
		case <-ctx.Done():
		case <-time.After(time.Second):
		}
	}
}

// nextEvent waits for the next one. It is empty once the node has stopped.
func nextEvent() string {
	n := running()
	if n == nil {
		return ""
	}
	select {
	case event := <-n.events:
		return event
	case <-n.ended:
		return ""
	}
}

// login asks for a page to sign in on. It comes as an event.
func login() int {
	n := running()
	if n == nil {
		return failed
	}
	client, err := n.server.LocalClient()
	if err != nil {
		return failed
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if client.StartLoginInteractive(ctx) != nil {
		return failed
	}
	return 0
}

// logout tells Tailscale that this device is gone.
func logout() int {
	n := running()
	if n == nil {
		return failed
	}
	client, err := n.server.LocalClient()
	if err != nil {
		return failed
	}
	ctx, cancel := context.WithTimeout(context.Background(), 12*time.Second)
	defer cancel()
	if client.Logout(ctx) != nil {
		return failed
	}
	return 0
}

func stop() {
	mu.Lock()
	n := current
	current = nil
	mu.Unlock()
	if n == nil {
		return
	}
	close(n.ended)
	dropStreams()
	n.cancel()
	n.server.Close()
	debug.FreeOSMemory()
}
