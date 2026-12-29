# Sessift 手机版

在 iPhone 和 Android 手机上搜索、阅读各台电脑上的 AI 编程助手会话。用 Go 和 [MyGo](https://github.com/egoist/mygo) 写，一份代码出两个平台。

手机上不存会话，也不建索引。App 直接 SSH 到每台电脑，运行电脑上的 `sessift serve --stdio`。这和命令行查其他机器走的是同一套远程协议（`docs/remote-protocol.md`），各台机器的结果在手机上合并。

## 用法

1. 电脑上装好 sessift（`brew install kadaliao/tap/sessift`），打开 SSH（macOS：系统设置 → 通用 → 共享 → 远程登录）。
2. App 第一次打开时生成自己的 SSH 密钥（ed25519，由 MyGo 存进系统的凭据存储，iOS 上是钥匙串）。在“机器”页复制公钥，或者直接复制“添加命令”，到电脑上运行，把公钥加进 `~/.ssh/authorized_keys`。
3. 在“添加机器”里填名字、主机、用户名，点“测试连接”确认能连上，再保存。

手机要能连到电脑的 SSH 端口。出门在外的话，可以用 Tailscale 这类组网工具。

第一次连接时记下电脑的主机密钥，以后对不上就拒绝连接。电脑重装过系统的话，到这台机器的设置里点“忘记主机密钥”。

## 功能

- 会话列表：所有机器的会话按最后活跃时间合并，下拉刷新，滚到底加载更多。
- 边打字边搜，命中的词高亮。可以按机器、来源、时间（最近 24 小时、7 天、30 天、90 天）筛选，也可以选择列出子 agent。来源只列出当前机器和时间范围里有会话的（远端服务要 0.7.0 以上，更早的版本列出全部来源）。筛选后没有会话时，可以一键清除筛选。
- 阅读会话：Markdown 排版，工具调用折叠（点开看全文），图片显示缩略图，点开放大、双指缩放，左右滑看会话里的上一张、下一张，从左边缘往右滑是返回（关掉图片，回到会话）。长会话从最新的一页开始，往前往后都能接着加载；从搜索结果进来时定位到命中的那条。
- 复制恢复命令和会话 ID，好在电脑上接着做。
- 机器出错时列表上方显示原因，点进去可以改设置。

## 开发

需要 Go 1.27 以上。MyGo 的命令行已经作为 tool 写进 `go.mod`，用 `go tool mygo` 运行。iOS 需要 Xcode，Android 需要 Android SDK 和 NDK（`go tool mygo doctor` 检查）。

```sh
cd mobile
go vet ./... && go tool mygo vet
go test ./...                                    # 需要 sessift 命令行：先 cargo build，或者设 SESSIFT_BIN
go tool mygo build -debug -platform ios/simulator   # build/ios-simulator/Sessift.app
go tool mygo build -debug -platform android/arm64   # build/android/sessift-<版本>.apk
```

测试里起的是真的 SSH 服务端（`internal/remote/sshtest`），跑的是真的 `sessift serve --stdio`（fixture 后端，数据在 `internal/demo`），界面测试用 MyGo 的 `ui.NewTester`。设了 `SHOTS=<目录>` 时界面测试顺便存截图。

### 在模拟器上跑

`cmd/devserver` 在本机 2201、2202 端口扮演两台机器（mbp 和 mac-mini），接受任何密钥，会话是 `internal/demo` 里虚构的：

```sh
go run ./cmd/devserver -sessift ../target/release/sessift
```

App 里添加机器时，主机填 `127.0.0.1`，端口填 2201 或 2202，用户名随便填。

- iOS 模拟器：`xcrun simctl install booted build/ios-simulator/Sessift.app`，再 `xcrun simctl launch booted com.kadaliao.sessift`。
- Android 模拟器：`adb install -r build/android/sessift-0.1.0.apk`。还要用 `adb reverse tcp:2201 tcp:2201`（2202 同样）让模拟器连到本机的端口。

`-debug` 构建带着 MyGo 的自动化插件（正式构建不带），可以用 `mygo-automation` 从外面操作界面：

```sh
# iOS
SIMCTL_CHILD_MYGO_AUTOMATION=/tmp/sessift.sock xcrun simctl launch booted com.kadaliao.sessift
mygo-automation open --socket /tmp/sessift.sock
# Android
adb shell "am start -n com.kadaliao.sessift/dev.mygo.MyGoActivity --es mygo.env 'MYGO_AUTOMATION=@sessift'"
adb forward tcp:9300 localabstract:sessift
mygo-automation open --socket tcp:localhost:9300

mygo-automation snapshot -i         # 列出控件，@eN 是引用
mygo-automation press @e12 --settle
```

### 装到真手机

- **Android**：`adb install -r build/android/sessift-<版本>.apk`。
- **iPhone**：要开发者团队和一个包含这台手机的开发描述文件。`mygo build -platform ios` 会挑钥匙串里有证书、最贴合 App 标识的已安装描述文件。签名用的 `ios.team` 和 `ios.distribution: "development"` 只在本机临时写进 `mygo.json`，不提交。

  1. **描述文件**：没有合适的描述文件时，让 Xcode 建一个。用 xcodegen 生成一个同标识、自动签名的空工程，`xcodebuild -allowProvisioningUpdates` 编一次；Xcode 没登录 Apple 账号的话，加上 App Store Connect API 密钥（`-authenticationKeyPath`、`-authenticationKeyID`、`-authenticationKeyIssuerID`）。手机上次注册之后才进的团队，要用 `-destination generic/platform=iOS` 编，Xcode 才会刷新团队的通配描述文件，把它加进去。
  2. **编译**：`go tool mygo build -platform ios` 得到 `build/ios-arm64/sessift-<版本>.ipa`。
  3. **安装**：在和手机配对的那台 Mac 上运行 `xcrun devicectl device install app --device <UDID> <ipa>`（`xcrun devicectl list devices` 查 UDID）。手机要打开开发者模式。

  经 SSH 在另一台 Mac 上跑 `xcodebuild` 时，那台 Mac 的钥匙串是锁着的，Xcode 读不到登录的账号（报 "No Accounts"），只能用 API 密钥。

App 连同一局域网里的电脑时，iOS 第一次会请用户允许访问本地网络，`mygo.json` 的 `ios.infoPlist` 里写了用途说明（`NSLocalNetworkUsageDescription`）。

### 图标

`resources/icon.png`（满版）和 `resources/icon-foreground.png`（Android 自适应图标的前景）由 `scripts/icon.py` 根据桌面版的 `gui/macos/icon.svg` 生成，需要 Playwright。生成的文件已经提交，平时构建用不着它。`resources/` 里的文件都会打进安装包，脚本不要放在这里。

## 代码地图

| 文件 | 职责 |
|---|---|
| `main.go` | 入口：数据目录、配置、App 的 SSH 密钥（系统的凭据存储，用不了时存成只有 App 能读的文件）、窗口 |
| `internal/wire/` | 远程协议的客户端：帧编解码和 zstd（`codec.go`）、握手、按 id 分发回复、取消（`conn.go`）、消息类型（`types.go`） |
| `internal/remote/` | SSH：App 的密钥、首次连接记住主机密钥（`keys.go`）；到一台机器的连接、空闲后先探测、断了重连一次、出错原因翻成中文（`client.go`）；`sshtest/` 是测试和开发用的 SSH 服务端 |
| `internal/app/` | 机器配置（`sessift.json`）和校验；多台机器的结果合并 |
| `internal/view/` | 界面：`model.go` 状态、请求和防抖，`list.go` 会话列表和搜索，`reader.go` 阅读页，`machines.go` 机器管理，`root.go` 路由，`style.go` 来源的名字和颜色、时间格式、高亮，`ime.go` 输入法的组合文字 |
| `internal/demo/` | 虚构的会话，给测试、开发服务端和截图用 |
| `cmd/devserver/` | 在本机扮演两台机器，给模拟器上的 App 连 |

## 踩过的坑

- **输入法正在组合的文字不在输入框的值里**（拼音选字之前，Gboard 打英文时带下划线的词）。输入框失去焦点时，MyGo 会把它丢掉。所以“保存”“测试连接”按下时不抢焦点，先把组合的文字并进值里再读（`ime.go` 的 `committing`），键盘的回车或搜索键也先并进去。
- **Android 的 Gboard 打英文也会组合**，而 MyGo 不提供读组合文字的接口，所以 Android 上的英文要按空格、点候选词或按搜索键才开始搜，中文选完字就搜。
- **`adb shell input text` 往刚获得焦点的输入框里打字，开头的字会丢**（模拟器注入按键的问题，点屏幕键盘打字不丢）。用自动化插件的 `fill` 改值，或者先打一个字再删掉。
- **iOS 的系统返回按钮不在 App 的界面里**，自动化插件按不到。要回到列表就重新启动 App。
