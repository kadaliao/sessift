// Package wire speaks sessift's remote protocol (docs/remote-protocol.md) to a
// `sessift serve --stdio` at the other end of a byte stream: frames, zstd,
// the handshake, and requests answered out of order.
package wire

// Protocol is the protocol number this client speaks.
const Protocol = 1

// Filters narrow searches and session lists. Every field may be empty.
type Filters struct {
	Source    string `json:"source,omitempty"`
	Project   string `json:"project,omitempty"`
	Cwd       string `json:"cwd,omitempty"`
	Role      string `json:"role,omitempty"`
	SessionID string `json:"session_id,omitempty"`
	SinceMS   int64  `json:"since_ms,omitempty"`
	UntilMS   int64  `json:"until_ms,omitempty"`
	// Kind is a comma-separated list of session kinds, or the groups
	// "conversation" and "all".
	Kind string `json:"kind,omitempty"`
}

type SearchRequest struct {
	Query          string  `json:"query"`
	Limit          int     `json:"limit"`
	SnippetChars   int     `json:"snippet_chars"`
	Filters        Filters `json:"filters"`
	UniqueSessions bool    `json:"unique_sessions,omitempty"`
	// Prefix lets the last word be unfinished (search as you type).
	Prefix bool `json:"prefix,omitempty"`
}

type SearchHit struct {
	Score      float64 `json:"score"`
	TsMS       int64   `json:"ts_ms"`
	Source     string  `json:"source"`
	SessionID  string  `json:"session_id"`
	SourcePath string  `json:"source_path"`
	RecordID   string  `json:"record_id"`
	Project    string  `json:"project"`
	Role       string  `json:"role"`
	Snippet    string  `json:"snippet"`
	Title      string  `json:"title,omitempty"`
}

type SessionsRequest struct {
	Limit   int     `json:"limit"`
	Offset  int     `json:"offset"`
	Filters Filters `json:"filters"`
	Brief   bool    `json:"brief,omitempty"`
}

// SourcesRequest asks how many sessions each source has; Filters.Source is
// ignored.
type SourcesRequest struct {
	Filters Filters `json:"filters"`
}

type SourceCount struct {
	Source   string `json:"source"`
	Sessions int    `json:"sessions"`
}

type SessionSummary struct {
	Source       string `json:"source"`
	SessionID    string `json:"session_id"`
	SourcePath   string `json:"source_path"`
	Project      string `json:"project"`
	Cwd          string `json:"cwd,omitempty"`
	Title        string `json:"title,omitempty"`
	StartedMS    int64  `json:"started_ms,omitempty"`
	LastMS       int64  `json:"last_ms"`
	MessageCount int64  `json:"message_count,omitempty"`
	Kind         string `json:"kind,omitempty"`
	ResumeCmd    string `json:"resume_cmd,omitempty"`
}

type ReadRequest struct {
	SessionID  string `json:"session_id"`
	SourcePath string `json:"source_path,omitempty"`
	Offset     int    `json:"offset"`
	Limit      int    `json:"limit"`
	MaxChars   int    `json:"max_chars"`
	// ToolChars cuts each tool call and output to this many characters
	// before the page's budget is shared out; 0 leaves them whole.
	ToolChars int `json:"tool_chars,omitempty"`
	// RecordChars cuts every record to this many characters first.
	RecordChars int `json:"record_chars,omitempty"`
}

type ContextRequest struct {
	RecordID  string `json:"record_id"`
	SessionID string `json:"session_id,omitempty"`
	Before    int    `json:"before"`
	After     int    `json:"after"`
	MaxChars  int    `json:"max_chars"`
	ToolChars int    `json:"tool_chars,omitempty"`
}

type Page struct {
	SessionID  string       `json:"session_id"`
	SourcePath string       `json:"source_path"`
	Offset     int          `json:"offset"`
	Total      *int         `json:"total,omitempty"`
	NextOffset *int         `json:"next_offset"`
	Records    []RecordView `json:"records"`
}

type RecordView struct {
	RecordID   string      `json:"record_id"`
	TsMS       int64       `json:"ts_ms"`
	Role       string      `json:"role"`
	ToolName   string      `json:"tool_name,omitempty"`
	Text       string      `json:"text"`
	TotalChars int64       `json:"total_chars"`
	Truncated  bool        `json:"truncated"`
	Images     []ImageInfo `json:"images,omitempty"`
}

type ImageInfo struct {
	MediaType string `json:"media_type"`
	Bytes     int64  `json:"bytes"`
}

type ImageRequest struct {
	RecordID  string `json:"record_id"`
	SessionID string `json:"session_id,omitempty"`
	Index     int    `json:"index"`
}

type ImageData struct {
	MediaType string `json:"media_type"`
	// Data is base64, as the session record has it.
	Data string `json:"data"`
}

type BackendInfo struct {
	Kind    string `json:"kind"`
	Version string `json:"version"`
}

type ServerInfo struct {
	Host           string      `json:"host"`
	Version        string      `json:"version"`
	Protocol       int         `json:"protocol"`
	Backend        BackendInfo `json:"backend"`
	UptimeMS       int64       `json:"uptime_ms"`
	ActiveRequests int         `json:"active_requests"`
}

// ServerHello is the server's answer to the client's hello.
type ServerHello struct {
	Protocol int          `json:"protocol"`
	Version  string       `json:"version"`
	Host     string       `json:"host"`
	Features []string     `json:"features"`
	Backend  *BackendInfo `json:"backend,omitempty"`
}

// Replies, as the "reply" of an "ok" names them by "kind".
type (
	searchReply   struct{ Hits []SearchHit }
	sessionsReply struct{ Sessions []SessionSummary }
	sourcesReply  struct{ Sources []SourceCount }
	pongReply     struct {
		ServerTimeMS int64 `json:"server_time_ms"`
	}
)
