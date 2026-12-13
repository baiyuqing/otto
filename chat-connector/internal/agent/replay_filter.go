package agent

import (
	"bufio"
	"bytes"
	"encoding/json"
	"io"

	"github.com/coder/acp-go-sdk"
)

// maxFilteredLine is the longest line the replay filter assembles. The SDK
// accepts lines up to 10 MiB. A longer line is passed on in pieces, which
// the filter does not recognize, and the SDK then reports it as too long.
const maxFilteredLine = 10 << 20

var sessionUpdateMethod = []byte(`"session/update"`)

// replayFilter sits between the child's stdout and the ACP SDK and removes
// the session/update lines that session/load replays (history), so the SDK
// never sees them. The SDK queues at most 1024 notifications for its one
// processing goroutine and closes the connection when its reader gets that
// far ahead. A replay is thousands of lines read back to back, so a
// processing goroutine that is descheduled for a moment is enough to close
// the connection, however cheap the handler is.
//
// A line is dropped when it is a session/update notification for a session
// that is loading and is not a wake reply or session notice. Every other line
// is passed unchanged, including lines that do not parse.
type replayFilter struct {
	p   *process
	br  *bufio.Reader
	out []byte // the rest of the line being handed to the SDK
}

func newReplayFilter(r io.Reader, p *process) *replayFilter {
	return &replayFilter{p: p, br: bufio.NewReaderSize(r, 64<<10)}
}

func (f *replayFilter) Read(b []byte) (int, error) {
	for len(f.out) == 0 {
		line, err := f.nextLine()
		if len(line) > 0 && !f.isReplay(line) {
			f.out = line
		}
		if err != nil && len(f.out) == 0 {
			return 0, err
		}
		if err != nil {
			break
		}
	}
	n := copy(b, f.out)
	f.out = f.out[n:]
	return n, nil
}

// nextLine returns the next line with its newline. At the end of the input it
// returns what is left and the error.
func (f *replayFilter) nextLine() ([]byte, error) {
	var line []byte
	for {
		chunk, err := f.br.ReadSlice('\n')
		line = append(line, chunk...)
		if err == bufio.ErrBufferFull && len(line) < maxFilteredLine {
			continue
		}
		if err == bufio.ErrBufferFull {
			err = nil
		}
		return line, err
	}
}

// isReplay reports whether line is a replayed session/update of a session
// that is being loaded.
func (f *replayFilter) isReplay(line []byte) bool {
	if !bytes.Contains(line, sessionUpdateMethod) {
		return false
	}
	var m struct {
		ID     json.RawMessage `json:"id"`
		Method string          `json:"method"`
		Params json.RawMessage `json:"params"`
	}
	if json.Unmarshal(line, &m) != nil || len(m.ID) != 0 || m.Method != "session/update" {
		return false
	}
	var n acp.SessionNotification
	if json.Unmarshal(m.Params, &n) != nil || !f.p.isLoading(string(n.SessionId)) {
		return false
	}
	return !keptDuringLoad(n.Update)
}

// keptDuringLoad reports whether an update of a loading session still goes
// to the handler: Otto sends wake replies and session notices outside the
// history.
func keptDuringLoad(u acp.SessionUpdate) bool {
	_, wake := WakeReply(u)
	_, _, notice := SessionNotice(u)
	return wake || notice
}
