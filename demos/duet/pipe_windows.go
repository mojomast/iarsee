package main

import (
	"context"
	"io"
	"net"
	"time"

	"github.com/Microsoft/go-winio"
	"golang.org/x/sys/windows"
)

const pipeTimeout = time.Second

func currentSID() (*windows.SID, error) {
	user, err := windows.GetCurrentProcessToken().GetTokenUser()
	if err != nil {
		return nil, err
	}
	return user.User.Sid, nil
}

func pipeName(sid *windows.SID) string {
	return `\\.\pipe\iarsee-duet-v1-` + sid.String()
}

func listenLocal(name string, sid *windows.SID) (net.Listener, error) {
	// The owner and sole allowed principal are the current user. go-winio
	// rejects remote clients and reserves the first instance of the name.
	id := sid.String()
	return winio.ListenPipe(name, &winio.PipeConfig{
		SecurityDescriptor: "O:" + id + "D:P(A;;GA;;;" + id + ")",
		InputBufferSize:    64,
		OutputBufferSize:   64,
	})
}

func requestLocal(a action) snapshot {
	sid, err := currentSID()
	if err != nil {
		return snapshot{}
	}
	return requestPipe(pipeName(sid), sid, a)
}

func requestPipe(name string, sid *windows.SID, a action) snapshot {
	ctx, cancel := context.WithTimeout(context.Background(), pipeTimeout)
	defer cancel()
	conn, err := winio.DialPipeAccessImpLevel(ctx, name,
		windows.GENERIC_READ|windows.GENERIC_WRITE, winio.PipeImpLevelAnonymous)
	if err != nil {
		return snapshot{}
	}
	defer conn.Close()
	handle, ok := conn.(interface{ Fd() uintptr })
	if !ok {
		return snapshot{}
	}
	sd, err := windows.GetSecurityInfo(windows.Handle(handle.Fd()), windows.SE_KERNEL_OBJECT,
		windows.OWNER_SECURITY_INFORMATION)
	if err != nil {
		return snapshot{}
	}
	owner, _, err := sd.Owner()
	if err != nil || !sid.Equals(owner) {
		return snapshot{}
	}
	deadline, _ := ctx.Deadline()
	if conn.SetDeadline(deadline) != nil || !writeFrame(conn, []byte{byte(a)}) {
		return snapshot{}
	}
	var reply [4]byte
	if _, err := io.ReadFull(conn, reply[:]); err != nil || reply[0] != 1 ||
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
	if conn.SetDeadline(time.Now().Add(pipeTimeout)) != nil {
		return false
	}
	var msg [1]byte
	if _, err := io.ReadFull(conn, msg[:]); err != nil {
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
	if writeFrame(conn, reply[:]) {
		// Keep the instance up until the client reads the response and closes.
		conn.Read(msg[:])
	}
	if a == end {
		s.cancel()
		return true
	}
	return false
}
