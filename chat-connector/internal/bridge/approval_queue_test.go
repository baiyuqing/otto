package bridge

import (
	"slices"
	"strings"
	"testing"

	"github.com/baiyuqing/otto/chat-connector/internal/agent/fake"
)

func (h *harness) approvalCount() int {
	h.plat.mu.Lock()
	defer h.plat.mu.Unlock()
	return len(h.plat.approvals)
}

func (h *harness) waitQueuedPermissions(c *chat, n int) {
	h.t.Helper()
	h.waitFor(func() bool {
		c.mu.Lock()
		defer c.mu.Unlock()
		return len(c.permQueue) == n
	}, "queued permission requests")
}

// A permission request that arrives while another is pending waits and gets
// its card when the shown one is decided. Requests are shown in arrival
// order, a bare /allow in a private chat decides the shown card only, and
// both requests get their own answer.
func TestConcurrentPermissionRequestsAreShownInOrder(t *testing.T) {
	t.Parallel()
	h := newHarness(t, setup{})
	c := h.b.chat(h.plat, "c1")
	h.say("permpair:a|b")
	h.waitFor(func() bool { return h.approvalCount() == 1 }, "first card")
	if err := fake.Release(h.dir); err != nil {
		t.Fatal(err)
	}
	h.waitQueuedPermissions(c, 1)
	settle()
	if h.approvalCount() != 1 {
		t.Fatalf("second request got a card while the first is pending")
	}
	if got := h.calls("permpair:"); len(got) != 0 {
		t.Fatalf("agent got an answer before any decision: %q", got)
	}
	// A bare /allow decides the first card, not the queued request.
	h.say("/allow")
	h.waitFor(func() bool { return h.approvalCount() == 2 }, "second card")
	texts := h.plat.texts()
	if !strings.HasPrefix(texts[0], "a\n\nRequest:") {
		t.Fatalf("first card = %q", texts[0])
	}
	h.plat.mu.Lock()
	first, second := h.plat.approvals[0], h.plat.approvals[1]
	h.plat.mu.Unlock()
	if first == second {
		t.Fatal("both requests have the same id")
	}
	// The decided card is not accepted any more, the shown one is.
	click := func(id, text string) {
		m := h.msg("c1", "u1", text)
		m.ApprovalID = id
		h.plat.deliver(m)
	}
	click(first, "/allow")
	settle()
	if got := h.calls("permpair:"); !slices.Equal(got, []string{"permpair:a:allow_once"}) {
		t.Fatalf("agent answers after the stale click = %q", got)
	}
	click(second, "/deny")
	h.waitFor(func() bool { return len(h.calls("permpair:")) == 2 }, "second answer")
	if got := h.calls("permpair:"); !slices.Equal(got, []string{"permpair:a:allow_once", "permpair:b:reject_once"}) {
		t.Fatalf("agent answers = %q", got)
	}
}

// A queued request whose context ends is removed and never gets a card, and
// the shown request is not affected.
func TestQueuedPermissionRequestCancelledGetsNoCard(t *testing.T) {
	t.Parallel()
	h := newHarness(t, setup{})
	c := h.b.chat(h.plat, "c1")
	h.say("permpair:a|b|cancelb")
	h.waitFor(func() bool { return h.approvalCount() == 1 }, "first card")
	if err := fake.Release(h.dir); err != nil {
		t.Fatal(err)
	}
	h.waitQueuedPermissions(c, 1)
	h.waitQueuedPermissions(c, 0) // the agent cancels request b 200 ms after sending it
	h.waitFor(func() bool { return slices.Contains(h.calls("permpair:"), "permpair:b:cancelled") }, "cancelled answer")
	first := h.plat.approvalID()
	m := h.msg("c1", "u1", "/allow")
	m.ApprovalID = first
	h.plat.deliver(m)
	h.waitFor(func() bool { return len(h.calls("permpair:")) == 2 }, "first answer")
	settle()
	if n := h.approvalCount(); n != 1 {
		t.Fatalf("cards = %d, want only the first", n)
	}
	if got := h.calls("permpair:"); !slices.Equal(got, []string{"permpair:b:cancelled", "permpair:a:allow_once"}) {
		t.Fatalf("agent answers = %q", got)
	}
	for _, text := range h.plat.texts() {
		if strings.Contains(text, "answered elsewhere") {
			t.Fatalf("a queued request that never had a card produced the notice %q", text)
		}
	}
}

// /stop cancels the shown request and the queued ones.
func TestStopCancelsQueuedPermissionRequests(t *testing.T) {
	t.Parallel()
	h := newHarness(t, setup{})
	c := h.b.chat(h.plat, "c1")
	h.say("permpair:a|b")
	h.waitFor(func() bool { return h.approvalCount() == 1 }, "first card")
	if err := fake.Release(h.dir); err != nil {
		t.Fatal(err)
	}
	h.waitQueuedPermissions(c, 1)
	h.say("/stop")
	h.waitFor(func() bool { return len(h.calls("permpair:")) == 2 }, "both answers")
	for _, got := range h.calls("permpair:") {
		if !strings.HasSuffix(got, ":cancelled") {
			t.Fatalf("answers = %q, want both cancelled", h.calls("permpair:"))
		}
	}
	if n := h.approvalCount(); n != 1 {
		t.Fatalf("cards = %d, want only the first", n)
	}
}
