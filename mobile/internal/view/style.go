package view

import (
	"fmt"
	"strings"
	"time"
	"unicode"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

// Sources are the agents sessift reads, in the order the filter lists them.
var Sources = []string{
	"claude", "codex", "pi", "opencode", "grok", "antigravity", "gemini", "qwen",
	"copilot", "cursor", "droid", "kimi", "goose", "crush", "kilo", "cline", "roo",
	"dsh",
}

// SourceName is how a source is called on screen.
func SourceName(source string) string {
	switch source {
	case "claude":
		return "Claude"
	case "codex":
		return "Codex"
	case "pi":
		return "Pi"
	case "opencode":
		return "OpenCode"
	case "grok":
		return "Grok"
	case "antigravity":
		return "Antigravity"
	case "gemini":
		return "Gemini CLI"
	case "qwen":
		return "Qwen Code"
	case "copilot":
		return "Copilot"
	case "droid":
		return "Droid"
	case "cursor":
		return "Cursor"
	case "kimi":
		return "Kimi Code"
	case "goose":
		return "Goose"
	case "crush":
		return "Crush"
	case "kilo":
		return "Kilo Code"
	case "cline":
		return "Cline"
	case "roo":
		return "Roo Code"
	case "dsh":
		return "DeepSeek Harness"
	}
	return "Agent"
}

var sourceColors = map[string]s.Color{
	"claude":      s.RGB(0xD9, 0x77, 0x57),
	"codex":       s.RGB(0x10, 0xA3, 0x7F),
	"pi":          s.RGB(0x8E, 0x6C, 0xEF),
	"opencode":    s.RGB(0x3B, 0x82, 0xF6),
	"grok":        s.RGB(0x9C, 0xA3, 0xAF),
	"antigravity": s.RGB(0x42, 0x85, 0xF4),
	"gemini":      s.RGB(0x06, 0xB6, 0xD4),
	"qwen":        s.RGB(0x63, 0x66, 0xF1),
	"copilot":     s.RGB(0xA8, 0x55, 0xF7),
	"droid":       s.RGB(0xD9, 0x77, 0x06),
	"cursor":      s.RGB(0x64, 0x74, 0x8B),
	"kimi":        s.RGB(0xEC, 0x48, 0x99),
	"goose":       s.RGB(0x84, 0xCC, 0x16),
	"crush":       s.RGB(0xE1, 0x1D, 0x48),
	"kilo":        s.RGB(0xEA, 0xB3, 0x08),
	"cline":       s.RGB(0x14, 0xB8, 0xA6),
	"roo":         s.RGB(0xBE, 0x18, 0x5D),
	"dsh":         s.RGB(0x4D, 0x6B, 0xFE),
}

// SourceColor is a source's own color.
func SourceColor(source string) s.Color {
	if c, ok := sourceColors[source]; ok {
		return c
	}
	return s.RGB(0x9C, 0xA3, 0xAF)
}

// KindName names the kinds of sessions that are not a conversation.
func KindName(kind string) string {
	switch kind {
	case "subagent":
		return "子 agent"
	case "fork":
		return "分叉"
	case "background":
		return "后台"
	case "guardian":
		return "审查"
	}
	return kind
}

// Ranges are the time filter's choices, in days back from now; 0 is all time.
// The terminal UI and the desktop app offer the same.
var Ranges = []int{0, 1, 7, 30, 90}

// RangeName names a choice of the time filter.
func RangeName(days int) string {
	switch days {
	case 0:
		return "全部时间"
	case 1:
		return "24 小时"
	}
	return fmt.Sprintf("%d 天", days)
}

// since is where the time filter starts: sessions last active from then on,
// in Unix milliseconds; 0 lets all through.
func since(days int) int64 {
	if days == 0 {
		return 0
	}
	return now().Add(-time.Duration(days) * 24 * time.Hour).UnixMilli()
}

// now is the clock the times are written against; tests set it.
var now = time.Now

// Relative is `刚才`, `5 分钟前`, `14:02`, `昨天 14:02`, `11-03`, or
// `2025-11-03` for another year.
func Relative(ms int64) string {
	if ms <= 0 {
		return ""
	}
	t, n := time.UnixMilli(ms).Local(), now()
	minutes := int(n.Sub(t) / time.Minute)
	switch {
	case minutes < 1:
		return "刚才"
	case minutes < 60:
		return fmt.Sprintf("%d 分钟前", minutes)
	case sameDay(t, n):
		return t.Format("15:04")
	case sameDay(t, n.AddDate(0, 0, -1)):
		return t.Format("昨天 15:04")
	case t.Year() == n.Year():
		return t.Format("01-02")
	}
	return t.Format("2006-01-02")
}

// Clock is the time of day, with the date when it is not today.
func Clock(ms int64) string {
	t, n := time.UnixMilli(ms).Local(), now()
	switch {
	case sameDay(t, n):
		return t.Format("15:04")
	case t.Year() == n.Year():
		return t.Format("01-02 15:04")
	}
	return t.Format("2006-01-02 15:04")
}

// Span is `2026-11-26 10:32–11:05`, with both dates when it crosses days.
func Span(start, end int64) string {
	if end <= 0 {
		return ""
	}
	e := time.UnixMilli(end).Local()
	if start <= 0 || start >= end {
		return e.Format("2006-01-02 15:04")
	}
	b := time.UnixMilli(start).Local()
	if sameDay(b, e) {
		return b.Format("2006-01-02 15:04") + "–" + e.Format("15:04")
	}
	return b.Format("2006-01-02 15:04") + " – " + e.Format("2006-01-02 15:04")
}

func sameDay(a, b time.Time) bool {
	ay, am, ad := a.Date()
	by, bm, bd := b.Date()
	return ay == by && am == bm && ad == bd
}

// Chars is a count of characters: `860 字`, `1.2 万字`.
func Chars(n int64) string {
	if n < 10000 {
		return fmt.Sprintf("%d 字", n)
	}
	return fmt.Sprintf("%.1f 万字", float64(n)/10000)
}

// Terms are the words of a query, to mark in what it found.
func Terms(query string) []string {
	var out []string
	for _, w := range strings.FieldsFunc(query, func(r rune) bool {
		return unicode.IsSpace(r) || r == '"'
	}) {
		if w = strings.TrimSpace(w); w != "" {
			out = append(out, w)
		}
	}
	return out
}

// Marked splits text into spans, the terms in it in mark's style.
func Marked(text string, terms []string, mark s.Attr) []ui.Span {
	if len(terms) == 0 || text == "" {
		return []ui.Span{{Text: text}}
	}
	lower := strings.ToLower(text)
	var spans []ui.Span
	start := 0
	for start < len(text) {
		at, n := -1, 0
		for _, t := range terms {
			if i := strings.Index(lower[start:], strings.ToLower(t)); i >= 0 && (at < 0 || i < at || (i == at && len(t) > n)) {
				at, n = i, len(t)
			}
		}
		if at < 0 {
			break
		}
		at += start
		// strings.ToLower keeps byte lengths for the scripts that matter
		// here; a term whose case changes length marks nothing.
		if at+n > len(text) || strings.ToLower(text[at:at+n]) != lower[at:at+n] {
			break
		}
		if at > start {
			spans = append(spans, ui.Span{Text: text[start:at]})
		}
		spans = append(spans, ui.Span{Text: text[at : at+n], Style: mark})
		start = at + n
	}
	if start < len(text) {
		spans = append(spans, ui.Span{Text: text[start:]})
	}
	return spans
}

// OneLine is text on one line: newlines and runs of spaces become one
// space.
func OneLine(text string) string {
	return strings.Join(strings.Fields(text), " ")
}

var (
	fill    = s.Of(s.Width(s.Fill), s.Height(s.Fill))
	muted   = s.TextColor(s.Palette.TextMuted)
	small   = s.Of(s.FontSize(12), s.TextColor(s.Palette.TextMuted))
	mark    = s.Of(s.Background(s.LightDark(s.RGB(0xFF, 0xE5, 0x8F), s.RGB(0x7A, 0x5B, 0x00))), s.Radius(2))
	mono    = s.Of(s.Font("monospace"), s.FontSize(12))
	section = s.Of(s.FontSize(13), s.TextColor(s.Palette.TextMuted), s.Padding(16, 16, 6, 16))
	card    = s.Of(s.Background(s.Palette.Surface), s.Radius(12))
)
