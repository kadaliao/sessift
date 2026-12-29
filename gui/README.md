# sessift-gui

sessift 的桌面窗口（[egui](https://github.com/emilk/egui) / eframe），用法见仓库 README 的"桌面窗口"一节。这里记开发时要知道的事。

## 结构

| 文件 | 职责 |
|---|---|
| `main.rs` | 入口：字体、样式、窗口（内容延伸到透明标题栏下面，侧栏后面是系统的侧栏材质）；`sessift-gui index` 转给 sessift 的命令行（库在后台建索引时会这样调用当前程序） |
| `service.rs` | 后台请求：本机直接调后端，远端机器每台保持一条自己的连接（不经 broker：窗口和命令行是两个程序，build_id 不同，共用 broker 会互相把对方的 broker 换掉）。结果经通道送回界面 |
| `app.rs` | 窗口状态：会话列表、搜索（停止打字 220ms 后搜）、筛选、快捷键、开发用的截图 |
| `convo.rs` | 一个会话的阅读区：分页加载、按块虚拟滚动（先估高度，画过一次后记下实际高度，滚动位置按视野顶端那一块保持不动）、工具调用折叠、会话内查找 |
| `thread.rs` | 把记录分成块：一条消息一块，连续的工具调用和输出合成一块，输出按工具名配对到最早一个还没配上的调用 |
| `marks.rs` | 高亮搜索的词：文字照常画完，再到绘制列表里按字形找匹配的位置，在字的后面加底色。普通文本、Markdown、代码框都走这一条路；要滚动到的那一处在哪里，也是这样得到的 |
| `images.rs` | 图片按需取回、缩略图、放大查看 |
| `zoom.rs` | 放大后的缩放和平移：先适合窗口（不超过实际大小），以指针或双击处为中心缩放，最多 8 倍；比窗口大时边缘不离开窗口 |
| `mac.rs` | macOS 的样子：浅色和深色的系统配色、字号，egui 没有原生样式的控件（工具栏图标按钮、下拉菜单按钮、菜单项、分段控件、搜索框、拖动窗口的区域） |
| `fonts.rs` | 系统字体：SF Pro（可变字体，中粗体用 `wght` 590）、苹方（常规和中粗体两个字形）、SF Mono，加上 Phosphor 图标；用 mmap 读，不拷贝 |
| `style.rs` | 来源名称和颜色、时间格式 |

## 开发时截图和测性能

设了 `SESSIFT_GUI_SHOT=<png 路径>` 时，窗口自动打开一个会话，截图存到这个路径后退出（也不记住窗口位置）。这时窗口浮在最上层，但不激活、不接收键盘和鼠标，不打扰正在用电脑的人。配合这些变量：

| 变量 | 作用 |
|---|---|
| `SESSIFT_GUI_ROW=<n>` | 打开列表里第 n 个会话（从 0 开始） |
| `SESSIFT_GUI_QUERY=<词>` | 先搜索，打开第一条结果，停在命中处 |
| `SESSIFT_GUI_OPEN=<机器>/<会话 ID>` | 直接打开这个会话 |
| `SESSIFT_GUI_EXPAND=1` | 展开全部工具调用 |
| `SESSIFT_GUI_END=1` | 跳到末尾 |
| `SESSIFT_GUI_FIND=<词>` | 在会话里查找这个词，停在第一处；`SESSIFT_GUI_FIND_AT=<n>` 停在第 n 处（从 0 开始） |
| `SESSIFT_GUI_LIGHTBOX=1` | 放大第一张取回的图片 |
| `SESSIFT_GUI_MENU=machine` / `source` / `time` / `kind` | 打开侧栏的一个下拉菜单 |
| `SESSIFT_GUI_BENCH=1` | 每帧往下翻一页直到底，在标准错误输出每帧耗时的中位数、p95 和最大值 |
| `SESSIFT_GUI_THEME=dark` / `light` | 固定深色或浅色（窗口外观一起切换） |
| `SESSIFT_GUI_HOLD=<秒>` | 截图后再停这么久，并在标准错误输出窗口位置 |

`SESSIFT_GUI_SHOT` 存的是 egui 自己画的内容，没有红绿灯，侧栏是透明的。要带标题栏和侧栏材质的真实窗口，用 `scripts/screenshots/gui_shot.sh`，它按窗口号只截这个窗口。用虚构数据（不碰真实的 `~/.sessift`）：

```sh
D=$(mktemp -d)
scripts/screenshots/demo.py $D target/release/sessift   # 虚构会话，分在 local 和 devbox 两台假机器上
scripts/screenshots/gui_demo.py $D   # 再加两个带图片、长工具输出的会话（要 Playwright）
scripts/screenshots/gui_shot.sh $D docs/images/gui.png SESSIFT_GUI_THEME=light SESSIFT_GUI_ROW=1 SESSIFT_GUI_END=1
sips --resampleWidth 1600 docs/images/gui.png   # README 里的截图是这样生成的
```

### 录操作视频

`SESSIFT_GUI_RECORD=<out.mp4>` 加 `SESSIFT_GUI_SCRIPT=<脚本>` 时，窗口按脚本移动指针、点击、拖动、滚动、双指捏合、按键、打字（`record.rs` 开头有脚本格式），把每一帧画面按真实的快慢交给 ffmpeg 录成 60 帧的视频：哪一帧慢了，视频里就停在那里。旁边写一个同名的 `.json`，记着每帧的指针位置和指针样式（视频里没有指针，要自己画）、每帧界面代码的耗时、每次打开会话用了多久。窗口和截图模式一样置顶、不抢键盘鼠标；侧栏不用系统材质，由 egui 自己涂色。`SESSIFT_GUI_SIZE=1280x760` 指定窗口大小（点）。产品介绍视频就是这样录的。

测性能要用 release 编译。2026-12 在一个 432MB、2700 条记录、600 多张图的真实会话上：打开 0.3～0.6 秒；工具折叠时翻页每帧中位数 0.7ms、p95 3.5ms；全部展开时 2.0ms、6.7ms。

## 打包成 App

`scripts/release.sh` 编译发版用的文件，放在 `target/dist/`：命令行的压缩包，和装着 `Sessift.app` 的磁盘映像。App 就是 `sessift-gui` 加上 `macos/` 里的 `Info.plist`（版本号由脚本填）和图标，用 Developer ID 签名（hardened runtime），给了 `NOTARY_PROFILE` 时再交给苹果公证、钉上公证票据。

图标的源文件是 `macos/icon.svg`，改了以后运行 `macos/icon.py` 重新生成 `AppIcon.icns`（App 用）和 `icon.png`（不在 App 里运行时，Dock 上显示的图标），这两个文件都提交。

Homebrew 里 App 是 `kadaliao/tap` 的 cask `sessift-gui`，它依赖命令行的 formula `sessift`，所以一条命令两个都装上。

## 踩过的坑

- egui 0.36 起要 rustc 1.95，现在用 0.35（eframe 0.35 的 `App` 分成 `logic` 和 `ui` 两个方法）。工具链升级后可以一起升。
- 默认字体缺很多符号，"▸""▾"会显示成方块。图标一律用 Phosphor（`egui-phosphor` 0.13 对应 egui 0.35，更新的版本要更新的 egui）。
- **侧栏材质不能用 `window-vibrancy`**：它把 NSVisualEffectView 加成 egui 那个视图的子视图，在 OpenGL 窗口上会盖住全部内容。`main.rs` 把它放进窗口的框架视图、排在内容视图后面，窗口设成透明，egui 在侧栏不画背景。
- **强制主题要同时告诉窗口**：标题栏和侧栏材质跟着窗口的外观（`ViewportCommand::SetTheme`），只改 egui 的主题时，深色界面会叠在浅色材质上。平时两边都跟随系统。
- **截图运行不能抢焦点**：winit 启动时默认把程序切到前台（`activateIgnoringOtherApps(true)`），键盘输入就进了测试窗口；被挡住的窗口 eframe 又不画。所以截图模式关掉启动激活、窗口不激活、置顶、鼠标穿透。截真实窗口时只能按窗口号（`screencapture -l`），按屏幕区域截会截到别的窗口。
- 先画内容、后画背景会盖住文字：悬停和选中的背景先放一个 `Shape::Noop` 占位，画完内容再 `set` 成矩形。
- 跳转（末尾、搜索命中）的目标位置是按估计高度算的，画出来以后高度会变。跳转要每帧重新应用，直到一帧里没有高度变化为止；"末尾"一直跟着底部，直到用户自己滚动或点击。
