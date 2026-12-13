package telegram

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// silentServer accepts every request and never answers it until the client
// gives up. It counts requests per method.
func silentServer(t *testing.T) (*httptest.Server, func(method string) int) {
	t.Helper()
	var mu sync.Mutex
	counts := map[string]int{}
	release := make(chan struct{})
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		method := r.URL.Path[strings.LastIndex(r.URL.Path, "/")+1:]
		mu.Lock()
		counts[method]++
		mu.Unlock()
		select {
		case <-r.Context().Done():
		case <-release:
		}
	}))
	t.Cleanup(srv.Close)
	t.Cleanup(func() { close(release) }) // runs before srv.Close
	return srv, func(method string) int {
		mu.Lock()
		defer mu.Unlock()
		return counts[method]
	}
}

// An API call whose server never answers ends at callTimeout with a transport
// error that is a deadline error and does not contain the token.
func TestCallTimesOutOnSilentServer(t *testing.T) {
	srv, _ := silentServer(t)
	b := New(testToken, nil)
	b.APIBase = srv.URL
	b.callTimeout = 100 * time.Millisecond
	start := time.Now()
	err := b.call(context.Background(), "sendMessage", map[string]any{"chat_id": 1, "text": "x"}, nil)
	if elapsed := time.Since(start); elapsed > 3*time.Second {
		t.Fatalf("call took %v, want about 100 ms", elapsed)
	}
	var te *transportError
	if !errors.As(err, &te) || !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("err = %v (%T), want a transport deadline error", err, err)
	}
	if strings.Contains(err.Error(), testToken) {
		t.Errorf("error contains the token: %v", err)
	}
}

// getUpdates uses PollTimeout plus pollGrace, not callTimeout.
func TestGetUpdatesDeadlineIsPollTimeoutPlusGrace(t *testing.T) {
	b := New(testToken, nil)
	b.PollTimeout, b.pollGrace, b.callTimeout = 50*time.Second, 10*time.Second, 30*time.Second
	if got := b.timeout("getUpdates"); got != 60*time.Second {
		t.Errorf("getUpdates timeout = %v, want 60 s", got)
	}
	for _, m := range []string{"sendMessage", "sendChatAction", "answerCallbackQuery", "getMe", "setMyCommands"} {
		if got := b.timeout(m); got != 30*time.Second {
			t.Errorf("%s timeout = %v, want 30 s", m, got)
		}
	}
	if b2 := New(testToken, nil); b2.callTimeout != 30*time.Second || b2.pollGrace != 10*time.Second {
		t.Errorf("defaults: callTimeout %v, pollGrace %v", b2.callTimeout, b2.pollGrace)
	}
}

// A getUpdates that times out goes through the backoff path, and polling
// continues with the next call.
func TestRunBacksOffAfterGetUpdatesTimeout(t *testing.T) {
	var polls atomic.Int32
	release := make(chan struct{})
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		method := r.URL.Path[strings.LastIndex(r.URL.Path, "/")+1:]
		w.Header().Set("Content-Type", "application/json")
		switch method {
		case "getMe":
			_ = json.NewEncoder(w).Encode(map[string]any{"ok": true, "result": map[string]any{"id": 99, "username": "OttoBot"}})
		case "getUpdates":
			if polls.Add(1) == 1 { // first poll never answers
				select {
				case <-r.Context().Done():
				case <-release:
				}
				return
			}
			_ = json.NewEncoder(w).Encode(map[string]any{"ok": true, "result": []any{upd(5, privMsg(1, "after timeout"))}})
		default:
			_ = json.NewEncoder(w).Encode(map[string]any{"ok": true, "result": true})
		}
	}))
	t.Cleanup(srv.Close)
	t.Cleanup(func() { close(release) }) // runs before srv.Close
	store, _ := openStore(t)
	b := New(testToken, store)
	b.APIBase = srv.URL
	b.PollTimeout, b.pollGrace = 0, 100*time.Millisecond
	b.backoffMin, b.backoffMax = time.Millisecond, 4*time.Millisecond
	r := start(b)
	select {
	case m := <-r.msgs:
		if m.Text != "after timeout" {
			t.Errorf("text = %q", m.Text)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("no message after the timed-out poll")
	}
	if err, _ := r.stop(t); err != nil {
		t.Fatal(err)
	}
	if polls.Load() < 2 {
		t.Errorf("%d getUpdates calls, want at least 2", polls.Load())
	}
}
