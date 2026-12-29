package remote

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"golang.org/x/crypto/ssh"

	"github.com/kadaliao/sessift/mobile/internal/remote/sshtest"
	"github.com/kadaliao/sessift/mobile/internal/wire"
)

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

const fixture = `{"sessions":[{"source":"claude","session_id":"aaa","source_path":"/s/aaa.jsonl","project":"shop","title":"修复登录","last_ms":2000}]}`

// setup starts an SSH server whose home has sessift where `sessift remote
// install` puts it, and which takes only the key of the identity returned.
func setup(t *testing.T) (*sshtest.Server, *Identity, string) {
	t.Helper()
	bin := sessiftBinary(t)
	home := t.TempDir()
	os.MkdirAll(filepath.Join(home, ".sessift", "bin"), 0o755)
	if err := os.Symlink(bin, filepath.Join(home, ".sessift", "bin", "sessift")); err != nil {
		t.Fatal(err)
	}
	os.WriteFile(filepath.Join(home, "fixture.json"), []byte(fixture), 0o644)
	id, err := NewIdentity("test")
	if err != nil {
		t.Fatal(err)
	}
	srv := &sshtest.Server{
		Accept: func(k ssh.PublicKey) bool {
			return string(k.Marshal()) == string(id.signer.PublicKey().Marshal())
		},
		Env: []string{"HOME=" + home, "SESSIFT_HOME=" + filepath.Join(home, ".sessift"),
			"SESSIFT_FIXTURE=" + filepath.Join(home, "fixture.json")},
	}
	if err := srv.Start("127.0.0.1:0"); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { srv.Close() })
	return srv, id, home
}

func machine(srv *sshtest.Server) Machine {
	host, port, _ := strings.Cut(srv.Addr(), ":")
	m := Machine{Name: "test", Host: host, User: "me"}
	for _, c := range port {
		m.Port = m.Port*10 + int(c-'0')
	}
	return m
}

func list(ctx context.Context, c *Client) ([]wire.SessionSummary, error) {
	var got []wire.SessionSummary
	err := c.Do(ctx, func(ctx context.Context, conn *wire.Conn) error {
		var err error
		got, err = conn.Sessions(ctx, wire.SessionsRequest{Limit: 10})
		return err
	})
	return got, err
}

func TestConnectAndRemember(t *testing.T) {
	srv, id, _ := setup(t)
	var mu sync.Mutex
	var saved map[string]string
	hosts := NewHostKeys(nil, func(all map[string]string) { mu.Lock(); saved = all; mu.Unlock() })
	pool := NewPool(id, hosts, "test")
	defer pool.CloseAll()
	c := pool.Client(machine(srv))

	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	got, err := list(ctx, c)
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 1 || got[0].Title != "修复登录" {
		t.Errorf("sessions: %+v", got)
	}
	mu.Lock()
	learnt := len(saved)
	mu.Unlock()
	if learnt != 1 || hosts.Fingerprint(srv.Addr()) != srv.HostFingerprint() {
		t.Errorf("host key not remembered: %v", saved)
	}

	// A closed connection is made again.
	c.Close()
	if _, err := list(ctx, c); err != nil {
		t.Fatalf("after close: %v", err)
	}
	// So is one that died without the client knowing.
	c.mu.Lock()
	dead := c.conn
	c.mu.Unlock()
	dead.Close()
	if _, err := list(ctx, c); err != nil {
		t.Fatalf("after the connection died: %v", err)
	}
}

func TestRefusals(t *testing.T) {
	srv, id, _ := setup(t)
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	other, _ := NewIdentity("other")
	_, err := list(ctx, NewPool(other, NewHostKeys(nil, nil), "test").Client(machine(srv)))
	if err == nil || !strings.Contains(err.Error(), "没有接受 App 的公钥") {
		t.Errorf("a key not accepted: %v", err)
	}

	stranger, _ := NewIdentity("host")
	changed := NewHostKeys(map[string]string{srv.Addr(): stranger.AuthorizedKey("")}, nil)
	_, err = list(ctx, NewPool(id, changed, "test").Client(machine(srv)))
	if err == nil || !strings.Contains(err.Error(), "主机密钥和上次不一样") {
		t.Errorf("a changed host key: %v", err)
	}

	m := machine(srv)
	m.Command = "/nowhere/sessift"
	_, err = list(ctx, NewPool(id, NewHostKeys(nil, nil), "test").Client(m))
	if wire.CodeOf(err) != wire.CodeRemoteMissing {
		t.Errorf("sessift missing: %v (%s)", err, wire.CodeOf(err))
	}

	m = machine(srv)
	m.Host, m.Port = "127.0.0.1", 1
	_, err = list(ctx, NewPool(id, NewHostKeys(nil, nil), "test").Client(m))
	if wire.CodeOf(err) != wire.CodeUnavailable || !strings.Contains(err.Error(), "拒绝连接") {
		t.Errorf("nothing listening: %v", err)
	}
}

func TestIdentityRoundTrip(t *testing.T) {
	id, err := NewIdentity("phone")
	if err != nil {
		t.Fatal(err)
	}
	again, err := ParseIdentity(id.PEM())
	if err != nil {
		t.Fatal(err)
	}
	if again.Fingerprint() != id.Fingerprint() {
		t.Error("the key changed on the way back")
	}
	line := id.AuthorizedKey("sessift-phone")
	if !strings.HasPrefix(line, "ssh-ed25519 ") || !strings.HasSuffix(line, " sessift-phone") {
		t.Errorf("authorized key: %q", line)
	}
}
