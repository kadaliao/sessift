// Package view is the app's interface: the sessions of every machine and a
// search over them, a session to read, and the machines to search.
package view

import (
	"context"
	"maps"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/egoist/mygo/ui"

	"github.com/kadaliao/sessift/mobile/internal/app"
	"github.com/kadaliao/sessift/mobile/internal/remote"
	"github.com/kadaliao/sessift/mobile/internal/wire"
)

const (
	listPage    = 60
	searchLimit = 80
	// debounce is how long typing pauses before a search goes out.
	debounce = 250 * time.Millisecond
	// fastTimeout bounds a list or a search; slowTimeout reading a session
	// over a slow link.
	fastTimeout = 30 * time.Second
	slowTimeout = 60 * time.Second
)

// App is the state the views show.
type App struct {
	version string
	dir     string
	id      *remote.Identity
	hosts   *remote.HostKeys
	pool    *remote.Pool

	cfgMu sync.Mutex
	cfg   app.Config

	// Machines are the machines to search, as saved.
	Machines *ui.Signal[[]remote.Machine]
	// Status is how each machine answered last: "" for well.
	Status *ui.Signal[map[string]string]

	Router *ui.Router

	// The list, or the search when Query holds words.
	Query         *ui.Signal[string]
	MachineFilter *ui.Signal[string]
	SourceFilter  *ui.Signal[string]
	// RangeFilter is how many days back the list goes; 0 for all time.
	RangeFilter *ui.Signal[int]
	Agents      *ui.Signal[bool]
	Rows        *ui.Signal[[]Row]
	// Counts is how many sessions each source has on each machine, for the
	// filters but the source: what the source filter offers. A machine
	// whose server cannot say (before 0.7.0) has nil.
	Counts   *ui.Signal[map[string]map[string]int]
	Loading  *ui.Signal[bool]
	Problems *ui.Signal[[]Problem]
	list     listState
	listedAt time.Time // when the list was last asked for

	readers map[string]*Reader
	nextID  int

	c *ui.Context
}

// Row is a session in the list, or the best hit of one in a search.
type Row struct {
	Machine    string
	Source     string
	SessionID  string
	SourcePath string
	Project    string
	Title      string
	Kind       string
	LastMS     int64
	Messages   int64
	// A search's hit.
	Hit      bool
	RecordID string
	Role     string
	Snippet  string
}

// Key tells rows apart.
func (r Row) Key() string { return r.Machine + "\x00" + r.SessionID + "\x00" + r.SourcePath }

// Problem is a machine that did not answer.
type Problem struct {
	Machine string
	Message string
}

type listState struct {
	gen       int
	cancel    context.CancelFunc
	query     string
	since     int64 // the time filter's start, fixed when the list starts over, so pages agree
	sessions  map[string][]wire.SessionSummary
	hits      map[string][]wire.SearchHit
	problems  map[string]string
	pending   int
	offset    int
	more      bool
	loading   bool
	debounced func()
}

// New makes the state for config cfg, kept in dir, signing in with id.
func New(version, dir string, cfg app.Config, id *remote.Identity) *App {
	a := &App{
		version:       version,
		dir:           dir,
		id:            id,
		cfg:           cfg,
		Machines:      ui.NewSignalFunc(slices.Clone(cfg.Machines), slices.Equal),
		Status:        ui.NewSignalFunc(map[string]string{}, nil),
		Router:        ui.NewRouter("/"),
		Query:         ui.NewSignal(""),
		MachineFilter: ui.NewSignal(""),
		SourceFilter:  ui.NewSignal(""),
		RangeFilter:   ui.NewSignal(0),
		Agents:        ui.NewSignal(false),
		Rows:          ui.NewSignalFunc([]Row(nil), nil),
		Counts:        ui.NewSignalFunc(map[string]map[string]int{}, nil),
		Loading:       ui.NewSignal(false),
		Problems:      ui.NewSignalFunc([]Problem(nil), slices.Equal),
		readers:       map[string]*Reader{},
	}
	a.Router.SystemStack = true
	a.hosts = remote.NewHostKeys(cfg.HostKeys, func(all map[string]string) {
		a.cfgMu.Lock()
		a.cfg.HostKeys = all
		cfg := a.cfg
		a.cfgMu.Unlock()
		cfg.Save(dir)
	})
	a.pool = remote.NewPool(id, a.hosts, "mobile-"+version)
	return a
}

// Close ends every connection.
func (a *App) Close() { a.pool.CloseAll() }

// Identity is the app's key.
func (a *App) Identity() *remote.Identity { return a.id }

// post runs fn on the main thread, as a handler.
func (a *App) post(fn func()) { a.c.Post(fn) }

// saveMachines keeps machines and shows them.
func (a *App) saveMachines(machines []remote.Machine) error {
	a.cfgMu.Lock()
	a.cfg.Machines = slices.Clone(machines)
	cfg := a.cfg
	a.cfgMu.Unlock()
	if err := cfg.Save(a.dir); err != nil {
		return err
	}
	names := make([]string, len(machines))
	for i, m := range machines {
		names[i] = m.Name
	}
	a.pool.Keep(names)
	a.Machines.Set(slices.Clone(machines))
	if f := a.MachineFilter.Peek(); f != "" && !slices.Contains(names, f) {
		a.MachineFilter.Set("")
	}
	return nil
}

func (a *App) config() app.Config {
	a.cfgMu.Lock()
	defer a.cfgMu.Unlock()
	return a.cfg
}

// chosen are the machines the filter leaves.
func (a *App) chosen() []remote.Machine {
	all := a.Machines.Peek()
	f := a.MachineFilter.Peek()
	if f == "" {
		return all
	}
	for _, m := range all {
		if m.Name == f {
			return []remote.Machine{m}
		}
	}
	return nil
}

func (a *App) machine(name string) (remote.Machine, bool) {
	for _, m := range a.Machines.Peek() {
		if m.Name == name {
			return m, true
		}
	}
	return remote.Machine{}, false
}

// each runs fn on every machine at once, and done on the main thread with
// each one's error as it answers.
func (a *App) each(ctx context.Context, machines []remote.Machine, timeout time.Duration,
	fn func(ctx context.Context, m remote.Machine, conn *wire.Conn) error, done func(m remote.Machine, err error)) {
	for _, m := range machines {
		client := a.pool.Client(m)
		go func() {
			ctx, cancel := context.WithTimeout(ctx, timeout)
			defer cancel()
			err := client.Do(ctx, func(ctx context.Context, conn *wire.Conn) error { return fn(ctx, m, conn) })
			a.post(func() {
				a.noteStatus(m.Name, err)
				done(m, err)
			})
		}()
	}
}

// call runs fn on one machine, and done on the main thread.
func (a *App) call(ctx context.Context, m remote.Machine, timeout time.Duration,
	fn func(ctx context.Context, conn *wire.Conn) error, done func(err error)) {
	a.each(ctx, []remote.Machine{m}, timeout,
		func(ctx context.Context, _ remote.Machine, conn *wire.Conn) error { return fn(ctx, conn) },
		func(_ remote.Machine, err error) { done(err) })
}

func (a *App) noteStatus(name string, err error) {
	code := wire.CodeOf(err)
	if code == wire.CodeCancelled {
		return
	}
	st := a.Status.Peek()
	msg := ""
	if err != nil && code != wire.CodeBackend && code != wire.CodeBadRequest {
		msg = err.Error()
	}
	if st[name] == msg {
		if _, ok := st[name]; ok {
			return
		}
	}
	next := make(map[string]string, len(st)+1)
	for k, v := range st {
		next[k] = v
	}
	next[name] = msg
	a.Status.Set(next)
}

// listKey is what the list depends on.
type listKey struct {
	query, machine, source string
	days                   int
	agents                 bool
	machines               int
}

func (a *App) listKey() listKey {
	return listKey{
		query:    strings.TrimSpace(a.Query.Get()),
		machine:  a.MachineFilter.Get(),
		source:   a.SourceFilter.Get(),
		days:     a.RangeFilter.Get(),
		agents:   a.Agents.Get(),
		machines: machinesVersion(a.Machines.Get()),
	}
}

// machinesVersion changes when a machine is added, removed or changed.
func machinesVersion(ms []remote.Machine) int {
	h := 17
	for _, m := range ms {
		for _, part := range []string{m.Name, m.Host, m.User, m.Command} {
			for _, c := range part {
				h = h*31 + int(c)
			}
		}
		h = h*31 + m.Port
	}
	return h
}

// followList refreshes the list as what it depends on changes: at once for
// the filters, once typing pauses for the query.
func (a *App) followList() {
	ui.Watch(a.listKey, func(k, prev listKey) {
		if a.list.debounced != nil {
			a.list.debounced()
			a.list.debounced = nil
		}
		same := k
		same.query = prev.query
		typing := prev != (listKey{}) && k.query != prev.query && same == prev
		if typing && k.query != "" {
			a.list.debounced = a.c.After(debounce, a.Refresh)
			return
		}
		a.Refresh()
	})
}

// searchNow searches at once, without waiting for typing to pause.
func (a *App) searchNow() {
	ui.Flush() // the list's Watch sees the word just committed
	if a.list.debounced != nil {
		a.list.debounced()
		a.list.debounced = nil
		a.Refresh()
	}
}

func (a *App) filters() wire.Filters {
	kind := "conversation"
	if a.Agents.Peek() {
		kind = "all"
	}
	return wire.Filters{Source: a.SourceFilter.Peek(), SinceMS: a.list.since, Kind: kind}
}

// Refresh asks again for the list, or the search, from the top.
func (a *App) Refresh() {
	if a.list.cancel != nil {
		a.list.cancel()
	}
	ctx, cancel := context.WithCancel(context.Background())
	machines := a.chosen()
	a.listedAt = time.Now()
	a.list = listState{
		gen:      a.list.gen + 1,
		cancel:   cancel,
		query:    strings.TrimSpace(a.Query.Peek()),
		since:    since(a.RangeFilter.Peek()),
		sessions: map[string][]wire.SessionSummary{},
		hits:     map[string][]wire.SearchHit{},
		problems: map[string]string{},
		pending:  len(machines),
		loading:  len(machines) > 0,
	}
	a.Loading.Set(a.list.loading)
	a.Problems.Set(nil)
	if len(machines) == 0 {
		a.Rows.Set(nil)
		return
	}
	a.fetch(ctx, machines)
	a.count(ctx, machines)
}

// count asks each machine how many sessions each source has, apart from
// the list, which it does not hold up, nor the machine's status.
func (a *App) count(ctx context.Context, machines []remote.Machine) {
	gen := a.list.gen
	f := a.filters()
	f.Source = ""
	for _, m := range machines {
		client := a.pool.Client(m)
		go func() {
			ctx, cancel := context.WithTimeout(ctx, fastTimeout)
			defer cancel()
			var sources []wire.SourceCount
			err := client.Do(ctx, func(ctx context.Context, conn *wire.Conn) error {
				var err error
				sources, err = conn.Sources(ctx, wire.SourcesRequest{Filters: f})
				return err
			})
			var counts map[string]int
			switch {
			case wire.CodeOf(err) == wire.CodeUnsupported:
			case err != nil:
				return // the list says what went wrong
			default:
				counts = make(map[string]int, len(sources))
				for _, s := range sources {
					counts[s.Source] = s.Sessions
				}
			}
			a.post(func() {
				if a.list.gen != gen {
					return
				}
				next := maps.Clone(a.Counts.Peek())
				next[m.Name] = counts
				a.Counts.Set(next)
			})
		}()
	}
}

// Choosable is what the source filter offers: the sources with sessions
// on the machines it looks at, and the one chosen. All of them until a
// machine has answered, or while one cannot say; a machine that did not
// answer has nothing to choose.
func (a *App) Choosable() []string {
	counts := a.Counts.Get()
	machine := a.MachineFilter.Get()
	has := map[string]bool{}
	heard := false
	for _, m := range a.Machines.Get() {
		if machine != "" && m.Name != machine {
			continue
		}
		c, ok := counts[m.Name]
		if !ok {
			continue
		}
		if c == nil {
			return Sources
		}
		heard = true
		for src, n := range c {
			has[src] = has[src] || n > 0
		}
	}
	if !heard {
		return Sources
	}
	chosen := a.SourceFilter.Get()
	var out []string
	for _, src := range Sources {
		if has[src] || src == chosen {
			out = append(out, src)
		}
		delete(has, src)
	}
	// Sources newer than the app, by name.
	var more []string
	for src, ok := range has {
		if ok {
			more = append(more, src)
		}
	}
	slices.Sort(more)
	return append(out, more...)
}

// resumeAfter is how long the app is away before coming back refreshes the
// list.
const resumeAfter = 30 * time.Second

// Resume refreshes the list when the app comes back after a while: the
// agents went on working meanwhile. Any goroutine may call it.
func (a *App) Resume() {
	c := a.c
	if c == nil {
		return
	}
	c.Post(func() {
		if time.Since(a.listedAt) > resumeAfter && !a.list.loading {
			a.Refresh()
		}
	})
}

// More loads the next page of the list; a search has one page.
func (a *App) More() {
	l := &a.list
	if l.query != "" || l.loading || !l.more {
		return
	}
	machines := a.chosen()
	l.offset += listPage
	l.pending = len(machines)
	l.loading = true
	l.more = false
	a.Loading.Set(true)
	ctx, cancel := context.WithCancel(context.Background())
	prev := l.cancel
	l.cancel = func() { prev(); cancel() }
	a.fetch(ctx, machines)
}

func (a *App) fetch(ctx context.Context, machines []remote.Machine) {
	l := &a.list
	gen, query, offset, filters := l.gen, l.query, l.offset, a.filters()
	results := make(map[string]any, len(machines))
	var mu sync.Mutex
	a.each(ctx, machines, fastTimeout, func(ctx context.Context, m remote.Machine, conn *wire.Conn) error {
		var got any
		var err error
		if query == "" {
			got, err = conn.Sessions(ctx, wire.SessionsRequest{Limit: listPage, Offset: offset, Filters: filters})
		} else {
			got, err = conn.Search(ctx, wire.SearchRequest{
				Query: query, Limit: searchLimit, SnippetChars: 160, Filters: filters,
				UniqueSessions: true, Prefix: true,
			})
		}
		mu.Lock()
		results[m.Name] = got
		mu.Unlock()
		return err
	}, func(m remote.Machine, err error) {
		if a.list.gen != gen {
			return
		}
		l := &a.list
		l.pending--
		mu.Lock()
		got := results[m.Name]
		mu.Unlock()
		if err != nil {
			if wire.CodeOf(err) != wire.CodeCancelled {
				l.problems[m.Name] = err.Error()
			}
		} else if query == "" {
			page := got.([]wire.SessionSummary)
			l.sessions[m.Name] = append(l.sessions[m.Name], page...)
			if len(page) == listPage {
				l.more = true
			}
		} else {
			l.hits[m.Name] = got.([]wire.SearchHit)
		}
		if l.pending == 0 {
			l.loading = false
			a.Loading.Set(false)
		}
		a.showList()
	})
}

func (a *App) showList() {
	l := &a.list
	var rows []Row
	if l.query == "" {
		for _, s := range app.MergeSessions(l.sessions) {
			rows = append(rows, Row{
				Machine: s.Machine, Source: s.Item.Source, SessionID: s.Item.SessionID,
				SourcePath: s.Item.SourcePath, Project: s.Item.Project, Title: s.Item.Title,
				Kind: s.Item.Kind, LastMS: s.Item.LastMS, Messages: s.Item.MessageCount,
			})
		}
	} else {
		for _, h := range app.MergeHits(l.hits, searchLimit) {
			rows = append(rows, Row{
				Machine: h.Machine, Source: h.Item.Source, SessionID: h.Item.SessionID,
				SourcePath: h.Item.SourcePath, Project: h.Item.Project, Title: h.Item.Title,
				LastMS: h.Item.TsMS, Hit: true, RecordID: h.Item.RecordID, Role: h.Item.Role,
				Snippet: OneLine(h.Item.Snippet),
			})
		}
	}
	a.Rows.Set(rows)
	var problems []Problem
	for name, msg := range l.problems {
		problems = append(problems, Problem{Machine: name, Message: msg})
	}
	slices.SortFunc(problems, func(x, y Problem) int { return strings.Compare(x.Machine, y.Machine) })
	a.Problems.Set(problems)
}

// Open shows row's session.
func (a *App) Open(row Row) {
	a.nextID++
	id := itoa(a.nextID)
	r := a.newReader(row)
	a.readers[id] = r
	// Keep the readers the history can go back to, and a few more.
	if len(a.readers) > 8 {
		for k := range a.readers {
			if k != id && atoi(k) < a.nextID-8 {
				a.readers[k].Close()
				delete(a.readers, k)
			}
		}
	}
	a.Router.Push("/s/" + id)
}

func itoa(n int) string {
	if n == 0 {
		return "0"
	}
	var b []byte
	for ; n > 0; n /= 10 {
		b = append([]byte{byte('0' + n%10)}, b...)
	}
	return string(b)
}

func atoi(s string) int {
	n := 0
	for _, c := range s {
		if c < '0' || c > '9' {
			return -1
		}
		n = n*10 + int(c-'0')
	}
	return n
}
