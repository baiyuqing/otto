package bridge

import (
	"context"
	"errors"
	"strings"
	"testing"

	"github.com/baiyuqing/otto/chat-connector/internal/agent"
)

func TestSharedCardsArePresentedOnlyToTheirExactOrigin(t *testing.T) {
	h := newHarness(t, setup{})
	c := h.b.chat(h.plat, "c1")
	request := agent.SharedApproval{
		ID: "request-a", Revision: 1, Title: "Review plan", State: "pending",
		PresentationOrigin: "chat:telegram:another-chat",
	}
	c.showApprovals(context.Background(), "session-a", []agent.SharedApproval{request})
	if got := h.plat.texts(); len(got) != 0 {
		t.Fatalf("unrelated approval was presented: %q", got)
	}
	request.PresentationOrigin = c.presentationOrigin()
	c.showApprovals(context.Background(), "session-a", []agent.SharedApproval{request})
	if got := h.plat.texts(); len(got) != 2 {
		t.Fatalf("matching approval was not presented once: %q", got)
	}
}

func TestSharedCardRetryKeepsDetailsAndDoesNotCloseAnInFlightDecision(t *testing.T) {
	h := newHarness(t, setup{})
	c := h.b.chat(h.plat, "c1")
	r := agent.SharedApproval{ID: "request-a", Revision: 1, Title: "Review plan", State: "pending", Blocking: true, PresentationOrigin: c.presentationOrigin()}
	r.Subject.Details = "Complete proposal"
	h.plat.mu.Lock()
	h.plat.cardErr = errors.New("temporary delivery failure")
	h.plat.mu.Unlock()
	ctx := context.Background()
	c.showApprovals(ctx, "session-a", []agent.SharedApproval{r})
	c.showApprovals(ctx, "session-a", []agent.SharedApproval{r})
	if len(h.plat.texts()) != 1 {
		t.Fatal("retry repeated the complete details message")
	}
	h.plat.mu.Lock()
	h.plat.cardErr = nil
	h.plat.mu.Unlock()
	c.showApprovals(ctx, "session-a", []agent.SharedApproval{r})
	c.showApprovals(ctx, "session-a", []agent.SharedApproval{r})
	if len(h.plat.texts()) != 2 {
		t.Fatal("card delivery was not retried once and deduplicated")
	}
	c.mu.Lock()
	c.sharedCards[r.ID].deciding = true
	c.mu.Unlock()
	c.showApprovals(ctx, "session-a", nil)
	h.plat.mu.Lock()
	closed := len(h.plat.statuses)
	h.plat.mu.Unlock()
	if closed != 0 {
		t.Fatal("a committed decision was closed before application completed")
	}
	c.mu.Lock()
	c.sharedCards[r.ID].deciding = false
	c.mu.Unlock()
	c.showApprovals(ctx, "session-a", nil)
	h.plat.mu.Lock()
	defer h.plat.mu.Unlock()
	if len(h.plat.statuses) != 1 {
		t.Fatal("an externally decided card did not close")
	}
}

// A decision on a shared card waits for a showApprovals call that is running,
// because that call stores the function that edits the card.
func TestSharedDecisionWaitsForRunningPublication(t *testing.T) {
	h := newHarness(t, setup{})
	c := h.b.chat(h.plat, "c1")
	r := agent.SharedApproval{ID: "request-a", Revision: 1, Title: "Review plan", State: "pending", PresentationOrigin: c.presentationOrigin()}
	c.showApprovals(context.Background(), "session-a", []agent.SharedApproval{r})
	c.mu.Lock()
	card := c.sharedCards[r.ID]
	c.mu.Unlock()
	if card == nil || card.finish == nil {
		t.Fatalf("card = %+v, want a published card", card)
	}
	// The chat is bound to another session, so a decision that runs ends with
	// the notice below and sends nothing to the agent.
	if err := h.b.opts.Store.SetSession(c.key, "session-b"); err != nil {
		t.Fatal(err)
	}
	c.approvalViewMu.Lock() // a showApprovals call in progress
	c.decideShared(card, true, "")
	settle()
	for _, text := range h.plat.texts() {
		if strings.Contains(text, "belongs to another session") {
			t.Fatal("the decision ran while a publication was in progress")
		}
	}
	c.approvalViewMu.Unlock()
	h.waitFor(func() bool {
		for _, text := range h.plat.texts() {
			if strings.Contains(text, "belongs to another session") {
				return true
			}
		}
		return false
	}, "decision after the publication")
}
