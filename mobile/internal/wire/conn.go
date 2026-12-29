package wire

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"slices"
	"sync"
	"sync/atomic"
	"time"
)

// Code names why a request failed: the server's codes, and the client's own
// for what happened on the way.
type Code string

const (
	CodeBadRequest       Code = "bad_request"
	CodeUnsupported      Code = "unsupported"
	CodeBackend          Code = "backend"
	CodeCancelled        Code = "cancelled"
	CodeInternal         Code = "internal"
	CodeProtocol         Code = "protocol"
	CodeProtocolMismatch Code = "protocol_mismatch"
	// Client side.
	CodeTimeout       Code = "timeout"
	CodeDisconnected  Code = "disconnected"
	CodeUnavailable   Code = "unavailable"
	CodeRemoteMissing Code = "remote_missing"
)

// Error is a failed request, or a connection that could not serve it.
type Error struct {
	Code    Code
	Message string
}

func (e *Error) Error() string { return e.Message }

// CodeOf is err's Code, or "" when err is not an *Error.
func CodeOf(err error) Code {
	if e, ok := errors.AsType[*Error](err); ok {
		return e.Code
	}
	return ""
}

// Conn is one connection to a server: requests go out on it concurrently,
// and their replies come back in any order.
type Conn struct {
	w     io.WriteCloser
	wmu   sync.Mutex
	zstd  bool
	hello ServerHello

	mu      sync.Mutex
	pending map[uint64]chan result
	next    uint64
	done    chan struct{}
	err     error // why the connection closed, once done is closed

	heard atomic.Int64 // when the last frame came, in Unix nanoseconds
}

type result struct {
	reply  json.RawMessage
	tookMS int64
	err    *Error
}

// Handshake starts a connection over r and w: it skips what the remote
// shell prints before the server's magic, says hello and reads the
// server's. client is the version the client reports.
func Handshake(r io.Reader, w io.WriteCloser, client string) (*Conn, error) {
	br := bufio.NewReaderSize(r, 64<<10)
	if err := skipMagic(br); err != nil {
		return nil, err
	}
	hello, _ := json.Marshal(map[string]any{
		"t": "hello", "protocol": Protocol, "version": client, "features": []string{"zstd"},
	})
	if err := writeFrame(w, hello, false); err != nil {
		return nil, err
	}
	body, err := readFrame(br)
	if err != nil {
		return nil, fmt.Errorf("reading the server's hello: %w", err)
	}
	var env envelope
	if err := json.Unmarshal(body, &env); err != nil {
		return nil, fmt.Errorf("reading the server's hello: %w", err)
	}
	switch env.T {
	case "hello":
	case "fatal":
		return nil, &Error{Code: Code(env.Code), Message: env.Message}
	default:
		return nil, fmt.Errorf("the server answered %q to hello", env.T)
	}
	c := &Conn{w: w, pending: map[uint64]chan result{}, done: make(chan struct{})}
	if err := json.Unmarshal(body, &c.hello); err != nil {
		return nil, err
	}
	if c.hello.Protocol != Protocol {
		return nil, &Error{Code: CodeProtocolMismatch, Message: fmt.Sprintf(
			"the server speaks protocol %d (sessift %s), this app %d", c.hello.Protocol, c.hello.Version, Protocol)}
	}
	c.zstd = slices.Contains(c.hello.Features, "zstd")
	c.heard.Store(time.Now().UnixNano())
	go c.readLoop(br)
	return c, nil
}

// Hello is what the server said of itself.
func (c *Conn) Hello() ServerHello { return c.hello }

// Heard is when the server last sent anything.
func (c *Conn) Heard() time.Time { return time.Unix(0, c.heard.Load()) }

// Done is closed once the connection is gone.
func (c *Conn) Done() <-chan struct{} { return c.done }

// Close ends the connection; the server exits as its input closes.
func (c *Conn) Close() error {
	c.fail(errors.New("closed"))
	return c.w.Close()
}

type envelope struct {
	T       string          `json:"t"`
	ID      uint64          `json:"id"`
	TookMS  int64           `json:"took_ms"`
	Reply   json.RawMessage `json:"reply"`
	Code    string          `json:"code"`
	Message string          `json:"message"`
}

func (c *Conn) readLoop(r io.Reader) {
	for {
		body, err := readFrame(r)
		if err != nil {
			if errors.Is(err, io.EOF) || errors.Is(err, io.ErrUnexpectedEOF) {
				err = errors.New("the connection closed")
			}
			c.fail(err)
			return
		}
		c.heard.Store(time.Now().UnixNano())
		var env envelope
		if json.Unmarshal(body, &env) != nil {
			continue
		}
		switch env.T {
		case "ok":
			c.deliver(env.ID, result{reply: env.Reply, tookMS: env.TookMS})
		case "err":
			c.deliver(env.ID, result{err: &Error{Code: Code(env.Code), Message: env.Message}})
		case "fatal":
			c.fail(&Error{Code: Code(env.Code), Message: env.Message})
			c.w.Close()
			return
		}
		// Anything else is a notice of a newer server: ignored.
	}
}

func (c *Conn) deliver(id uint64, r result) {
	c.mu.Lock()
	ch := c.pending[id]
	delete(c.pending, id)
	c.mu.Unlock()
	if ch != nil {
		ch <- r
	}
}

func (c *Conn) fail(err error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	select {
	case <-c.done:
	default:
		c.err = err
		close(c.done)
	}
}

func (c *Conn) send(body []byte) error {
	c.wmu.Lock()
	defer c.wmu.Unlock()
	return writeFrame(c.w, body, c.zstd)
}

// call sends op kind with its parameters req and decodes the reply, of
// kind want, into out.
func (c *Conn) call(ctx context.Context, kind string, req any, want string, out any) error {
	op, err := opJSON(kind, req)
	if err != nil {
		return err
	}
	ch := make(chan result, 1)
	c.mu.Lock()
	select {
	case <-c.done:
		c.mu.Unlock()
		return c.closedErr()
	default:
	}
	c.next++
	id := c.next
	c.pending[id] = ch
	c.mu.Unlock()

	msg := fmt.Appendf(nil, `{"t":"req","id":%d,"op":%s}`, id, op)
	if err := c.send(msg); err != nil {
		c.forget(id)
		return &Error{Code: CodeDisconnected, Message: err.Error()}
	}
	select {
	case r := <-ch:
		if r.err != nil {
			return r.err
		}
		return decodeReply(r.reply, want, out)
	case <-ctx.Done():
		c.forget(id)
		go c.send(fmt.Appendf(nil, `{"t":"cancel","id":%d}`, id))
		if errors.Is(ctx.Err(), context.DeadlineExceeded) {
			return &Error{Code: CodeTimeout, Message: "no answer in time"}
		}
		return &Error{Code: CodeCancelled, Message: "cancelled"}
	case <-c.done:
		return c.closedErr()
	}
}

func (c *Conn) forget(id uint64) {
	c.mu.Lock()
	delete(c.pending, id)
	c.mu.Unlock()
}

func (c *Conn) closedErr() error {
	if e, ok := errors.AsType[*Error](c.err); ok {
		return e
	}
	return &Error{Code: CodeDisconnected, Message: c.err.Error()}
}

// opJSON is req as an op: its fields with "kind" added.
func opJSON(kind string, req any) ([]byte, error) {
	if req == nil {
		return fmt.Appendf(nil, `{"kind":%q}`, kind), nil
	}
	body, err := json.Marshal(req)
	if err != nil {
		return nil, err
	}
	if len(body) < 2 || body[0] != '{' {
		return nil, fmt.Errorf("%s: parameters are not an object", kind)
	}
	head := fmt.Appendf(nil, `{"kind":%q`, kind)
	if string(body) != "{}" {
		head = append(head, ',')
	}
	return append(head, body[1:]...), nil
}

func decodeReply(raw json.RawMessage, want string, out any) error {
	var kind struct {
		Kind string `json:"kind"`
	}
	if err := json.Unmarshal(raw, &kind); err != nil {
		return &Error{Code: CodeProtocol, Message: "unreadable reply: " + err.Error()}
	}
	if kind.Kind != want {
		return &Error{Code: CodeProtocol, Message: fmt.Sprintf("asked for %s, got %s", want, kind.Kind)}
	}
	if out == nil {
		return nil
	}
	if err := json.Unmarshal(raw, out); err != nil {
		return &Error{Code: CodeProtocol, Message: "unreadable reply: " + err.Error()}
	}
	return nil
}

// Ping asks the server to answer at once.
func (c *Conn) Ping(ctx context.Context) error {
	return c.call(ctx, "ping", nil, "pong", nil)
}

// Info is the server's version, backend and load.
func (c *Conn) Info(ctx context.Context) (ServerInfo, error) {
	var info ServerInfo
	err := c.call(ctx, "info", nil, "info", &info)
	return info, err
}

// Search runs a full-text search.
func (c *Conn) Search(ctx context.Context, req SearchRequest) ([]SearchHit, error) {
	var r searchReply
	err := c.call(ctx, "search", req, "search", &r)
	return r.Hits, err
}

// Sessions lists sessions, the most recently active first.
func (c *Conn) Sessions(ctx context.Context, req SessionsRequest) ([]SessionSummary, error) {
	var r sessionsReply
	err := c.call(ctx, "sessions", req, "sessions", &r)
	return r.Sessions, err
}

// Sources reports the sources with sessions matching the filters, whatever
// their source. Servers before 0.7.0 answer CodeUnsupported.
func (c *Conn) Sources(ctx context.Context, req SourcesRequest) ([]SourceCount, error) {
	var r sourcesReply
	err := c.call(ctx, "sources", req, "sources", &r)
	return r.Sources, err
}

// Read reads a page of a session's records.
func (c *Conn) Read(ctx context.Context, req ReadRequest) (Page, error) {
	var p Page
	err := c.call(ctx, "read", req, "page", &p)
	return p, err
}

// Context reads the records around one.
func (c *Conn) Context(ctx context.Context, req ContextRequest) (Page, error) {
	var p Page
	err := c.call(ctx, "context", req, "page", &p)
	return p, err
}

// Image fetches one image of a record.
func (c *Conn) Image(ctx context.Context, req ImageRequest) (ImageData, error) {
	var d ImageData
	err := c.call(ctx, "image", req, "image", &d)
	return d, err
}
