// Package demo makes made-up sessions on two made-up machines, in the form
// of sessift's fixture backend: for tests, development and screenshots.
package demo

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"image"
	"image/color"
	"image/png"
	"strings"
	"time"
)

type session struct {
	Source       string `json:"source"`
	SessionID    string `json:"session_id"`
	SourcePath   string `json:"source_path"`
	Project      string `json:"project"`
	Cwd          string `json:"cwd,omitempty"`
	Title        string `json:"title,omitempty"`
	StartedMS    int64  `json:"started_ms,omitempty"`
	LastMS       int64  `json:"last_ms"`
	MessageCount int    `json:"message_count"`
	Kind         string `json:"kind,omitempty"`
	ResumeCmd    string `json:"resume_cmd,omitempty"`
}

type record struct {
	RecordID   string      `json:"record_id"`
	TsMS       int64       `json:"ts_ms"`
	Role       string      `json:"role"`
	ToolName   string      `json:"tool_name,omitempty"`
	Text       string      `json:"text"`
	TotalChars int         `json:"total_chars"`
	Truncated  bool        `json:"truncated"`
	Images     []imageInfo `json:"images,omitempty"`
}

type imageInfo struct {
	MediaType string `json:"media_type"`
	Bytes     int    `json:"bytes"`
}

type imageData struct {
	MediaType string `json:"media_type"`
	Data      string `json:"data"`
}

type fixture struct {
	Sessions []session              `json:"sessions"`
	Records  map[string][]record    `json:"records"`
	Images   map[string][]imageData `json:"images,omitempty"`
}

// turn is one record of a script: who, and what.
type turn struct {
	role, tool, text string
	images           int
}

func user(text string) turn         { return turn{role: "user", text: text} }
func agent(text string) turn        { return turn{role: "assistant", text: text} }
func call(tool, text string) turn   { return turn{role: "tool_use", tool: tool, text: text} }
func output(tool, text string) turn { return turn{role: "tool_result", tool: tool, text: text} }
func pictures(text string, n int) turn {
	return turn{role: "user", text: text, images: n}
}

type script struct {
	source, id, project, title, kind string
	ago                              time.Duration
	turns                            []turn
}

// Machines are the made-up machines' names, in order.
var Machines = []string{"mbp", "mac-mini"}

// Fixtures are the fixture backend's data for each machine, as of now.
func Fixtures(now time.Time) map[string][]byte {
	scripts := map[string][]script{
		"mbp": {
			{source: "claude", id: "8f1c2a90-blog-rss", project: "blog", title: "给博客加上 RSS 订阅", ago: 6 * time.Minute, turns: []turn{
				user("博客想加 RSS 订阅，用现成的库还是自己拼 XML？"),
				agent("用现成的库更省事。Go 里 **gorilla/feeds** 同时支持 RSS 2.0 和 Atom，几行就能生成：\n\n```go\nfeed := &feeds.Feed{\n    Title: \"我的博客\",\n    Link:  &feeds.Link{Href: \"https://example.com\"},\n}\nrss, err := feed.ToRss()\n```\n\n我先把依赖加上。"),
				call("Bash", "go get github.com/gorilla/feeds"),
				output("Bash", "go: added github.com/gorilla/feeds v1.2.0"),
				call("Edit", "internal/site/rss.go\n+ func (s *Site) RSS(w http.ResponseWriter, r *http.Request) {\n+     feed := s.feed(20)\n+     w.Header().Set(\"Content-Type\", \"application/rss+xml\")\n+     feed.WriteRss(w)\n+ }"),
				output("Edit", "已修改 internal/site/rss.go"),
				call("Bash", "go test ./internal/site/..."),
				output("Bash", "ok  \texample.com/blog/internal/site\t0.412s"),
				agent("加好了：\n\n- `/rss.xml` 输出最近 20 篇文章\n- 页面头部加了 `<link rel=\"alternate\">`，阅读器能自动发现\n- 测试通过"),
				user("不错，顺便把全文也放进去"),
				agent("改成输出全文了，`content:encoded` 里是渲染好的 HTML。"),
			}},
			{source: "codex", id: "0b7e44d1-shop-login", project: "shop-web", title: "修复登录后跳回首页的问题", ago: 3 * time.Hour, turns: []turn{
				user("登录成功后总是跳回首页，应该回到登录前的页面"),
				call("shell", "rg -n \"redirect\" src/auth"),
				output("shell", "src/auth/login.ts:42:  router.push(\"/\")"),
				agent("登录后写死了跳到 `/`。改成读取 `?next=` 参数，没有时再回首页，并且只接受站内路径，防止开放重定向。"),
				call("apply_patch", "src/auth/login.ts\n-  router.push(\"/\")\n+  router.push(safeNext(params.get(\"next\")))"),
				output("apply_patch", "Done!"),
				agent("修好了，加了三条测试：带 next、不带 next、next 是外站地址。"),
			}},
			{source: "opencode", id: "ses_3k9d-notes-sync", project: "notes", title: "笔记同步冲突时保留两份", ago: 26 * time.Hour, turns: []turn{
				user("两台设备同时改同一篇笔记，后同步的会把先同步的覆盖掉"),
				agent("可以按修改时间判断冲突：版本号对不上时不覆盖，把对方的版本存成「冲突副本」，让你自己合并。"),
			}},
		},
		"mac-mini": {
			{source: "claude", id: "5e2b9c13-photos-archive", project: "photo-tools", title: "按拍摄日期整理照片", ago: 20 * time.Hour, turns: []turn{
				user("把 ~/Pictures/inbox 里的照片按拍摄日期归到 年/月 目录下"),
				agent("先读 EXIF 里的拍摄时间，读不到的再用文件修改时间。我写个脚本先试运行，只打印要移动的文件。"),
				call("Bash", "python3 organize.py --dry-run ~/Pictures/inbox"),
				output("Bash", "IMG_0412.HEIC -> 2026/11/IMG_0412.HEIC\nIMG_0413.HEIC -> 2026/11/IMG_0413.HEIC\nDSC_2201.JPG -> 2025/08/DSC_2201.JPG\n共 312 个文件"),
				pictures("这是整理前的样子，有些文件名重复了", 2),
				agent("看到了，重名的文件会在后面加 `-1`、`-2`，不会覆盖。正式运行吗？"),
				user("运行吧"),
				call("Bash", "python3 organize.py ~/Pictures/inbox"),
				output("Bash", "已移动 312 个文件，重名 4 个已改名"),
				agent("整理完了：312 个文件，按 26 个月份归档，4 个重名文件改了名。"),
			}},
			{source: "pi", id: "pi-71aa-cron", project: "ops", title: "排查定时备份没有执行", ago: 50 * time.Hour, turns: []turn{
				user("每天凌晨的备份这周一次都没跑"),
				call("bash", "launchctl print gui/501/com.example.backup | head"),
				output("bash", "state = not running\nlast exit code = 78: EX_CONFIG"),
				agent("退出码 78 是配置错误：plist 里的脚本路径写成了旧目录。改正后手动触发一次，备份成功。"),
			}},
			{source: "gemini", id: "gm-2c90-readme", project: "photo-tools", title: "写 README 的使用说明", ago: 6 * 24 * time.Hour, turns: []turn{
				user("给 photo-tools 写一段使用说明"),
				agent("## 使用\n\n```sh\npython3 organize.py --dry-run <目录>\n```\n\n先试运行确认结果，再去掉 `--dry-run` 正式整理。"),
			}},
		},
	}
	out := map[string][]byte{}
	for machine, list := range scripts {
		f := fixture{Records: map[string][]record{}, Images: map[string][]imageData{}}
		for _, sc := range list {
			last := now.Add(-sc.ago)
			start := last.Add(-time.Duration(len(sc.turns)) * 47 * time.Second)
			path := fmt.Sprintf("/Users/demo/.%s/sessions/%s.jsonl", sc.source, sc.id)
			messages := 0
			var recs []record
			for i, t := range sc.turns {
				rec := record{
					RecordID: fmt.Sprintf("%s-%d", sc.id, i), TsMS: start.Add(time.Duration(i) * 47 * time.Second).UnixMilli(),
					Role: t.role, ToolName: t.tool, Text: t.text, TotalChars: len([]rune(t.text)),
				}
				if t.role == "user" || t.role == "assistant" {
					messages++
				}
				for n := range t.images {
					data := photo(n)
					rec.Images = append(rec.Images, imageInfo{MediaType: "image/png", Bytes: len(data)})
					f.Images[rec.RecordID] = append(f.Images[rec.RecordID], imageData{MediaType: "image/png", Data: base64.StdEncoding.EncodeToString(data)})
				}
				recs = append(recs, rec)
			}
			f.Records[sc.id] = recs
			kind := sc.kind
			if kind == "" {
				kind = "main"
			}
			f.Sessions = append(f.Sessions, session{
				Source: sc.source, SessionID: sc.id, SourcePath: path, Project: sc.project,
				Cwd: "/Users/demo/code/" + sc.project, Title: sc.title,
				StartedMS: start.UnixMilli(), LastMS: last.UnixMilli(), MessageCount: messages, Kind: kind,
				ResumeCmd: fmt.Sprintf("cd /Users/demo/code/%s && %s --resume %s", sc.project, resumeTool(sc.source), sc.id),
			})
		}
		data, _ := json.MarshalIndent(f, "", " ")
		out[machine] = data
	}
	return out
}

func resumeTool(source string) string {
	switch source {
	case "codex":
		return "codex resume"
	}
	return strings.ToLower(source)
}

// photo is a made-up picture of a folder of photos, larger than a
// thumbnail, with a name under each photo to see it sharp when zoomed; the
// n-th of a message has another background, to tell them apart.
func photo(n int) []byte {
	const k = 3 // drawn at 480×300, then k times larger
	const w, h = 480 * k, 300 * k
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	for y := range h {
		for x := range w {
			img.Set(x, y, color.RGBA{uint8(40 + y/6/k + 50*n), uint8(60 + x/8/k), uint8(140 - 60*n), 255})
		}
	}
	fill := func(x0, y0, x1, y1 int, c color.RGBA) {
		for y := y0; y < y1; y++ {
			for x := x0; x < x1; x++ {
				img.Set(x, y, c)
			}
		}
	}
	tiles := []color.RGBA{{0xF4, 0xA2, 0x61, 255}, {0x2A, 0x9D, 0x8F, 255}, {0xE9, 0xC4, 0x6A, 255}, {0xE7, 0x6F, 0x51, 255}}
	white := color.RGBA{255, 255, 255, 255}
	for i := range 8 {
		x0, y0 := (30+(i%4)*110)*k, (40+(i/4)*120)*k
		fill(x0, y0, x0+90*k, y0+90*k, tiles[i%len(tiles)])
		// A file name: thin bars, one pixel apart.
		for b := range 6 + i%3 {
			bx := x0 + b*12
			fill(bx, y0+93*k, bx+9, y0+93*k+4, white)
		}
	}
	var buf bytes.Buffer
	png.Encode(&buf, img)
	return buf.Bytes()
}
