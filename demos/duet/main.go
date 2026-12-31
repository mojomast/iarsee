package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"io"
	"os"
)

type event struct {
	Type  string `json:"type"`
	Label string `json:"label"`
}

type view struct {
	Lines []string `json:"lines"`
	Draft *string  `json:"draft"`
}

type action byte

const (
	refresh action = iota + 1
	ready
	wait
	end
)

type light byte

const (
	waiting light = iota
	isReady
)

func (l light) String() string {
	if l == isReady {
		return "Ready"
	}
	return "Waiting"
}

type snapshot struct {
	connected bool
	local     light
	peer      light
	limited   bool
}

func panel(e event, request func(action) snapshot) view {
	a := refresh
	draft := false
	switch e.Type {
	case "open":
	case "action":
		switch e.Label {
		case "Refresh":
		case "Ready":
			a = ready
		case "Wait":
			a = wait
		case "End":
			a = end
		case "Draft":
			draft = true
		default:
			return view{Lines: []string{"Use the Duet panel buttons."}}
		}
	default:
		return view{Lines: []string{"Use the Duet panel buttons."}}
	}
	s := request(a)
	if !s.connected {
		return view{Lines: []string{"Duet: no active session.", "Pair in a private terminal; then Refresh."}}
	}
	result := view{Lines: []string{"Duet: one trusted contact connected.",
		fmt.Sprintf("You: %s | Partner: %s", s.local, s.peer)}}
	if s.limited {
		result.Lines = append(result.Lines, "Update limit reached. Refresh to see current lights.")
	}
	if draft {
		text := fmt.Sprintf("Duet lights - me: %s; partner: %s.", s.local, s.peer)
		result.Draft = &text
	}
	return result
}

func serve(in io.Reader, out io.Writer, request func(action) snapshot) error {
	input := bufio.NewScanner(in)
	const maxPayload = 16 * 1024
	input.Buffer(make([]byte, 4096), maxPayload+2)
	output := json.NewEncoder(out)
	for input.Scan() {
		var e event
		if len(input.Bytes()) > maxPayload || json.Unmarshal(input.Bytes(), &e) != nil {
			if err := output.Encode(view{Lines: []string{"Invalid plugin event."}}); err != nil {
				return err
			}
			continue
		}
		if err := output.Encode(panel(e, request)); err != nil {
			return err
		}
	}
	return input.Err()
}

func main() {
	switch {
	case len(os.Args) == 1:
		if serve(os.Stdin, os.Stdout, requestLocal) != nil {
			os.Exit(1)
		}
	case len(os.Args) == 3 && os.Args[1] == "pair" &&
		(os.Args[2] == "host" || os.Args[2] == "join"):
		if !pair(os.Args[2] == "host") {
			os.Exit(1)
		}
	default:
		fmt.Fprintln(os.Stderr, "Usage: duet.exe [pair host | pair join]")
		os.Exit(2)
	}
}
