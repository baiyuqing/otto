package bridge

import (
	"fmt"
	"slices"
	"strings"
	"testing"
)

func TestApprovalButtonsBoundToRequest(t *testing.T) {
	t.Parallel()
	h := newHarness(t, setup{})
	h.say("perm:first")
	h.waitSent(1)
	first := h.plat.approvalID()
	click := func(chat, sender, id, text string) {
		m := h.msg(chat, sender, text)
		m.ApprovalID = id
		h.plat.deliver(m)
	}
	click("c1", "intruder", first, "/allow")
	click("c2", "u1", first, "/allow")
	click("c1", "u1", "wrong", "/allow")
	settle()
	if len(h.calls("perm:")) != 0 {
		t.Fatal("invalid callback answered request")
	}
	click("c1", "u1", first, "/allow")
	h.waitCall("perm:")
	h.waitFor(func() bool { h.plat.mu.Lock(); defer h.plat.mu.Unlock(); return len(h.plat.statuses) == 1 }, "card completion")
	// The turn is over when its reply arrives. A message sent before that is
	// guidance for the running turn, not a new prompt.
	h.waitFor(func() bool { return slices.Contains(h.plat.texts(), "outcome=allow_once") }, "end of the first turn")
	h.say("perm:second")
	h.waitFor(func() bool { h.plat.mu.Lock(); defer h.plat.mu.Unlock(); return len(h.plat.approvals) == 2 }, "second card")
	second := h.plat.approvalID()
	if first == second {
		t.Fatal("request ID reused")
	}
	click("c1", "u1", first, "/allow")
	settle()
	if len(h.calls("perm:")) != 1 {
		t.Fatal("old card answered new request")
	}
	click("c1", "u1", second, "/deny")
	h.waitFor(func() bool { return len(h.calls("perm:")) == 2 }, "deny")
	if got := h.calls("perm:"); got[0] != "perm:allow_once" || got[1] != "perm:reject_once" {
		t.Fatal(got)
	}
	click("c1", "u1", second, "/allow")
	settle()
	if len(h.calls("perm:")) != 2 {
		t.Fatal("duplicate callback reached agent")
	}
}

func TestApprovalCardFailureFallsBackToCommands(t *testing.T) {
	t.Parallel()
	h := newHarness(t, setup{})
	h.plat.mu.Lock()
	h.plat.cardErr = fmt.Errorf("card unavailable")
	h.plat.mu.Unlock()
	h.say("perm:ls")
	got := h.waitSent(1)
	if !strings.Contains(got[0], "Reply /allow or /deny") {
		t.Fatal(got)
	}
	h.say("/allow")
	h.waitCall("perm:")
	if h.calls("perm:")[0] != "perm:allow_once" {
		t.Fatal(h.calls("perm:"))
	}
}

func TestPersistentReadPermissionUsesExistingCards(t *testing.T) {
	t.Parallel()
	for _, tc := range []struct{ name, reply, want string }{
		{"allow", "/allow", "read_grant"},
		{"deny", "/deny", "reject_once"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			t.Parallel()
			h := newHarness(t, setup{})
			h.say("permread:Permanently allow reading /fixture; saved to read_paths")
			got := h.waitSent(1)
			if !strings.Contains(got[0], "Permanently allow reading /fixture") {
				t.Fatalf("card = %q", got[0])
			}
			// The only allow option is allow_always, so the card says so and
			// names the option's own title.
			if !strings.Contains(got[0], "This approval is permanent.") || !strings.Contains(got[0], `"Save read access"`) {
				t.Fatalf("card does not say the approval is permanent: %q", got[0])
			}
			h.plat.mu.Lock()
			labels := append([]string(nil), h.plat.approveLabels...)
			h.plat.mu.Unlock()
			if len(labels) != 1 || labels[0] != "Allow always" {
				t.Fatalf("approve button labels = %q, want [Allow always]", labels)
			}
			id := h.plat.approvalID()
			msg := h.msg("c1", "u1", tc.reply)
			msg.ApprovalID = id
			h.plat.deliver(msg)
			h.waitCall("perm:")
			if got := h.calls("perm:"); len(got) != 1 || got[0] != "perm:"+tc.want {
				t.Fatalf("agent outcomes = %q", got)
			}
			h.waitFor(func() bool { h.plat.mu.Lock(); defer h.plat.mu.Unlock(); return len(h.plat.statuses) == 1 }, "read card resolved")
			wantStatus := map[string]string{"allow": "Approved (always).", "deny": "Denied."}[tc.name]
			h.plat.mu.Lock()
			status := h.plat.statuses[0]
			h.plat.mu.Unlock()
			if status != wantStatus {
				t.Fatalf("status = %q, want %q", status, wantStatus)
			}
		})
	}
}

// With an allow_once option offered, the card does not claim to be permanent
// and the button is labelled Approve.
func TestAllowOnceCardIsNotLabelledPermanent(t *testing.T) {
	t.Parallel()
	h := newHarness(t, setup{})
	h.say("perm:ls")
	got := h.waitSent(1)
	if strings.Contains(got[0], "permanent") {
		t.Fatalf("allow_once card says permanent: %q", got[0])
	}
	h.plat.mu.Lock()
	labels := append([]string(nil), h.plat.approveLabels...)
	h.plat.mu.Unlock()
	if len(labels) != 1 || labels[0] != "Approve" {
		t.Fatalf("approve button labels = %q, want [Approve]", labels)
	}
}

// /allow in the chat on an allow_always-only request says the approval is
// permanent in its reply.
func TestAllowCommandOnAlwaysOnlyRequestSaysPermanent(t *testing.T) {
	t.Parallel()
	h := newHarness(t, setup{})
	h.say("permread:Permanently allow reading /fixture")
	h.waitSent(1)
	h.say("/allow")
	h.waitCall("perm:")
	h.waitFor(func() bool { return strings.Contains(strings.Join(h.plat.texts(), "|"), "Allowed always (permanent).") }, "permanent allow reply")
	if got := h.calls("perm:"); len(got) != 1 || got[0] != "perm:read_grant" {
		t.Fatalf("agent outcomes = %q", got)
	}
}

func (h *harness) sayInGroup(text string) {
	m := h.msg("c1", "u1", text)
	m.Group = true
	h.plat.deliver(m)
}

// In a group a bare /allow decides nothing and names the id to use. /allow
// with the request id from the card works, and /deny stays bare.
func TestGroupBareAllowIsRefused(t *testing.T) {
	t.Parallel()
	h := newHarness(t, setup{})
	h.sayInGroup("perm:rm -rf build")
	card := h.waitSent(1)[0]
	id := h.plat.approvalID()
	if !strings.Contains(card, "Request: "+id) || !strings.Contains(card, "/allow "+id) {
		t.Fatalf("card does not show the id for /allow <id>: %q", card)
	}
	h.sayInGroup("/allow")
	got := h.waitSent(2)
	if !strings.Contains(got[1], "In a group") || !strings.Contains(got[1], "/allow <id>") || !strings.Contains(got[1], `"Request:" line`) {
		t.Fatalf("refusal = %q", got[1])
	}
	settle()
	if calls := h.calls("perm:"); len(calls) != 0 {
		t.Fatalf("bare /allow in a group reached the agent: %q", calls)
	}
	h.sayInGroup("/allow wrong-id")
	settle()
	if calls := h.calls("perm:"); len(calls) != 0 {
		t.Fatalf("/allow with a wrong id answered the request: %q", calls)
	}
	h.sayInGroup("/allow " + id)
	h.waitCall("perm:")
	if calls := h.calls("perm:"); len(calls) != 1 || calls[0] != "perm:allow_once" {
		t.Fatalf("agent outcomes = %q", calls)
	}
}

func TestGroupBareDenyStillWorks(t *testing.T) {
	t.Parallel()
	h := newHarness(t, setup{})
	h.sayInGroup("perm:ls")
	h.waitSent(1)
	h.sayInGroup("/deny")
	h.waitCall("perm:")
	if calls := h.calls("perm:"); len(calls) != 1 || calls[0] != "perm:reject_once" {
		t.Fatalf("agent outcomes = %q", calls)
	}
}

// A private chat keeps bare /allow.
func TestPrivateBareAllowWorks(t *testing.T) {
	t.Parallel()
	h := newHarness(t, setup{})
	h.say("perm:ls")
	h.waitSent(1)
	h.say("/allow")
	h.waitCall("perm:")
	if calls := h.calls("perm:"); len(calls) != 1 || calls[0] != "perm:allow_once" {
		t.Fatalf("agent outcomes = %q", calls)
	}
}
