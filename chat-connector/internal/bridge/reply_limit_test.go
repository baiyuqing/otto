package bridge

import (
	"strings"
	"testing"
	"unicode/utf8"
)

// A reply over 1 MiB is cut at 1 MiB on a character boundary and ends with a
// fixed notice. Text that arrives after the cut is dropped.
func TestReplyIsCappedAt1MiB(t *testing.T) {
	t.Parallel()
	h := newHarness(t, setup{})
	// 1100 chunks of 1 KiB, then 1000 euro signs (3 bytes each), then "tail".
	h.say("big:1100")
	got := h.waitSent(1)[0]
	want := replyTruncatedNotice
	if want != "Reply truncated at 1 MiB." {
		t.Fatalf("notice = %q", want)
	}
	body, ok := strings.CutSuffix(got, "\n\n"+want)
	if !ok {
		t.Fatalf("reply does not end with the notice: ...%q", got[max(0, len(got)-80):])
	}
	if len(body) != maxReplyBytes {
		t.Fatalf("collected %d bytes, want %d", len(body), maxReplyBytes)
	}
	if !utf8.ValidString(body) {
		t.Fatal("reply was cut inside a character")
	}
	if strings.Contains(body, "tail") {
		t.Fatal("text after the cut was kept")
	}
	// The next turn starts with an empty buffer and no notice.
	h.say("next")
	if got := h.waitSent(2)[1]; got != "echo: next" {
		t.Fatalf("next reply = %q", got)
	}
}

// A reply under the limit is sent as is.
func TestShortReplyHasNoNotice(t *testing.T) {
	t.Parallel()
	h := newHarness(t, setup{})
	h.say("big:2")
	got := h.waitSent(1)[0]
	if strings.Contains(got, replyTruncatedNotice) {
		t.Fatalf("notice on a short reply")
	}
}

// The cut never splits a character: after 1023 KiB, 1024 bytes are left. The
// euro signs (3 bytes each) fill 1023 of them, the next chunk "tail" gets the
// last byte, and the rest is dropped.
func TestReplyCutKeepsCharactersWhole(t *testing.T) {
	t.Parallel()
	h := newHarness(t, setup{})
	h.say("big:1023")
	got := h.waitSent(1)[0]
	body, ok := strings.CutSuffix(got, "\n\n"+replyTruncatedNotice)
	if !ok || !utf8.ValidString(body) {
		t.Fatalf("reply = ...%q", got[max(0, len(got)-80):])
	}
	if len(body) != maxReplyBytes || !strings.HasSuffix(body, "\u20actail"[:len("\u20ac")+1]) {
		t.Fatalf("collected %d bytes, want %d ending in a whole euro sign and \"t\"", len(body), maxReplyBytes)
	}
}
