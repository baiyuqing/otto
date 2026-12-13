package agent

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"math"
	"os"
	"os/exec"
	"sync"
	"time"

	"github.com/coder/acp-go-sdk"
)

// restartDelay returns the delay before the next start. prev is the delay
// applied before the process that just exited and ran is how long that
// process ran: a run of resetAfter or longer clears the delay; a shorter one
// doubles it from minDelay up to maxDelay.
func restartDelay(prev, ran time.Duration) time.Duration {
	switch {
	case ran >= resetAfter:
		return 0
	case prev == 0:
		return minDelay
	default:
		return min(prev*2, maxDelay)
	}
}

func sleep(ctx context.Context, d time.Duration) error {
	t := time.NewTimer(d)
	defer t.Stop()
	select {
	case <-t.C:
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}

// process is one running (or exited) child.
type process struct {
	cmd   *exec.Cmd
	conn  *acp.ClientSideConnection
	stdin io.WriteCloser
	// writeFailed is closed when a write to stdin fails. The SDK reports
	// that as an ordinary internal error, possibly before the exit or the
	// end of stdout is observed.
	writeFailed chan struct{}
	tail        *tail
	stopOnce    sync.Once
	exited      chan struct{} // closed after Wait returns and endedAt is set

	startedAt        time.Time
	approvalDialogue bool
	sharedApprovals  bool
	approvalPolicy   bool
	channelContext   bool
	taskControl      bool
	// endedAt and waitErr are valid after exited is closed.
	endedAt time.Time
	waitErr error

	// updates carries session updates to the handler; nil without a handler.
	updates *updateQueue

	mu      sync.Mutex
	open    map[string]bool
	loading map[string]bool
	loadMu  sync.Mutex // serialize replay and publication of loaded sessions
}

// isDone reports whether the child has exited or the ACP connection has
// closed. The SDK closes the connection on overflow of its notification queue
// or an oversized line while the child keeps running.
func (p *process) isDone() bool {
	select {
	case <-p.exited:
		return true
	case <-p.conn.Done():
		return true
	default:
		return false
	}
}

func (p *process) isOpen(id string) bool {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.open[id]
}

func (p *process) setOpen(id string) {
	p.mu.Lock()
	p.open[id] = true
	p.mu.Unlock()
}

// beginLoad reports false when id is already open; otherwise it marks id as
// loading.
func (p *process) beginLoad(id string) bool {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.open[id] {
		return false
	}
	p.loading[id] = true
	return true
}

func (p *process) endLoad(id string, ok bool) {
	p.mu.Lock()
	delete(p.loading, id)
	if ok {
		p.open[id] = true
	}
	p.mu.Unlock()
}

func (p *process) isLoading(id string) bool {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.loading[id]
}

// wrap turns the error of a failed call into an *ExitError when the process
// has exited (or its stdout closed), and returns err unchanged otherwise.
func (p *process) wrap(err error) error {
	if err == nil {
		return nil
	}
	select {
	case <-p.conn.Done():
	case <-p.exited:
	case <-p.writeFailed:
	default:
		return err
	}
	select {
	case <-p.exited:
	case <-time.After(exitWait):
		return err
	}
	return p.exitError()
}

func (p *process) exitError() *ExitError {
	status := "exit status 0"
	if p.waitErr != nil {
		status = p.waitErr.Error()
	}
	return &ExitError{Status: status, Stderr: p.tail.lines()}
}

// stopGrace is the time a child gets after its stdin closes to exit before
// SIGKILL. A variable so tests can shorten it.
var stopGrace = stopGraceDefault

// stop closes the child's stdin and waits up to stopGrace for it to exit,
// then sends SIGKILL, and returns after the child has exited. Otto runs its
// cleanup on stdin EOF, which ends the sandboxed commands and MCP servers it
// started in their own process groups. The goroutine that calls cmd.Wait in
// start remains the only waiter: stop only observes p.exited. Concurrent
// calls share one stop; a process that already exited is not logged.
func (p *process) stop(reason string) {
	p.stopOnce.Do(func() {
		select {
		case <-p.exited:
			return
		default:
		}
		_ = p.stdin.Close()
		if p.cmd == nil {
			return
		}
		pid := p.cmd.Process.Pid
		t := time.NewTimer(stopGrace)
		defer t.Stop()
		select {
		case <-p.exited:
			slog.Info("agent_stopped", "pid", pid, "reason", reason, "grace", stopGrace)
		case <-t.C:
			slog.Warn("agent_killed_after_grace", "pid", pid, "reason", reason, "grace", stopGrace)
			_ = p.cmd.Process.Kill()
		}
	})
	if p.cmd != nil {
		<-p.exited
	}
}

// start launches the command and runs the ACP initialize handshake. On a
// handshake failure the process is left in a.cur, exited, so the next call
// applies the restart delay. a.mu is held.
func (a *Agent) start(ctx context.Context) (*process, error) {
	if len(a.opts.Command) == 0 {
		return nil, errors.New("agent command is empty")
	}
	cmd := exec.Command(a.opts.Command[0], a.opts.Command[1:]...)
	cmd.Dir = a.opts.Dir
	cmd.Env = a.opts.Env
	cmd.WaitDelay = waitDelay
	p := &process{cmd: cmd, exited: make(chan struct{}), writeFailed: make(chan struct{}), open: map[string]bool{}, loading: map[string]bool{}}
	p.tail = &tail{}
	cmd.Stderr = p.tail
	var err error
	if p.stdin, err = cmd.StdinPipe(); err != nil {
		return nil, err
	}
	// An os.Pipe instead of StdoutPipe: Wait closes StdoutPipe's reader when
	// the process exits, which can discard output the SDK has not read yet.
	stdoutR, stdoutW, err := os.Pipe()
	if err != nil {
		return nil, err
	}
	cmd.Stdout = stdoutW
	p.startedAt = a.opts.Now()
	if err := cmd.Start(); err != nil {
		stdoutR.Close()
		stdoutW.Close()
		return nil, fmt.Errorf("start agent: %w", err)
	}
	stdoutW.Close()
	slog.Info("agent_started", "pid", cmd.Process.Pid, "command", a.opts.Command[0])
	go func() {
		p.waitErr = cmd.Wait()
		p.endedAt = a.opts.Now()
		close(p.exited)
		slog.Warn("agent_exited", "status", p.exitError().Status)
	}()
	// No SetLogger: the receive goroutine reads the logger as soon as the
	// connection exists, and the SDK's default is slog.Default().
	p.conn = acp.NewClientSideConnection(&client{a: a, p: p, handler: a.handler}, &stdinWriter{p: p}, newReplayFilter(stdoutR, p))
	p.startUpdates(a.handler)
	go func() {
		<-p.conn.Done()
		stdoutR.Close()
		// A closed connection leaves the child unattached; stop it so
		// exited closes and the next call starts a new one.
		p.stop("connection closed")
	}()
	a.cur = p

	return a.initialize(ctx, p)
}

func (a *Agent) initialize(ctx context.Context, p *process) (*process, error) {
	ctx, cancel := context.WithTimeout(ctx, initializeTimeout)
	defer cancel()
	resp, err := p.conn.Initialize(ctx, acp.InitializeRequest{
		ProtocolVersion:    acp.ProtocolVersionNumber,
		ClientInfo:         &acp.Implementation{Name: "otto-connect"},
		ClientCapabilities: acp.ClientCapabilities{Meta: a.clientMeta()},
		Meta:               map[string]any{"otto": map[string]any{"approvals": map[string]any{"version": 1}}},
	})
	if err == nil && resp.ProtocolVersion != acp.ProtocolVersionNumber {
		err = fmt.Errorf("agent speaks ACP version %d, need %d", resp.ProtocolVersion, acp.ProtocolVersionNumber)
	}
	if err != nil {
		err = p.wrap(err)
		p.stop("initialize failed")
		var ee *ExitError
		if !errors.As(err, &ee) {
			return nil, fmt.Errorf("initialize agent: %w", err)
		}
		return nil, err
	}
	otto, _ := resp.AgentCapabilities.Meta["otto"].(map[string]any)
	p.approvalDialogue, _ = otto["approvalDialogue"].(bool)
	p.sharedApprovals = advertisesSharedApprovals(resp.AgentCapabilities.Meta)
	p.approvalPolicy = advertisesApprovalPolicy(resp.AgentCapabilities.Meta)
	p.channelContext, _ = otto["channelContext"].(bool)
	p.taskControl, _ = otto["taskControl"].(bool)
	return p, nil
}

// clientMeta returns _meta.otto.scheduleDelivery, or nil without platforms.
func (a *Agent) clientMeta() map[string]any {
	if len(a.platforms) == 0 {
		return map[string]any{"otto": map[string]any{"inputSource": "connector"}}
	}
	meta := map[string]any{"scheduleDelivery": a.platforms, "inputSource": "connector"}
	if a.deliveryChats != nil {
		meta["scheduleDeliveryChats"] = a.deliveryChats
	}
	return map[string]any{"otto": meta}
}

func advertisesSharedApprovals(meta map[string]any) bool {
	otto, _ := meta["otto"].(map[string]any)
	approvals, _ := otto["approvals"].(map[string]any)
	return approvals["version"] == float64(1) || approvals["version"] == 1
}

// stdinWriter writes to the process's stdin and closes writeFailed on the
// first failed write.
type stdinWriter struct {
	p    *process
	once sync.Once
}

func (w *stdinWriter) Write(b []byte) (int, error) {
	n, err := w.p.stdin.Write(b)
	if err != nil {
		w.once.Do(func() { close(w.p.writeFailed) })
	}
	return n, err
}

// client implements acp.Client for one process.
type client struct {
	a       *Agent
	p       *process
	handler Handler
}

func (c *client) SessionUpdate(_ context.Context, n acp.SessionNotification) error {
	if c.handler == nil {
		return nil
	}
	if c.p.isLoading(string(n.SessionId)) {
		// replayFilter dropped the replayed lines before the SDK read
		// them. This covers an update that raced the start of the load.
		if !keptDuringLoad(n.Update) {
			return nil
		}
	}
	// Only queue: the SDK closes the connection when its notification
	// queue overflows behind a slow handler.
	c.p.updates.push(string(n.SessionId), n.Update)
	return nil
}

// SessionNotice returns the plain text and passive-delivery origin of a valid
// Otto session notice. An empty origin is discoverable, not broadcast.
func SessionNotice(u acp.SessionUpdate) (string, string, bool) {
	text, otto, ok := ottoChunkMeta(u, "sessionNotice", "noticeId")
	if !ok {
		return "", "", false
	}
	origin, ok := otto["presentationOrigin"].(string)
	if !ok {
		return "", "", false
	}
	return text, origin, true
}

func ottoChunkMeta(u acp.SessionUpdate, flag, idKey string) (string, map[string]any, bool) {
	chunk := u.AgentMessageChunk
	if chunk == nil || chunk.Content.Text == nil {
		return "", nil, false
	}
	otto, ok := chunk.Meta["otto"].(map[string]any)
	if !ok || otto[flag] != true {
		return "", nil, false
	}
	id, ok := otto[idKey].(float64)
	if !ok || math.IsInf(id, 0) || math.IsNaN(id) || id < 1 || math.Trunc(id) != id {
		return "", nil, false
	}
	return chunk.Content.Text.Text, otto, true
}

// WakeReply returns the Markdown text of a valid Otto wake-turn reply, which
// Otto sends outside any prompt.
func WakeReply(u acp.SessionUpdate) (string, bool) {
	return ottoChunk(u, "wakeReply", "replyId")
}

// ottoChunk returns the text of an agent message chunk whose _meta.otto has
// flag == true and an integer idKey >= 1.
func ottoChunk(u acp.SessionUpdate, flag, idKey string) (string, bool) {
	text, _, ok := ottoChunkMeta(u, flag, idKey)
	return text, ok
}

func (c *client) RequestPermission(ctx context.Context, r acp.RequestPermissionRequest) (acp.RequestPermissionResponse, error) {
	if c.handler == nil {
		return acp.RequestPermissionResponse{Outcome: acp.NewRequestPermissionOutcomeCancelled()}, nil
	}
	c.p.awaitUpdates(ctx)
	return c.handler.Permission(ctx, string(r.SessionId), r), nil
}

// ExtensionHandler is implemented by a Handler that serves agent-to-client
// extension methods (names that start with "_").
type ExtensionHandler interface {
	Extension(ctx context.Context, method string, params json.RawMessage) (any, error)
}

// HandleExtensionMethod implements acp.ExtensionMethodHandler.
func (c *client) HandleExtensionMethod(ctx context.Context, method string, params json.RawMessage) (any, error) {
	c.p.awaitUpdates(ctx)
	if method == "_otto/local_commands/update" {
		var update struct {
			SessionID string `json:"sessionId"`
		}
		if json.Unmarshal(params, &update) == nil && c.p.isLoading(update.SessionID) {
			return map[string]any{}, nil
		}
	}
	if h, ok := c.handler.(ExtensionHandler); ok {
		return h.Extension(ctx, method, params)
	}
	return nil, acp.NewMethodNotFound(method)
}

var errNoCapability = errors.New("not supported: otto-connect advertises no fs or terminal capability")

func (*client) ReadTextFile(context.Context, acp.ReadTextFileRequest) (acp.ReadTextFileResponse, error) {
	return acp.ReadTextFileResponse{}, errNoCapability
}

func (*client) WriteTextFile(context.Context, acp.WriteTextFileRequest) (acp.WriteTextFileResponse, error) {
	return acp.WriteTextFileResponse{}, errNoCapability
}

func (*client) CreateTerminal(context.Context, acp.CreateTerminalRequest) (acp.CreateTerminalResponse, error) {
	return acp.CreateTerminalResponse{}, errNoCapability
}

func (*client) KillTerminal(context.Context, acp.KillTerminalRequest) (acp.KillTerminalResponse, error) {
	return acp.KillTerminalResponse{}, errNoCapability
}

func (*client) TerminalOutput(context.Context, acp.TerminalOutputRequest) (acp.TerminalOutputResponse, error) {
	return acp.TerminalOutputResponse{}, errNoCapability
}

func (*client) ReleaseTerminal(context.Context, acp.ReleaseTerminalRequest) (acp.ReleaseTerminalResponse, error) {
	return acp.ReleaseTerminalResponse{}, errNoCapability
}

func (*client) WaitForTerminalExit(context.Context, acp.WaitForTerminalExitRequest) (acp.WaitForTerminalExitResponse, error) {
	return acp.WaitForTerminalExitResponse{}, errNoCapability
}

// tail is the io.Writer behind the child's stderr. It keeps the last
// stderrLines complete lines and logs each one at debug level: the lines can
// hold paths, provider error bodies and prompt fragments. The connector sets
// no log level, so they are not written unless a build enables debug. When
// the process exits during a turn, the bridge logs the kept lines at warn.
type tail struct {
	mu   sync.Mutex
	buf  []byte
	last []string
}

func (t *tail) Write(b []byte) (int, error) {
	t.mu.Lock()
	defer t.mu.Unlock()
	t.buf = append(t.buf, b...)
	for {
		i := bytes.IndexByte(t.buf, '\n')
		if i < 0 {
			if len(t.buf) > stderrLineBytes {
				// No newline within the cap: record the cap-sized prefix as
				// one line and drop it from the buffer.
				t.add(string(t.buf[:stderrLineBytes]))
				t.buf = append(t.buf[:0], t.buf[stderrLineBytes:]...)
				continue
			}
			break
		}
		t.add(string(bytes.TrimRight(t.buf[:i], "\r")))
		t.buf = t.buf[i+1:]
	}
	return len(b), nil
}

func (t *tail) add(line string) {
	slog.Debug("agent stderr: " + line)
	t.last = append(t.last, line)
	if len(t.last) > stderrLines {
		t.last = t.last[1:]
	}
}

// lines returns the kept lines, including an unterminated last line.
func (t *tail) lines() []string {
	t.mu.Lock()
	defer t.mu.Unlock()
	out := append([]string(nil), t.last...)
	if len(t.buf) > 0 {
		out = append(out, string(t.buf))
		if len(out) > stderrLines {
			out = out[1:]
		}
	}
	return out
}
