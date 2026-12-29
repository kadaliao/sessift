package view

import (
	"strings"

	"fmt"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/mobile"

	"github.com/kadaliao/sessift/mobile/internal/remote"
)

// listPage is the first page: the search, the filters and the sessions of
// every machine, or what the search found.
func (a *App) listView() {
	choosingMachine := ui.NewSignal(false)
	choosingSource := ui.NewSignal(false)
	choosingRange := ui.NewSignal(false)
	refreshing := ui.NewSignal(false)
	ui.Watch(a.Loading.Get, func(loading, _ bool) {
		if !loading {
			refreshing.Set(false)
		}
	})

	ui.Column().Style(fill).Children(func() {
		ui.Row().Style(s.Padding(8, 12, 4, 12), s.Gap(8), s.Align(s.Center)).Children(func() {
			var search *ui.TextInputElement
			search = ui.SearchField(a.Query).Placeholder("搜索所有机器上的会话").
				Autocorrect(false).Capitalize(ui.CapitalizeNone).ReturnKey(ui.ReturnSearch).
				OnSubmit(func() {
					commit(search)
					a.searchNow()
				})
			search.Label("搜索").Style(s.Grow(1))
			ui.Button("").Label("机器").OnClick(func() { a.Router.Push("/machines") }).Children(func() {
				ui.Icon(iconServer)
			})
		})
		ui.Row().Style(s.Padding(4, 12, 8, 12), s.Gap(8), s.Overflow(s.ScrollX), s.NoShrink(true)).Children(func() {
			chip(func() string {
				if m := a.MachineFilter.Get(); m != "" {
					return m
				}
				return "全部机器"
			}, func() bool { return a.MachineFilter.Get() != "" }, func() { choosingMachine.Set(true) })
			chip(func() string {
				if src := a.SourceFilter.Get(); src != "" {
					return SourceName(src)
				}
				return "全部来源"
			}, func() bool { return a.SourceFilter.Get() != "" }, func() { choosingSource.Set(true) })
			chip(func() string { return RangeName(a.RangeFilter.Get()) },
				func() bool { return a.RangeFilter.Get() != 0 }, func() { choosingRange.Set(true) })
			chip(func() string { return "含子 agent" }, a.Agents.Get, func() { a.Agents.Set(!a.Agents.Peek()) })
		})
		ui.For(a.Problems, func(p Problem) string { return p.Machine }, func(p Problem) {
			ui.Row().Style(s.Margin(0, 12, 6, 12), s.Padding(8, 12), s.Radius(10), s.Gap(8),
				s.Background(s.LightDark(s.RGB(0xFD, 0xEC, 0xEC), s.RGB(0x3C, 0x1E, 0x1E))),
				s.Cursor(s.CursorPointer)).Role(ui.RoleButton).Label(p.Machine + " 出错").
				OnClick(func() { a.Router.Push("/machines/" + p.Machine) }).Children(func() {
				ui.Text(p.Machine).Style(s.FontWeight(s.Bold), s.FontSize(13), s.NoShrink(true))
				first, _, _ := strings.Cut(p.Message, "\n")
				ui.Text(first).Style(s.FontSize(13), s.MaxLines(3), s.Grow(1), s.Shrink(1), s.MinWidth(0))
			})
		})
		ui.Show(func() bool { return len(a.Machines.Get()) == 0 }, a.welcome, func() {
			// Without rows, a page of its own: what a List shows while it has
			// none lays out a character a line on iOS.
			ui.Show(func() bool { return len(a.Rows.Get()) == 0 }, func() {
				ui.ScrollView().Style(s.Grow(1), s.Width(s.Fill)).PullToRefresh(refreshing, a.Refresh).Children(a.empty)
			}, func() {
				ui.List(a.Rows, Row.Key, a.rowView).EstimatedRowHeight(76).
					NearEnd(10).EndReached(func(int) { a.More() }).Style(s.Grow(1), s.Width(s.Fill)).
					PullToRefresh(refreshing, a.Refresh)
			})
		})
	})

	choices(choosingMachine, "选择机器", func() int { return 1 + len(a.Machines.Get()) }, func() {
		choice("全部机器", func() bool { return a.MachineFilter.Get() == "" }, func() {
			a.MachineFilter.Set("")
			choosingMachine.Set(false)
		})
		ui.For(a.Machines, func(m remote.Machine) string { return m.Name }, func(m remote.Machine) {
			choice(m.Name, func() bool { return a.MachineFilter.Get() == m.Name }, func() {
				a.MachineFilter.Set(m.Name)
				choosingMachine.Set(false)
			})
		})
	})
	choices(choosingSource, "选择来源", func() int { return 1 + len(a.Choosable()) }, func() {
		choice("全部来源", func() bool { return a.SourceFilter.Get() == "" }, func() {
			a.SourceFilter.Set("")
			choosingSource.Set(false)
		})
		ui.For(a.Choosable, func(src string) string { return src }, func(src string) {
			choice(SourceName(src), func() bool { return a.SourceFilter.Get() == src }, func() {
				a.SourceFilter.Set(src)
				choosingSource.Set(false)
			})
		})
	})
	choices(choosingRange, "选择时间", func() int { return len(Ranges) }, func() {
		for _, days := range Ranges {
			choice(RangeName(days), func() bool { return a.RangeFilter.Get() == days }, func() {
				a.RangeFilter.Set(days)
				choosingRange.Set(false)
			})
		}
	})
}

// empty is what the list shows without rows: that it is loading, or why
// there are none, with a way out of filters that leave nothing.
func (a *App) empty() {
	narrowed := func() []string {
		var parts []string
		if m := a.MachineFilter.Get(); m != "" {
			parts = append(parts, m)
		}
		if src := a.SourceFilter.Get(); src != "" {
			parts = append(parts, SourceName(src))
		}
		if days := a.RangeFilter.Get(); days != 0 {
			parts = append(parts, RangeName(days))
		}
		return parts
	}
	ui.Column().Style(s.Width(s.Fill), s.Padding(80, 32, 32, 32), s.Gap(8), s.Align(s.Center)).Children(func() {
		ui.Show(a.Loading, func() { ui.Spinner() }, func() {
			ui.Text(func() string {
				if q := strings.TrimSpace(a.Query.Get()); q != "" {
					return "没有找到“" + q + "”"
				}
				if len(narrowed()) > 0 {
					return "没有符合条件的会话"
				}
				return "还没有会话"
			}).Style(s.FontSize(17), s.FontWeight(s.Medium), s.TextAlign(s.Center))
			ui.Text(func() string {
				if parts := narrowed(); len(parts) > 0 {
					return strings.Join(parts, " · ")
				}
				if a.Query.Get() != "" {
					return "换个词再搜一次试试"
				}
				return "电脑上用过 agent 之后，会话会出现在这里"
			}).Style(muted, s.TextAlign(s.Center))
			ui.Show(func() bool { return len(narrowed()) > 0 }, func() {
				ui.Box().Style(s.Height(8))
				ui.Button("清除筛选").OnClick(func() {
					a.MachineFilter.Set("")
					a.SourceFilter.Set("")
					a.RangeFilter.Set(0)
				})
			})
		})
	})
}

// choices shows a list of choices in a sheet as tall as they are, up to
// nearly the window's height, past which they scroll. It rests at one
// height only: resting below its tallest, a sheet leaves its bottom out of
// the window, and there the list's last choices scroll back out of sight.
func choices(open *ui.Signal[bool], label string, rows func() int, content func()) {
	c := ui.Current()
	safe := c.SafeArea()
	mobile.Sheet(open, mobile.SheetOptions{Label: label, DetentsFunc: func() []float32 {
		h := c.Size().Get().Height
		if h <= 0 {
			return []float32{0.5}
		}
		row := float32(44) // mobile.ListRow's height
		if mobile.Current() == mobile.Material {
			row = 56
		}
		// The rows, the list's padding, the grabber and the home indicator.
		need := float32(rows())*row + 8 + 24 + 20 + safe.Get().Bottom
		return []float32{min(0.92, need/h)}
	}}, func() {
		ui.ScrollView().Style(s.Grow(1)).Children(func() {
			ui.Column().Style(s.Padding(8, 0, 24, 0)).Children(content)
		})
	})
}

// chip is a filter's button, filled while it narrows the list.
func chip(label func() string, on func() bool, click func()) {
	ui.Row().Style(s.Padding(6, 12), s.Radius(16), s.Gap(4), s.Align(s.Center), s.NoShrink(true),
		s.Cursor(s.CursorPointer), s.Dynamic(func() s.Attr {
			if on() {
				return s.Of(s.Background(s.Palette.Accent), s.TextColor(s.Palette.AccentText))
			}
			return s.Of(s.Background(s.Palette.Surface), s.TextColor(s.Palette.Text))
		})).Role(ui.RoleButton).Label(label).OnClick(click).Children(func() {
		ui.Text(label).Style(s.FontSize(14), s.NoWrap(true))
	})
}

// choice is a row of a sheet choosing one of several.
func choice(label string, chosen func() bool, pick func()) {
	mobile.ListRow(mobile.RowOptions{Title: label, Trailing: func() {
		ui.Show(chosen, func() { ui.Text("✓").Style(s.TextColor(s.Palette.Accent), s.FontWeight(s.Bold)) })
	}}).OnClick(pick)
}

func (a *App) rowView(row Row, _ ui.ListRow) {
	ui.Column().Style(s.Padding(10, 16), s.Gap(4), s.Cursor(s.CursorPointer)).
		Role(ui.RoleButton).Label(rowLabel(row)).OnClick(func() { a.Open(row) }).Children(func() {
		ui.Row().Style(s.Gap(6), s.Align(s.Center)).Children(func() {
			sourceBadge(row.Source)
			ui.Text(row.Machine).Style(small, s.NoShrink(true))
			if row.Kind != "" && row.Kind != "main" {
				ui.Text(KindName(row.Kind)).Style(small, s.NoShrink(true))
			}
			ui.Box().Style(s.Grow(1))
			ui.Text(Relative(row.LastMS)).Style(small, s.NoShrink(true))
		})
		title := row.Title
		if title == "" {
			title = row.Project
		}
		if title != "" {
			ui.Text(title).Style(s.FontSize(16), s.FontWeight(s.Medium), s.MaxLines(2))
		}
		if row.Hit {
			ui.Spans(Marked(row.Snippet, Terms(a.list.query), mark)).Style(s.FontSize(14), muted, s.MaxLines(3))
		} else {
			meta := row.Project
			if row.Messages > 0 {
				if meta != "" {
					meta += " · "
				}
				meta += fmt.Sprintf("%d 条", row.Messages)
			}
			if meta != "" && meta != title {
				ui.Text(meta).Style(small, s.MaxLines(1))
			}
		}
	})
	ui.Box().Style(s.Height(0.5), s.Margin(0, 0, 0, 16), s.Background(s.Palette.Border))
}

func rowLabel(r Row) string {
	t := r.Title
	if t == "" {
		t = r.Project
	}
	return SourceName(r.Source) + " " + r.Machine + " " + t
}

// welcome is the first page while there are no machines.
func (a *App) welcome() {
	ui.Column().Style(s.Padding(40, 28), s.Gap(14), s.Align(s.Center)).Children(func() {
		ui.Text("在手机上查看各台电脑上的 agent 会话").Style(s.FontSize(20), s.FontWeight(s.Bold), s.TextAlign(s.Center))
		ui.Text("App 通过 SSH 连到你的电脑，在那里现场搜索，只把结果传回手机。电脑上要装好 sessift，并把 App 的公钥加进 ~/.ssh/authorized_keys。").
			Style(muted, s.TextAlign(s.Center))
		ui.PrimaryButton("添加机器").OnClick(func() { a.Router.Push("/machines/+") })
	})
}
