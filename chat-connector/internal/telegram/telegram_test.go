package telegram

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"reflect"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/baiyuqing/otto/chat-connector/internal/bridge"
	"github.com/baiyuqing/otto/chat-connector/internal/state"
)

const testToken = "123456:TEST-token-VALUE"

type resp struct {
	status int
	body   any
}

func okR(result any) resp { return resp{200, map[string]any{"ok": true, "result": result}} }

func errR(status int, desc string, retryAfter int) resp {
	return resp{status, map[string]any{
		"ok": false, "error_code": status, "description": desc,
		"parameters": map[string]any{"retry_after": retryAfter},
	}}
}

type call struct {
	method string
	body   map[string]any
}

// fakeAPI is an httptest Bot API server that records every call.
type fakeAPI struct {
	srv    *httptest.Server
	handle func(method string, body map[string]any) resp
	mu     sync.Mutex
	calls  []call
}

func newAPI(t *testing.T, handle func(method string, body map[string]any) resp) *fakeAPI {
	t.Helper()
	f := &fakeAPI{handle: handle}
	f.srv = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		prefix := "/bot" + testToken + "/"
		if !strings.HasPrefix(r.URL.Path, prefix) || r.Method != http.MethodPost {
			t.Errorf("unexpected request %s %s", r.Method, r.URL.Path)
		}
		method := strings.TrimPrefix(r.URL.Path, prefix)
		var body map[string]any
		_ = json.NewDecoder(r.Body).Decode(&body)
		f.mu.Lock()
		f.calls = append(f.calls, call{method, body})
		f.mu.Unlock()
		res := f.handle(method, body)
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(res.status)
		_ = json.NewEncoder(w).Encode(res.body)
	}))
	t.Cleanup(f.srv.Close)
	return f
}

// botAPI answers getMe (id 99, "OttoBot"), serves the given getUpdates
// responses in order and then empty results, and accepts sends.
func botAPI(t *testing.T, polls ...resp) *fakeAPI {
	var mu sync.Mutex
	return newAPI(t, func(method string, _ map[string]any) resp {
		switch method {
		case "getMe":
			return okR(map[string]any{"id": 99, "username": "OttoBot"})
		case "getUpdates":
			mu.Lock()
			defer mu.Unlock()
			if len(polls) > 0 {
				r := polls[0]
				polls = polls[1:]
				return r
			}
			time.Sleep(5 * time.Millisecond)
			return okR([]any{})
		}
		return okR(true)
	})
}

func (f *fakeAPI) byMethod(method string) []call {
	f.mu.Lock()
	defer f.mu.Unlock()
	var out []call
	for _, c := range f.calls {
		if c.method == method {
			out = append(out, c)
		}
	}
	return out
}

func (f *fakeAPI) waitCalls(t *testing.T, method string, n int) {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for len(f.byMethod(method)) < n {
		if time.Now().After(deadline) {
			t.Fatalf("timed out waiting for %d %s calls", n, method)
		}
		time.Sleep(time.Millisecond)
	}
}

func openStore(t *testing.T) (*state.Store, string) {
	t.Helper()
	p := filepath.Join(t.TempDir(), "state.json")
	s, err := state.Open(p)
	if err != nil {
		t.Fatal(err)
	}
	return s, p
}

func newBot(api *fakeAPI, store *state.Store, menuChatIDs ...string) *Bot {
	b := New(testToken, store, menuChatIDs...)
	b.APIBase = api.srv.URL
	b.PollTimeout = 0
	b.backoffMin, b.backoffMax = time.Millisecond, 4*time.Millisecond
	b.retryBase = time.Millisecond
	return b
}

type running struct {
	msgs   chan bridge.Message
	cancel context.CancelFunc
	done   chan error
}

func start(b *Bot) *running {
	ctx, cancel := context.WithCancel(context.Background())
	r := &running{msgs: make(chan bridge.Message, 100), cancel: cancel, done: make(chan error, 1)}
	go func() { r.done <- b.Run(ctx, func(m bridge.Message) { r.msgs <- m }) }()
	return r
}

// stop cancels Run, waits for it and returns its result and the messages
// delivered so far.
func (r *running) stop(t *testing.T) (error, []bridge.Message) {
	t.Helper()
	r.cancel()
	select {
	case err := <-r.done:
		var got []bridge.Message
		for len(r.msgs) > 0 {
			got = append(got, <-r.msgs)
		}
		return err, got
	case <-time.After(5 * time.Second):
		t.Fatal("Run did not return after cancel")
		return nil, nil
	}
}

func upd(id int, msg map[string]any) map[string]any {
	return map[string]any{"update_id": id, "message": msg}
}

func privMsg(id int, text string) map[string]any {
	return map[string]any{
		"message_id": id, "from": map[string]any{"id": 7}, "date": 1700000000,
		"chat": map[string]any{"id": 7, "type": "private"}, "text": text,
	}
}

func groupMsg(id int, text string) map[string]any {
	return map[string]any{
		"message_id": id, "from": map[string]any{"id": 7}, "date": 1700000000,
		"chat": map[string]any{"id": -100123, "type": "supergroup"}, "text": text,
	}
}

func TestOffsetPersistedAndResumed(t *testing.T) {
	store, path := openStore(t)
	api := botAPI(t, okR([]any{upd(10, privMsg(1, "a")), upd(11, privMsg(2, "b"))}))
	r := start(newBot(api, store))
	api.waitCalls(t, "getUpdates", 2)
	err, got := r.stop(t)
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 2 || got[0].Text != "a" || got[1].Text != "b" {
		t.Fatalf("delivered %+v", got)
	}
	store.Close()
	reopened, err := state.Open(path)
	if err != nil {
		t.Fatal(err)
	}
	if off := reopened.TelegramOffset(); off != 12 {
		t.Fatalf("persisted offset = %d, want 12", off)
	}

	api2 := botAPI(t)
	r2 := start(newBot(api2, reopened))
	api2.waitCalls(t, "getUpdates", 1)
	r2.stop(t)
	first := api2.byMethod("getUpdates")[0].body
	if first["offset"] != float64(12) {
		t.Errorf("first getUpdates offset = %v, want 12", first["offset"])
	}
	if !reflect.DeepEqual(first["allowed_updates"], []any{"message", "callback_query"}) {
		t.Errorf("allowed_updates = %v", first["allowed_updates"])
	}
	if _, ok := first["timeout"]; !ok {
		t.Error("getUpdates has no timeout")
	}
}

func TestGroupFilterAndTextNormalization(t *testing.T) {
	reply := func(id int, from int) map[string]any {
		m := groupMsg(id, "yes")
		m["reply_to_message"] = map[string]any{"message_id": 1, "from": map[string]any{"id": from}}
		return m
	}
	noFrom := privMsg(14, "no sender")
	delete(noFrom, "from")
	updates := []any{
		upd(1, groupMsg(1, "plain group text")),              // dropped: no mention
		upd(2, groupMsg(2, "@ottobot  do it")),               // mention removed
		upd(3, groupMsg(3, "hey @OttoBot")),                  // case-insensitive, trailing
		upd(4, groupMsg(4, "a @ottobot b")),                  // middle mention, one space left
		upd(5, groupMsg(5, "x@ottobot hi")),                  // dropped: not a token start
		upd(6, groupMsg(6, "@ottobotty hi")),                 // dropped: longer name
		upd(7, reply(7, 99)),                                 // reply to the bot
		upd(8, reply(8, 5)),                                  // dropped: reply to someone else
		upd(9, groupMsg(9, "/stop@OttoBot")),                 // command to the bot
		upd(10, groupMsg(10, "/stop@otherbot")),              // dropped: other bot
		upd(11, groupMsg(11, "/stop")),                       // dropped: unaddressed command
		upd(12, privMsg(12, "plain  text")),                  // private: unchanged
		upd(13, privMsg(13, "/new@ottobot now")),             // private: command reduced
		upd(14, noFrom),                                      // dropped: no sender
		upd(15, map[string]any{"edited_message": "ignored"}), // no message
	}
	store, path := openStore(t)
	api := botAPI(t, okR(updates))
	r := start(newBot(api, store))
	api.waitCalls(t, "getUpdates", 2)
	err, got := r.stop(t)
	if err != nil {
		t.Fatal(err)
	}
	type idText struct {
		ID, Text string
		Group    bool
	}
	var have []idText
	for _, m := range got {
		have = append(have, idText{m.MessageID, m.Text, m.Group})
	}
	want := []idText{
		{"2", "do it", true}, {"3", "hey", true}, {"4", "a b", true}, {"7", "yes", true},
		{"9", "/stop", true}, {"12", "plain  text", false}, {"13", "/new now", false},
	}
	if !reflect.DeepEqual(have, want) {
		t.Errorf("delivered\n got %+v\nwant %+v", have, want)
	}
	store.Close()
	reopened, _ := state.Open(path)
	if off := reopened.TelegramOffset(); off != 16 {
		t.Errorf("offset = %d, want 16 (filtered updates advance it)", off)
	}
	m := got[0]
	if m.Platform != "telegram" || m.ChatID != "-100123" || m.SenderID != "7" || m.Time.Unix() != 1700000000 {
		t.Errorf("normalized fields: %+v", m)
	}
}

func TestMediaAndServiceMessages(t *testing.T) {
	photo := privMsg(1, "")
	delete(photo, "text")
	photo["photo"] = []any{map[string]any{"file_id": "f"}}
	photo["caption"] = "look at this"

	sticker := privMsg(2, "")
	delete(sticker, "text")
	sticker["sticker"] = map[string]any{"file_id": "s"}

	service := privMsg(3, "")
	delete(service, "text")
	service["new_chat_members"] = []any{map[string]any{"id": 5}}

	store, path := openStore(t)
	api := botAPI(t, okR([]any{upd(20, photo), upd(21, sticker), upd(22, service)}))
	r := start(newBot(api, store))
	api.waitCalls(t, "getUpdates", 2)
	_, got := r.stop(t)
	if len(got) != 2 {
		t.Fatalf("delivered %d messages, want 2: %+v", len(got), got)
	}
	if got[0].Text != "look at this" || !got[0].Attachment {
		t.Errorf("captioned photo: %+v", got[0])
	}
	if got[1].Text != "" || !got[1].Attachment {
		t.Errorf("sticker: %+v", got[1])
	}
	store.Close()
	reopened, _ := state.Open(path)
	if off := reopened.TelegramOffset(); off != 23 {
		t.Errorf("offset = %d, want 23 (service message advances it)", off)
	}
}

func TestRejectedTokenStopsRun(t *testing.T) {
	for _, code := range []int{401, 404} {
		api := newAPI(t, func(string, map[string]any) resp {
			return errR(code, "Unauthorized for bot"+testToken, 0)
		})
		store, _ := openStore(t)
		err := newBot(api, store).Run(context.Background(), func(bridge.Message) {})
		if err == nil {
			t.Fatalf("code %d: Run returned nil", code)
		}
		if strings.Contains(err.Error(), testToken) {
			t.Errorf("code %d: error contains token: %v", code, err)
		}
		if n := len(api.byMethod("getUpdates")); n != 0 {
			t.Errorf("code %d: getUpdates called %d times after rejected getMe", code, n)
		}
	}
}

// A 401 or 404 from getUpdates after a successful getMe, as after the token
// is revoked, ends Run with an error that names the condition and not the
// token. Other statuses keep being retried (TestRetriesTransientFailures).
func TestRejectedTokenWhilePollingStopsRun(t *testing.T) {
	for _, code := range []int{401, 404} {
		api := newAPI(t, func(method string, _ map[string]any) resp {
			if method == "getMe" {
				return okR(map[string]any{"id": 99, "is_bot": true, "username": "OttoBot"})
			}
			return errR(code, "Unauthorized for bot"+testToken, 0)
		})
		store, _ := openStore(t)
		done := make(chan error, 1)
		go func() { done <- newBot(api, store).Run(context.Background(), func(bridge.Message) {}) }()
		var err error
		select {
		case err = <-done:
		case <-time.After(10 * time.Second):
			t.Fatalf("code %d: Run did not return", code)
		}
		if err == nil || !strings.Contains(err.Error(), "rejected the bot token while polling") {
			t.Fatalf("code %d: err = %v", code, err)
		}
		if strings.Contains(err.Error(), testToken) {
			t.Errorf("code %d: error contains token: %v", code, err)
		}
		if n := len(api.byMethod("getUpdates")); n != 1 {
			t.Errorf("code %d: getUpdates called %d times, want 1", code, n)
		}
	}
}

func TestRetriesTransientFailures(t *testing.T) {
	var mu sync.Mutex
	meCalls := 0
	polls := []resp{
		errR(502, "bad gateway", 0),
		errR(409, "Conflict: terminated by other getUpdates request", 0),
		errR(429, "Too Many Requests", 0),
		{500, "not json"},
		okR([]any{upd(5, privMsg(1, "after errors"))}),
	}
	api := newAPI(t, func(method string, _ map[string]any) resp {
		mu.Lock()
		defer mu.Unlock()
		switch method {
		case "getMe":
			meCalls++
			if meCalls == 1 {
				return errR(500, "internal", 0)
			}
			return okR(map[string]any{"id": 99, "username": "OttoBot"})
		case "getUpdates":
			if len(polls) > 0 {
				r := polls[0]
				polls = polls[1:]
				return r
			}
			return okR([]any{})
		}
		return okR(true)
	})
	store, _ := openStore(t)
	r := start(newBot(api, store))
	select {
	case m := <-r.msgs:
		if m.Text != "after errors" {
			t.Errorf("text = %q", m.Text)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("message not delivered after transient errors")
	}
	if err, _ := r.stop(t); err != nil {
		t.Fatal(err)
	}
	if store.TelegramOffset() != 6 {
		t.Errorf("offset = %d, want 6", store.TelegramOffset())
	}
}

func TestRunStopsOnContextDuringLongPoll(t *testing.T) {
	released := make(chan struct{})
	api := newAPI(t, func(method string, _ map[string]any) resp {
		if method == "getMe" {
			return okR(map[string]any{"id": 99, "username": "OttoBot"})
		}
		if method != "getUpdates" {
			return okR(true)
		}
		<-released // hold the poll open until the test ends
		return okR([]any{})
	})
	defer close(released)
	store, _ := openStore(t)
	b := newBot(api, store)
	r := start(b)
	api.waitCalls(t, "getUpdates", 1)
	if err, _ := r.stop(t); err != nil { // stop waits up to 5 s
		t.Fatal(err)
	}
}

func TestTyping(t *testing.T) {
	api := botAPI(t)
	if err := newBot(api, nil).Typing(context.Background(), "-100123"); err != nil {
		t.Fatal(err)
	}
	c := api.byMethod("sendChatAction")
	if len(c) != 1 || c[0].body["action"] != "typing" || c[0].body["chat_id"] != float64(-100123) {
		t.Errorf("calls = %+v", c)
	}
}

type roundTripFunc func(*http.Request) (*http.Response, error)

func (f roundTripFunc) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

func TestTokenNeverInErrors(t *testing.T) {
	ctx := context.Background()
	assertClean := func(name string, err error) {
		t.Helper()
		if err == nil {
			t.Errorf("%s: expected an error", name)
			return
		}
		if strings.Contains(err.Error(), testToken) || strings.Contains(err.Error(), "TEST-token-VALUE") {
			t.Errorf("%s: error contains the token: %v", name, err)
		}
	}

	// Transport failure: the connection is refused. net/http wraps this in
	// a *url.Error whose text is the request URL with the token.
	closed := httptest.NewServer(http.NotFoundHandler())
	b := newBot(botAPI(t), nil)
	b.APIBase = closed.URL
	closed.Close()
	assertClean("send/refused", b.Send(ctx, "1", "", "x", false))
	assertClean("typing/refused", b.Typing(ctx, "1"))

	// Transport failure whose own message contains the URL.
	b = newBot(botAPI(t), nil)
	b.client = &http.Client{Transport: roundTripFunc(func(r *http.Request) (*http.Response, error) {
		return nil, errors.New("boom at " + r.URL.String())
	})}
	assertClean("send/custom transport", b.Send(ctx, "1", "", "x", false))

	// Bot API error whose description echoes the token, and a non-JSON 5xx.
	api := newAPI(t, func(string, map[string]any) resp { return errR(400, "bad bot"+testToken, 0) })
	assertClean("send/api error", newBot(api, nil).Send(ctx, "1", "", "x", false))
	api = newAPI(t, func(string, map[string]any) resp { return resp{502, "<html>/bot" + testToken + "</html>"} })
	assertClean("send/502", newBot(api, nil).Send(ctx, "1", "", "x", false))

	// Run's getMe failure path.
	api = newAPI(t, func(string, map[string]any) resp { return errR(401, "Unauthorized", 0) })
	assertClean("run/401", newBot(api, nil).Run(ctx, func(bridge.Message) {}))
}

func TestApprovalButtonsLifecycle(t *testing.T) {
	id := strings.Repeat("a", 32)
	api := newAPI(t, func(method string, body map[string]any) resp { return okR(map[string]any{"message_id": 42}) })
	b := New(testToken, nil)
	b.APIBase = api.srv.URL
	finish, err := b.SendApproval(context.Background(), "123", id, strings.Repeat("x", 4000), "Allow always")
	if err != nil {
		t.Fatal(err)
	}
	calls := api.byMethod("sendMessage")
	buttons := calls[0].body["reply_markup"].(map[string]any)["inline_keyboard"].([]any)[0].([]any)
	if buttons[0].(map[string]any)["text"] != "Allow always" || buttons[1].(map[string]any)["text"] != "Deny" {
		t.Fatalf("button labels = %v", buttons)
	}
	for i, action := range []string{"approve", "deny"} {
		button := buttons[i].(map[string]any)
		q := &callbackQuery{ID: "q1", From: &user{ID: 7}, Message: &message{}, Data: button["callback_data"].(string)}
		q.Message.Chat.ID = 123
		m, ok := normalizeCallback(q)
		want := "/deny"
		if action == "approve" {
			want = "/allow"
		}
		if !ok || m.ApprovalID != id || m.Text != want || m.SenderID != "7" || m.ChatID != "123" {
			t.Fatalf("callback = %+v, %v", m, ok)
		}
	}
	if err = finish(context.Background(), "Approved."); err != nil {
		t.Fatal(err)
	}
	edit := api.byMethod("editMessageText")[0].body
	if edit["message_id"] != float64(42) || !strings.HasSuffix(edit["text"].(string), "Approved.") || len(edit["reply_markup"].(map[string]any)["inline_keyboard"].([]any)) != 0 {
		t.Fatal(edit)
	}
	if _, ok := normalizeCallback(&callbackQuery{Data: "approve:" + id}); ok {
		t.Fatal("missing sender/message accepted")
	}
}

func TestPollingDeliversAndAcknowledgesApproval(t *testing.T) {
	id := strings.Repeat("b", 32)
	api := botAPI(t, okR([]any{map[string]any{
		"update_id": 1,
		"callback_query": map[string]any{
			"id":   "query1",
			"from": map[string]any{"id": 7},
			"message": map[string]any{
				"message_id": 42,
				"chat":       map[string]any{"id": 123},
			},
			"data": "approve:" + id,
		},
	}}))
	store, _ := openStore(t)
	b := newBot(api, store)
	r := start(b)
	api.waitCalls(t, "answerCallbackQuery", 1)
	_, got := r.stop(t)
	if len(got) != 1 || got[0].ApprovalID != id || got[0].Text != "/allow" {
		t.Fatalf("messages = %+v", got)
	}
	if api.byMethod("answerCallbackQuery")[0].body["callback_query_id"] != "query1" {
		t.Fatal("wrong acknowledgement")
	}
}

func TestCommandMenuSynced(t *testing.T) {
	api := botAPI(t)
	store, _ := openStore(t)
	r := start(newBot(api, store))
	api.waitCalls(t, "getUpdates", 1)
	r.stop(t)

	var want []any
	for _, c := range bridge.Commands {
		want = append(want, map[string]any{"command": c.Name, "description": c.Description})
	}
	set := api.byMethod("setMyCommands")
	if len(set) != 1 || !reflect.DeepEqual(set[0].body, map[string]any{"commands": want}) {
		t.Fatalf("setMyCommands calls = %+v, want one with commands %v", set, want)
	}
	del := api.byMethod("deleteMyCommands")
	if len(del) != 2 ||
		!reflect.DeepEqual(del[0].body, map[string]any{"scope": map[string]any{"type": "all_private_chats"}}) ||
		!reflect.DeepEqual(del[1].body, map[string]any{"scope": map[string]any{"type": "all_group_chats"}}) {
		t.Fatalf("deleteMyCommands calls = %+v", del)
	}
}

func TestCommandMenuButtonSyncedForDefaultAndPrivateChats(t *testing.T) {
	api := botAPI(t)
	store, _ := openStore(t)
	r := start(newBot(api, store, "123", "-100", "bad", "0"))
	api.waitCalls(t, "getUpdates", 1)
	r.stop(t)

	buttons := api.byMethod("setChatMenuButton")
	want := []map[string]any{
		{"menu_button": map[string]any{"type": "commands"}},
		{"chat_id": float64(123), "menu_button": map[string]any{"type": "commands"}},
	}
	if len(buttons) != len(want) {
		t.Fatalf("setChatMenuButton calls = %+v, want %d calls", buttons, len(want))
	}
	for i := range want {
		if !reflect.DeepEqual(buttons[i].body, want[i]) {
			t.Errorf("setChatMenuButton[%d] = %#v, want %#v", i, buttons[i].body, want[i])
		}
	}
}

func TestCommandMenuFailureDoesNotStopRun(t *testing.T) {
	var logs bytes.Buffer
	previous := slog.Default()
	slog.SetDefault(slog.New(slog.NewTextHandler(&logs, nil)))
	t.Cleanup(func() { slog.SetDefault(previous) })
	var mu sync.Mutex
	polled := false
	api := newAPI(t, func(method string, _ map[string]any) resp {
		switch method {
		case "getMe":
			return okR(map[string]any{"id": 99, "username": "OttoBot"})
		case "setMyCommands", "deleteMyCommands", "setChatMenuButton":
			return errR(400, "Bad Request", 0)
		case "getUpdates":
			mu.Lock()
			defer mu.Unlock()
			if !polled {
				polled = true
				return okR([]any{upd(1, privMsg(1, "hello"))})
			}
			time.Sleep(5 * time.Millisecond)
		}
		return okR([]any{})
	})
	store, _ := openStore(t)
	r := start(newBot(api, store, "123"))
	api.waitCalls(t, "deleteMyCommands", 2)
	api.waitCalls(t, "setChatMenuButton", 2)
	select {
	case m := <-r.msgs:
		if m.Text != "hello" {
			t.Fatalf("delivered %q", m.Text)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("update not delivered after command menu failure")
	}
	if err, _ := r.stop(t); err != nil {
		t.Fatal(err)
	}
	if n := len(api.byMethod("setMyCommands")); n != 1 {
		t.Errorf("setMyCommands called %d times, want 1 (no retry)", n)
	}
	if !strings.Contains(logs.String(), "telegram command menu update failed") ||
		!strings.Contains(logs.String(), "method=setChatMenuButton") {
		t.Errorf("menu button failure was not logged: %s", logs.String())
	}
}
