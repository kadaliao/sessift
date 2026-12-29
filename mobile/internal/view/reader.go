package view

import (
	"context"
	"encoding/base64"
	"fmt"
	"slices"
	"strings"
	"time"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/markdown"
	"github.com/egoist/mygo/ui/mobile"

	"github.com/kadaliao/sessift/mobile/internal/remote"
	"github.com/kadaliao/sessift/mobile/internal/wire"
)

const (
	// A page of records: limit × recordChars within maxChars, so that a
	// page always reaches its last record.
	readPage    = 50
	recordChars = 4000
	maxChars    = 200000
	// toolChars keeps long tool output from crowding out the conversation.
	toolChars = 1500
	// thumbSide is the most pixels a thumbnail keeps on a side, fullSide
	// a picture in the viewer.
	thumbSide = 480
	fullSide  = 4096
)

// Reader is one session being read: a window of its records, which grows
// toward either end as asked.
type Reader struct {
	a      *App
	row    Row
	terms  []string
	ctx    context.Context
	cancel context.CancelFunc

	// Main thread only.
	recs    []wire.RecordView
	lo      int // index of recs[0] in the session
	total   int // -1 while unknown
	more    bool
	topBusy bool
	endBusy bool
	thumbs  map[string]*ui.Signal[ui.ImageSource]
	raw     map[string][]byte // the images fetched, for the viewer

	Items    *ui.Signal[[]Item]
	Summary  *ui.Signal[wire.SessionSummary]
	Err      *ui.Signal[string]
	Busy     *ui.Signal[bool]
	Expanded *ui.Set[string]
	// Focus is the item to show once the records come: the hit, or the
	// last; -1 once shown.
	Focus  *ui.Signal[int]
	Viewer *ui.Signal[bool]
	Shown  *ui.Signal[ui.ImageSource]
	// Place is where the image shown is among the session's, "2 / 5";
	// empty when it is the only one.
	Place *ui.Signal[string]
	zoom  *ui.Signal[mobile.Zoom]
	// viewing is the key of the image in the viewer; slide how far a
	// finger moved it across, which follows the finger while sliding and
	// springs after.
	viewing string
	slide   *ui.Signal[float32]
	sliding *ui.Signal[bool]
	swipe   swipe
}

// Item is a row of a reader's list.
type Item struct {
	Kind  int
	Index int // the record's place in the session
	Rec   *wire.RecordView
}

const (
	itemHead = iota
	itemEarlier
	itemRecord
	itemLater
)

func (it Item) key() string {
	switch it.Kind {
	case itemHead:
		return "head"
	case itemEarlier:
		return "earlier"
	case itemLater:
		return "later"
	}
	return itoa(it.Index)
}

func (a *App) newReader(row Row) *Reader {
	ctx, cancel := context.WithCancel(context.Background())
	r := &Reader{
		a: a, row: row, ctx: ctx, cancel: cancel, total: -1,
		thumbs:   map[string]*ui.Signal[ui.ImageSource]{},
		raw:      map[string][]byte{},
		Items:    ui.NewSignalFunc([]Item{{Kind: itemHead}}, nil),
		Summary:  ui.NewSignal(wire.SessionSummary{}),
		Err:      ui.NewSignal(""),
		Busy:     ui.NewSignal(true),
		Expanded: ui.NewSet[string](),
		Focus:    ui.NewSignal(-1),
		Viewer:   ui.NewSignal(false),
		Shown:    ui.NewSignalFunc[ui.ImageSource](nil, nil),
		Place:    ui.NewSignal(""),
		zoom:     ui.NewSignal(mobile.Zoom{}),
		slide:    ui.NewSignal[float32](0),
		sliding:  ui.NewSignal(false),
	}
	if row.Hit {
		r.terms = Terms(a.list.query)
	}
	r.start()
	return r
}

// Close stops what the reader still asks for.
func (r *Reader) Close() { r.cancel() }

func (r *Reader) machine() (remote.Machine, bool) { return r.a.machine(r.row.Machine) }

func (r *Reader) readReq(offset, limit int) wire.ReadRequest {
	return wire.ReadRequest{
		SessionID: r.row.SessionID, SourcePath: r.row.SourcePath,
		Offset: offset, Limit: limit, MaxChars: maxChars, ToolChars: toolChars, RecordChars: recordChars,
	}
}

// readRange reads records [from, to), or from on to the end when to < 0,
// in as many pages as it takes.
func (r *Reader) readRange(ctx context.Context, conn *wire.Conn, from, to int) ([]wire.RecordView, *int, bool, error) {
	var out []wire.RecordView
	var total *int
	for {
		limit := readPage
		if to >= 0 {
			limit = min(readPage, to-from)
			if limit <= 0 {
				return out, total, true, nil
			}
		}
		page, err := conn.Read(ctx, r.readReq(from, limit))
		if err != nil {
			return out, total, false, err
		}
		total = page.Total
		out = append(out, page.Records...)
		more := page.NextOffset != nil
		if len(page.Records) == 0 || !more || to < 0 {
			return out, total, more, nil
		}
		from = *page.NextOffset
	}
}

// start reads the page around the hit, or the session's last page.
func (r *Reader) start() {
	m, ok := r.machine()
	if !ok {
		r.Busy.Set(false)
		r.Err.Set("这台机器已经删掉了")
		return
	}
	var recs []wire.RecordView
	var lo, at int
	var total *int
	var more bool
	r.a.call(r.ctx, m, slowTimeout, func(ctx context.Context, conn *wire.Conn) error {
		at = -1
		if r.row.Hit && r.row.RecordID != "" {
			p, err := conn.Context(ctx, wire.ContextRequest{
				RecordID: r.row.RecordID, SessionID: r.row.SessionID, MaxChars: 256,
			})
			switch {
			case err == nil:
				for i, rec := range p.Records {
					if rec.RecordID == r.row.RecordID {
						at = p.Offset + i
					}
				}
			case wire.CodeOf(err) != wire.CodeUnsupported:
				return err
			}
			lo = max(0, at-readPage/5)
		} else {
			p, err := conn.Read(ctx, wire.ReadRequest{
				SessionID: r.row.SessionID, SourcePath: r.row.SourcePath,
				Offset: 1 << 30, Limit: 1, MaxChars: 256,
			})
			if err != nil {
				return err
			}
			if p.Total != nil {
				lo = max(0, *p.Total-readPage)
			}
		}
		var err error
		recs, total, more, err = r.readRange(ctx, conn, lo, lo+readPage)
		return err
	}, func(err error) {
		r.Busy.Set(false)
		if err != nil {
			r.Err.Set(err.Error())
			return
		}
		r.recs, r.lo, r.more = recs, lo, more
		if total != nil {
			r.total = *total
			r.more = lo+len(recs) < r.total
		}
		r.show()
		focus := len(recs) // the last record: the head comes first
		if r.lo > 0 {
			focus++
		}
		if at >= 0 {
			focus = at - lo + 1
			if r.lo > 0 {
				focus++
			}
		}
		r.Focus.Set(focus)
	})
	r.a.call(r.ctx, m, fastTimeout, func(ctx context.Context, conn *wire.Conn) error {
		sessions, err := conn.Sessions(ctx, wire.SessionsRequest{Limit: 20, Filters: wire.Filters{
			SessionID: r.row.SessionID, Kind: "all",
		}})
		if err != nil {
			return err
		}
		for _, ss := range sessions {
			if ss.SourcePath == r.row.SourcePath || r.row.SourcePath == "" {
				summary := ss
				r.a.post(func() { r.Summary.Set(summary) })
				break
			}
		}
		return nil
	}, func(error) {})
}

func (r *Reader) show() {
	items := []Item{{Kind: itemHead}}
	if r.lo > 0 {
		items = append(items, Item{Kind: itemEarlier})
	}
	for i := range r.recs {
		items = append(items, Item{Kind: itemRecord, Index: r.lo + i, Rec: &r.recs[i]})
	}
	if r.more {
		items = append(items, Item{Kind: itemLater})
	}
	r.Items.Set(items)
}

// Earlier reads the page before the records shown.
func (r *Reader) Earlier() {
	m, ok := r.machine()
	if !ok || r.topBusy || r.lo == 0 {
		return
	}
	r.topBusy = true
	from, to := max(0, r.lo-readPage), r.lo
	var recs []wire.RecordView
	r.a.call(r.ctx, m, slowTimeout, func(ctx context.Context, conn *wire.Conn) error {
		var err error
		recs, _, _, err = r.readRange(ctx, conn, from, to)
		return err
	}, func(err error) {
		r.topBusy = false
		if err != nil {
			r.a.c.Toast("没读到更早的记录：" + err.Error())
			return
		}
		r.recs = append(slices.Clone(recs), r.recs...)
		r.lo = to - len(recs)
		r.show()
	})
}

// Later reads the page after the records shown.
func (r *Reader) Later() {
	m, ok := r.machine()
	if !ok || r.endBusy || !r.more {
		return
	}
	r.endBusy = true
	from := r.lo + len(r.recs)
	var recs []wire.RecordView
	var total *int
	var more bool
	r.a.call(r.ctx, m, slowTimeout, func(ctx context.Context, conn *wire.Conn) error {
		var err error
		recs, total, more, err = r.readRange(ctx, conn, from, from+readPage)
		return err
	}, func(err error) {
		r.endBusy = false
		if err != nil {
			r.a.c.Toast("没读到后面的记录：" + err.Error())
			return
		}
		r.recs = append(r.recs, recs...)
		r.more = more
		if total != nil {
			r.total = *total
			r.more = r.lo+len(r.recs) < r.total
		}
		r.show()
	})
}

// Whole reads record index again, without cutting it.
func (r *Reader) Whole(index int) {
	m, ok := r.machine()
	if !ok {
		return
	}
	var page wire.Page
	r.a.call(r.ctx, m, slowTimeout, func(ctx context.Context, conn *wire.Conn) error {
		var err error
		page, err = conn.Read(ctx, wire.ReadRequest{
			SessionID: r.row.SessionID, SourcePath: r.row.SourcePath, Offset: index, Limit: 1, MaxChars: maxChars,
		})
		return err
	}, func(err error) {
		if err != nil {
			r.a.c.Toast("没读到全文：" + err.Error())
			return
		}
		i := index - r.lo
		if len(page.Records) == 0 || i < 0 || i >= len(r.recs) {
			return
		}
		r.recs[i] = page.Records[0]
		r.Expanded.Add(page.Records[0].RecordID)
		r.show()
	})
}

// thumb is image n of rec as a thumbnail, fetched the first time it is
// asked for.
func (r *Reader) thumb(rec *wire.RecordView, n int) *ui.Signal[ui.ImageSource] {
	key := fmt.Sprintf("%s#%d", rec.RecordID, n)
	if sig, ok := r.thumbs[key]; ok {
		return sig
	}
	sig := ui.NewSignalFunc[ui.ImageSource](nil, nil)
	r.thumbs[key] = sig
	m, ok := r.machine()
	if !ok {
		return sig
	}
	var bitmap *ui.Bitmap
	var raw []byte
	r.a.call(r.ctx, m, slowTimeout, func(ctx context.Context, conn *wire.Conn) error {
		data, err := conn.Image(ctx, wire.ImageRequest{RecordID: rec.RecordID, SessionID: r.row.SessionID, Index: n})
		if err != nil {
			return err
		}
		raw, err = base64.StdEncoding.DecodeString(data.Data)
		if err != nil {
			return err
		}
		bitmap, err = ui.DecodeBitmapScaled(raw, thumbSide)
		return err
	}, func(err error) {
		if err == nil && bitmap != nil {
			r.raw[key] = raw
			sig.Set(bitmap)
			// Swiped to before it came.
			if r.Viewer.Peek() && r.viewing == key && r.Shown.Peek() == nil {
				r.Shown.Set(bitmap)
				r.sharpen(key, bitmap)
			}
		}
	})
	return sig
}

// picture is an image of a record read: its key, the record's place in
// recs, and which of the record's images it is.
type picture struct {
	key    string
	rec, n int
}

// pictures are the images of the records read, in the order they show.
func (r *Reader) pictures() []picture {
	var out []picture
	for i := range r.recs {
		for n := range r.recs[i].Images {
			out = append(out, picture{fmt.Sprintf("%s#%d", r.recs[i].RecordID, n), i, n})
		}
	}
	return out
}

// near is the image d places from the one shown, if there is one.
func (r *Reader) near(d int) (picture, bool) {
	all := r.pictures()
	for i, p := range all {
		if p.key == r.viewing {
			if j := i + d; j >= 0 && j < len(all) {
				return all[j], true
			}
			break
		}
	}
	return picture{}, false
}

// step shows the image d places from the one shown: the next one for 1,
// the one before for -1.
func (r *Reader) step(d int) bool {
	p, ok := r.near(d)
	if !ok {
		return false
	}
	r.thumb(&r.recs[p.rec], p.n) // fetched now, if its row never showed
	r.open(p.key)
	return true
}

// open shows image key in the viewer: its thumbnail at once (or as soon
// as it comes), the picture at its own size once decoded.
func (r *Reader) open(key string) {
	r.viewing = key
	r.zoom.Set(mobile.Zoom{})
	if !r.Viewer.Peek() {
		// Where the last swipe left it, as it closed.
		r.sliding.Set(true)
		r.slide.Set(0)
	}
	r.Viewer.Set(true)
	all := r.pictures()
	place := ""
	for i, p := range all {
		if p.key == key && len(all) > 1 {
			place = fmt.Sprintf("%d / %d", i+1, len(all))
		}
	}
	r.Place.Set(place)
	var thumb ui.ImageSource
	if sig := r.thumbs[key]; sig != nil {
		thumb = sig.Peek()
	}
	r.Shown.Set(thumb)
	if thumb != nil {
		r.sharpen(key, thumb)
	}
}

// sharpen shows image key at its own size in place of thumb once decoded.
func (r *Reader) sharpen(key string, thumb ui.ImageSource) {
	raw := r.raw[key]
	if raw == nil {
		return
	}
	c := r.a.c
	go func() {
		full, err := ui.DecodeBitmapScaled(raw, fullSide)
		if err != nil {
			return
		}
		c.Post(func() {
			if r.Viewer.Peek() && r.viewing == key && r.Shown.Peek() == thumb {
				r.Shown.Set(full)
			}
		})
	}()
}

// view is the reader's page.
func (r *Reader) view() {
	c := ui.Current()
	var list *ui.ListElement[Item, string]
	ui.Column().Style(fill).Children(func() {
		list = ui.List(r.Items, Item.key, r.item).EstimatedRowHeight(80).Style(s.Grow(1)).
			NearEnd(4).EndReached(func(int) { r.Later() })
		ui.Show(r.Busy, func() {
			ui.Row().Style(s.Justify(s.Center), s.Padding(24)).Children(func() {
				ui.Spinner()
			})
		})
	})
	ui.Watch(r.Focus.Get, func(focus, _ int) {
		if focus < 0 {
			return
		}
		r.Focus.Set(-1)
		c.After(0, func() { list.ScrollTo(focus, s.Start) })
	})
	r.viewer()
}

func (r *Reader) item(it Item, _ ui.ListRow) {
	switch it.Kind {
	case itemHead:
		r.head()
	case itemEarlier:
		ui.Row().Style(s.Justify(s.Center), s.Padding(4, 16, 12, 16)).Children(func() {
			ui.Button("加载更早的记录").OnClick(r.Earlier)
		})
	case itemLater:
		ui.Row().Style(s.Justify(s.Center), s.Padding(12, 16)).Children(func() {
			ui.Button("加载后面的记录").OnClick(r.Later)
		})
	default:
		r.record(it)
	}
}

func (r *Reader) head() {
	c := ui.Current()
	row := r.row
	ui.Column().Style(s.Padding(12, 16, 8, 16), s.Gap(6)).Children(func() {
		title := row.Title
		if title == "" {
			title = "（没有标题）"
		}
		ui.Text(title).Style(s.FontSize(20), s.FontWeight(s.Bold)).Selectable()
		ui.Row().Style(s.Gap(6), s.Align(s.Center), s.Wrap(true)).Children(func() {
			sourceBadge(row.Source)
			ui.Text(row.Machine).Style(small)
			ui.Text(func() string {
				var parts []string
				sum := r.Summary.Get()
				if p := row.Project; p != "" {
					parts = append(parts, p)
				}
				if sum.LastMS > 0 {
					parts = append(parts, Span(sum.StartedMS, sum.LastMS))
				}
				if sum.MessageCount > 0 {
					parts = append(parts, fmt.Sprintf("%d 条", sum.MessageCount))
				}
				if k := KindName(sum.Kind); k != "" && k != "main" {
					parts = append(parts, k)
				}
				return strings.Join(parts, " · ")
			}).Style(small)
		})
		ui.Row().Style(s.Gap(8), s.Wrap(true)).Children(func() {
			ui.Button("复制恢复命令").Disabled(func() bool { return r.Summary.Get().ResumeCmd == "" }).OnClick(func() {
				c.WriteClipboard(r.Summary.Peek().ResumeCmd)
				c.Toast("已复制恢复命令，到 " + row.Machine + " 的终端里粘贴")
			})
			ui.Button("复制会话 ID").OnClick(func() {
				c.WriteClipboard(row.SessionID)
				c.Toast("已复制会话 ID")
			})
		})
		ui.Show(func() bool { return r.Err.Get() != "" }, func() {
			ui.Text(r.Err).Style(s.TextColor(s.Palette.Danger), s.Padding(8, 0))
		})
	})
}

var mdOptions markdown.Options

func (r *Reader) record(it Item) {
	rec := it.Rec
	hit := r.row.Hit && rec.RecordID == r.row.RecordID
	box := s.Of(s.Padding(6, 16), s.Gap(4))
	if hit {
		box = s.Of(box, s.Background(s.LightDark(s.RGB(0xFF, 0xF6, 0xD5), s.RGB(0x3A, 0x30, 0x10))))
	}
	ui.Column().Style(box).Children(func() {
		switch rec.Role {
		case "user":
			r.userRecord(rec)
		case "assistant":
			r.assistantRecord(rec)
		case "summary":
			ui.Column().Style(card, s.Padding(10, 12), s.Gap(4)).Children(func() {
				ui.Text("回顾 · " + Clock(rec.TsMS)).Style(small)
				ui.Spans(Marked(rec.Text, r.terms, mark)).Style(s.FontSize(14)).Selectable()
			})
		default:
			r.toolRecord(rec)
		}
		if rec.Truncated {
			ui.Row().Children(func() {
				ui.Button(fmt.Sprintf("显示全部（%s）", Chars(rec.TotalChars))).OnClick(func() { r.Whole(it.Index) })
			})
		}
		if len(rec.Images) > 0 {
			r.images(rec)
		}
	})
}

func (r *Reader) userRecord(rec *wire.RecordView) {
	ui.Text("你 · " + Clock(rec.TsMS)).Style(small)
	ui.Column().Style(s.Background(s.LightDark(s.RGB(0xE8, 0xF0, 0xFE), s.RGB(0x1E, 0x2A, 0x3C))),
		s.Radius(12), s.Padding(10, 12)).Children(func() {
		ui.Spans(Marked(strings.TrimSpace(rec.Text), r.terms, mark)).Style(s.FontSize(15)).Selectable()
	})
}

func (r *Reader) assistantRecord(rec *wire.RecordView) {
	ui.Text(SourceName(r.row.Source) + " · " + Clock(rec.TsMS)).Style(small)
	ui.Column().Selectable().Children(func() {
		markdown.View(rec.Text, &mdOptions)
	})
}

func (r *Reader) toolRecord(rec *wire.RecordView) {
	id := rec.RecordID
	label := "输出"
	if rec.Role == "tool_use" {
		label = rec.ToolName
		if label == "" {
			label = "工具"
		}
	}
	ui.Column().Style(card, s.Padding(8, 12), s.Gap(6), s.Cursor(s.CursorPointer)).
		Role(ui.RoleButton).Label(label).OnClick(func() { r.Expanded.Toggle(id) }).Children(func() {
		ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
			arrow := "▸"
			ui.Text(func() string {
				if r.Expanded.Has(id) {
					return "▾"
				}
				return arrow
			}).Style(muted, s.FontSize(12))
			ui.Text(label).Style(s.FontSize(13), s.FontWeight(s.Medium), s.NoShrink(true))
			ui.Show(func() bool { return !r.Expanded.Has(id) }, func() {
				ui.Text(firstLine(rec.Text)).Style(mono, muted, s.MaxLines(1), s.Grow(1))
			})
		})
		ui.Show(func() bool { return r.Expanded.Has(id) }, func() {
			ui.Spans(Marked(strings.TrimRight(rec.Text, "\n"), r.terms, mark)).Style(mono).Selectable()
		})
	})
}

// firstLine is the first line of text that holds anything, cut short.
func firstLine(text string) string {
	for line := range strings.Lines(text) {
		if line = strings.TrimSpace(line); line != "" {
			if r := []rune(line); len(r) > 160 {
				return string(r[:160]) + "…"
			}
			return line
		}
	}
	return ""
}

func (r *Reader) images(rec *wire.RecordView) {
	ui.Row().Style(s.Gap(8), s.Wrap(true)).Children(func() {
		for n := range rec.Images {
			img := r.thumb(rec, n)
			key := fmt.Sprintf("%s#%d", rec.RecordID, n)
			ui.Box().Style(s.Width(func() float32 { return thumbWidth(img.Get()) }), s.Height(thumbHeight),
				s.Radius(8), s.Background(s.Palette.Surface),
				s.Overflow(s.Clip), s.Cursor(s.CursorPointer)).Role(ui.RoleButton).Label("图片").
				OnClick(func() {
					if img.Peek() != nil {
						r.open(key)
					}
				}).Children(func() {
				ui.Image(img).Fit(ui.Cover).Style(s.Width(s.Fill), s.Height(s.Fill))
			})
		}
	})
}

// thumbHeight is the height of a thumbnail in a record; thumbWidth its
// width for the picture's shape, square until it is fetched.
const thumbHeight = 120

func thumbWidth(img ui.ImageSource) float32 {
	b, ok := img.(*ui.Bitmap)
	if !ok || b == nil {
		return thumbHeight
	}
	w, h := b.Size()
	if w <= 0 || h <= 0 {
		return thumbHeight
	}
	return min(max(float32(thumbHeight)*float32(w)/float32(h), 60), 260)
}

// viewer shows the image tapped, which fingers zoom; swiped across, the
// session's next or previous image, and from the left edge to the right it
// goes back, closing. Zoomed, a finger moves the picture instead. The
// page's own swipe back waits while it shows (Route.PreventPop in View).
func (r *Reader) viewer() {
	mobile.Sheet(r.Viewer, mobile.SheetOptions{Detents: []float32{0.92}, Label: "图片", MaxWidth: -1,
		Background: s.RGB(0, 0, 0)}, func() {
		frame := ui.Box().Style(s.Grow(1), s.Width(s.Fill), s.Overflow(s.Clip)).DragAxis(s.Horizontal)
		frame.OnPointer(func(ev ui.PointerEvent) { r.swiped(ev, frame.Bounds().W) }).Children(func() {
			ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill), s.Dynamic(func() s.Attr {
				st := s.Of(s.Translate(r.slide.Get(), 0))
				if !r.sliding.Get() {
					st = s.Of(st, ui.Animate(slideBack))
				}
				return st
			})).Children(func() {
				mobile.Zoomable(r.zoom, mobile.ZoomOptions{Max: 6}, func() {
					ui.Image(r.Shown).Fit(ui.Contain).Style(s.Width(s.Fill), s.Height(s.Fill))
				}).Style(s.Grow(1), s.Width(s.Fill))
			})
		})
		ui.Show(func() bool { return r.Place.Get() != "" }, func() {
			ui.Row().Style(s.Justify(s.Center), s.Padding(10)).Children(func() {
				ui.Text(r.Place).Style(s.FontSize(13), s.TextColor(s.RGB(0xFF, 0xFF, 0xFF)),
					s.Background(s.RGBA(0xFF, 0xFF, 0xFF, 0.18)), s.Radius(10), s.PaddingX(10), s.PaddingY(3))
			})
		})
	})
}

var slideBack = &ui.Transition{Animation: ui.Snappy, Pose: true}

// swipe is a finger sliding the image across.
type swipe struct {
	on        bool
	edge      bool // from the left edge: going back
	x0        float32
	lastX     float32
	lastT     time.Time
	speed     float32 // DIPs a millisecond, the way it went last
	direction int     // -1 toward the previous image, 1 the next, 0 none there
}

// A swipe goes to the next image past swipeFar, or flung faster than
// swipeFast past swipeSlop; toward no image, the picture only yields a
// little. One from within swipeEdge of the left edge goes back past a
// third of the width, or flung, as iOS's.
const (
	swipeFar   = 72
	swipeSlop  = 24
	swipeFast  = 0.5
	swipeYield = 0.3
	swipeEdge  = 24
)

func (r *Reader) swiped(ev ui.PointerEvent, width float32) {
	w := &r.swipe
	x, now := ev.Window.X, time.Now()
	switch ev.Kind {
	case ui.PointerPress:
		*w = swipe{on: true, edge: x <= swipeEdge, x0: x, lastX: x, lastT: now}
		r.sliding.Set(true)
	case ui.PointerMove:
		if !w.on {
			*w = swipe{on: true, x0: x, lastX: x, lastT: now}
			r.sliding.Set(true)
		}
		if dt := float32(now.Sub(w.lastT).Seconds() * 1000); dt > 0 {
			w.speed = (x - w.lastX) / dt
		}
		w.lastX, w.lastT = x, now
		dx := x - w.x0
		if w.edge {
			r.slide.Set(max(0, dx))
			return
		}
		d := 1
		if dx > 0 {
			d = -1
		}
		w.direction = 0
		if _, ok := r.near(d); ok {
			w.direction = d
		} else {
			dx *= swipeYield
		}
		r.slide.Set(dx)
	case ui.PointerRelease, ui.PointerCancel:
		if !w.on {
			return
		}
		dx := w.lastX - w.x0
		if w.edge {
			back := dx > width/3 || dx > swipeSlop && w.speed > swipeFast
			*w = swipe{}
			if ev.Kind == ui.PointerRelease && back {
				r.Viewer.Set(false) // the picture stays where the finger left it as it goes
				return
			}
			r.sliding.Set(false)
			r.slide.Set(0)
			return
		}
		far := abs32(dx) > swipeFar || abs32(dx) > swipeSlop && abs32(w.speed) > swipeFast && (w.speed > 0) == (dx > 0)
		d := w.direction
		*w = swipe{}
		if ev.Kind == ui.PointerRelease && far && d != 0 && r.step(d) {
			// The new image comes in from the side the finger left.
			r.slide.Set(float32(d) * min(width, 160))
			r.a.c.After(0, func() {
				r.sliding.Set(false)
				r.slide.Set(0)
			})
			return
		}
		r.sliding.Set(false)
		r.slide.Set(0)
	}
}

func abs32(v float32) float32 {
	if v < 0 {
		return -v
	}
	return v
}

// sourceBadge is a source's name on its color.
func sourceBadge(source string) {
	ui.Row().Style(s.Gap(4), s.Align(s.Center), s.NoShrink(true)).Children(func() {
		ui.Box().Style(s.Width(8), s.Height(8), s.Radius(4), s.Background(SourceColor(source)))
		ui.Text(SourceName(source)).Style(s.FontSize(12), s.FontWeight(s.Medium), s.TextColor(SourceColor(source)))
	})
}
