//go:build linux

package main

import (
	"context"
	"errors"
	"io"
	"net"
	"os"
	"path/filepath"
	"sync"
	"syscall"
	"time"

	"golang.org/x/sys/unix"
)

const pipeTimeout = time.Second

func socketPath() (string, error) {
	if runtimeDir := os.Getenv("XDG_RUNTIME_DIR"); runtimeDir != "" && filepath.IsAbs(runtimeDir) {
		return filepath.Join(runtimeDir, "iarsee", "duet-v1.sock"), nil
	}
	if stateDir := os.Getenv("XDG_STATE_HOME"); stateDir != "" && filepath.IsAbs(stateDir) {
		return filepath.Join(stateDir, "iarsee", "duet-v1.sock"), nil
	}
	if home := os.Getenv("HOME"); home != "" && filepath.IsAbs(home) {
		return filepath.Join(home, ".local", "state", "iarsee", "duet-v1.sock"), nil
	}
	return "", errors.New("XDG_RUNTIME_DIR, XDG_STATE_HOME, or HOME must be set to an absolute path")
}

func ensurePrivateDir(dir string, uid uint32) error {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	info, err := os.Lstat(dir)
	if err != nil {
		return err
	}
	if info.Mode()&os.ModeSymlink != 0 || !info.IsDir() {
		return errors.New("socket directory is not a regular directory")
	}
	st, ok := info.Sys().(*syscall.Stat_t)
	if !ok || st.Uid != uid {
		return errors.New("socket directory is not owned by current user")
	}
	if err := os.Chmod(dir, 0o700); err != nil {
		return err
	}
	return nil
}

func verifyPeerUID(conn *net.UnixConn, expectedUID uint32) bool {
	raw, err := conn.SyscallConn()
	if err != nil {
		return false
	}
	var ok bool
	_ = raw.Control(func(fd uintptr) {
		cred, err := unix.GetsockoptUcred(int(fd), unix.SOL_SOCKET, unix.SO_PEERCRED)
		ok = err == nil && cred.Uid == expectedUID
	})
	return ok
}

func listenLocal(path string) (net.Listener, error) {
	uid := uint32(os.Geteuid())
	if err := ensurePrivateDir(filepath.Dir(path), uid); err != nil {
		return nil, err
	}
	if info, err := os.Lstat(path); err == nil {
		if info.Mode()&os.ModeSocket == 0 {
			return nil, errors.New("existing path is not a socket")
		}
		if probe, err := net.DialTimeout("unix", path, 100*time.Millisecond); err == nil {
			probe.Close()
			return nil, errors.New("duet socket already in use")
		}
		if err := os.Remove(path); err != nil {
			return nil, err
		}
	}
	oldMask := syscall.Umask(0o177)
	ln, err := net.Listen("unix", path)
	syscall.Umask(oldMask)
	if err != nil {
		return nil, err
	}
	if err := os.Chmod(path, 0o600); err != nil {
		ln.Close()
		_ = os.Remove(path)
		return nil, err
	}
	return &socketListener{Listener: ln, path: path}, nil
}

type socketListener struct {
	net.Listener
	path string
	once sync.Once
}

func (l *socketListener) Close() error {
	var err error
	l.once.Do(func() {
		err = l.Listener.Close()
		_ = os.Remove(l.path)
	})
	return err
}

func requestLocal(a action) snapshot {
	path, err := socketPath()
	if err != nil {
		return snapshot{}
	}
	return requestSocket(path, a)
}

func requestSocket(path string, a action) snapshot {
	uid := uint32(os.Geteuid())
	info, err := os.Lstat(path)
	if err != nil || info.Mode()&os.ModeSocket == 0 {
		return snapshot{}
	}
	st, ok := info.Sys().(*syscall.Stat_t)
	if !ok || st.Uid != uid || info.Mode().Perm()&0o077 != 0 {
		return snapshot{}
	}
	ctx, cancel := context.WithTimeout(context.Background(), pipeTimeout)
	defer cancel()
	var d net.Dialer
	rawConn, err := d.DialContext(ctx, "unix", path)
	if err != nil {
		return snapshot{}
	}
	defer rawConn.Close()
	uconn, ok := rawConn.(*net.UnixConn)
	if !ok || !verifyPeerUID(uconn, uid) {
		return snapshot{}
	}
	deadline, _ := ctx.Deadline()
	if uconn.SetDeadline(deadline) != nil || !writeFrame(uconn, []byte{byte(a)}) {
		return snapshot{}
	}
	var reply [4]byte
	if _, err := io.ReadFull(uconn, reply[:]); err != nil || reply[0] != 1 ||
		light(reply[1]) > isReady || light(reply[2]) > isReady || reply[3] > 1 {
		return snapshot{}
	}
	return snapshot{connected: true, local: light(reply[1]), peer: light(reply[2]), limited: reply[3] == 1}
}

func serveLocal(s *session, ln net.Listener) {
	for s.ctx.Err() == nil {
		conn, err := ln.Accept()
		if err != nil {
			return
		}
		stop := serveLocalRequest(s, conn)
		conn.Close()
		if stop {
			return
		}
	}
}

func serveLocalRequest(s *session, conn net.Conn) bool {
	uconn, ok := conn.(*net.UnixConn)
	if !ok || !verifyPeerUID(uconn, uint32(os.Geteuid())) {
		return false
	}
	if uconn.SetDeadline(time.Now().Add(pipeTimeout)) != nil {
		return false
	}
	var msg [1]byte
	if _, err := io.ReadFull(uconn, msg[:]); err != nil {
		return false
	}
	a := action(msg[0])
	if a < refresh || a > end {
		return false
	}
	state := s.apply(a)
	var reply [4]byte
	if state.connected {
		reply = [4]byte{1, byte(state.local), byte(state.peer), 0}
		if state.limited {
			reply[3] = 1
		}
	}
	if writeFrame(uconn, reply[:]) {
		// Keep the instance up until the client reads the response and closes.
		_, _ = uconn.Read(msg[:])
	}
	if a == end {
		s.cancel()
		return true
	}
	return false
}
