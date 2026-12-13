// Package agent owns one ACP child process and exposes the
// session operations the bridge needs. It connects on first use or through
// Keep, and reconnects on the next use or by Keep after the transport closes.
package agent

import (
	"context"
	"errors"
	"log/slog"
	"slices"
	"sync"
	"time"

	"github.com/baiyuqing/otto/chat-connector/internal/metrics"
	"github.com/coder/acp-go-sdk"
)

const (
	stderrLines     = 20
	stderrLineBytes = 64 << 10 // longest stderr line kept before a forced split
	minDelay        = time.Second
	maxDelay        = 60 * time.Second
	resetAfter      = 60 * time.Second
	exitWait        = 5 * time.Second
	closeTimeout    = 10 * time.Second
	// initializeTimeout bounds the ACP initialize call.
	initializeTimeout = 30 * time.Second
	// waitDelay bounds cmd.Wait after the child exits while a descendant
	// still holds its pipes.
	waitDelay = 3 * time.Second
)

// ErrNotOpen is returned by Prompt when the session is not open in the
// current agent process, for example after a restart. Call Load first.
var ErrNotOpen = errors.New("session is not open in the agent process")

// ErrClosed is returned after Close.
var ErrClosed = errors.New("agent is closed")

// ExitError reports that the agent process exited while a call was in
// flight (or before it could start). Stderr holds the last 20 lines. Error
// returns the status only: stderr can hold paths and provider error bodies,
// so callers log Stderr and never put it in a message for a chat.
type ExitError struct {
	Status string
	Stderr []string
}

func (e *ExitError) Error() string {
	return "agent process exited (" + e.Status + ")"
}

// Handler receives what the agent sends for a session. Update is called on
// one goroutine per process, in the order the agent sent the updates, after
// SessionUpdate queued them in an unbounded queue (updates.go), so a slow
// Update delays later updates, the end of Prompt and Load, and the start of
// Permission and extension calls that arrived after them, but never closes
// the connection. Permission may block; the SDK runs each request on its own
// goroutine, and it starts after Update returned for every update the agent
// sent before the request.
type Handler interface {
	Update(sessionID string, u acp.SessionUpdate)
	Permission(ctx context.Context, sessionID string, req acp.RequestPermissionRequest) acp.RequestPermissionResponse
}

// Options configure an Agent. Zero values of the hooks select production
// behavior.
type Options struct {
	Command []string         // program and arguments
	Dir     string           // working directory of the process and cwd of every session; absolute
	Env     []string         // child environment; nil inherits the connector's
	Metrics *metrics.Metrics // nil disables counting

	// Test hooks.
	Now         func() time.Time
	Sleep       func(ctx context.Context, d time.Duration) error
	CloseWait   time.Duration // time to wait after closing stdin before kill; default 10 s
	StderrLevel slog.Level    // level of agent stderr log lines; default info
}

// Agent is one ACP agent child process, safe for concurrent use.
type Agent struct {
	opts Options

	mu      sync.Mutex // guards the fields below; held while starting a process, never while waiting out a restart delay
	handler Handler
	// platforms are the configured platform names, sent at initialize as
	// _meta.otto.scheduleDelivery.
	platforms     []string
	deliveryChats []string
	cur           *process
	delay         time.Duration // restart delay owed after the last exit
	// backoffUntil is the earliest start time after an exit; zero when none.
	backoffUntil time.Time
	closed       bool
}

// New returns an Agent that has not started a process.
func New(opts Options) *Agent {
	if opts.Now == nil {
		opts.Now = time.Now
	}
	if opts.Sleep == nil {
		opts.Sleep = sleep
	}
	if opts.CloseWait == 0 {
		opts.CloseWait = closeTimeout
	}
	return &Agent{opts: opts}
}

// SetHandler must be called before the first session operation.
func (a *Agent) SetHandler(h Handler) {
	a.mu.Lock()
	a.handler = h
	a.mu.Unlock()
}

// SetPlatforms must be called before the first process starts.
func (a *Agent) SetPlatforms(names []string) {
	a.mu.Lock()
	a.platforms = slices.Clone(names)
	a.mu.Unlock()
}

// SetDeliveryChats scopes scheduled deliveries to admitted chat destinations.
// Call before connecting; an empty non-nil list explicitly disables delivery.
func (a *Agent) SetDeliveryChats(chats []string) {
	a.mu.Lock()
	a.deliveryChats = append([]string{}, chats...)
	a.mu.Unlock()
}

// Keep connects at once and after every exit of the process, using the
// restart delay of process, and calls onUp after each successful connect. It
// returns when ctx ends or the agent is closed. A failed start is retried
// after a delay that doubles from minDelay to maxDelay.
func (a *Agent) Keep(ctx context.Context, onUp func()) {
	var backoff time.Duration
	for ctx.Err() == nil {
		p, err := a.process(ctx)
		if err != nil {
			if ctx.Err() != nil || errors.Is(err, ErrClosed) {
				return
			}
			slog.Warn("connecting to agent failed", "error", err)
			backoff = restartDelay(backoff, 0)
			if a.opts.Sleep(ctx, backoff) != nil {
				return
			}
			continue
		}
		backoff = 0
		onUp()
		select {
		case <-p.exited:
		case <-ctx.Done():
			return
		}
	}
}

// New creates a session and returns its id.
func (a *Agent) New(ctx context.Context) (string, error) {
	p, err := a.process(ctx)
	if err != nil {
		return "", err
	}
	resp, err := p.conn.NewSession(ctx, acp.NewSessionRequest{Cwd: a.opts.Dir, McpServers: []acp.McpServer{}})
	if err != nil {
		return "", p.wrap(err)
	}
	p.setOpen(string(resp.SessionId))
	return string(resp.SessionId), nil
}

// Load opens session id in the current process; it returns nil at once when
// it is already open. Updates for id are dropped until the call returns,
// because they are the replayed history. An error that is not an *ExitError
// means the agent refused the load.
func (a *Agent) Load(ctx context.Context, id string) error {
	p, err := a.process(ctx)
	if err != nil {
		return err
	}
	p.loadMu.Lock()
	defer p.loadMu.Unlock()
	if !p.beginLoad(id) {
		return nil
	}
	// The SDK returns the response after all earlier notifications went
	// through SessionUpdate, so no replayed update arrives after this.
	_, err = p.conn.LoadSession(ctx, acp.LoadSessionRequest{SessionId: acp.SessionId(id), Cwd: a.opts.Dir, McpServers: []acp.McpServer{}})
	p.awaitUpdates(ctx)
	p.endLoad(id, err == nil)
	return p.wrap(err)
}

// List returns the first page of session/list for the agent's workspace. The
// agent decides the order and the page size (otto: newest first, 20).
func (a *Agent) List(ctx context.Context) ([]acp.SessionInfo, error) {
	p, err := a.process(ctx)
	if err != nil {
		return nil, err
	}
	resp, err := p.conn.ListSessions(ctx, acp.ListSessionsRequest{Cwd: &a.opts.Dir})
	if err != nil {
		return nil, p.wrap(err)
	}
	return resp.Sessions, nil
}

// Prompt sends text to session id and waits for the turn to end. ctx must
// not be cancelled to stop a turn: the agent ignores the SDK's request
// cancellation, so use Cancel and keep waiting.
func (a *Agent) Prompt(ctx context.Context, id, text string) (acp.StopReason, error) {
	return a.PromptWithChannel(ctx, id, text, "", "", "", "", text)
}

// PromptWithChannel sends structured channel metadata when the connected
// agent advertises support, and uses legacyText with older agents. chat is
// "<platform>:<chat id>" and is sent as _meta.otto.chat next to the channel.
// A non-empty requestID is sent as _meta.otto.requestId whether or not the
// agent advertises channelContext; it only correlates logs. A non-empty
// inputID is sent as _meta.otto.inputId, the idempotency key: Otto runs a
// prompt with an inputId it already received in this session once.
func (a *Agent) PromptWithChannel(ctx context.Context, id, text, channel, chat, requestID, inputID, legacyText string) (acp.StopReason, error) {
	p := a.live()
	if p == nil || !p.isOpen(id) {
		return "", ErrNotOpen
	}
	if !p.channelContext {
		text = legacyText
	}
	request := acp.PromptRequest{SessionId: acp.SessionId(id), Prompt: []acp.ContentBlock{acp.TextBlock(text)}}
	meta := map[string]any{}
	if p.channelContext && (channel == "telegram") {
		meta["channel"] = channel
		if chat != "" {
			meta["chat"] = chat
		}
	}
	if requestID != "" {
		meta["requestId"] = requestID
	}
	if inputID != "" {
		meta["inputId"] = inputID
	}
	if len(meta) > 0 {
		request.Meta = map[string]any{"otto": meta}
	}
	resp, err := p.conn.Prompt(ctx, request)
	// The reply chunks of the turn are in the update queue; the caller reads
	// the reply when Prompt returns.
	p.awaitUpdates(ctx)
	if err != nil {
		return "", p.wrap(err)
	}
	return resp.StopReason, nil
}

// Cancel sends session/cancel. It does nothing when no process is running.
func (a *Agent) Cancel(ctx context.Context, id string) error {
	p := a.live()
	if p == nil {
		return nil
	}
	return p.wrap(p.conn.Cancel(ctx, acp.CancelNotification{SessionId: acp.SessionId(id)}))
}

// Kill terminates the child process. The next operation starts a new one.
func (a *Agent) Kill() {
	if p := a.live(); p != nil {
		if p.cmd != nil {
			_ = p.cmd.Process.Kill()
		} else {
			_ = p.stdin.Close()
		}
		<-p.exited
	}
}

// Close closes the transport, waits up to CloseWait for the child to exit,
// then kills it. Later calls return ErrClosed.
func (a *Agent) Close() error {
	a.mu.Lock()
	a.closed = true
	p := a.cur
	a.mu.Unlock()
	if p == nil {
		return nil
	}
	_ = p.stdin.Close()
	select {
	case <-p.exited:
	case <-time.After(a.opts.CloseWait):
		slog.Warn("agent did not exit after stdin closed; killing", "wait", a.opts.CloseWait)
		if p.cmd != nil {
			_ = p.cmd.Process.Kill()
		} else {
			_ = p.stdin.Close()
		}
		<-p.exited
	}
	return nil
}

// live returns the running process, or nil.
func (a *Agent) live() *process {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.cur == nil || a.cur.isDone() {
		return nil
	}
	return a.cur
}

// process returns the running process, starting one first when needed. The
// restart waits until the previous process's exit time plus the current
// delay. a.mu is released while waiting; a.backoffUntil makes concurrent
// callers wait for the same deadline. The start itself runs under a.mu so
// two callers never start two processes.
func (a *Agent) process(ctx context.Context) (*process, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	for {
		if a.closed {
			return nil, ErrClosed
		}
		if a.cur != nil {
			if !a.cur.isDone() {
				return a.cur, nil
			}
			// The child is stopped when its connection closes; wait for
			// endedAt to be set.
			prev := a.cur
			a.mu.Unlock()
			<-prev.exited
			a.mu.Lock()
			if a.cur != prev {
				continue
			}
			a.opts.Metrics.AgentRestart()
			a.delay = restartDelay(a.delay, prev.endedAt.Sub(prev.startedAt))
			a.backoffUntil = prev.endedAt.Add(a.delay)
			if a.delay == 0 {
				a.backoffUntil = time.Time{}
			}
			a.cur = nil
		}
		until := a.backoffUntil
		if wait := until.Sub(a.opts.Now()); !until.IsZero() && wait > 0 {
			slog.Info("agent_restart_scheduled", "delay_ms", wait.Milliseconds())
			a.mu.Unlock()
			err := a.opts.Sleep(ctx, wait)
			a.mu.Lock()
			if err != nil {
				return nil, err
			}
			if a.backoffUntil.Equal(until) {
				a.backoffUntil = time.Time{}
			}
			continue
		}
		a.backoffUntil = time.Time{}
		break
	}
	p, err := a.start(ctx)
	if err == nil {
		a.opts.Metrics.AgentUp(1)
		go func() {
			<-p.exited
			a.opts.Metrics.AgentUp(-1)
		}()
	}
	return p, err
}
