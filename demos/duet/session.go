package main

import (
	"context"
	"io"
	"net"
	"sync"
	"time"
)

const (
	protocolHello = "iarsee-duet/1\n"
	updateSpacing = 250 * time.Millisecond
	maxUpdates    = 120
	ioTimeout     = 2 * time.Second
	updateTimeout = 500 * time.Millisecond
)

type updateBudget struct {
	count int
	last  time.Time
}

func (b *updateBudget) take(now time.Time) bool {
	if b.count >= maxUpdates || now.Sub(b.last) < updateSpacing {
		return false
	}
	b.count++
	b.last = now
	return true
}

type session struct {
	ctx    context.Context
	cancel context.CancelFunc
	conn   net.Conn

	// Only the local pipe loop writes to conn and uses outgoing.
	outgoing updateBudget
	mu       sync.Mutex
	lights   snapshot
}

// The joiner sends the opening frame first; both check the exact app version.
func handshake(conn net.Conn, host bool) bool {
	if conn.SetDeadline(time.Now().Add(ioTimeout)) != nil {
		return false
	}
	send := func() bool { return writeFrame(conn, []byte(protocolHello)) }
	receive := func() bool {
		var hello [len(protocolHello)]byte
		_, err := io.ReadFull(conn, hello[:])
		return err == nil && string(hello[:]) == protocolHello
	}
	valid := host && receive() && send() || !host && send() && receive()
	return valid && conn.SetDeadline(time.Time{}) == nil
}

func writeFrame(w io.Writer, frame []byte) bool {
	n, err := w.Write(frame)
	return err == nil && n == len(frame)
}

func newSession(ctx context.Context, cancel context.CancelFunc, conn net.Conn) *session {
	s := &session{ctx: ctx, cancel: cancel, conn: conn, lights: snapshot{connected: true}}
	go s.receive()
	return s
}

func (s *session) receive() {
	defer s.cancel()
	var data [1]byte
	for n := 0; ; n++ {
		if _, err := io.ReadFull(s.conn, data[:]); err != nil ||
			light(data[0]) > isReady || n >= maxUpdates {
			return
		}
		s.mu.Lock()
		s.lights.peer = light(data[0])
		s.mu.Unlock()
	}
}

func (s *session) apply(a action) snapshot {
	if s.ctx.Err() != nil || a == end {
		return snapshot{}
	}
	if a == ready || a == wait {
		next := waiting
		if a == ready {
			next = isReady
		}
		s.mu.Lock()
		same := s.lights.local == next
		s.mu.Unlock()
		if !same {
			if !s.outgoing.take(time.Now()) {
				s.mu.Lock()
				state := s.lights
				s.mu.Unlock()
				state.limited = true
				return state
			}
			if s.conn.SetWriteDeadline(time.Now().Add(updateTimeout)) != nil ||
				!writeFrame(s.conn, []byte{byte(next)}) {
				s.cancel()
				return snapshot{}
			}
			s.mu.Lock()
			s.lights.local = next
			s.mu.Unlock()
		}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.lights
}
