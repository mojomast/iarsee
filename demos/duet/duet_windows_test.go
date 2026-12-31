package main

import (
	"bytes"
	"context"
	"encoding/json"
	"net"
	"strings"
	"testing"
	"time"

	"github.com/tailscale/tailcat"
)

func TestOfflinePanelAndPipe(t *testing.T) {
	sid, err := currentSID()
	if err != nil {
		t.Fatal("cannot identify test user")
	}
	name := pipeName(sid) + "-test-" + time.Now().Format("150405.000000000")
	ln, err := listenLocal(name, sid)
	if err != nil {
		t.Fatal("cannot open private test pipe")
	}
	defer ln.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	context.AfterFunc(ctx, func() { ln.Close() })
	left, right := net.Pipe()
	defer left.Close()
	defer right.Close()
	hostReady := make(chan bool, 1)
	go func() { hostReady <- handshake(left, true) }()
	if !handshake(right, false) || !<-hostReady {
		t.Fatal("offline Duet handshake failed")
	}
	host := newSession(ctx, cancel, left)
	peerCtx, peerCancel := context.WithCancel(context.Background())
	defer peerCancel()
	peer := newSession(peerCtx, peerCancel, right)
	go serveLocal(host, ln)
	request := func(a action) snapshot { return requestPipe(name, sid, a) }

	if got := request(refresh); got != (snapshot{connected: true}) {
		t.Fatalf("local pipe refresh: %+v", got)
	}
	if got := request(ready); !got.connected || got.local != isReady {
		t.Fatalf("local Ready: %+v", got)
	}
	if got := request(wait); !got.limited || got.local != isReady {
		t.Fatalf("rate-limited Wait: %+v", got)
	}
	awaitLight(t, peer, isReady)
	if got := peer.apply(ready); !got.connected || got.local != isReady {
		t.Fatalf("partner Ready: %+v", got)
	}
	awaitLight(t, host, isReady)

	var out bytes.Buffer
	input := strings.NewReader(`{"type":"chat","text":"ignored"}` + "\n" +
		`{"type":"open"}` + "\n" + `{"type":"action","label":"Draft"}` + "\n" +
		`{"type":"action","label":"End"}` + "\n")
	if err := serve(input, &out, request); err != nil {
		t.Fatal("JSON panel session failed")
	}
	dec := json.NewDecoder(&out)
	for i := 0; i < 4; i++ {
		v := view{}
		if dec.Decode(&v) != nil {
			t.Fatal("expected one JSON view per input event")
		}
		if i == 2 {
			if v.Draft == nil || *v.Draft != "Duet lights - me: Ready; partner: Ready." {
				t.Fatal("unexpected IRC draft")
			}
		} else if v.Draft != nil {
			t.Fatal("unexpected draft outside Draft action")
		}
		if i == 3 && v.Lines[0] != "Duet: no active session." {
			t.Fatal("End did not return a disconnected panel")
		}
	}
	select {
	case <-ctx.Done():
	case <-time.After(time.Second):
		t.Fatal("End did not cancel the helper")
	}
}

func awaitLight(t *testing.T, s *session, want light) {
	t.Helper()
	deadline := time.Now().Add(time.Second)
	for {
		if s.apply(refresh).peer == want {
			return
		}
		if time.Now().After(deadline) {
			t.Fatal("peer light did not arrive")
		}
		time.Sleep(time.Millisecond)
	}
}

func TestUnexpectedPeerFrameCancels(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	left, right := net.Pipe()
	defer left.Close()
	defer right.Close()
	newSession(ctx, cancel, left)
	if !writeFrame(right, []byte{255}) {
		t.Fatal("could not send local test frame")
	}
	<-ctx.Done()
	if ctx.Err() != context.Canceled {
		t.Fatal("invalid frame did not cancel session")
	}
}

func TestInviteRequiresCompactPSKAddress(t *testing.T) {
	id := tailcat.NewPrivateKey()
	id.Public.RegionID = 1
	if validatedInvite(string(id.Public.Addr())) == "" {
		t.Fatal("valid compact invitation rejected")
	}
	id.Public.PresharedKey = tailcat.PresharedKey{}
	if validatedInvite(string(id.Public.Addr())) != "" || validatedInvite("example.org") != "" {
		t.Fatal("accepted a PSK-free invitation or a hostname")
	}
}
