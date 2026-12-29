package view

import (
	"image/png"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/egoist/mygo/ui"

	"github.com/kadaliao/sessift/mobile/internal/app"
	"github.com/kadaliao/sessift/mobile/internal/demo"
	"github.com/kadaliao/sessift/mobile/internal/remote"
	"github.com/kadaliao/sessift/mobile/internal/remote/sshtest"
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

// machines starts the demo's machines, each an SSH server over the fixture
// backend.
func machines(t *testing.T) []remote.Machine {
	bin := sessiftBinary(t)
	dir := t.TempDir()
	fixtures := demo.Fixtures(time.Now())
	var out []remote.Machine
	for _, name := range demo.Machines {
		home := filepath.Join(dir, name)
		os.MkdirAll(filepath.Join(home, ".sessift", "bin"), 0o755)
		os.Symlink(bin, filepath.Join(home, ".sessift", "bin", "sessift"))
		fixture := filepath.Join(home, "fixture.json")
		os.WriteFile(fixture, fixtures[name], 0o644)
		srv := &sshtest.Server{Env: []string{"HOME=" + home, "SESSIFT_HOME=" + filepath.Join(home, ".sessift"), "SESSIFT_FIXTURE=" + fixture}}
		if err := srv.Start("127.0.0.1:0"); err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { srv.Close() })
		host, port, _ := strings.Cut(srv.Addr(), ":")
		p, _ := strconv.Atoi(port)
		out = append(out, remote.Machine{Name: name, Host: host, Port: p, User: "demo"})
	}
	return out
}

type harness struct {
	t  *testing.T
	a  *App
	tt *ui.Tester
}

func start(t *testing.T, ms []remote.Machine) *harness {
	id, err := remote.NewIdentity("test")
	if err != nil {
		t.Fatal(err)
	}
	a := New("test", t.TempDir(), app.Config{Machines: ms}, id)
	t.Cleanup(a.Close)
	tt := ui.NewTester(a.View, 390, 780)
	return &harness{t: t, a: a, tt: tt}
}

// until runs frames until ok holds, while the machines answer in real time.
func (h *harness) until(what string, ok func() bool) {
	h.t.Helper()
	deadline := time.Now().Add(15 * time.Second)
	for !ok() {
		if time.Now().After(deadline) {
			h.t.Fatalf("%s: never happened; texts %q", what, h.tt.Texts())
		}
		h.tt.Frame()
		time.Sleep(5 * time.Millisecond)
	}
	h.tt.Frame()
}

// fill types text into the field named label.
func (h *harness) fill(label, text string) {
	h.t.Helper()
	field, ok := h.tt.AccessByRole(ui.RoleTextField, label)
	if !ok {
		h.t.Fatalf("no field %s", label)
	}
	h.tt.ClickAt(field.Bounds.Center())
	h.tt.Type(text)
}

// shot saves what shows, when $SHOTS names a directory.
func (h *harness) shot(name string) {
	dir := os.Getenv("SHOTS")
	if dir == "" {
		return
	}
	h.tt.Advance(time.Second)
	f, err := os.Create(filepath.Join(dir, name+".png"))
	if err != nil {
		h.t.Fatal(err)
	}
	defer f.Close()
	png.Encode(f, h.tt.Image())
}

func TestBrowseSearchAndRead(t *testing.T) {
	h := start(t, machines(t))
	tt := h.tt

	// Both machines' sessions, the newest first; sub-agents left out.
	h.until("the list", func() bool {
		return tt.HasText("给博客加上 RSS 订阅") && tt.HasText("按拍摄日期整理照片")
	})
	if tt.HasText("检查 RSS 输出是否合法") {
		t.Error("a sub-agent's session shows without asking")
	}
	rows := h.a.Rows.Peek()
	if len(rows) != 6 || rows[0].Title != "给博客加上 RSS 订阅" || rows[1].Machine != "mbp" {
		t.Errorf("rows: %+v", rows)
	}
	h.shot("1-list")

	// A filter narrows the list at once.
	if err := tt.Click("全部来源"); err != nil {
		t.Fatal(err)
	}
	tt.Advance(time.Second)
	if err := tt.Click("Codex"); err != nil {
		t.Fatal(err)
	}
	h.until("the codex sessions", func() bool { return len(h.a.Rows.Peek()) == 1 && !h.a.Loading.Peek() })
	if h.a.Rows.Peek()[0].Title != "修复登录后跳回首页的问题" {
		t.Errorf("filtered: %+v", h.a.Rows.Peek())
	}
	h.a.SourceFilter.Set("")
	tt.Frame()
	tt.Advance(time.Second)

	// The filter offers only the sources with sessions.
	if err := tt.Click("全部来源"); err != nil {
		t.Fatal(err)
	}
	tt.Advance(time.Second)
	offered := func(name string) bool { _, ok := tt.AccessByRole(ui.RoleButton, name); return ok }
	if !offered("Codex") || !offered("Gemini CLI") || offered("Grok") || offered("DeepSeek Harness") {
		t.Errorf("offered: %q", tt.Texts())
	}
	tt.Key(0, ui.KeyEscape)
	tt.Advance(time.Second)

	// A server that cannot say leaves all of them. The last scrolls into
	// sight, and stays there: a sheet resting below its tallest leaves its
	// bottom out of the window.
	h.a.Counts.Set(map[string]map[string]int{"mbp": nil, "mac-mini": {"claude": 1}})
	if err := tt.Click("全部来源"); err != nil {
		t.Fatal(err)
	}
	tt.Advance(time.Second)
	tt.Scroll(ui.Point{X: 195, Y: 600}, 0, 2000)
	tt.Advance(time.Second)
	last, ok := tt.AccessByRole(ui.RoleButton, "DeepSeek Harness")
	if b := last.Bounds; !ok || b.Y+b.H > 780 || b.Y < 0 {
		t.Fatalf("the last source, scrolled to: %+v (%v)", b, ok)
	}
	tt.ClickAt(last.Bounds.Center())
	tt.Advance(time.Second)
	if got := h.a.SourceFilter.Peek(); got != "dsh" {
		t.Errorf("chose %q", got)
	}
	h.a.SourceFilter.Set("")
	tt.Frame()

	// The time filter: what was active in the last 24 hours.
	tt.Advance(time.Second) // the sources' sheet goes away
	if err := tt.Click("全部时间"); err != nil {
		t.Fatal(err)
	}
	tt.Advance(time.Second)
	if err := tt.Click("24 小时"); err != nil {
		t.Fatal(err)
	}
	h.until("the last day's sessions", func() bool { return len(h.a.Rows.Peek()) == 3 && !h.a.Loading.Peek() })
	for _, r := range h.a.Rows.Peek() {
		if time.Since(time.UnixMilli(r.LastMS)) > 24*time.Hour {
			t.Errorf("older than a day: %+v", r)
		}
	}
	h.shot("1b-range")
	h.a.RangeFilter.Set(0)
	tt.Frame()

	// Nothing to show reads across the list, not a character a line.
	h.a.SourceFilter.Set("grok")
	h.until("no grok sessions", func() bool { return len(h.a.Rows.Peek()) == 0 && !h.a.Loading.Peek() })
	tt.Advance(time.Second)
	h.shot("1c-empty")
	if b, ok := tt.Find("没有符合条件的会话"); !ok || b.W < 100 || b.H > 40 {
		t.Errorf("nothing to show: %+v (%v) in %q", b, ok, tt.Texts())
	}
	if err := tt.Click("清除筛选"); err != nil {
		t.Fatal(err)
	}
	h.until("the sessions again", func() bool { return len(h.a.Rows.Peek()) == 6 && !h.a.Loading.Peek() })
	if h.a.SourceFilter.Peek() != "" {
		t.Errorf("the filter stayed: %q", h.a.SourceFilter.Peek())
	}

	// Typing searches once it pauses.
	if err := tt.Focus("搜索"); err != nil {
		t.Fatal(err)
	}
	tt.Type("重名")
	tt.Advance(debounce + 50*time.Millisecond)
	h.until("the search", func() bool {
		rows := h.a.Rows.Peek()
		return len(rows) == 1 && rows[0].Hit && !h.a.Loading.Peek()
	})
	if got := h.a.Rows.Peek()[0]; got.Machine != "mac-mini" || !strings.Contains(got.Snippet, "重名") {
		t.Errorf("hit: %+v", got)
	}
	h.shot("2-search")

	// Opening a hit shows the session around it.
	if err := tt.Click(rowLabel(h.a.Rows.Peek()[0])); err != nil {
		t.Fatal(err)
	}
	h.until("the session", func() bool { return tt.HasText("这是整理前的样子") && tt.HasText("复制恢复命令") })
	h.until("the summary", func() bool { return tt.HasText("条") })
	h.shot("3-reader")

	// A tool call opens to show all it holds.
	if tt.HasText("共 312 个文件") {
		t.Error("a tool's output shows before it is opened")
	}
	if err := tt.Click("Bash"); err != nil {
		t.Fatal(err)
	}
	tt.Frame()
	if !tt.HasText("python3 organize.py --dry-run") {
		t.Errorf("the tool call did not open: %q", tt.Texts())
	}

	// A picture opens in the viewer; a finger swiped across goes to the
	// session's next and previous ones, and one from the left edge closes
	// it, as going back does, on the session's page.
	var reader *Reader
	for _, r := range h.a.readers {
		reader = r
	}
	view := func() {
		h.until("the viewer", func() bool {
			if thumb, ok := tt.AccessByRole(ui.RoleButton, "图片"); ok && !reader.Viewer.Peek() {
				tt.ClickAt(thumb.Bounds.Center())
			}
			return reader.Viewer.Peek()
		})
		tt.Advance(time.Second)
	}
	view()
	if got := reader.Place.Peek(); got != "1 / 2" {
		t.Errorf("place: %q", got)
	}
	from := func(x, dx float32) {
		y := float32(420)
		tt.FingerDown(ui.Point{X: x, Y: y})
		for i := 1; i <= 6; i++ {
			tt.FingerMove(ui.Point{X: x + dx*float32(i)/6, Y: y})
			tt.Frame()
		}
		tt.FingerUp(ui.Point{X: x + dx, Y: y})
		tt.Advance(time.Second)
	}
	swipe := func(dx float32) { from(195-dx/2, dx) }
	first := reader.viewing
	swipe(-180)
	if got := reader.Place.Peek(); got != "2 / 2" || reader.viewing == first {
		t.Fatalf("a swipe to the left did not show the next picture: %q", got)
	}
	h.until("the next picture", func() bool { return reader.Shown.Peek() != nil })
	h.shot("4-viewer")
	swipe(-180)
	if got := reader.Place.Peek(); got != "2 / 2" {
		t.Errorf("past the last picture: %q", got)
	}
	if got := reader.slide.Peek(); got != 0 {
		t.Errorf("the picture did not spring back: %v", got)
	}
	swipe(180)
	if got := reader.Place.Peek(); got != "1 / 2" || reader.viewing != first {
		t.Errorf("a swipe to the right did not go back: %q", got)
	}
	if !reader.Viewer.Peek() {
		t.Fatal("a swipe to the right closed the viewer")
	}
	from(4, 200)
	if reader.Viewer.Peek() || !h.a.Router.CanGoBack() {
		t.Errorf("a swipe from the edge: viewer open %v, on the session's page %v", reader.Viewer.Peek(), h.a.Router.CanGoBack())
	}
	tt.Advance(time.Second)
	view()
	if got := reader.slide.Peek(); got != 0 {
		t.Errorf("opened again, the picture is %v across", got)
	}
	tt.Key(0, ui.KeyEscape) // Android's back: Escape first, which the sheet takes
	tt.Advance(time.Second)
	if reader.Viewer.Peek() || !h.a.Router.CanGoBack() {
		t.Errorf("going back: viewer open %v, on the session's page %v", reader.Viewer.Peek(), h.a.Router.CanGoBack())
	}
	if u := tt.Untracked(); len(u) > 0 {
		t.Errorf("untracked reads: %v", u)
	}
}

func TestMachines(t *testing.T) {
	h := start(t, nil)
	tt := h.tt
	h.until("the welcome", func() bool { return tt.HasText("添加机器") })
	h.shot("0-welcome")
	if err := tt.Click("添加机器"); err != nil {
		t.Fatal(err)
	}
	h.until("the form", func() bool { return tt.HasText("用户名") })
	if err := tt.Click("保存"); err != nil {
		t.Fatal(err)
	}
	tt.Frame()
	if !tt.HasText("给这台机器起个名字") {
		t.Errorf("saving an empty form: %q", tt.Texts())
	}
	h.fill("名字", "mm")
	h.fill("主机", "192.168.1.20")
	// A word the keyboard still composes counts, as the button commits it.
	field, _ := tt.AccessByRole(ui.RoleTextField, "用户名")
	tt.ClickAt(field.Bounds.Center())
	tt.Compose("me", 2)
	if err := tt.Click("保存"); err != nil {
		t.Fatal(err)
	}
	h.until("the machine saved", func() bool { return len(h.a.Machines.Peek()) == 1 })
	cfg, err := app.LoadConfig(h.a.dir)
	if err != nil || len(cfg.Machines) != 1 || cfg.Machines[0].Host != "192.168.1.20" || cfg.Machines[0].Port != 0 {
		t.Errorf("saved config: %+v, %v", cfg, err)
	}

	h.a.Router.Push("/machines")
	h.until("the machines", func() bool { return tt.HasText("App 的公钥") })
	if !tt.HasText(h.a.id.AuthorizedKey(keyComment)) {
		t.Error("the public key does not show")
	}
	h.shot("4-machines")
}
