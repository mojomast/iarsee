//go:build linux

package main

import (
	"context"
	"fmt"
	"io"
	"log"
	"net"
	"os"
	"os/signal"
	"sync/atomic"
	"time"

	"github.com/tailscale/tailcat"
	"golang.org/x/sys/unix"
	"tailscale.com/tailcfg"
	"tailscale.com/types/key"
	"tailscale.com/wgengine/filter"
)

const (
	duetPort        = 47255
	inviteWindow    = 2 * time.Minute
	sessionLifetime = 10 * time.Minute
	maxInviteLength = 256
)

func discardLog(string, ...any) {}

func isTTY(fd int) bool {
	_, err := unix.IoctlGetTermios(fd, unix.TCGETS)
	return err == nil
}

// ask reads printable ASCII directly from the terminal with echo disabled. It
// does not use a shell, clipboard API, or the plugin's message reader.
func ask(ctx context.Context, prompt string, limit int) string {
	fd := int(os.Stdin.Fd())
	orig, err := unix.IoctlGetTermios(fd, unix.TCGETS)
	if err != nil {
		return ""
	}
	raw := *orig
	raw.Lflag &^= unix.ECHO | unix.ICANON | unix.ISIG
	raw.Cc[unix.VMIN] = 1
	raw.Cc[unix.VTIME] = 0
	if unix.IoctlSetTermios(fd, unix.TCSETS, &raw) != nil {
		return ""
	}
	defer unix.IoctlSetTermios(fd, unix.TCSETS, orig)

	fmt.Fprintln(os.Stdout, prompt)
	result := make(chan string, 1)
	go func() {
		data := make([]byte, 0, limit)
		defer clear(data[:cap(data)])
		result <- readTTYLine(os.Stdin, data, limit)
	}()
	select {
	case input := <-result:
		return input
	case <-ctx.Done():
		return ""
	}
}

func readTTYLine(in io.Reader, data []byte, limit int) string {
	var b [1]byte
	for {
		n, err := in.Read(b[:])
		if err != nil || n != 1 {
			return ""
		}
		ch := b[0]
		switch ch {
		case '\r', '\n':
			return string(data)
		case '\b', 0x7f:
			if len(data) > 0 {
				data = data[:len(data)-1]
			}
		case 3, 27: // Ctrl+C or Escape
			return ""
		default:
			if ch < ' ' || ch > '~' || len(data) == limit {
				return ""
			}
			data = append(data, ch)
		}
	}
}

func pair(host bool) bool {
	if !isTTY(int(os.Stdin.Fd())) || !isTTY(int(os.Stdout.Fd())) {
		fmt.Fprintln(os.Stderr, "Pairing requires an interactive terminal with input and output attached.")
		return false
	}
	// Tailcat may include connection material in its diagnostic errors and
	// library logs. No raw errors or library logs are sent to either output.
	log.SetOutput(io.Discard)
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt)
	defer stop()
	prep, cancel := context.WithTimeout(ctx, 5*time.Minute)
	defer cancel()
	fmt.Println("Private, unrecorded terminal only. Exchange in person by reading and typing.")
	fmt.Println("No IRC, clipboard, transcripts, or screen sharing. Esc cancels input.")
	fmt.Println("A live session uses public relay services and can reveal IPs to the contact and relay.")

	var allowed key.NodePublic
	var clientKey key.NodePrivate
	var invite tailcat.Addr
	if host {
		pin := ask(prep, "Type your contact's join code (input hidden):", 80)
		if allowed.UnmarshalText([]byte(pin)) != nil || allowed.IsZero() || allowed.String() != pin {
			fmt.Println("Pairing cancelled or join code invalid.")
			return false
		}
	} else {
		clientKey = key.NewNode()
		fmt.Println("Read this one-time join code only to your verified contact:")
		fmt.Println(clientKey.Public().String())
		invite = validatedInvite(ask(prep, "Type the invitation from that same contact (input hidden):", maxInviteLength))
		if invite == "" {
			fmt.Println("Pairing cancelled or invitation invalid.")
			return false
		}
	}
	if ask(prep, "Confirm this is your verified contact. Type CONNECT to start networking:", 7) != "CONNECT" ||
		prep.Err() != nil {
		fmt.Println("Pairing cancelled.")
		return false
	}
	path, err := socketPath()
	if err != nil {
		fmt.Println("Cannot determine private socket path.")
		return false
	}
	sock, err := listenLocal(path)
	if err != nil {
		fmt.Println("Cannot open the private panel connection. Close any other Duet helper.")
		return false
	}
	defer sock.Close()
	if host {
		return hostPair(ctx, sock, allowed)
	}
	return joinPair(ctx, sock, clientKey, invite)
}

func validatedInvite(text string) tailcat.Addr {
	if len(text) > maxInviteLength || len(text) < 3 || text[:2] != "tc" {
		return ""
	}
	addr := tailcat.Addr(text)
	info, err := tailcat.ParseAddr(addr)
	// Only compact invitations with a region ID from the default DERP map:
	// no peer-selected hostnames, custom relays, or disabled PSKs.
	if err != nil || info.ServerPublic.IsZero() || info.ServerDiscoPublic.IsZero() ||
		info.PresharedKey.IsZero() || info.Hybrid || info.RegionID <= 0 ||
		len(info.Region) != 0 || info.Addr() != addr {
		return ""
	}
	return addr
}

func duetServer(identity *tailcat.PrivateKey, region *tailcfg.DERPRegion, allowed key.NodePublic, revoked *atomic.Bool) *tailcat.Server {
	return &tailcat.Server{
		Key:            identity.Private,
		PresharedKey:   identity.Public.PresharedKey,
		Region:         region,
		Logf:           discardLog,
		ServedTCPPorts: []filter.PortRange{},
		ServedUDPPorts: []filter.PortRange{},
		AllowClient:    func(k key.NodePublic) bool { return !revoked.Load() && k == allowed },
	}
}

func hostPair(ctx context.Context, sock net.Listener, allowed key.NodePublic) bool {
	pairing, cancel := context.WithTimeout(ctx, inviteWindow)
	defer cancel()
	bootstrap := tailcat.ConnInfo{RegionID: -1}
	if bootstrap.Expand(pairing, tailcat.ExpandForServer) != nil || len(bootstrap.Region) != 1 {
		fmt.Println("Could not select a relay.")
		return false
	}
	identity := tailcat.NewPrivateKey()
	var revoked atomic.Bool
	server := duetServer(identity, bootstrap.Region[0], allowed, &revoked)
	defer server.Close()
	listener, err := server.Listen(pairing, "tcp", fmt.Sprintf(":%d", duetPort))
	if err != nil {
		fmt.Println("Could not start the Duet listener.")
		return false
	}
	defer listener.Close()
	defer func() {
		revoked.Store(true)
		server.DisconnectClient(allowed)
	}()
	stopAccept := context.AfterFunc(pairing, func() { listener.Close() })
	defer stopAccept()
	identity.Public.RegionID = bootstrap.Region[0].RegionID
	fmt.Println("Read this private invitation only to your verified contact:")
	fmt.Println(identity.Public.Addr())
	conn, err := listener.Accept()
	if err != nil {
		fmt.Println("No connection before cancellation or expiry.")
		return false
	}
	defer conn.Close()
	listener.Close()
	actual, ok := server.PeerKey(conn.RemoteAddr())
	if !ok || actual != allowed {
		fmt.Println("Peer verification failed.")
		return false
	}
	if !verifyProtocol(pairing, conn, true) {
		return false
	}
	runPaired(ctx, sock, conn)
	drain(server.DrainTCP)
	return true
}

func joinPair(ctx context.Context, sock net.Listener, identity key.NodePrivate, invite tailcat.Addr) bool {
	pairing, cancel := context.WithTimeout(ctx, inviteWindow)
	defer cancel()
	client := &tailcat.Client{Server: invite, Key: identity, Logf: discardLog}
	defer client.Close()
	conn, err := client.DialTCPPort(pairing, duetPort)
	if err != nil {
		fmt.Println("Could not connect before cancellation or expiry.")
		return false
	}
	defer conn.Close()
	if !verifyProtocol(pairing, conn, false) {
		return false
	}
	runPaired(ctx, sock, conn)
	drain(client.DrainTCP)
	return true
}

func verifyProtocol(ctx context.Context, conn net.Conn, host bool) bool {
	stop := context.AfterFunc(ctx, func() { conn.Close() })
	ok := handshake(conn, host)
	if !stop() || !ok || ctx.Err() != nil {
		fmt.Println("Duet protocol check failed or pairing expired.")
		return false
	}
	return true
}

func runPaired(ctx context.Context, sock net.Listener, conn net.Conn) {
	active, cancel := context.WithTimeout(ctx, sessionLifetime)
	defer cancel()
	context.AfterFunc(active, func() { sock.Close() })
	fmt.Println("Duet connected. Open the panel and Refresh. End or Ctrl+C stops the session.")
	serveLocal(newSession(active, cancel, conn), sock)
	conn.Close()
	fmt.Println("Duet session ended.")
}

func drain(drainTCP func(context.Context) error) {
	ctx, cancel := context.WithTimeout(context.Background(), 500*time.Millisecond)
	defer cancel()
	drainTCP(ctx)
}
