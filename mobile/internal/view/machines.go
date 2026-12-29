package view

import (
	"context"
	"fmt"
	"slices"
	"strconv"
	"strings"

	"github.com/egoist/mygo"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/mobile"

	"github.com/kadaliao/sessift/mobile/internal/remote"
	"github.com/kadaliao/sessift/mobile/internal/wire"
)

// keyComment ends the public key's line, to tell it apart in
// authorized_keys.
const keyComment = "sessift-mobile"

// machinesView lists the machines, and the app's key to let it in.
func (a *App) machinesView() {
	c := ui.Current()
	ui.ScrollView().Style(fill).Children(func() {
		ui.Column().Style(s.Padding(0, 0, 32, 0)).Children(func() {
			mobile.Section("机器", func() {
				ui.For(a.Machines, func(m remote.Machine) string { return m.Name }, func(m remote.Machine) {
					mobile.ListRow(mobile.RowOptions{
						Title:      m.Name,
						Subtitle:   m.User + "@" + m.Addr(),
						Disclosure: true,
						Trailing: func() {
							ui.Text(func() string {
								msg, ok := a.Status.Get()[m.Name]
								switch {
								case !ok:
									return ""
								case msg == "":
									return "正常"
								}
								return "出错"
							}).Style(s.FontSize(13), s.Dynamic(func() s.Attr {
								if a.Status.Get()[m.Name] != "" {
									return s.TextColor(s.Palette.Danger)
								}
								return s.TextColor(s.Palette.Success)
							}))
						},
					}).OnClick(func() { a.Router.Push("/machines/" + m.Name) })
				})
				mobile.ListRow(mobile.RowOptions{Title: "添加机器", Leading: func() {
					ui.Text("+").Style(s.TextColor(s.Palette.Accent), s.FontSize(20))
				}}).OnClick(func() { a.Router.Push("/machines/+") })
			})
			ui.Text("App 的公钥").Style(section)
			ui.Column().Style(s.Margin(0, 16), s.Padding(12), s.Gap(10), card).Children(func() {
				ui.Text("把下面这行加进每台电脑的 ~/.ssh/authorized_keys，App 才能登录。电脑上要开着 SSH（macOS：系统设置 › 通用 › 共享 › 远程登录）。").
					Style(s.FontSize(13), muted)
				ui.Text(a.id.AuthorizedKey(keyComment)).Style(mono).Selectable()
				ui.Text("指纹 " + a.id.Fingerprint()).Style(small).Selectable()
				ui.Row().Style(s.Gap(8), s.Wrap(true)).Children(func() {
					ui.Button("复制公钥").OnClick(func() {
						c.WriteClipboard(a.id.AuthorizedKey(keyComment))
						c.Toast("已复制公钥")
					})
					ui.Button("复制添加命令").OnClick(func() {
						c.WriteClipboard(authorizeCommand(a.id.AuthorizedKey(keyComment)))
						c.Toast("已复制命令，到电脑的终端里粘贴运行")
					})
					ui.Button("分享…").OnClick(func() {
						if err := mygo.Share(mygo.ShareOptions{Text: a.id.AuthorizedKey(keyComment)}); err != nil {
							c.Toast("分享失败：" + err.Error())
						}
					})
				})
			})
			ui.Text("sessift 是一个开源工具，在电脑上用 brew install kadaliao/tap/sessift 安装。").Style(section)
		})
	})
}

// authorizeCommand adds key to authorized_keys, in any shell.
func authorizeCommand(key string) string {
	return "mkdir -p ~/.ssh && chmod 700 ~/.ssh && echo '" + key + "' >> ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys"
}

// editView changes the machine named name, or adds one for "+".
func (a *App) editView(name string) {
	c := ui.Current()
	m, existing := a.machine(name)
	if name == "+" {
		existing = false
	}
	if !existing {
		m = remote.Machine{Port: 22}
	}
	port := ""
	if m.Port != 0 {
		port = strconv.Itoa(m.Port)
	}
	fName, fHost, fPort, fUser, fCmd := ui.NewSignal(m.Name), ui.NewSignal(m.Host), ui.NewSignal(port),
		ui.NewSignal(m.User), ui.NewSignal(m.Command)
	problem := ui.NewSignal("")
	testing := ui.NewSignal(false)
	result := ui.NewSignal("")
	resultOK := ui.NewSignal(false)
	confirmDelete := ui.NewSignal(false)

	read := func() (remote.Machine, string) {
		got := remote.Machine{
			Name: strings.TrimSpace(fName.Peek()), Host: strings.TrimSpace(fHost.Peek()),
			User: strings.TrimSpace(fUser.Peek()), Command: strings.TrimSpace(fCmd.Peek()),
		}
		if p := strings.TrimSpace(fPort.Peek()); p != "" {
			n, err := strconv.Atoi(p)
			if err != nil || n < 1 || n > 65535 {
				return got, "端口要在 1 到 65535 之间"
			}
			got.Port = n
		}
		if got.Port == 22 {
			got.Port = 0
		}
		old := ""
		if existing {
			old = name
		}
		return got, a.config().CheckMachine(old, got)
	}

	ui.ScrollView().Style(fill).Children(func() {
		ui.Column().Style(s.Padding(16), s.Gap(14)).Children(func() {
			fields := []*ui.TextInputElement{
				field("名字", "例如 mbp、mac-mini", fName, ui.KeyboardDefault),
				field("主机", "主机名或 IP 地址", fHost, ui.KeyboardURL),
				field("端口", "22", fPort, ui.KeyboardNumber),
				field("用户名", "登录电脑用的用户名", fUser, ui.KeyboardDefault),
				field("sessift 命令（可不填）", "~/.sessift/bin/sessift", fCmd, ui.KeyboardDefault),
			}
			ui.Show(func() bool { return problem.Get() != "" }, func() {
				ui.Text(problem).Style(s.TextColor(s.Palette.Danger))
			})
			ui.Row().Style(s.Gap(10), s.Wrap(true)).Children(func() {
				committing(ui.PrimaryButton("保存"), fields, func() {
					got, bad := read()
					if bad != "" {
						problem.Set(bad)
						return
					}
					cfg := a.config()
					old := ""
					if existing {
						old = name
					}
					cfg.PutMachine(old, got)
					if err := a.saveMachines(cfg.Machines); err != nil {
						problem.Set("没保存上：" + err.Error())
						return
					}
					c.Toast("已保存")
					a.Router.Back()
				})
				committing(ui.Button(func() string {
					if testing.Get() {
						return "连接中…"
					}
					return "测试连接"
				}).Disabled(testing), fields, func() {
					got, bad := read()
					if bad != "" {
						problem.Set(bad)
						return
					}
					problem.Set("")
					testing.Set(true)
					result.Set("")
					a.test(got, func(msg string, ok bool) {
						testing.Set(false)
						result.Set(msg)
						resultOK.Set(ok)
					})
				})
			})
			ui.Show(func() bool { return result.Get() != "" }, func() {
				ui.Text(result).Style(s.FontSize(14), s.Dynamic(func() s.Attr {
					if resultOK.Get() {
						return s.TextColor(s.Palette.Success)
					}
					return s.TextColor(s.Palette.Danger)
				})).Selectable()
			})
			if existing {
				ui.Text(func() string {
					if msg := a.Status.Get()[name]; msg != "" {
						return "上次出错：" + msg
					}
					return ""
				}).Style(s.FontSize(13), s.TextColor(s.Palette.Danger), s.BreakAll(true)).Selectable()
				if fp := a.hosts.Fingerprint(m.Addr()); fp != "" {
					ui.Column().Style(s.Gap(6), s.Padding(8, 0, 0, 0)).Children(func() {
						ui.Text("主机密钥 "+fp).Style(small, s.BreakAll(true)).Selectable()
						ui.Button("忘记主机密钥").OnClick(func() {
							a.hosts.Forget(m.Addr())
							a.pool.Client(m).Close()
							c.Toast("忘掉了，重新连接时记住新的主机密钥")
							a.Router.Back()
							a.Refresh()
						})
					})
				}
				ui.Button("删除这台机器").Style(s.TextColor(s.Palette.Danger)).OnClick(func() { confirmDelete.Set(true) })
			}
		})
	})
	if existing {
		mobile.ActionSheet(confirmDelete, mobile.ActionSheetOptions{Title: "删除 " + name + "？", Message: "只是从 App 里去掉，电脑上什么都不变。"},
			mobile.Action{Label: "删除", Destructive: true, OnTap: func() {
				cfg := a.config()
				cfg.RemoveMachine(name)
				if err := a.saveMachines(cfg.Machines); err != nil {
					c.Toast("没删掉：" + err.Error())
					return
				}
				a.Router.Back()
			}},
		)
	}
}

func field(label, placeholder string, value *ui.Signal[string], kb ui.KeyboardKind) *ui.TextInputElement {
	var in *ui.TextInputElement
	ui.Column().Style(s.Gap(6)).Children(func() {
		ui.Text(label).Style(s.FontSize(13), muted)
		in = ui.TextInput(value).Placeholder(placeholder).Keyboard(kb).
			Capitalize(ui.CapitalizeNone).Autocorrect(false).ReturnKey(ui.ReturnNext)
		in.Label(label)
	})
	return in
}

// test connects to m and says what it found there.
func (a *App) test(m remote.Machine, done func(msg string, ok bool)) {
	var info wire.ServerInfo
	// A machine being edited gets a client of its own, closed afterwards.
	pool := remote.NewPool(a.id, a.hosts, "mobile-"+a.version)
	client := pool.Client(m)
	go func() {
		ctx, cancel := context.WithTimeout(context.Background(), remote.ConnectTimeout+10e9)
		defer cancel()
		err := client.Do(ctx, func(ctx context.Context, conn *wire.Conn) error {
			var err error
			info, err = conn.Info(ctx)
			return err
		})
		pool.CloseAll()
		a.post(func() {
			if err != nil {
				done(err.Error(), false)
				return
			}
			done(fmt.Sprintf("连上了：%s，sessift %s，%s", info.Host, info.Version, backendNote(info.Backend)), true)
		})
	}()
}

// backendNote is "1234 个会话" from a native backend's "0.6.2 1234 sessions".
func backendNote(b wire.BackendInfo) string {
	fields := strings.Fields(b.Version)
	if i := slices.Index(fields, "sessions"); i > 0 {
		return fields[i-1] + " 个会话"
	}
	return b.Version
}
