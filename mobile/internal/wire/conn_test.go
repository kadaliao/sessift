package wire

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestFrameRoundTrip(t *testing.T) {
	small := []byte(`{"t":"ping"}`)
	big := bytes.Repeat([]byte(`{"text":"重复的内容 repeated"}`), 400)
	for _, compress := range []bool{false, true} {
		for _, body := range [][]byte{small, big} {
			var buf bytes.Buffer
			if err := writeFrame(&buf, body, compress); err != nil {
				t.Fatal(err)
			}
			if compress && len(body) > compressAbove && buf.Len() >= len(body) {
				t.Errorf("a big body was not compressed: %d bytes", buf.Len())
			}
			got, err := readFrame(&buf)
			if err != nil {
				t.Fatal(err)
			}
			if !bytes.Equal(got, body) {
				t.Errorf("round trip changed the body (compress=%v, %d bytes)", compress, len(body))
			}
		}
	}
}

func TestSkipMagic(t *testing.T) {
	r := bufio.NewReader(strings.NewReader("Welcome!\nlast login: today\n\x00SESS\x00SESSIFT\x00rest"))
	if err := skipMagic(r); err != nil {
		t.Fatal(err)
	}
	rest, _ := io.ReadAll(r)
	if string(rest) != "rest" {
		t.Errorf("after the magic: %q", rest)
	}

	r = bufio.NewReader(strings.NewReader("fish: Unknown command: sessift\n"))
	err := skipMagic(r)
	var noise *NoiseError
	if !errors.As(err, &noise) || !strings.Contains(err.Error(), "Unknown command") {
		t.Errorf("want the shell's words, got %v", err)
	}
}

func TestOpJSON(t *testing.T) {
	cases := []struct {
		kind string
		req  any
		want string
	}{
		{"ping", nil, `{"kind":"ping"}`},
		{"image", ImageRequest{RecordID: "r1"}, `{"kind":"image","record_id":"r1","index":0}`},
		{"x", struct{}{}, `{"kind":"x"}`},
	}
	for _, c := range cases {
		got, err := opJSON(c.kind, c.req)
		if err != nil || string(got) != c.want {
			t.Errorf("opJSON(%s) = %s, %v; want %s", c.kind, got, err, c.want)
		}
	}
}

// fakeServer answers on the other ends of two pipes as `sessift serve
// --stdio` does, with handle making each reply.
func fakeServer(t *testing.T, handle func(id uint64, op map[string]any) string) (*Conn, func()) {
	t.Helper()
	cr, sw := io.Pipe() // server → client
	sr, cw := io.Pipe() // client → server
	go func() {
		defer sw.Close()
		sw.Write([]byte("motd\n"))
		sw.Write(Magic)
		hello, err := readFrame(sr)
		if err != nil || !strings.Contains(string(hello), `"hello"`) {
			return
		}
		writeFrame(sw, []byte(`{"t":"hello","protocol":1,"version":"9.9.9","host":"fake","features":["zstd"]}`), false)
		for {
			body, err := readFrame(sr)
			if err != nil {
				return
			}
			var msg struct {
				T  string         `json:"t"`
				ID uint64         `json:"id"`
				Op map[string]any `json:"op"`
			}
			json.Unmarshal(body, &msg)
			if msg.T != "req" {
				continue
			}
			go func() {
				if reply := handle(msg.ID, msg.Op); reply != "" {
					writeFrame(sw, []byte(reply), true)
				}
			}()
		}
	}()
	conn, err := Handshake(cr, cw, "test")
	if err != nil {
		t.Fatal(err)
	}
	return conn, func() { conn.Close() }
}

func TestConnRepliesOutOfOrder(t *testing.T) {
	conn, stop := fakeServer(t, func(id uint64, op map[string]any) string {
		switch op["kind"] {
		case "search":
			time.Sleep(50 * time.Millisecond) // the slow one answers last
			snippet := strings.Repeat("长", 3000)
			return `{"t":"ok","id":` + itoa(id) + `,"took_ms":1,"reply":{"kind":"search","hits":[{"score":1.5,"ts_ms":7,"source":"claude","session_id":"s1","source_path":"/p","record_id":"r","project":"p","role":"user","snippet":"` + snippet + `"}]}}`
		case "ping":
			return `{"t":"ok","id":` + itoa(id) + `,"took_ms":0,"reply":{"kind":"pong","server_time_ms":1}}`
		case "read":
			return `{"t":"err","id":` + itoa(id) + `,"code":"backend","message":"not found"}`
		}
		return ""
	})
	defer stop()
	if conn.Hello().Host != "fake" || !conn.zstd {
		t.Fatalf("hello: %+v", conn.Hello())
	}

	ctx := context.Background()
	done := make(chan []SearchHit)
	go func() {
		hits, err := conn.Search(ctx, SearchRequest{Query: "x", Limit: 1, SnippetChars: 10})
		if err != nil {
			t.Error(err)
		}
		done <- hits
	}()
	if err := conn.Ping(ctx); err != nil {
		t.Fatal(err)
	}
	hits := <-done
	if len(hits) != 1 || hits[0].SessionID != "s1" || len([]rune(hits[0].Snippet)) != 3000 {
		t.Errorf("hits: %d", len(hits))
	}
	_, err := conn.Read(ctx, ReadRequest{SessionID: "s"})
	if CodeOf(err) != CodeBackend || err.Error() != "not found" {
		t.Errorf("read: %v", err)
	}
}

func TestConnCancelAndClose(t *testing.T) {
	conn, stop := fakeServer(t, func(uint64, map[string]any) string { return "" }) // never answers
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Millisecond)
	defer cancel()
	if err := conn.Ping(ctx); CodeOf(err) != CodeTimeout {
		t.Errorf("want a timeout, got %v", err)
	}
	stop()
	if err := conn.Ping(context.Background()); CodeOf(err) != CodeDisconnected {
		t.Errorf("want disconnected after close, got %v", err)
	}
}

func itoa(n uint64) string { b, _ := json.Marshal(n); return string(b) }

// sessiftBinary is a sessift to run as the server: $SESSIFT_BIN, or the
// repository's build.
func sessiftBinary(t *testing.T) string {
	if bin := os.Getenv("SESSIFT_BIN"); bin != "" {
		return bin
	}
	for _, p := range []string{"../../../target/debug/sessift", "../../../target/release/sessift"} {
		if abs, _ := filepath.Abs(p); abs != "" {
			if _, err := os.Stat(abs); err == nil {
				return abs
			}
		}
	}
	t.Skip("no sessift binary: cargo build, or set SESSIFT_BIN")
	return ""
}

// TestRealServer talks to `sessift serve --stdio` over the fixture backend.
func TestRealServer(t *testing.T) {
	bin := sessiftBinary(t)
	dir := t.TempDir()
	fixture := filepath.Join(dir, "fixture.json")
	os.WriteFile(fixture, []byte(`{
	  "sessions": [
	    {"source":"claude","session_id":"aaa","source_path":"/s/aaa.jsonl","project":"shop","title":"修复登录","last_ms":2000,"message_count":2},
	    {"source":"codex","session_id":"bbb","source_path":"/s/bbb.jsonl","project":"blog","last_ms":1000,"message_count":1}
	  ],
	  "records": {
	    "aaa": [
	      {"record_id":"aaa-0","ts_ms":1500,"role":"user","text":"登录页报错了","total_chars":6,"truncated":false},
	      {"record_id":"aaa-1","ts_ms":2000,"role":"assistant","text":"已修复登录的跳转","total_chars":8,"truncated":false}
	    ]
	  }
	}`), 0o644)
	cmd := exec.Command(bin, "serve", "--stdio")
	cmd.Env = append(os.Environ(), "SESSIFT_FIXTURE="+fixture, "SESSIFT_HOME="+filepath.Join(dir, "home"))
	stdin, _ := cmd.StdinPipe()
	stdout, _ := cmd.StdoutPipe()
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer cmd.Wait()
	conn, err := Handshake(stdout, stdin, "test")
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	sessions, err := conn.Sessions(ctx, SessionsRequest{Limit: 10})
	if err != nil {
		t.Fatal(err)
	}
	if len(sessions) != 2 || sessions[0].SessionID != "aaa" || sessions[0].Title != "修复登录" {
		t.Errorf("sessions: %+v", sessions)
	}
	hits, err := conn.Search(ctx, SearchRequest{Query: "登录", Limit: 10, SnippetChars: 100})
	if err != nil {
		t.Fatal(err)
	}
	if len(hits) == 0 || hits[0].SessionID != "aaa" {
		t.Errorf("hits: %+v", hits)
	}
	page, err := conn.Read(ctx, ReadRequest{SessionID: "aaa", Limit: 50, MaxChars: 16000})
	if err != nil {
		t.Fatal(err)
	}
	if len(page.Records) != 2 || page.Records[1].Text != "已修复登录的跳转" || page.NextOffset != nil {
		t.Errorf("page: %+v", page)
	}
	// A session it does not have reads as an empty page.
	if page, err := conn.Read(ctx, ReadRequest{SessionID: "nope", Limit: 50, MaxChars: 16000}); err != nil || len(page.Records) != 0 {
		t.Errorf("reading a missing session: %+v, %v", page, err)
	}
	sources, err := conn.Sources(ctx, SourcesRequest{Filters: Filters{Source: "claude", SinceMS: 1500}})
	if err != nil || len(sources) != 1 || sources[0] != (SourceCount{Source: "claude", Sessions: 1}) {
		t.Errorf("sources since 1500: %+v, %v", sources, err)
	}
}
