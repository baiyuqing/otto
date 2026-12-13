package agent

import (
	"context"
	"encoding/json"
	"io"
	"slices"
	"strings"
	"testing"
	"testing/iotest"

	"github.com/baiyuqing/otto/chat-connector/internal/agent/fake"
	"github.com/coder/acp-go-sdk"
)

func updateLine(t *testing.T, session string, u acp.SessionUpdate) string {
	t.Helper()
	params, err := json.Marshal(acp.SessionNotification{SessionId: acp.SessionId(session), Update: u})
	if err != nil {
		t.Fatal(err)
	}
	return `{"jsonrpc":"2.0","method":"session/update","params":` + string(params) + "}\n"
}

// Only session/update notifications of a loading session that are not wake
// replies or notices are removed. Everything else, including lines that do
// not parse and a last line without a newline, reaches the SDK unchanged, at
// any read size.
func TestReplayFilterRemovesOnlyReplayedHistory(t *testing.T) {
	wake := wakeChunk(map[string]any{"otto": map[string]any{"wakeReply": true, "replyId": float64(1)}}, acp.TextBlock("timer"))
	notice := noticeChunk(map[string]any{"sessionNotice": true, "noticeId": float64(1), "presentationOrigin": "chat:fake:c1"})
	history := []string{
		updateLine(t, "s1", acp.UpdateAgentMessageText("old")),
		updateLine(t, "s1", acp.UpdateUserMessageText("old")),
		updateLine(t, "s1", acp.UpdateAgentThoughtText("old")),
	}
	kept := []string{
		updateLine(t, "s1", wake),
		updateLine(t, "s1", notice),
		updateLine(t, "s2", acp.UpdateAgentMessageText("live of another session")),
		`{"jsonrpc":"2.0","id":3,"result":{}}` + "\n",
		`{"jsonrpc":"2.0","id":4,"method":"session/update","params":{}}` + "\n",
		`not json, mentions "session/update"` + "\n",
		strings.TrimSuffix(updateLine(t, "s2", acp.UpdateAgentMessageText("no newline")), "\n"),
	}
	var in, want strings.Builder
	for i := range kept {
		if i < len(history) {
			in.WriteString(history[i])
		}
		in.WriteString(kept[i])
		want.WriteString(kept[i])
	}
	for _, size := range []int{1, 7, 4096} {
		p := &process{loading: map[string]bool{"s1": true}}
		f := newReplayFilter(iotest.OneByteReader(strings.NewReader(in.String())), p)
		var got strings.Builder
		buf := make([]byte, size)
		for {
			n, err := f.Read(buf)
			got.Write(buf[:n])
			if err == io.EOF {
				break
			}
			if err != nil {
				t.Fatal(err)
			}
		}
		if got.String() != want.String() {
			t.Fatalf("read size %d: got\n%s\nwant\n%s", size, got.String(), want.String())
		}
	}
}

// Updates pass once the session is no longer loading.
func TestReplayFilterPassesLiveUpdates(t *testing.T) {
	p := &process{loading: map[string]bool{}}
	line := updateLine(t, "s1", acp.UpdateAgentMessageText("live"))
	got, err := io.ReadAll(newReplayFilter(strings.NewReader(line), p))
	if err != nil || string(got) != line {
		t.Fatalf("got %q, %v", got, err)
	}
}

// A replay longer than the SDK's 1024-entry notification queue neither
// reaches the SDK nor closes the connection, and the session stays usable.
func TestLoadWithLongReplayKeepsTheConnection(t *testing.T) {
	a, rec, dir := fakeAgent(t, "FAKE_REPLAY=20000")
	ctx := context.Background()
	id, err := a.New(ctx)
	if err != nil {
		t.Fatal(err)
	}
	_ = a.cur.stdin.Close()
	<-a.cur.exited
	if err := a.Load(ctx, id); err != nil {
		t.Fatal(err)
	}
	if _, err := a.Prompt(ctx, id, "chunks"); err != nil {
		t.Fatal(err)
	}
	if n := rec.count(); n != 5 {
		t.Fatalf("handler got %d updates, want the 5 of the prompt", n)
	}
	if got := len(slices.DeleteFunc(fake.Calls(dir), func(c string) bool { return !strings.HasPrefix(c, "init:") })); got != 2 {
		t.Fatalf("agent started %d times, want 2 (one restart)", got)
	}
}
