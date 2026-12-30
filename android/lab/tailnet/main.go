//go:build ts_omit_peerapiserver && ts_omit_portmapper && ts_omit_captiveportal

// Command tailnet is a whole tailnet on one computer for the phone's tests: Tailscale's test control server,
// a relay, STUN and a node called "pc", which passes on to the lab's link port. Everything listens on 127.0.0.1.
// The phone uses the app's own Tailscale with http://10.0.2.2:18080 in place of Tailscale's server, which only a
// debug build accepts.
package main

import (
	"context"
	"crypto/tls"
	"flag"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"tailscale.com/derp/derpserver"
	"tailscale.com/envknob"
	"tailscale.com/net/stun"
	"tailscale.com/tailcfg"
	"tailscale.com/tsnet"
	"tailscale.com/tstest/integration/testcontrol"
	"tailscale.com/types/key"
	"tailscale.com/wgengine/magicsock"
)

// Only the copy that build.sh makes has this: see loopback.go.txt.
var _ = [1]bool{magicsock.LoopbackOnly}

const (
	controlPort, relayPort, stunPort = 18080, 18443, 13478
	// The emulator's name for this computer.
	host = "10.0.2.2"
)

func check(err error) {
	if err != nil {
		log.Fatal(err)
	}
}

// relays is one region with the same relay under two addresses. Each side uses the one that it can reach.
func relays() *tailcfg.DERPMap {
	at := func(name, ip string) *tailcfg.DERPNode {
		return &tailcfg.DERPNode{Name: name, RegionID: 1, HostName: ip, IPv4: ip, IPv6: "none", STUNPort: stunPort,
			DERPPort: relayPort, InsecureForTests: true, STUNTestIP: ip}
	}
	return &tailcfg.DERPMap{OmitDefaultRegions: true, Regions: map[tailcfg.DERPRegionID]*tailcfg.DERPRegion{1: {
		RegionID: 1, RegionCode: "lab", RegionName: "Lab", Nodes: []*tailcfg.DERPNode{at("1a", "127.0.0.1"), at("1b", host)},
	}}}
}

func main() {
	dir := flag.String("dir", "", "an empty folder")
	port := flag.Int("port", 31877, "the lab's link port")
	to := flag.String("to", "127.0.0.1:31880", "where the pc passes it on to")
	flag.Parse()
	envknob.SetNoLogsNoSupport()
	os.Setenv("TS_LOGS_DIR", *dir)

	listener, err := net.Listen("tcp", fmt.Sprintf("127.0.0.1:%d", relayPort))
	check(err)
	relay := httptest.NewUnstartedServer(derpserver.Handler(derpserver.New(key.NewNode(), func(string, ...any) {})))
	relay.Listener.Close()
	relay.Listener = listener
	relay.Config.TLSNextProto = map[string]func(*http.Server, *tls.Conn, http.Handler){}
	relay.StartTLS()

	udp, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1), Port: stunPort})
	check(err)
	go func() {
		b := make([]byte, 2048)
		for {
			n, from, err := udp.ReadFromUDPAddrPort(b)
			if err != nil {
				continue
			}
			if tx, err := stun.ParseBindingRequest(b[:n]); err == nil {
				udp.WriteToUDPAddrPort(stun.Response(tx, netip.AddrPortFrom(netip.MustParseAddr(host), from.Port())), from)
			}
		}
	}()

	control := &testcontrol.Server{
		Logf: func(string, ...any) {}, DERPMap: relays(), RequireAuth: true, AllNodesSameUser: true, AllOnline: true,
		MagicDNSDomain: "lab.ts.net", ExplicitBaseURL: fmt.Sprintf("http://%s:%d", host, controlPort),
	}
	var page atomic.Value
	page.Store("")
	pc := &tsnet.Server{Dir: *dir, Hostname: "pc", ControlURL: fmt.Sprintf("http://127.0.0.1:%d", controlPort), Port: 41999,
		UserLogf: func(string, ...any) {}, Logf: func(string, ...any) {}}
	phones := func(do func(*tailcfg.Node)) {
		for _, n := range control.AllNodes() {
			if !strings.HasPrefix(n.Name, "pc.") {
				do(n)
			}
		}
	}
	commands, err := net.Listen("tcp", fmt.Sprintf("127.0.0.1:%d", controlPort))
	check(err)
	go http.Serve(commands, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case strings.HasPrefix(r.URL.Path, "/auth/"): // in place of Tailscale's page
			page.Store(r.URL.Path)
			fmt.Fprintln(w, "Lab sign-in page")
		case r.URL.Path == "/lab/seen": // the test followed the link itself
			page.Store(r.URL.Query().Get("page"))
		case r.URL.Path == "/lab/ok":
			phones(func(n *tailcfg.Node) { n.KeyExpiry = time.Time{}; control.UpdateNode(n) })
			fmt.Fprint(w, control.CompleteAuth(page.Load().(string)))
		case r.URL.Path == "/lab/approval":
			control.RequireMachineAuth = r.URL.RawQuery == "on"
		case r.URL.Path == "/lab/approve":
			phones(func(n *tailcfg.Node) { k := n.Key; control.CompleteDeviceApproval("x", "x/admin", &k) })
		case r.URL.Path == "/lab/expire":
			phones(func(n *tailcfg.Node) { n.KeyExpiry = time.Now().Add(-time.Minute); control.UpdateNode(n) })
		case r.URL.Path == "/lab/phones":
			phones(func(n *tailcfg.Node) { fmt.Fprintln(w, n.Name, n.Hostinfo.NoLogsNoSupport(), n.Hostinfo.ShieldsUp()) })
		case r.URL.Path == "/lab/ip":
			four, _ := pc.TailscaleIPs()
			fmt.Fprint(w, four)
		case r.URL.Path == "/favicon.ico": // the control server stops at what it does not know
			http.NotFound(w, r)
		default:
			control.ServeHTTP(w, r)
		}
	}))

	check(pc.Start())
	client, err := pc.LocalClient()
	check(err)
	for {
		st, err := client.StatusWithoutPeers(context.Background())
		check(err)
		if st.BackendState == "Running" {
			break
		}
		if st.AuthURL != "" {
			control.CompleteAuth(st.AuthURL)
		}
		time.Sleep(200 * time.Millisecond)
	}
	link, err := pc.Listen("tcp", fmt.Sprintf(":%d", *port))
	check(err)
	log.Print("ready")
	for {
		in, err := link.Accept()
		check(err)
		go func() {
			defer in.Close()
			out, err := net.Dial("tcp", *to)
			if err != nil {
				return
			}
			var once sync.WaitGroup
			once.Add(2)
			pass := func(a, b net.Conn) { io.Copy(a, b); a.Close(); once.Done() }
			go pass(out, in)
			go pass(in, out)
			once.Wait()
		}()
	}
}
