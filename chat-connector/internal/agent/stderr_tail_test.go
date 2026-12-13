package agent

import (
	"log/slog"
	"strings"
	"testing"
)

func TestTailBoundsALineWithoutNewline(t *testing.T) {
	t.Parallel()
	tl := &tail{}
	for i := 0; i < 3; i++ {
		if _, err := tl.Write([]byte(strings.Repeat("x", stderrLineBytes/2+1))); err != nil {
			t.Fatal(err)
		}
		if len(tl.buf) > stderrLineBytes {
			t.Fatalf("buf = %d bytes, want <= %d", len(tl.buf), stderrLineBytes)
		}
	}
	if len(tl.last) == 0 {
		t.Fatal("no line recorded for output past the cap")
	}
}

// The child's stderr lines are logged at debug level only; at the default
// level (info) nothing of them reaches the log.
func TestTailLogsLinesAtDebugOnly(t *testing.T) {
	var logs strings.Builder
	old := slog.Default()
	slog.SetDefault(slog.New(slog.NewTextHandler(&logs, &slog.HandlerOptions{Level: slog.LevelDebug})))
	defer slog.SetDefault(old)
	tl := &tail{}
	if _, err := tl.Write([]byte("secret-path /home/x\n")); err != nil {
		t.Fatal(err)
	}
	line := logs.String()
	if !strings.Contains(line, "level=DEBUG") || !strings.Contains(line, "secret-path") {
		t.Fatalf("log = %q, want a debug line with the stderr text", line)
	}
	logs.Reset()
	slog.SetDefault(slog.New(slog.NewTextHandler(&logs, nil)))
	if _, err := tl.Write([]byte("another line\n")); err != nil {
		t.Fatal(err)
	}
	if logs.Len() != 0 {
		t.Fatalf("info-level log = %q, want no stderr line", logs.String())
	}
	if got := strings.Join(tl.lines(), "|"); got != "secret-path /home/x|another line" {
		t.Fatalf("kept lines = %q", got)
	}
}
