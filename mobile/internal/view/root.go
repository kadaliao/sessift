package view

import (
	_ "embed"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

//go:embed icons/server.svg
var serverSVG []byte

var iconServer = ui.MustParseSVG(serverSVG)

// View is the window's view: the pages, on the system's stack on phones.
func (a *App) View() {
	a.c = ui.Current()
	a.followList()
	ui.Column().Style(fill, s.Background(s.Palette.Background)).Children(func() {
		ui.Show(func() bool { return !a.Router.InSystemStack() && a.Router.CanGoBack() }, func() {
			ui.Row().Style(s.Padding(8), s.Gap(8), s.Align(s.Center)).Children(func() {
				ui.BackButton(a.Router)
				ui.Text(a.Router.Title).Style(s.FontWeight(s.Bold))
			})
		})
		a.Router.View(func(r *ui.Route) {
			switch {
			case r.Match("/"):
				r.Title("会话")
				a.listView()
			case r.Match("/s/{id}"):
				reader := a.readers[r.Param("id")]
				if reader == nil {
					r.Title("会话")
					ui.Text("这个会话已经关掉了").Style(muted, s.Padding(24))
					return
				}
				r.Title(func() string {
					if t := reader.row.Title; t != "" {
						return t
					}
					return SourceName(reader.row.Source)
				})
				// While a picture shows, a finger swiped across goes through
				// the pictures: the system's swipe back, which iOS 26 starts
				// anywhere on the page, is off, and the back button closes
				// the picture instead of leaving the page.
				r.PreventPop(reader.Viewer)
				r.OnPopAttempt(func() { reader.Viewer.Set(false) })
				reader.view()
			case r.Match("/machines"):
				r.Title("机器")
				a.machinesView()
			case r.Match("/machines/{name}"):
				name := r.Param("name")
				if name == "+" {
					r.Title("添加机器")
				} else {
					r.Title(name)
				}
				a.editView(name)
			default:
				ui.Text("找不到这一页").Style(muted, s.Padding(24))
			}
		})
	})
}
