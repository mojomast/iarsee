//go:build ts_omit_captiveportal && ts_omit_portmapper

package main

import (
	"context"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"sync/atomic"
	"testing"
	"time"

	"github.com/tailscale/tailcat"
	"tailscale.com/derp/derpserver"
	"tailscale.com/feature"
	"tailscale.com/tailcfg"
	"tailscale.com/types/key"
)

func TestTailcatLoopback(t *testing.T) {
	// Use only an in-process, loopback DERP server. These build tags omit
	// external captive-portal and port-mapping probes.
	restoreProxy := feature.HookProxyFromEnvironment.SetForTest(func(*http.Request) (*url.URL, error) {
		return nil, nil
	})
	defer restoreProxy()
	relay := derpserver.New(key.NewNode(), discardLog)
	defer relay.Close()
	httpRelay := httptest.NewTLSServer(derpserver.Handler(relay))
	defer httpRelay.Close()
	region := &tailcfg.DERPRegion{RegionID: 1, Nodes: []*tailcfg.DERPNode{{
		Name: "loopback", RegionID: 1, HostName: "127.0.0.1",
		IPv4: "127.0.0.1", IPv6: "none", STUNPort: -1,
		DERPPort: httpRelay.Listener.Addr().(*net.TCPAddr).Port, InsecureForTests: true,
	}}}
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()

	joinKey := key.NewNode()
	strangerKey := key.NewNode()
	var revoked atomic.Bool
	host := duetServer(tailcat.NewPrivateKey(), region, joinKey.Public(), &revoked)
	defer host.Close()
	allow := host.AllowClient
	var sawStranger atomic.Bool
	host.AllowClient = func(k key.NodePublic) bool {
		if k == strangerKey.Public() {
			sawStranger.Store(true)
		}
		return allow(k)
	}
	ln, err := host.Listen(ctx, "tcp", ":47255")
	if err != nil {
		t.Fatal("could not start loopback Tailcat listener")
	}
	defer ln.Close()
	context.AfterFunc(ctx, func() { ln.Close() })
	invite := host.TailcatAddr()
	accepted := make(chan net.Conn, 1)
	go func() {
		conn, _ := ln.Accept()
		accepted <- conn
	}()
	join := &tailcat.Client{Server: invite, Key: joinKey, Logf: discardLog}
	defer join.Close()
	right, err := join.DialTCPPort(ctx, duetPort)
	if err != nil {
		t.Fatal("allowlisted Tailcat client did not connect through loopback relay")
	}
	defer right.Close()
	left := <-accepted
	if left == nil {
		t.Fatal("Tailcat listener did not accept the verified peer")
	}
	defer left.Close()
	peer, ok := host.PeerKey(left.RemoteAddr())
	if !ok || peer != joinKey.Public() {
		t.Fatal("accepted connection did not identify the allowlisted peer")
	}
	ln.Close()
	hello := make(chan bool, 1)
	go func() { hello <- handshake(left, true) }()
	if !handshake(right, false) || !<-hello {
		t.Fatal("Duet handshake over Tailcat failed")
	}
	remote := newSession(ctx, cancel, left)
	local := newSession(ctx, cancel, right)
	if !local.apply(ready).connected {
		t.Fatal("Duet update over Tailcat failed")
	}
	awaitLight(t, remote, isReady)

	stranger := &tailcat.Client{Server: invite, Key: strangerKey, Logf: discardLog}
	defer stranger.Close()
	denialCtx, stopDenial := context.WithTimeout(ctx, 5*time.Second)
	defer stopDenial()
	if _, err := stranger.Ping(denialCtx); err == nil {
		t.Fatal("unexpected client admitted")
	}
	if !sawStranger.Load() {
		t.Fatal("stranger did not reach loopback admission check")
	}
}
