# sessift

在本机和其他机器上，一起搜索、浏览、恢复 AI 编程助手的会话：Claude Code、Codex、Pi、OpenCode、Grok、Antigravity、Gemini CLI、Copilot CLI、Cursor CLI、DeepSeek Harness 等 18 种工具（见[支持的来源](#支持的来源)）。

![在 shell 里按 Alt-M 打开，边打字边搜，Tab 分栏预览，e 把恢复命令放到命令行](docs/images/search.gif)

- **快**：本机加一台远端机器一起搜，从敲下命令到出结果约 30 毫秒。
- **数据不用同步**：会话留在各自的机器上，查询时到每台机器现场查，只把结果传回来。能 `ssh` 上去就行。
- **找到就能接着干**：Enter 直接恢复会话，远端的会话自动 `ssh -t` 过去。
- **哪里都能打开**：shell 里按 Alt-M，herdr 里按 prefix+m；agent 也能自己查（自带 skill）。
- **只读**：不改动任何会话文件，索引放在 `~/.sessift`。

## 安装

```sh
brew install kadaliao/tap/sessift   # macOS（Apple Silicon）
sessift init                        # 生成配置 ~/.sessift/config.toml
sessift                             # 打开交互界面
```

要[桌面窗口](#桌面窗口)的话改用 `brew install --cask kadaliao/tap/sessift-gui`，命令行会一起装上。

第一次要用全名 `kadaliao/tap/sessift`，Homebrew 会自动加上并信任这个 tap。其他平台用 `cargo install --git https://github.com/kadaliao/sessift --locked`，或者从 [Releases](https://github.com/kadaliao/sessift/releases) 下载。第一次运行会先建索引，会话多时要几秒到十几秒。

## 交互界面

打字就是搜索，搜索框为空时列出最近的会话。列表里显示会话标题：你起的名字，或者 agent 自己生成的标题（多数工具都会起），都没有时是你的第一句话；搜索结果在标题后面接着显示命中的那一段。标题也会搜：只记得会话叫什么时，输入标题里的词就能找到。Tab 或 ↓ 进入列表，列表里单个字母就是命令：

| 按键 | 作用 |
|---|---|
| Enter / e | 恢复会话 / 只把恢复命令放到命令行 |
| Tab / Space | 分栏预览 / 速览 |
| o | 全文阅读：Markdown 排版，`/` 查找，t 展开工具输出 |
| O | 预览和全文改成最早的在前，再按改回最新的在前（默认） |
| s / t / m / a | 筛选来源、时间、机器、会话种类（搜索框里加 Alt） |
| y / Y | 复制会话 ID / 恢复命令 |
| Esc | 回到搜索框；再按清空、退出 |

预览默认最新的消息在前：先看到会话最后做到哪一步，往下是更早的，搜索结果还会接着显示命中的那几条。全文阅读也从最新的一条开始（从搜索结果打开时停在命中处），往上下滚动时再按需加载。Claude Code 的回顾（离开一阵回来时它写的"目标、进展、下一步"）标成"◆ 回顾"。

鼠标也能用：单击选中，双击恢复，单击筛选弹出菜单，滚轮滚动。

![搜索"超时"，o 打开全文并跳到命中的那条，t 展开工具输出，/ 查找](docs/images/reader.gif)

### shell 快捷键

```sh
sessift shell fish | source     # fish：放进 fish_user_key_bindings 函数
eval "$(sessift shell zsh)"      # zsh：放进 ~/.zshrc
eval "$(sessift shell bash)"     # bash：只放到命令行，不自动执行
```

按 Alt-M 打开，恢复命令交给 shell 执行，会进入历史记录。换键用 `--key ctrl-o`。Alt 组合键要终端把 Option 当 Alt 发送（Ghostty 设 `macos-option-as-alt = true`，iTerm2 设 Esc+）。只对之后启动的 shell 生效，已经开着的终端执行一次 `exec fish`。

### herdr

![在 herdr 里按 Ctrl-B m 弹出浮层，选中会话按 Enter，在下面的 shell 里恢复](docs/images/herdr.gif)

在 [herdr](https://herdr.dev) 里，任何 pane 上都能用浮层打开，包括正在跑 agent 的 pane（agent 自己会收走 Alt-M）：

```sh
herdr plugin install kadaliao/sessift/herdr
```

```toml
# ~/.config/herdr/config.toml
[[keys.command]]
key = "prefix+m"
type = "plugin_action"
command = "sessift.open"
description = "搜索并恢复 agent 会话"
```

按 Enter 时：会话已经在某个 pane 里开着，就跳过去；浮层下面是空闲的 shell，就在那里恢复；否则在当前 workspace 新开一个 tab。

### 桌面窗口

![桌面窗口：左边是会话列表，右边是对话，连续的工具调用折叠成一行，截图直接显示](docs/images/gui.png)

想坐下来从头读一个长会话时，用桌面窗口 `sessift-gui` 更顺手。界面照 macOS 自带应用的样子做：系统字体、侧栏半透明、跟随系统的深色模式。

- 连续的工具调用折叠成一行（"15 次工具调用 Read ×8 · Bash ×6"，出错的标红），点开逐条看，每条调用和输出也是一行，再点开才是全文；长输出先显示 400 行。
- 图片直接显示：贴进对话的图、截图工具的输出，折叠时缩略图也留在原处，点击放大。放大后可以再缩放：双指捏合、⌘ 加滚轮、⌘+ / ⌘- / ⌘0，双击在"适合窗口"和实际大小之间切换，比窗口大时拖动或滚动看别处；方向键换到会话里的上一张、下一张，"用预览打开"交给系统的看图程序。远端机器上的图片按需取回。
- 侧栏按机器、来源、时间（最近 24 小时、7 天、30 天、90 天）和会话种类筛选。
- 助手的回复按 Markdown 排版；"只看对话"隐藏全部工具调用；⌘F 在会话里查找，⌘K 搜索全部会话，搜到的词在正文里高亮；PageUp/PageDown、空格、Home/End 翻页。

```sh
brew install --cask kadaliao/tap/sessift-gui   # 装到「应用程序」里的 Sessift，连同命令行
```

也可以从 [Releases](https://github.com/kadaliao/sessift/releases) 下载 `Sessift-<版本>.dmg`，拖进「应用程序」。

用的是和命令行同一份配置和索引，远端机器照样能看。App 和命令行要同一个版本，不然两边会把对方的索引重建一遍；用 Homebrew 装的，`brew upgrade` 会把两个一起升级。看远端机器上的图片，那台机器的 sessift 也要更新到同一版本（`sessift remote install <机器>`），旧版本只显示图片的个数。

自己编译：`cargo build --release -p sessift-gui`，然后运行 `target/release/sessift-gui`。

## 多台机器

远端要能 `ssh <别名>` 免密登录。同一平台时一条命令把本机的 sessift 装过去，再在配置里加上这台机器：

```sh
sessift remote install devbox    # 装到 devbox 的 ~/.sessift/bin/sessift
```

```toml
# ~/.sessift/config.toml
[defaults]
machines = ["local", "devbox"]   # 默认查哪些机器
timeout = "5s"                   # 每台机器的截止时间

[[machine]]
id = "devbox"
label = "开发机"                 # 可选，显示用
ssh = "devbox"                   # ~/.ssh/config 里的 Host
# remote_command = "~/.sessift/bin/sessift"   # 平台不同时，指向远端自己编译的 sessift
```

各台机器同时查，先到先显示，超时的机器给出提示、不拖累其他机器。后台的 broker 为每台机器保持一条 SSH 连接，断网、休眠后自动重连。`sessift doctor` 检查连接、版本和延迟。

<details>
<summary>其余配置项</summary>

用环境变量 `SESSIFT_HOME` 可以换掉 `~/.sessift`。

```toml
[backend]
kind = "native"
# refresh_every = "2s"           # 查询前最多多久检查一次新记录；"0" 表示不自动更新
# max_concurrency = 4            # 本机作为远端时，同时执行的请求数

[broker]
# enabled = true                 # false 表示每次直接起 SSH
# idle_timeout = "30m"           # 空闲多久后退出
# probe_after_idle = "20s"       # 连接空闲多久后，下次请求先探测连接是否还活着

[[machine]]
# ssh_options = ["-o", "Compression=no"]
```

</details>

### 远端是 Mac 时恢复 Claude 会话

Claude Code 在 macOS 上把登录信息存在钥匙串里。通过 SSH 登录时钥匙串是锁着的（哪怕那台机器的屏幕前已经登录），Claude 读不到，就会让你 `/login`。所以恢复远端的 Claude 会话时，sessift 先检查一下，读不到就提示输入那台机器的登录密码解锁。解锁只对这一条 SSH 连接有效，下次恢复还要输入。

不想每次输入密码，就在远端生成一个长期令牌，只给 SSH 会话用：

```sh
ssh -t devbox claude setup-token    # 按提示在浏览器里授权，最后打印出令牌
```

把令牌加到远端的 shell 配置里，要放在非交互的 shell 也会读的地方（zsh 的 `~/.zshenv`；fish 的 `config.fish`，写在 `status is-interactive` 判断之外）：

```sh
# zsh / bash
[ -n "$SSH_CONNECTION" ] && export CLAUDE_CODE_OAUTH_TOKEN=<令牌>
# fish
set -q SSH_CONNECTION; and set -gx CLAUDE_CODE_OAUTH_TOKEN <令牌>
```

远端有了这个变量，sessift 就不再提示解锁；那台机器屏幕前的 Claude 照旧用钥匙串里的登录。

## 给 agent 用

```sh
sessift skill install
```

装上自带的 [skill](skills/sessift/SKILL.md) 以后，你说"上次在另一台机器上是怎么配 nginx 的""接着做昨天那个迁移脚本"，Claude Code、Codex 等会自己用 sessift 去找、去读。它写到 `~/.agents/skills/sessift/`，并链接到 `~/.claude/skills/`；升级 sessift 后再执行一次。agent 里运行时会自动排除 agent 自己正在进行的会话。

## 命令行

| 命令 | 作用 |
|---|---|
| `sessift search <词…>` | 搜索。`-m` 选机器（`all` 为全部），`--since 7d`、`--project`、`--source` 等过滤，`--per-session` 每个会话一条 |
| `sessift sessions` | 按最后活跃时间列会话 |
| `sessift read <会话 ID>` | 分页读正文；`--around <record_id>` 从搜索命中处读，`--tail 30` 读最后 30 条 |
| `sessift doctor` | 诊断连接、版本、延迟 |
| `sessift remote install <机器…>` | 安装或更新远端的 sessift |

终端里输出文本，管道里输出 JSON Lines，`--format json` 输出带每台机器耗时的完整文档。完整参数见 `sessift <命令> --help`。

## 支持的来源

| 工具 | 读取的位置 | 恢复命令 |
|---|---|---|
| Claude Code | `~/.claude/projects` | `claude --resume` |
| Codex | `~/.codex/sessions`（包括压缩过的 `.jsonl.zst`） | `codex resume` |
| Pi | `~/.pi/agent/sessions` | `pi --session` |
| OpenCode | `~/.local/share/opencode` | `opencode --session` |
| Grok | `~/.grok/sessions` | `grok --resume` |
| Antigravity CLI | `~/.gemini/antigravity-cli` | `agy --conversation` |
| Gemini CLI | `~/.gemini/tmp` | `gemini --resume` |
| Qwen Code | `~/.qwen/projects` | `qwen --resume` |
| GitHub Copilot CLI | `~/.copilot/session-state` | `copilot --resume` |
| Cursor CLI | `~/.cursor/chats` | `cursor-agent --resume` |
| Factory Droid | `~/.factory/sessions` | `droid --resume` |
| Kimi Code | `~/.kimi-code/sessions` | `kimi --resume` |
| Goose | `~/.local/share/goose/sessions` | `goose session -r` |
| Crush | 各项目的 `.crush/crush.db`（项目列表在 `~/.local/share/crush`） | `crush -s` |
| Kilo Code | `~/.local/share/kilo` | `kilo --session` |
| Cline | `~/.cline/data`，以及 VS Code 等编辑器里旧版扩展的任务 | `cline --id` |
| Roo Code | VS Code 等编辑器里扩展的任务 | 没有，改为在终端里阅读 |
| DeepSeek Harness | `~/.dsh/sessions`（包括压缩的 `.jsonl.zstd`） | 没有，改为在终端里阅读 |

各工具改位置的环境变量（如 `CODEX_HOME`、`COPILOT_HOME`、`DSH_HOME`）也认。恢复时先回到会话的工作目录；子 agent 的会话恢复它的父会话。会话列表默认只列人参与的对话，子 agent 和脚本跑的会话按 `a` 或 `--kind all` 显示。

Antigravity 以前的来源都用真实会话核对过。从 Gemini CLI 往下的是按各工具的源码或发布包实现的，作者手边没有这些工具的会话，只用虚构的样本测试过；用着发现不对，欢迎提 issue。各来源的解析规则见 [`docs/formats.md`](docs/formats.md)。

## 性能

MacBook 加一台 Mac mini，链路往返约 25ms，20 次取中位数：

| 场景 | 耗时 |
|---|---|
| 搜索，本机 + 远端 | 30ms |
| 搜索，只查本机 | 24ms |
| 查询前检查新记录，没有变化 | 约 19ms |
| 从零建索引（9.7GB、47 万条记录） | 8.8 秒，索引 462MB |

## 开发

```sh
cargo fmt --check && cargo clippy --workspace --all-targets && cargo test --workspace
scripts/screenshots/run.sh      # 重新生成 README 里的 GIF（虚构数据）
NOTARY_PROFILE=<配置名> scripts/release.sh   # 发版用的命令行压缩包和签名公证过的 App
```

桌面窗口的代码在 [gui/](gui/)，开发时的截图和性能测量见 [gui/README.md](gui/README.md)。

设计和路线图见 [docs/plan.md](docs/plan.md)，远程协议见 [docs/remote-protocol.md](docs/remote-protocol.md)，各来源的格式见 [docs/formats.md](docs/formats.md)。
