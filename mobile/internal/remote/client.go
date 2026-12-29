package remote

import (
	"context"
	"errors"
	"fmt"
	"net"
	"strconv"
	"strings"
	"sync"
	"time"

	"golang.org/x/crypto/ssh"

	"github.com/kadaliao/sessift/mobile/internal/wire"
)

// Machine is a computer to search, reached over SSH.
type Machine struct {
	Name string `json:"name"`
	Host string `json:"host"`
	Port int    `json:"port,omitempty"`
	User string `json:"user"`
	// Command starts sessift there; empty finds it as `sessift remote
	// install` or Homebrew put it.
	Command string `json:"command,omitempty"`
}

// Addr is host:port.
func (m Machine) Addr() string {
	port := m.Port
	if port == 0 {
		port = 22
	}
	return net.JoinHostPort(m.Host, strconv.Itoa(port))
}

// findSessift runs sessift from ~/.sessift/bin, where `sessift remote
// install` puts it, or from the PATH. It goes through sh: the login shell
// may be fish, and fish's single quotes keep the script as it is.
const findSessift = `sh -c 'b=$HOME/.sessift/bin/sessift; [ -x "$b" ] || b=sessift; exec "$b" serve --stdio'`

func (m Machine) command() string {
	if c := strings.TrimSpace(m.Command); c != "" {
		return c + " serve --stdio"
	}
	return findSessift
}

const (
	// ConnectTimeout bounds the TCP connection, SSH and the server's hello.
	ConnectTimeout = 20 * time.Second
	// probeAfterIdle: a connection quiet for longer is pinged before use,
	// as a phone that slept, or changed networks, keeps dead sockets.
	probeAfterIdle = 20 * time.Second
	keepAliveEvery = 15 * time.Second
)

// Client keeps one connection to a machine, made when first needed and
// made again when it dies.
type Client struct {
	machine Machine
	id      *Identity
	hosts   *HostKeys
	version string

	mu      sync.Mutex
	conn    *wire.Conn
	dialing chan struct{}
	dialErr error
}

// Machine is what the client connects to.
func (c *Client) Machine() Machine { return c.machine }

// Do runs fn with a live connection. A connection that dies under fn is
// made again and fn runs once more: every operation only reads, so running
// one twice is safe.
func (c *Client) Do(ctx context.Context, fn func(context.Context, *wire.Conn) error) error {
	retried := false
	for {
		conn, err := c.ready(ctx)
		if err != nil {
			return err
		}
		err = fn(ctx, conn)
		if wire.CodeOf(err) == wire.CodeDisconnected && !retried && ctx.Err() == nil {
			c.drop(conn)
			retried = true
			continue
		}
		return err
	}
}

// Connected is the server's hello while a connection is up.
func (c *Client) Connected() (wire.ServerHello, bool) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.conn == nil {
		return wire.ServerHello{}, false
	}
	return c.conn.Hello(), true
}

func (c *Client) ready(ctx context.Context) (*wire.Conn, error) {
	c.mu.Lock()
	conn := c.conn
	c.mu.Unlock()
	if conn != nil {
		select {
		case <-conn.Done():
			c.drop(conn)
			conn = nil
		default:
		}
	}
	if conn != nil && time.Since(conn.Heard()) > probeAfterIdle {
		// Half the time left, between one and two seconds.
		wait := 2 * time.Second
		if dl, ok := ctx.Deadline(); ok {
			wait = min(wait, max(time.Until(dl)/2, time.Second))
		}
		pctx, cancel := context.WithTimeout(ctx, wait)
		err := conn.Ping(pctx)
		cancel()
		if err != nil {
			if ctx.Err() != nil {
				return nil, ctxError(ctx)
			}
			c.drop(conn)
			conn = nil
		}
	}
	if conn != nil {
		return conn, nil
	}
	return c.dial(ctx)
}

// dial waits for a new connection, started by this call or an earlier
// one: the dial goes on past ctx, for the next request to use.
func (c *Client) dial(ctx context.Context) (*wire.Conn, error) {
	c.mu.Lock()
	if c.conn != nil {
		conn := c.conn
		c.mu.Unlock()
		return conn, nil
	}
	wait := c.dialing
	if wait == nil {
		wait = make(chan struct{})
		c.dialing = wait
		go c.connect(wait)
	}
	c.mu.Unlock()
	select {
	case <-wait:
		c.mu.Lock()
		conn, err := c.conn, c.dialErr
		c.mu.Unlock()
		if conn == nil {
			return nil, err
		}
		return conn, nil
	case <-ctx.Done():
		return nil, ctxError(ctx)
	}
}

func (c *Client) connect(done chan struct{}) {
	conn, err := open(c.machine, c.id, c.hosts, c.version)
	c.mu.Lock()
	c.conn, c.dialErr, c.dialing = conn, err, nil
	c.mu.Unlock()
	close(done)
}

// drop closes conn if it is still the client's.
func (c *Client) drop(conn *wire.Conn) {
	c.mu.Lock()
	if c.conn == conn {
		c.conn = nil
	}
	c.mu.Unlock()
	conn.Close()
}

// Close ends the connection; the next Do makes another.
func (c *Client) Close() {
	c.mu.Lock()
	conn := c.conn
	c.conn = nil
	c.mu.Unlock()
	if conn != nil {
		conn.Close()
	}
}

func ctxError(ctx context.Context) error {
	if errors.Is(ctx.Err(), context.DeadlineExceeded) {
		return &wire.Error{Code: wire.CodeTimeout, Message: "连接超时"}
	}
	return &wire.Error{Code: wire.CodeCancelled, Message: "已取消"}
}

// open connects to m and starts sessift there.
func open(m Machine, id *Identity, hosts *HostKeys, version string) (*wire.Conn, error) {
	addr := m.Addr()
	unavailable := func(format string, args ...any) error {
		return &wire.Error{Code: wire.CodeUnavailable, Message: fmt.Sprintf(format, args...)}
	}
	raw, err := (&net.Dialer{Timeout: ConnectTimeout, KeepAlive: keepAliveEvery}).Dial("tcp", addr)
	if err != nil {
		return nil, unavailable("连不上 %s：%s", addr, describeNetErr(err))
	}
	// The deadline covers SSH and the server's hello; lifted once it said it.
	raw.SetDeadline(time.Now().Add(ConnectTimeout))
	config := &ssh.ClientConfig{
		User:            m.User,
		Auth:            []ssh.AuthMethod{ssh.PublicKeys(id.signer)},
		HostKeyCallback: hosts.callback(addr),
		Timeout:         ConnectTimeout,
		ClientVersion:   "SSH-2.0-sessift-mobile",
	}
	cc, chans, reqs, err := ssh.NewClientConn(raw, addr, config)
	if err != nil {
		raw.Close()
		if changed, ok := errors.AsType[*HostKeyChangedError](err); ok {
			return nil, &wire.Error{Code: wire.CodeUnavailable, Message: changed.Error()}
		}
		if strings.Contains(err.Error(), "unable to authenticate") {
			return nil, unavailable("%s 没有接受 App 的公钥：把公钥加进 %s 的 ~/.ssh/authorized_keys", m.Name, m.User)
		}
		return nil, unavailable("和 %s 建立 SSH 连接失败：%s", addr, describeNetErr(err))
	}
	client := ssh.NewClient(cc, chans, reqs)
	sess, err := client.NewSession()
	if err != nil {
		client.Close()
		return nil, unavailable("%s 不让开会话：%v", m.Name, err)
	}
	stdin, _ := sess.StdinPipe()
	stdout, _ := sess.StdoutPipe()
	stderr := &tail{max: 4 << 10}
	sess.Stderr = stderr
	if err := sess.Start(m.command()); err != nil {
		client.Close()
		return nil, unavailable("在 %s 上启动 sessift 失败：%v", m.Name, err)
	}
	conn, err := wire.Handshake(stdout, stdin, version)
	if err != nil {
		client.Close()
		return nil, describeStart(m, err, stderr.String())
	}
	raw.SetDeadline(time.Time{})
	go func() {
		<-conn.Done()
		client.Close()
	}()
	go keepAlive(client, conn)
	return conn, nil
}

// keepAlive asks the server to answer now and then, and gives up on a
// connection that stopped answering.
func keepAlive(client *ssh.Client, conn *wire.Conn) {
	tick := time.NewTicker(keepAliveEvery)
	defer tick.Stop()
	misses := 0
	for {
		select {
		case <-conn.Done():
			return
		case <-tick.C:
		}
		answered := make(chan error, 1)
		go func() {
			_, _, err := client.SendRequest("keepalive@openssh.com", true, nil)
			answered <- err
		}()
		select {
		case err := <-answered:
			if err != nil {
				conn.Close()
				return
			}
			misses = 0
		case <-time.After(keepAliveEvery):
			if misses++; misses >= 3 {
				conn.Close()
				return
			}
		case <-conn.Done():
			return
		}
	}
}

// describeStart explains a server that did not start: sessift missing, a
// shell that printed too much, an old version.
func describeStart(m Machine, err error, stderr string) error {
	if e, ok := errors.AsType[*wire.Error](err); ok && e.Code == wire.CodeProtocolMismatch {
		return &wire.Error{Code: e.Code, Message: m.Name + " 上的 sessift 版本和 App 不配套，请更新：" + e.Message}
	}
	said := strings.TrimSpace(stderr)
	if noise, ok := errors.AsType[*wire.NoiseError](err); ok {
		said = strings.TrimSpace(said + "\n" + strings.TrimSpace(string(noise.Noise)))
	}
	lower := strings.ToLower(said)
	for _, sign := range []string{"not found", "unknown command", "no such file"} {
		if strings.Contains(lower, sign) {
			return &wire.Error{Code: wire.CodeRemoteMissing, Message: m.Name + " 上没找到 sessift：先在这台电脑上安装（brew install kadaliao/tap/sessift）"}
		}
	}
	if said == "" {
		said = err.Error()
	}
	return &wire.Error{Code: wire.CodeUnavailable, Message: fmt.Sprintf("%s 上的 sessift 没有启动：%s", m.Name, firstLines(said, 3))}
}

func describeNetErr(err error) string {
	var nerr net.Error
	if errors.As(err, &nerr) && nerr.Timeout() {
		return "超时"
	}
	msg := err.Error()
	switch {
	case strings.Contains(msg, "connection refused"):
		return "对方拒绝连接（SSH 没开，或端口不对）"
	case strings.Contains(msg, "no such host"):
		return "找不到这个主机名"
	case strings.Contains(msg, "network is unreachable"), strings.Contains(msg, "no route to host"):
		return "网络不通"
	}
	return msg
}

func firstLines(s string, n int) string {
	lines := strings.SplitN(s, "\n", n+1)
	if len(lines) > n {
		lines = lines[:n]
	}
	return strings.Join(lines, " ")
}

// tail keeps the last max bytes written to it.
type tail struct {
	mu  sync.Mutex
	max int
	buf []byte
}

func (t *tail) Write(p []byte) (int, error) {
	t.mu.Lock()
	defer t.mu.Unlock()
	t.buf = append(t.buf, p...)
	if over := len(t.buf) - t.max; over > 0 {
		t.buf = t.buf[over:]
	}
	return len(p), nil
}

func (t *tail) String() string {
	t.mu.Lock()
	defer t.mu.Unlock()
	return string(t.buf)
}

// Pool keeps a client for each machine.
type Pool struct {
	id      *Identity
	hosts   *HostKeys
	version string

	mu      sync.Mutex
	clients map[string]*Client
}

// NewPool makes clients that sign in with id and check hosts; version is
// the app's, as it tells the servers.
func NewPool(id *Identity, hosts *HostKeys, version string) *Pool {
	return &Pool{id: id, hosts: hosts, version: version, clients: map[string]*Client{}}
}

// Client is m's client, made again when m changed.
func (p *Pool) Client(m Machine) *Client {
	p.mu.Lock()
	defer p.mu.Unlock()
	if c := p.clients[m.Name]; c != nil {
		if c.machine == m {
			return c
		}
		c.Close()
	}
	c := &Client{machine: m, id: p.id, hosts: p.hosts, version: p.version}
	p.clients[m.Name] = c
	return c
}

// Keep closes the clients of machines not named.
func (p *Pool) Keep(names []string) {
	keep := map[string]bool{}
	for _, n := range names {
		keep[n] = true
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	for name, c := range p.clients {
		if !keep[name] {
			c.Close()
			delete(p.clients, name)
		}
	}
}

// CloseAll closes every connection, as the app goes to the background.
func (p *Pool) CloseAll() {
	p.mu.Lock()
	defer p.mu.Unlock()
	for _, c := range p.clients {
		c.Close()
	}
}
