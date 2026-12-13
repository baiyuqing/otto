package bridge

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"fmt"
	"log/slog"
	"strings"
	"time"

	"github.com/coder/acp-go-sdk"
)

func (c *chat) cmdNew(m Message) {
	c.mu.Lock()
	if err := c.b.opts.Store.SetSession(c.key, ""); err != nil {
		slog.Warn("clearing session id failed", "chat", c.key, "error", err)
	}
	c.cancelReboundApprovalDialogueLocked()
	c.mu.Unlock()
	c.notify(m.MessageID, "The next message starts a new session.")
}

func (c *chat) cmdStop(m Message) {
	c.mu.Lock()
	wasRunning := c.requestStopLocked()
	if !wasRunning && c.dialogue == nil {
		c.mu.Unlock()
		c.notify(m.MessageID, "Nothing is running.")
		return
	}
	c.queue = nil
	c.stopTaskControlLocked()
	c.stopApprovalDialogueLocked()

	sid := c.sid
	if c.perm != nil {
		c.perm.decided <- cancel
	}
	for _, queued := range c.permQueue {
		queued.decided <- cancel
	}
	c.perm, c.permQueue = nil, nil
	c.mu.Unlock()
	// The running turn replies "Stopped." when the prompt returns
	// cancelled. ponytail: a cancel that reaches the agent before its
	// session/prompt request is ignored by it; the turn then runs to the end.
	if wasRunning && sid != "" {
		go func() {
			ctx, stop := context.WithTimeout(c.b.workCtx, 10*time.Second)
			defer stop()
			if err := c.b.opts.Agent.Cancel(ctx, sid); err != nil {
				slog.Warn("session/cancel failed", "chat", c.key, "error", err)
			}
		}()
	} else if !wasRunning {
		c.notify(m.MessageID, "Stopped.")
	}
}

func (c *chat) cmdSteer(m Message, guidance string) {
	if guidance == "" {
		c.notify(m.MessageID, "Usage: /steer <guidance>")
		return
	}
	if len(guidance) > 32_000 {
		c.notify(m.MessageID, "Guidance is too long; limit is 32000 bytes.")
		return
	}
	m.Text = guidance
	c.mu.Lock()
	if c.perm != nil || c.approvalDialogueAvailableLocked() || c.taskControlPhaseLocked() != taskControlActive || c.sid == "" {
		c.mu.Unlock()
		c.notify(m.MessageID, "/steer only works during an active task without a pending approval.")
		return
	}
	accepted := c.enqueueTaskControlLocked(controlItem{message: m, steer: true, text: guidance})
	c.mu.Unlock()
	if !accepted {
		c.notify(m.MessageID, fmt.Sprintf("Active-task control queue is full (%d messages); guidance was not accepted.", c.b.opts.QueueLimit))
	}
}

func (c *chat) cmdQueue(m Message, prompt string) {
	if prompt == "" {
		c.notify(m.MessageID, "Usage: /queue <prompt>")
		return
	}
	if len(prompt) > 32_000 {
		c.notify(m.MessageID, "Prompt is too long; limit is 32000 bytes.")
		return
	}
	if m.Attachment {
		c.notify(m.MessageID, "Attachments are not supported and were ignored.")
	}
	m.Text = prompt
	if c.enqueue(m) {
		c.notify(m.MessageID, "Accepted as a separate prompt; its answer will be sent separately.")
	}
}

// pendingPermission reports whether id is the id of the chat's pending
// permission request.
func (c *chat) pendingPermission(id string) bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.perm != nil && c.perm.id == id
}

// advancePermLocked ends the shown permission request: the oldest queued
// request, if any, becomes the shown one and its askPermission goroutine
// posts the card. c.mu is held.
func (c *chat) advancePermLocked() {
	c.perm = nil
	if len(c.permQueue) == 0 {
		return
	}
	c.perm = c.permQueue[0]
	c.permQueue = c.permQueue[1:]
	close(c.perm.shown)
}

// dequeuePermLocked removes perm from the queue and reports whether it was
// there. c.mu is held.
func (c *chat) dequeuePermLocked(perm *permission) bool {
	for i, queued := range c.permQueue {
		if queued == perm {
			c.permQueue = append(c.permQueue[:i], c.permQueue[i+1:]...)
			return true
		}
	}
	return false
}

func (c *chat) cmdDecide(m Message, ok bool) {
	c.mu.Lock()
	perm := c.perm
	if m.ApprovalID != "" && (perm == nil || perm.id != m.ApprovalID) {
		c.mu.Unlock()
		c.notify("", "This approval request is no longer pending.")
		return
	}
	if perm != nil {
		c.advancePermLocked()
	}
	c.mu.Unlock()
	if perm == nil {
		c.notify(m.MessageID, "No pending request.")
		return
	}
	if ok {
		perm.decided <- allow
		if perm.always {
			c.notify(m.MessageID, "Allowed always (permanent).")
		} else {
			c.notify(m.MessageID, "Allowed.")
		}
	} else {
		perm.decided <- deny
		c.notify(m.MessageID, "Denied.")
	}
}

func (c *chat) askPermission(ctx context.Context, req acp.RequestPermissionRequest) acp.RequestPermissionResponse {
	cancelled := acp.RequestPermissionResponse{Outcome: acp.NewRequestPermissionOutcomeCancelled()}
	pick := func(kind acp.PermissionOptionKind) (acp.PermissionOption, bool) {
		for _, o := range req.Options {
			if o.Kind == kind {
				return o, true
			}
		}
		return acp.PermissionOption{}, false
	}
	// /allow and the Approve button choose allow_once. Otto's sandbox read
	// request offers only allow_always, which is then the choice, and the card
	// says that the approval is permanent.
	allowOpt, okA := pick(acp.PermissionOptionKindAllowOnce)
	if !okA {
		allowOpt, okA = pick(acp.PermissionOptionKindAllowAlways)
	}
	allowID := allowOpt.OptionId
	always := okA && allowOpt.Kind == acp.PermissionOptionKindAllowAlways
	denyOpt, okD := pick(acp.PermissionOptionKindRejectOnce)
	denyID := denyOpt.OptionId
	if !okA || !okD {
		slog.Warn("permission request lacks allow or reject_once option", "chat", c.key)
		return cancelled
	}
	var nonce [16]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		return cancelled
	}
	perm := &permission{id: hex.EncodeToString(nonce[:]), decided: make(chan decision, 1), shown: make(chan struct{}), always: always}
	c.mu.Lock()
	if c.perm != nil {
		// Another request is pending: wait for it to be decided, cancelled
		// or answered elsewhere. A request whose context ends while it waits
		// is removed and never gets a card. /stop cancels it too.
		c.permQueue = append(c.permQueue, perm)
		c.mu.Unlock()
		select {
		case <-perm.shown:
		case <-perm.decided:
			return cancelled
		case <-ctx.Done():
			c.mu.Lock()
			if c.dequeuePermLocked(perm) {
				c.mu.Unlock()
				return cancelled
			}
			c.mu.Unlock()
			select {
			case <-perm.shown:
			default:
				return cancelled // /stop took it
			}
		}
		if ctx.Err() != nil {
			// Shown at the moment its context ended: no card.
			c.mu.Lock()
			if c.perm == perm {
				c.advancePermLocked()
			}
			c.mu.Unlock()
			return cancelled
		}
	} else {
		c.perm = perm
		c.mu.Unlock()
	}

	title := "(unnamed tool call)"
	if req.ToolCall.Title != nil {
		title = *req.ToolCall.Title
	}
	text := title + "\n\nRequest: " + perm.id
	approveLabel, approvedStatus := "Approve", "Approved."
	if always {
		approveLabel, approvedStatus = "Allow always", "Approved (always)."
		text += fmt.Sprintf("\n\nThis approval is permanent. Allow always selects the option %q.", allowOpt.Name)
	}
	text += "\n\nReply /allow or /deny. In a group, reply /allow " + perm.id + "."
	status := "Denied / expired."
	if p, ok := c.p.(ApprovalPlatform); ok {
		finish, err := p.SendApproval(ctx, c.id, perm.id, text, approveLabel)
		if err != nil {
			slog.Warn("approval card send failed", "chat", c.key, "error", err)
			c.send(ctx, "", text)
		} else {
			defer func() {
				cleanup, stop := context.WithTimeout(context.Background(), 10*time.Second)
				defer stop()
				if err := finish(cleanup, status); err != nil {
					slog.Warn("approval card update failed", "chat", c.key, "error", err)
				}
			}()
		}
	} else {
		c.send(ctx, "", text)
	}

	timer := time.NewTimer(c.b.opts.PermissionTimeout)
	defer timer.Stop()
	select {
	case d := <-perm.decided:
		switch d {
		case allow:
			status = approvedStatus
			return acp.RequestPermissionResponse{Outcome: acp.NewRequestPermissionOutcomeSelected(allowID)}
		case deny:
			status = "Denied."
			return acp.RequestPermissionResponse{Outcome: acp.NewRequestPermissionOutcomeSelected(denyID)}
		}
		status = "Cancelled."
		return cancelled
	case <-timer.C:
	case <-ctx.Done():
	}
	// Timeout or connection end. When /allow, /deny or /stop already took the
	// request (c.perm != perm), its decision is on its way.
	c.mu.Lock()
	taken := c.perm != perm
	if !taken {
		c.advancePermLocked()
	}
	c.mu.Unlock()
	if taken {
		switch <-perm.decided {
		case allow:
			status = approvedStatus
			return acp.RequestPermissionResponse{Outcome: acp.NewRequestPermissionOutcomeSelected(allowID)}
		case cancel:
			status = "Cancelled."
			return cancelled
		}
		status = "Denied."
		return acp.RequestPermissionResponse{Outcome: acp.NewRequestPermissionOutcomeSelected(denyID)}
	}
	if ctx.Err() != nil {
		status = "Closed; answered elsewhere or cancelled."
	}
	switch {
	case ctx.Err() == nil:
		c.send(ctx, "", "Permission request timed out; denied.")
	case context.Cause(ctx) == context.Canceled && c.b.workCtx.Err() == nil:
		// The SDK cancels a request context with the cause context.Canceled
		// only for $/cancel_request; a closed connection ends it with the
		// connection's error. /stop, /allow and /deny took the request above
		// (taken), and shutdown cancels workCtx, so neither reaches here.
		c.send(c.b.workCtx, "", "permission request answered elsewhere")
	}
	return acp.RequestPermissionResponse{Outcome: acp.NewRequestPermissionOutcomeSelected(denyID)}
}

// cmdSessions lists up to 10 sessions of the agent's workspace.
func (c *chat) cmdSessions(m Message) {
	go func() {
		ctx, stop := context.WithTimeout(c.b.workCtx, 30*time.Second)
		defer stop()
		list, err := c.b.opts.Agent.List(ctx)
		if err != nil {
			c.send(c.b.workCtx, m.MessageID, "Error: session/list failed: "+c.errorDetail("session/list", err))
			return
		}
		if len(list) == 0 {
			c.send(c.b.workCtx, m.MessageID, "No sessions.")
			return
		}
		cur := c.b.opts.Store.Session(c.key)
		var sb strings.Builder
		for i, s := range list[:min(len(list), maxListed)] {
			if i > 0 {
				sb.WriteByte('\n')
			}
			id := string(s.SessionId)
			mark := " "
			if id == cur {
				mark = "*"
			}
			fmt.Fprintf(&sb, "%s %s  %s  %s", mark, id[:min(len(id), 8)], updated(s), title(s))
		}
		c.send(c.b.workCtx, m.MessageID, sb.String())
	}()
}

const (
	maxListed    = 10
	minPrefix    = 4
	fullIDLength = 32
)

func title(s acp.SessionInfo) string {
	if s.Title == nil || *s.Title == "" {
		return "(untitled)"
	}
	return *s.Title
}

// updated formats UpdatedAt (RFC 3339) in the zone it carries.
func updated(s acp.SessionInfo) string {
	if s.UpdatedAt == nil {
		return "-"
	}
	t, err := time.Parse(time.RFC3339, *s.UpdatedAt)
	if err != nil {
		return *s.UpdatedAt
	}
	return t.Format("2006-01-02 15:04")
}

// cmdUse binds the chat to a session: it resolves id (the full id or a unique
// prefix of a session that session/list returns), sends session/load and
// stores the binding. An id that session/list does not return is refused.
func (c *chat) cmdUse(m Message, arg string) {
	c.mu.Lock()
	if !c.beginSwitchLocked() {
		c.mu.Unlock()
		c.notify(m.MessageID, "A message is running or queued; /use is refused. Send /stop first.")
		return
	}
	c.mu.Unlock()
	go func() {
		defer func() {
			c.mu.Lock()
			c.finishSwitchLocked()
			c.mu.Unlock()
		}()
		reply := func(text string) { c.send(c.b.workCtx, m.MessageID, text) }
		if arg == "" {
			reply("Usage: /use <session id>")
			return
		}
		if len(arg) < minPrefix {
			reply(fmt.Sprintf("A session id prefix needs at least %d characters.", minPrefix))
			return
		}
		ctx, stop := context.WithTimeout(c.b.workCtx, 2*time.Minute)
		defer stop()
		list, err := c.b.opts.Agent.List(ctx)
		if err != nil {
			reply("Error: session/list failed: " + c.errorDetail("session/list", err))
			return
		}
		var found []acp.SessionInfo
		for _, s := range list {
			id := string(s.SessionId)
			if id == arg || len(arg) < fullIDLength && strings.HasPrefix(id, arg) {
				found = append(found, s)
			}
		}
		var id string
		switch {
		case len(found) > 1:
			reply(fmt.Sprintf("%q matches %d sessions; use more characters.", arg, len(found)))
			return
		case len(found) == 1:
			id = string(found[0].SessionId)
		case len(arg) < fullIDLength:
			reply(fmt.Sprintf("No listed session starts with %q.", arg))
			return
		default:
			// Otto lists only the newest 20 sessions of the workspace, so an
			// id that is not listed may be an older session of the workspace.
			// It is refused anyway: a chat binds only to sessions /sessions shows.
			reply(fmt.Sprintf("No listed session has the id %q. /use accepts only sessions that /sessions lists.", arg))
			return
		}
		if err := c.b.load(ctx, id); err != nil {
			reply("Error: could not load session " + id + ": " + c.errorDetail("load session", err))
			return
		}
		c.mu.Lock()
		if err := c.b.opts.Store.SetSession(c.key, id); err != nil {
			slog.Warn("saving session id failed", "chat", c.key, "error", err)
		}
		c.cancelReboundApprovalDialogueLocked()
		c.mu.Unlock()
		reply("Using session " + id + ": " + title(found[0]))
	}()
}

// chatInputID is the idempotency key Otto receives for a chat message:
// chat:<platform>:<chat id>:<message id>, so a platform redelivery or a
// connector retry after a restart runs the message once. Characters outside
// Otto's input-id alphabet become '_'; it is empty without a message id or
// when longer than 128 bytes.
func chatInputID(m Message) string {
	if m.MessageID == "" {
		return ""
	}
	raw := "chat:" + m.Platform + ":" + m.ChatID + ":" + m.MessageID
	if len(raw) > 128 {
		return ""
	}
	out := []byte(raw)
	for i, c := range out {
		ok := c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' ||
			c == '.' || c == '_' || c == ':' || c == '-'
		if !ok {
			out[i] = '_'
		}
	}
	return string(out)
}
