package bridge

import (
	"bytes"
	"errors"
	"fmt"
	"log/slog"
	"strings"
	"sync"
	"testing"

	"github.com/baiyuqing/otto/chat-connector/internal/agent"
	"github.com/coder/acp-go-sdk"
)

type lockedBuffer struct {
	mu sync.Mutex
	b  bytes.Buffer
}

func (l *lockedBuffer) Write(p []byte) (int, error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.b.Write(p)
}

func (l *lockedBuffer) String() string {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.b.String()
}

// captureLog replaces the default logger until the test ends. Tests that use
// it must not call t.Parallel.
func captureLog(t *testing.T) *lockedBuffer {
	t.Helper()
	buf := &lockedBuffer{}
	old := slog.Default()
	slog.SetDefault(slog.New(slog.NewTextHandler(buf, &slog.HandlerOptions{Level: slog.LevelDebug})))
	t.Cleanup(func() { slog.SetDefault(old) })
	return buf
}

// The agent's stderr never reaches the chat. The exit status goes to the chat
// and the stderr tail goes to the log at warn level with the chat id.
func TestAgentExitKeepsStderrOutOfChat(t *testing.T) {
	logs := captureLog(t)
	h := newHarness(t, setup{})
	h.say("a")
	h.waitSent(1)
	h.say("exit")
	h.waitSent(2)
	settle()
	for _, text := range h.plat.texts() {
		if strings.Contains(text, "fatal: boom") || strings.Contains(text, "stderr") {
			t.Fatalf("chat message %q contains agent stderr", text)
		}
	}
	var line string
	for _, l := range strings.Split(logs.String(), "\n") {
		if strings.Contains(l, "chat_agent_exited") {
			line = l
		}
	}
	if line == "" {
		t.Fatalf("no chat_agent_exited log line in:\n%s", logs.String())
	}
	for _, want := range []string{"level=WARN", "chat_id=c1", "fatal: boom", "exit status 3"} {
		if !strings.Contains(line, want) {
			t.Errorf("log line %q lacks %q", line, want)
		}
	}
}

func TestErrorDetail(t *testing.T) {
	logs := captureLog(t)
	c := &chat{p: &fakePlatform{name: "fake"}, id: "c1"}
	rpc := &acp.RequestError{Code: -32603, Message: "session not found", Data: map[string]any{"details": "/private/path"}}
	tests := []struct {
		name string
		err  error
		want string
	}{
		{"json-rpc message only", fmt.Errorf("wrap: %w", rpc), "session not found"},
		{"agent exit", &agent.ExitError{Status: "exit status 1", Stderr: []string{"secret"}}, "The agent process exited (exit status 1). Details are in the connector log."},
		{"sentinel", agent.ErrApprovalPolicyUnsupported, agent.ErrApprovalPolicyUnsupported.Error()},
		{"decision error", &agent.DecisionError{State: "approved", Application: "failed", Detail: "denied by policy"}, "Approval decision recorded as approved; application failed: denied by policy"},
		{"transport error", errors.New("write unix /home/u/.otto/sock: broken pipe"), "Internal error. Details are in the connector log."},
	}
	for _, tt := range tests {
		if got := c.errorDetail("test", tt.err); got != tt.want {
			t.Errorf("%s: errorDetail = %q, want %q", tt.name, got, tt.want)
		}
	}
	if strings.Contains(logs.String(), "level=INFO") || !strings.Contains(logs.String(), "/home/u/.otto/sock") {
		t.Errorf("raw error missing from the warn log:\n%s", logs.String())
	}
}
