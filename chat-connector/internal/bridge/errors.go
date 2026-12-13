package bridge

import (
	"errors"
	"log/slog"
	"strings"

	"github.com/baiyuqing/otto/chat-connector/internal/agent"
	"github.com/coder/acp-go-sdk"
)

// agentExitedText is the chat message for an agent process that exited. It
// carries the exit status only. The stderr tail goes to the log.
func agentExitedText(status string) string {
	return "The agent process exited (" + status + "). Details are in the connector log."
}

// errorDetail returns the part of err that may be shown in a chat and logs
// err at warn level with the chat identity. action names what failed and goes
// to the log only.
//
// Shown: the message of a JSON-RPC error that Otto returned (Otto redacts
// those), the connector's own sentinel errors and the application error
// text of an Otto approval decision. Everything else (transport errors,
// filesystem errors, child process output and other Go errors) is replaced
// with a fixed text. An agent exit shows the status only, and its stderr
// tail is logged.
func (c *chat) errorDetail(action string, err error) string {
	attrs := []any{"platform", c.p.Name(), "chat_id", c.id, "action", action, "error", err}
	var ee *agent.ExitError
	if errors.As(err, &ee) {
		attrs = append(attrs, "status", ee.Status, "stderr", strings.Join(ee.Stderr, "\n"))
		slog.Warn("chat_agent_exited", attrs...)
		return agentExitedText(ee.Status)
	}
	slog.Warn("chat_error", attrs...)
	var re *acp.RequestError
	if errors.As(err, &re) {
		return re.Message
	}
	var de *agent.DecisionError
	if errors.As(err, &de) {
		return de.Error()
	}
	for _, s := range []error{
		agent.ErrNotOpen, agent.ErrClosed, agent.ErrApprovalUnsupported, agent.ErrApprovalPolicyUnsupported,
		agent.ErrTaskControlUnsupported, agent.ErrSharedApprovalUnsupported,
	} {
		if errors.Is(err, s) {
			return s.Error()
		}
	}
	return "Internal error. Details are in the connector log."
}
