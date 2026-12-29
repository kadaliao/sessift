# 会话记录格式

各来源的格式要点和解析规则，是 `src/index/source/` 的依据。2026-10 在作者的机器上用真实文件核对：Claude Code 2.1.31x、codex-cli 0.164、Pi 1.4、OpenCode 1.19、Grok Build 1.0.62；2026-12 加了 Antigravity CLI 1.5.27。之后加的 Gemini CLI 到 Roo Code，以及 DeepSeek Harness，是按各自的源码或发布包整理的，作者没有这些工具的会话，没有用真实文件核对过，各节开头写明了对照的版本。测试样本在 `tests/fixtures/`，内容全部虚构。

## 共同约定

- 记录有五种角色：`user`、`assistant`、`tool_use`、`tool_result`，以及 `summary`（agent 自己写的会话回顾，目前只有 Claude Code 的）。思考过程（thinking、reasoning）、系统提示、工具定义和注入的上下文都不当作记录。
- **记录的位置**：JSONL 来源用"行首字节偏移 + 行长 + 行内序号"，压缩文件按解压后的偏移算。OpenCode 用"part 在会话中的序号 + 子序号"（工具 part 的调用是 0，结果是 1）。
- **记录 ID**：`<会话键>-<偏移>-<序号>`，只要原文件不被改写就保持稳定。
- **解析约定**：一行产生哪些记录、文字是什么，只能取决于这一行本身。跨行状态只能用来补元数据（工具名、标题、cwd），或者整行跳过。读回记录时，单独重新解析那一行，按序号取对应的记录。测试会对每个样本核对这一点。
- **未写完的末行**：普通文件里没有换行结尾的最后一行可能还在写，留到下次再解析。Codex 的压缩文件已经写完，末行照常解析。DeepSeek Harness 的 `.jsonl.zstd` 一直在追加，每次追加一个以换行结尾的 zstd 帧，所以没有换行结尾的末行和解不开的残帧都留到下次。中间有坏行就跳过并计数。
- **图片**：图片和 base64 数据永远不进索引。Claude 的工具输出里图片占原始字节的 35%，Codex 占 53%，Pi 占 78%，Grok 的对话记录里占 57%。
- **读回图片**：解析一行时，记录除了文字还带上这一行里图片数据的位置（JSON pointer），只在读回时用，索引的内容不变，所以不用升解析器版本。数据可以是 `data:<类型>;base64,…` 的 URL，也可以是裸 base64（类型按开头几个字节判断：PNG、JPEG、GIF、WebP），取不出来的图片丢掉。各来源的位置：

  | 来源 | 记录 | 位置 |
  |---|---|---|
  | Claude | 工具输出 | `/message/content/<i>/content/<j>/source/data`（`type` 为 `image`、`source.type` 为 `base64`），类型在 `source.media_type` |
  | Claude | 用户贴的图 | `/message/content/<i>/source/data`，挂在这一行最后一条用户记录上 |
  | Codex | 用户消息、工具输出 | `/payload/content/<i>/image_url`、`/payload/output/<i>/image_url`（`input_image` 的 data URL，很少见） |
  | Codex | 生成的图 | `image_generation_call` 的 `/payload/result`，按 PNG |
  | Pi | 用户消息、工具输出 | `/message/content/<i>/data`，类型在 `mimeType` |
  | Grok | 工具输出 | `/images/<i>`（字符串）或 `/images/<i>/url` |
  | OpenCode | — | 暂不支持 |
  | Antigravity | — | 暂不支持（对话记录里没有图片数据） |
  | Gemini CLI | 用户消息、工具结果 | `inlineData`，以及工具结果的 `functionResponse.parts`、`response.__binary_injection__`，类型在 `mimeType` |
  | Qwen Code | 用户消息、工具结果 | `inlineData` 和 `functionResponse.parts` 里的图片 |
  | Copilot | 用户贴的图、工具输出 | `/data/attachments/<i>/data`、`/data/result/binaryResultsForLlm/<i>/data`（新版本挪到 `session.binary_asset` 行的不支持） |
  | Droid | 同 Claude | `/message/content/<i>/source/data`、`/message/content/<i>/content/<j>/source/data` |
  | Goose、Crush | 用户消息、工具结果 | 数据库里那条消息的内容，按消息的行号读回 |
  | Cline、Roo Code | 用户消息、工具结果 | 相对于消息的 `/content/<i>/…`，见各自一节 |
  | Cursor、Kimi Code、Kilo Code | — | 暂不支持 |
  | DeepSeek Harness | — | 暂不支持（图片存成附件，日志里只有附件 id） |
- **标题**：用户起的名字优先，其次是 agent 自己生成的标题（会概括会话，比第一句话短，也更好分辨），都没有时取第一条真正的用户消息。压成一行，最多 80 字。各来源的规则见下文。
- **消息数**：用户消息加助手消息的条数。

## Claude Code

- **位置**：`$CLAUDE_CONFIG_DIR/projects` 或 `~/.claude/projects`。
  - 主会话：`<编码后的 cwd>/<会话 id>.jsonl`。
  - 子 agent：`<编码后的 cwd>/<会话 id>/subagents/agent-<id>.jsonl`，旁边的 `.meta.json` 里有 `description`（作标题）和 `isFork`。
  - 其他文件一律忽略。
  - 目录名的编码会丢信息（中文变成 `-`），cwd 要从行里取。
- **会话 ID**：主会话是文件名；子 agent 是 `agent-<id>`，父会话是所在目录名。
- **会话种类**：
  - `subagent`：子 agent 文件。
  - `background`：第一条带 `parentUuid` 的行，其 `sessionKind` 是 `bg`、`daemon` 或 `daemon-worker`（`claude --bg`）。
  - `main`：其余情况。
- **只解析本会话自己的行**：
  - 桌面版 fork 出来的会话，开头是原会话的逐字拷贝，这些行的 `sessionId` 是原会话的。
  - fork 时连带拷贝的子 agent 文件，整个文件的 `sessionId` 都不是本会话的。
  - fork 子 agent（`isFork`，或第一行是 `fork-context-ref`）的继承部分，到第一条包含 `<fork-boilerplate>` 的用户行为止。
  - 规则：`sessionId` 不是本会话的行不产生记录，fork 子 agent 在继承部分结束前也不产生记录，但仍然从这些行里收集工具名。
- **按 `type` 分派**：
  - `assistant`：每个 `text` 块是一条助手记录，每个 `tool_use` 块是一条工具调用。`thinking` 跳过。`model` 为 `<synthetic>` 或带 `isApiErrorMessage` 的行是客户端报错，跳过。
  - `user`：带 `isMeta` 或 `isCompactSummary` 的整行跳过。`tool_result` 块是工具结果，工具名通过 `tool_use_id` 找。`text` 块是用户消息，但 `origin.kind` 不是 `human` 时跳过（任务通知、其他会话发来的消息）。
  - `attachment`：只有 `queued_command`（用户在 agent 忙时打的字）而且 `origin` 是人时，才是用户消息。
  - `custom-title`、`ai-title`、`agent-name`、`summary`：标题候选，后出现的覆盖先出现的。`ai-title` 是 Claude Code 生成的标题，会话进行中会随话题更新（一个会话里常有几十行），2026-11 本机 30 天内约七成会话有。
  - `system` 里 `subtype` 为 `away_summary` 的是回顾：用户离开一阵再回来时，Claude Code 写的"目标、进展、下一步"，2026-11 本机约四成会话有，一半是中文。取 `content`，去掉末尾的 `(disable recaps in /config)`，作为一条 `summary` 记录。其他 `system` 行跳过。
  - 其余类型跳过，包括 `api-request-blob`。它占字节数的 17%，`message` 里是请求内容的副本。
- **用户文字的处理**：
  - 以 `<system-reminder>`、`<task-notification>`、`<local-command-caveat>`、`[Request interrupted by user` 开头的跳过。
  - `<command-name>/x</command-name>…<command-args>a</command-args>` 变成 `/x a`。
  - `<bash-input>c</bash-input>` 变成 `! c`。
  - `<local-command-stdout>`、`<bash-stdout>` 取内容，内容为空则跳过。
  - `<pasted_content id="…">` 拆掉外壳；注意闭合标签也带 id。
  - `<fork-boilerplate>…</fork-boilerplate> Your directive: X` 变成 `X`。
- **工具调用的文字**：
  - Bash：`# 说明` 加命令。
  - Read：路径。
  - Edit：路径加 `- 旧` / `+ 新`。
  - Write：路径加内容。
  - Agent：说明、类型和提示。
  - 其他工具（含 MCP）：每个字段一行 `key: value`。
- **工具结果的文字**：取 `message.content`，可能是字符串，也可能是文本块列表，图片显示为 `[image]`。不要用 `toolUseResult`，那是界面用的更大的副本。
- **标题优先级**：
  1. 自定义标题。
  2. 子 agent 的 description。
  3. AI 生成的标题（`ai-title`）。
  4. 第一条真正的提问（Claude Code 自己的规则：跳过以标签开头的消息、被打断的消息，记下第一个斜杠命令作为兜底，去掉 `[Image #N]`）。
  5. agent 名、旧版 summary。
  6. 最先出现的斜杠命令。
- **恢复**：`cd '<cwd>' && claude --resume <id>`；子 agent 恢复它的父会话。
- **增量**：文件只追加，但 Claude Code 也有整文件改写的路径，所以每次核对上次解析位置前 256 字节的指纹，对不上就整文件重解析。

## Codex

- **位置**：`$CODEX_HOME` 或 `~/.codex` 下的 `sessions/YYYY/MM/DD/rollout-<时间>-<uuid>[_<代>].jsonl` 和 `archived_sessions/`。
  - 会话闲置约 7 天后，Codex 会把它压缩成同名的 `.jsonl.zst`：单个 zstd 帧，帧头带解压后大小，修改时间保留，原 `.jsonl` 删除。压缩前后内容逐字节相同，所以偏移不变。
  - 入库时把这种情况当作改名：解压后大小和原文件一致，就只改路径，记录 ID 保持不变。
  - 旧的 `.json`（2025 年 4 月之前的 TS 版）不支持。
- **会话 ID**：取第一行 `session_meta.payload.id`。不要用 `payload.session_id`，在子线程里它是根线程的 id。
  - 一个会话可能分成多个文件（`_<代>` 后缀，本机 11 个会话），目前各文件分别列出。
- **会话种类**（看 `payload.source` 和 `thread_source`）：
  - `guardian`：自动审批的复核线程。
  - `subagent`：父会话见 `parent_thread_id` 或 `source.subagent.thread_spawn.parent_thread_id`。
  - `fork`：有 `forked_from_id`。
  - `exec`：`source` 为 `exec`，即 `codex exec`。
  - `main`：其余情况。
- **复制来的父会话历史**：subagent、guardian、fork 文件开头是父会话历史的拷贝。跳过它们，直到第一条 `turn_context` 或 `event_msg/task_started` 的 `turn_id` 是 UUIDv7 且不小于本会话 id（UUIDv7 的字典序就是时间序）。文件里的 `subagent_history_start_ordinal` 在迁移过的文件里不可靠。
- **记录只取 `response_item` 行**：`event_msg` 是同一内容的重复渲染，全部跳过（解析前按行首字节就能跳过，省掉三分之一的解析量）。
  - `message`，角色是用户：用户消息。注入的上下文按 part 去掉：
    - 有 `content_item_kinds` 而且长度和 part 数一致时，只留 `user.*` 类型的 part。
    - 没有时按前缀去掉 `<environment_context>`、`# AGENTS.md instructions`、`<turn_aborted>`、`<skill>`、`<codex_internal_context>`（目标模式每轮自动续上的提示）等，完整列表见 `codex.rs`。
    - IDE 和桌面版的包装（以 `# Context from my IDE setup:` 或 `# Files mentioned by the user:` 开头，列出打开的文件、附件路径）只留 `## My request for Codex:` 或 `## My request:` 之后的请求。
    - 只含图片包装的 part 也去掉。
  - `message`，角色是助手：文字 part 用空行连接，去掉末尾的记忆引用 `<oai-mem-citation>…</oai-mem-citation>`。`developer`、`system` 角色跳过。
  - `function_call`、`custom_tool_call`、`local_shell_call`、`web_search_call`、`tool_search_call`、`image_generation_call`：工具调用。
    - 工具名：如果 `namespace` 以 `mcp__` 开头，工具名是 `namespace__name`。
    - 文字：`exec_command` 取 `cmd`；`shell` 的 `[bash, -lc, X]` 取 `X`；`apply_patch` 取补丁原文；其他取参数 JSON。
  - `*_output`：工具结果。`{"output": …, "metadata": …}` 形式的字符串取 `output`；数组里的图片显示为 `[image]`。
  - `agent_message`：多 agent 之间的消息，只取明文部分，当作工具结果。
  - `reasoning`、`additional_tools` 等跳过。
- **标题**：
  - 线程名优先。它不在 rollout 里，而在 Codex home 下的 `session_index.jsonl`：每给一个线程起名（Codex 在第一轮之后自动起，`/rename` 改）就追加一行 `{"id", "thread_name", "updated_at"}`，同一个线程以最后一行为准。2026-11 本机 729 个对话里 690 个有线程名。
  - 这个文件只追加，入库时记住读到的位置（`meta` 表的 `names:<路径>`），只读新增的完整行；inode 变了或文件变短就从头读。名字存进 `names` 表，同时改掉已有会话的标题；之后重新解析 rollout 时，`names` 里的名字仍然优先。
  - 没有线程名时用第一条用户消息。IDE 或桌面版的包装（`## My request for Codex:`、`## My request:`）只取最后一段。以 `<heartbeat>`、`<codex_delegation>` 开头的不算。subagent 没有用户消息时，用 `agent_path`。
- **恢复**：`cd '<cwd>' && codex resume <id>`；subagent 和 guardian 恢复父会话。
- **增量**：`.jsonl` 只追加。`.zst` 不再变化，一旦变化就整文件重解析。

## Pi

- **位置**：
  - 根目录：`$PI_CODING_AGENT_SESSION_DIR`；否则 `$PI_CODING_AGENT_DIR/sessions`；都没有时是 `~/.pi/agent/sessions`。
  - 会话文件：根目录下的 `<编码后的 cwd>/<时间>_<id>.jsonl`，只有两层，一个文件一个会话。
  - `artifacts/` 下的文件不是会话。`~/.pi` 里的上万个文件大多是 npm 包，与会话无关。
- **第一行**：`{"type":"session","id","timestamp","cwd"[,"parentSession"]}`，cwd 以这里为准。
- **会话种类**：
  - `fork`：头部有 `parentSession`（父会话文件路径）。复制来的条目时间早于头部时间，跳过它们。
  - `subagent`：文件名里的 id 和头部 id 不同，文件名形如 `<子 agent uuid>-<8>-<8>-<4>`。父会话从 `artifacts/<父 id>/subagent-scripts/*-<子 agent uuid>.sh` 找。
  - `main`：其余情况。
- **记录**：
  - `message`，角色是用户：文字块是用户消息。调用 skill 时 Pi 把整个 skill 文件包在 `<skill name="X">…</skill>` 里放在前面，记录里换成 `/skill:X` 加用户自己写的部分。
  - `message`，角色是助手：所有文字块合成一条助手记录，每个 `toolCall` 是一条工具调用（参数用 JSON）。
  - `message`，角色是 `toolResult`：工具结果，工具名取 `toolName`，出错时加前缀 `Error: `。
  - `message`，角色是 `bashExecution`：工具结果。
  - `custom_message`（子 agent 回报等）：工具结果，工具名记作 `custom:<类型>`。
  - `compaction`：助手记录。
  - `system` 角色、thinking 块、图片跳过。
- **标题**：
  - 用户用 `/name` 起的名字（`session_info`）优先。
  - 否则取第一条用户消息：`<skill name="X">…</skill>` 换成 `/skill:X `，开头的 `<file>` 块去掉（全是文件块时，取第一个文件块的内容）。
- **恢复**：`pi --session '<文件路径>'`，在任何目录下都能用。
- **增量**：文件只追加。崩溃修复后，文件中间可能留下一行坏行。

## OpenCode

- **位置**：`$OPENCODE_DATA_DIR`（可以用逗号分隔多个）或 `~/.local/share/opencode`，读其中的 `opencode*.db`。
  - 用 SQLite 只读模式打开。不用 `immutable`，那样会看不到 WAL 里已提交的数据；也不做 checkpoint。
  - `storage/` 是旧版 JSON 存储，新版已迁入数据库，不读。
- **会话**：`session` 表一行就是一个会话。`parent_id` 非空的是 `subagent`，cwd 取 `directory`。
- **记录**：
  - 读取顺序：消息按 `time_created, id`，part 按 `id`。
  - `text` part：用户消息（`synthetic` 或 `ignored` 的跳过）或助手消息。
  - `tool` part：产生两条记录。第一条是调用：有 `command` 时取命令，否则取输入的 JSON。第二条是结果，状态 `completed` 时取输出，`error` 时取 `Error: <错误>`，还在运行的没有结果。
  - `reasoning`、`step-*`、`patch`、`file` 跳过。
- **标题**：用 `session.title`。如果是 OpenCode 的占位标题（`New session - <ISO 时间>`），改用第一条非 synthetic 的用户消息。
- **恢复**：`cd '<directory>' && opencode --session <id>`。
- **增量**：
  - 先比较数据库文件和 `-wal` 文件的大小与修改时间；不能看 `-shm`，读操作也会改它。
  - 有变化时，对每个会话算一个签名：会话行，加上 `message` 和 `part` 各自的条数与最大 `time_updated`（约 2ms）。
  - 签名变了的会话整个重读；数据库里没有了的会话删除。
  - `session.time_updated` 不会随新消息更新，不能单靠它判断。

## Grok

- **位置**：`$GROK_HOME` 或 `~/.grok` 下的 `sessions/<URL 编码的 cwd>/<会话 id>/`。
  - 目录名编码后超过 255 字节时，Grok 改用缩写加哈希，原路径写在这一层的 `.cwd` 文件里。
  - 会话目录里解析 `chat_history.jsonl`（发给模型的对话），旁边的 `summary.json` 和 `updates.jsonl` 只取元数据。其余文件（`events.jsonl` 是 MCP 启动事件，还有 `prompt_context.json`、`rewind_points.jsonl`、`terminal/`、`*.lock` 等）不读。
  - 没有 `chat_history.jsonl` 的会话目录跳过。`sessions/session_search.sqlite` 是 Grok 自己的搜索索引，分组目录里的 `prompt_history.jsonl` 是输入历史，都不读。
- **会话 ID**：会话目录名，和 `summary.json` 的 `info.id` 一致。
- **`summary.json`**：
  - cwd 取 `info.cwd`；没有时读 `.cwd`，再没有就把分组目录名做 URL 解码。
  - 开始时间取 `created_at`，最后活跃取 `updated_at`、`last_active_at` 中较晚的。
  - Grok 常在写完对话记录之后才更新它（标题、最后活跃时间，晚几秒到一个多小时），所以判断会话有没有变化时，要把它的修改时间算进去。只有它变了时，不重新解析对话记录，只更新会话信息。
  - 模型 `current_model_id`、分支 `head_branch` 记在会话的附加信息里。
- **会话种类**（`summary.json`）：
  - `exec`：`session_kind` 为 `headless`（`grok -p` 跑的单次任务，相当于 `codex exec`）。
  - `fork`：有 `parent_session_id`（`/fork` 或恢复时另起的会话）。
  - `subagent`：`session_kind` 里带 `subagent`。按文档，子 agent 是 sessions 目录下的普通会话；两台机器上都还没有 fork 和子 agent 的样本，这两条规则没有用真实文件核对过，fork 开头从父会话继承的部分（`inherited_prefix_len`）目前也没有跳过。
  - `main`：其余情况。
- **按 `type` 分派**：
  - `user`：带 `synthetic_reason` 的是注入的内容，不算用户消息（`system_reminder`、`task_completed` 后台任务通知等）。其余的取 `<user_query>…</user_query>` 里的文字；整行就是 `<user_info>` 这类标签的（环境信息）跳过。
    - 用户的话都包在 `<user_query>` 里，外面可能还有说明（"The user sent a message while you were working:"）或技能信息（`<skill_information>`），只取里面的。
  - `assistant`：`content` 是助手记录；`tool_calls` 里每一项是一条工具调用，参数是 JSON 字符串。
  - `tool_result`：工具结果，工具名通过 `tool_call_id` 找。`images` 里是 base64 的 data URL，每张图只记一个 `[image]`。
  - `backend_tool_call`：服务端执行的工具（网页搜索）。工具名取 `kind.tool_type`，调用的文字是 `action.query`；`action.sources` 里的网址另记一条工具结果。
  - `system`（系统提示）、`reasoning`（加密的思考过程）跳过，解析前按行首字节就能跳过。
- **工具调用的文字**：
  - `run_terminal_command`、`monitor`：`# 说明` 加命令。
  - `read_file`：路径，加 `offset`、`limit`。
  - `search_replace`：路径加 `- 旧` / `+ 新`；`write`：路径加内容。
  - `grep`：pattern、path、glob；`list_dir`、`web_fetch`、`search_tool`：目录、网址、查询词。
  - `use_tool`（经网关调用的 MCP 工具）：第一行是真正的工具名，后面每个参数一行。
  - `spawn_subagent`：说明加提示；`todo_write`、`ask_user_question` 和 Claude 的 TodoWrite、AskUserQuestion 一样。
  - 其他工具：每个字段一行 `key: value`。
- **时间**：对话记录里没有逐条时间。
  - 每条记录用所在轮次的开始时间：带 `prompt_index` 的用户行（包括注入的）开始一轮，时间从 `updates.jsonl` 里同一 `promptIndex` 的 `user_message_chunk` 取（`params._meta.agentTimestampMs`，没有时用秒级的 `timestamp`）。`/rewind` 之后同一个序号可能再出现，取后出现的。
  - 压缩过的文件开头还没有轮次，用最近一次 `compaction_checkpoint` 的时间；都没有时用会话开始时间。
  - `updates.jsonl` 每个会话几 MB，入库时只按字节找这两种行再解析，并记住读到的位置，下次接着读。
- **压缩（`/compact` 或自动）**：
  - Grok 会改写整个 `chat_history.jsonl`：开头是系统提示，加上 `synthetic_reason` 为 `compaction_meta` 的两行（重发的 `<user_info>` 和压缩摘要），之后是保留下来的内容。
  - 压缩摘要当作一条助手记录，因为压缩前的对话已经不在文件里了，摘要是唯一的线索。
  - 压缩前的完整对话还在 `updates.jsonl`（ACP 更新流，只追加，助手消息分块）和 `compaction/segment_*.md`（Markdown）里，目前都不索引。
- **标题**：`summary.json` 的 `session_summary`（Grok 显示的标题，`/rename` 改的也在这里），没有时用 `generated_title`，再没有时用第一条用户消息。
- **恢复**：`cd '<cwd>' && grok --resume <id>`。`--resume` 也接受标题，但只在当前目录的会话里找，所以要先进 cwd。子 agent 恢复父会话。
- **增量**：会话进行中文件只追加，压缩和 `/rewind` 会整文件改写。和其他 JSONL 来源一样核对上次解析位置前 256 字节的指纹，对不上（或文件变短）就整文件重解析。
- **没有提问的会话**：只打开没提问的会话只有系统提示和注入内容，没有记录，不在列表里（本机 17 个里有 6 个）。

## Antigravity CLI（agy）

Google 在 2026-06 让个人用户从 Gemini CLI 换到了 Antigravity CLI（命令 `agy`）。`~/.gemini/antigravity` 是 Antigravity 编辑器的目录，不读。

- **位置**：`~/.gemini/antigravity-cli` 下：
  - `brain/<会话 id>/.system_generated/logs/transcript_full.jsonl`：对话记录，每个步骤一行，按步骤顺序追加。旁边的 `transcript.jsonl` 是截断过的副本，不读。
  - `conversations/<会话 id>.db`：agy 自己用的 SQLite（WAL），`steps` 表是 protobuf 编码的步骤，和对话记录一一对应（对话记录里只少了 `ERROR_MESSAGE`）。只从 `trajectory_metadata_blob` 取元数据。
  - `conversation_summaries.db`：所有会话的标题、工作目录、父会话等，表 `conversation_summaries`。
- **会话 ID**：`brain/` 下的目录名，也是 `conversations/` 里的文件名。
- **`trajectory_metadata_blob`**（protobuf `CortexTrajectoryMetadata`，手写解码，只取三个字段）：
  - cwd：字段 7（`workspace_uris`），没有时取字段 1 里的字段 1（工作区的文件夹）。是 `file://` URL，要做百分号解码。
  - 父会话：字段 5（`parent_conversation_id`）。有父会话的是子 agent。
  - 开始时间：字段 2（`Timestamp`，秒加纳秒）。
  - 数据库在 WAL 模式，`-shm` 不在时只读打不开，要用 `immutable=1` 再试。数据库不在时对话记录照样解析，只是没有 cwd 和父会话。
- **按 `type` 分派**（每行的字段：`step_index`、`type`、`status`、`created_at`、`content`、`thinking`、`tool_calls`、`model`）：
  - `USER_INPUT`：用户输入。agy 把用户的话包在 `<USER_REQUEST>…</USER_REQUEST>` 里，后面跟着 `<ADDITIONAL_METADATA>`、`<USER_SETTINGS_CHANGE>`、`<SKILL>` 等，只取 `<USER_REQUEST>` 里面的。没有这个标签、又以 `<` 开头的是注入的内容，跳过。
  - `PLANNER_RESPONSE`：助手回复。`content` 是助手记录（只有思考过程时为空，不记），`tool_calls` 里每一项是一条工具调用 `{name, args}`。`model` 记在会话的附加信息里。
  - `GENERIC`：工具结果，开头的 `Created At:`、`Completed At:` 两行去掉。结果里没有工具名，按顺序对应上一条 `PLANNER_RESPONSE` 的工具调用（在两台机器的全部会话上和数据库核对过，389 条全对）。
  - `SYSTEM_MESSAGE`：`[Message] … sender=<会话 id> … content=<正文>` 是另一个会话发来的消息。子 agent 开头的消息（`step_index` 为 0 或 1；有的子 agent 第 0 步是空的系统消息）是父会话交给它的任务，当用户记录；之后的是子 agent 交回的结果，记成工具 `message` 的结果（父会话要先有提问和启动子 agent 的调用，结果不会出现在前两步）。发送者是 `system` 或后台任务（`<会话 id>/task-<n>`）的是通知，跳过。
  - `ERROR_MESSAGE`（接口报错）和其他类型跳过。
- **工具调用的文字**：
  - `run_command`：`# toolSummary` 加 `CommandLine`。
  - `read_file`：路径加行号范围；`write_file`：路径加内容；`edit_file`：路径加 `- Target` / `+ Replacement`（多处修改在 `Edits` 里）。
  - `call_mcp_tool`：`服务名/工具名`，后面每个参数一行。
  - `invoke_subagent`、`send_message`：类型或收件人加正文；`update_steps`：每步一行 `[状态] 标题`；`ask_question`：问题加选项。
  - 其他工具：每个字段一行 `key: value`，有 `toolSummary` 时放在第一行。
- **标题**：`conversation_summaries.db` 的 `title`（agy 生成的，空的不算），和 Codex 的 `session_index.jsonl` 一样走"名字"：标题会晚于对话记录写入，单独入库，只看这个数据库和它的 `-wal` 有没有变化。没有时用第一条用户消息（子 agent 是它的任务）。
- **恢复**：`cd '<cwd>' && agy --conversation <id>`。子 agent 不能单独恢复，恢复父会话。
- **当前会话**：agy 给它运行的命令设置 `ANTIGRAVITY_CONVERSATION_ID`，sessift 在 agy 里运行时据此排除当前会话。
- **增量**：对话记录只追加，按 JSONL 来源的通用规则接着上次的位置解析。

## Gemini CLI

以下规则是对照 gemini-cli 源码（google-gemini/gemini-cli，提交 35ffa2f）整理的。作者的机器上没有它的会话，没有用真实文件核对过。测试用的是 `tests/fixtures/home/.gemini/` 里虚构的会话。

- **位置**：
  - 运行目录默认是 `~/.gemini`，设了 `GEMINI_CLI_HOME` 就用它代替家目录。
  - 在 macOS 沙箱（`SANDBOX=sandbox-exec`）里运行时，运行目录换成 `~/.cache/.gemini`。这两个目录都扫。
  - 会话放在 `tmp/<项目目录>/chats/` 下：
    - 主会话叫 `session-<UTC 时间，精确到分>-<会话 id 前 8 位>.jsonl`。同一分钟里重名时，中间加 `-<序号>`。
    - 子 agent 放在 `chats/<父会话 id>/<agent id>.jsonl`。
  - 项目目录名的来历：
    - 取项目路径的最后一段，转小写，非字母数字换成 `-`，重名时加 `-<序号>`。
    - 路径和目录名的对应记在 `projects.json`（`{"projects": {"<项目路径>": "<目录名>"}}`），目录里的 `.project_root` 也写着项目路径。
    - 旧版本拿项目路径的 SHA-256 当目录名。新版本第一次打开项目时，把旧目录**复制**（不是移动）到新目录。所以两边都有的文件，只读新目录那份。
  - 改成 JSONL 之前的版本写的是 `session-*.json`：一个 JSON 对象，每次改动都整个重写。
    - 恢复这种会话时，CLI 在旁边另写一个 `.jsonl`，旧的 `.json` 不删。
    - 所以旁边有同名 `.jsonl` 的 `.json` 跳过。
  - 以下不读：`*.tmp-<pid>`（写到一半的临时文件）、`*.unreadable-<时间>`（文件读不了时留的备份），以及项目目录里的 `logs/`、`checkpoints/` 等。
- **会话 ID**：取首行（或 `$set`）里的 `sessionId`，没有就用文件名。子 agent 的会话 ID 就是它的 agent id。
- **cwd**：
  - 先读项目目录里的 `.project_root`。
  - 没有这个文件时（旧的哈希目录），去 `projects.json` 里找三种匹配：目录名对得上的，或路径的 SHA-256 等于目录名的，或等于会话 `projectHash` 的。
- **会话种类**：放在 `chats/<父会话 id>/` 下的，或首行 `kind` 为 `subagent` 的，算 `subagent`，父会话就是所在目录名。其余算 `main`。
- **文件内容是修改日志，不是每行一条消息**。CLI 加载时从头按顺序重放：
  - 带 `id` 的行是一条消息。
    - 同一条消息每次变化都整条再写一遍，比如加了工具调用、有了工具结果、记了 token 数。
    - 内容以最后写的那份为准，排序位置按第一次出现的算。
  - `$rewindTo: <id>`：删掉这条消息和它之后的所有消息（找不到这个 id 就全删）。CLI 用它撤回失败或中断的那一轮。
  - `$set: {...}`：修改会话字段，比如 `lastUpdated`、`summary`、`sessionId`。
  - 首行是会话字段：`sessionId`、`projectHash`、`startTime`、`lastUpdated`、`kind`。
  - 旧版本的 `$set.messages`，以及首行里的 `messages`，是整份消息列表。
  - `$patch` 有三种用途：
    - 改消息内容。恢复会话时，CLI 把回复改写成带 `functionCall` 的 Part 列表，文字本身不变。
    - 遮蔽过长的工具输出。
    - 用 `removeIds` 删消息，用 `orderIds` 调顺序。恢复时删掉 `info`/`error`、斜杠命令和 `<session_context>`；压缩时删掉已被摘要替代的历史。
  - **`$patch` 一律忽略**。这样和其他来源一样保留压缩前的完整历史，被遮蔽的工具输出也留着原文。
  - 同理，整份消息列表也只往里补，不清空已有的。
- **解析**：
  - 文件每次变化都从头重放。重放时每行只读决定这行做什么的几个字段，不解析内容。
  - 每条消息取最后那份。记录的位置是这份 JSON 对象在文件里的字节范围；旧 `.json` 里是数组中的那个对象。回读时只读这一段。
  - 和上次解析的结果比较，从第一条位置或内容变了的消息开始替换记录，前面的不动。所以进行中的会话，每次只需重解析最后一两条消息。
- **按 `type` 分派**：
  - `user`：
    - 优先取 `displayContent`（用户实际输入的内容，`@文件` 没有展开），没有时取 `content`。
    - 以 `<session_context>`（环境信息）或 `<hook_context>`（hook 注入的内容）开头的部分不算。
    - 以下整条跳过：含 `functionResponse` 的（发回给模型的工具结果）、压缩摘要（含 `<state_snapshot>`）、CLI 自己发出的 "Please continue."。
  - `gemini`：
    - `content` 里的文字是助手记录。`thought: true` 的部分和 `thoughts` 字段是思考过程，跳过。
    - 以下几句是 CLI 自己补的，跳过："[The previous response was interrupted before it completed.]"、"Got it. Thanks for the additional context!"、"[Continuing from previous AI thoughts...]"。
    - `toolCalls` 里每一项生成一条工具调用和一条工具结果。
    - 模型名 `model` 记在会话的附加信息里。
  - `info`、`error`、`warning`：CLI 的提示，跳过。
- **工具结果**：
  - 文字依次取 `result` 里的 `functionResponse.response.output`、`error`，都没有时把其他字段按 `key: value` 每个一行列出。
  - 什么都没有时，用 `resultDisplay`（只在它是字符串时）。
  - 时间用工具调用自己的 `timestamp`。
- **工具调用的文字**（和 Qwen Code 共用一套规则）：
  - `run_shell_command`：`# 说明` 一行，下面是命令。
  - `read_file`：路径，加上 `start_line`/`end_line`（旧版本是 `offset`/`limit`）。
  - `write_file`：路径加内容。`replace`：路径加 `- 旧` / `+ 新`。
  - `grep_search`、`glob`：pattern、目录等。`list_directory`：目录。`web_fetch`：网址和提示。`google_web_search`：查询词。
  - 其他工具（包括以 agent 名调用的子 agent）：每个字段一行 `key: value`。
- **图片**：回读时能显示，不进索引。
  - 支持的位置：用户消息 `content` 里的 `inlineData`；工具结果里的 `inlineData`、`functionResponse.parts`、`response.__binary_injection__`。
  - 不是图片的 `inlineData`（PDF、音频）忽略。
- **标题**：
  - 主会话：先用 `$set.summary`（另一个进程调模型生成的摘要，不超过 80 字）。没有时，用第一条不以 `/`、`?` 开头的用户消息；再没有，用第一条斜杠命令。
  - 子 agent 的 `summary` 是它的最终结果，不适合当标题，所以子 agent 先用第一条用户消息（也就是它的任务）。
- **时间**：开始时间取 `startTime`。最后活跃时间取 `lastUpdated` 和所有记录时间里最晚的那个。
- **恢复**：
  - 命令是 `cd '<cwd>' && gemini --resume <会话 id>`。
  - `--resume` 只在当前项目的会话里按完整 id 查找（也接受序号和 `latest`），所以要先进入 cwd。
  - 子 agent 恢复的是父会话。
- **没有内容的会话**：只有 `<session_context>` 的会话没有记录，不出现在列表里。
- **当前会话**：Gemini CLI 不会把会话 id 放进它所运行命令的环境变量。

## Qwen Code

以下规则是对照 qwen-code 源码（QwenLM/qwen-code，提交 f52a79d）整理的。作者的机器上没有它的会话，没有用真实文件核对过。测试用的是 `tests/fixtures/home/.qwen/` 里虚构的会话。

Qwen Code 是从 Gemini CLI 分出来的。消息内容沿用 Gemini 的 `parts` 结构；记录方式则更像 Claude Code：每行一条记录，靠 `uuid`/`parentUuid` 串成链。

- **位置**：
  - 运行目录的优先级和 CLI 一致：先看 `QWEN_RUNTIME_DIR`，再看 `QWEN_HOME`，都没设就是 `~/.qwen`。
    - 设了 `QWEN_RUNTIME_DIR` 时，`QWEN_HOME`（或 `~/.qwen`）也照样扫，因为设之前的会话还在那里。
    - `~` 开头的路径按家目录展开。
    - 设置项 `advanced.runtimeOutputDir` 不读。
  - 会话放在 `projects/<cwd 中非字母数字都换成 ->/chats/<会话 id>.jsonl`。文件名必须是 32～36 个十六进制数字或 `-`，CLI 自己也按这个规则识别。归档的会话在 `chats/archive/`，同样收录。
  - 后台子 agent 放在 `projects/<项目>/subagents/<父会话 id>/agent-<agent id>.jsonl`。
    - 旁边的 `agent-<agent id>.meta.json` 里有 `agentType` 和 `description`。
    - 正在写的 `.jsonl.stream` 不读。
  - `chats/` 下的 `<id>.title.json`、`<id>.runtime.json` 等附属文件不读。改标题也会写进对话记录本身，不需要从它们取。
- **会话 ID**：取文件名。子 agent 记录里的 `sessionId` 是父会话的，所以子 agent 用文件名 `agent-<agent id>` 当 ID。
- **cwd、分支、版本**：分别取记录上的 `cwd`、`gitBranch`、`version`。
- **会话种类**：
  - `subagent`：`subagents/` 下的文件，父会话是所在目录名。
  - `fork`：文件里有带 `forkedFrom` 的记录，来自 `/branch` 或 `--fork-session`。
    - 分支时，CLI 把父会话当前那条链整个复制过来。每条都加上 `forkedFrom: {sessionId, messageUuid}`，`sessionId` 改成新会话的。
    - 复制来的记录跳过，免得和父会话重复命中。只从中记下工具名和标题。
    - 父会话取 `forkedFrom.sessionId`。
  - `main`：其余情况。`system/parent_session`（daemon 里另起的子会话）不处理。
- **按 `type` 分派**：
  - `user`：
    - 有 `systemPayload.displayText` 时用它，这是用户提交的原话。没有时取 `message.parts` 的文字，去掉 hook 附加的 `<qwen:user-prompt-submit-context>` 部分和 `<system-reminder>` 部分。
    - 以下跳过：
      - `subtype` 为 `notification`、`cron`、`goal_runtime`、`agent_message` 的；
      - `provenance` 为 `system`、`goal_runtime`、`goal_control`、`external_agent` 的；
      - 子 agent 里 `externalInputKind` 为 `notification` 的；
      - 没有 `displayText` 的 `agent_mention`。
    - `mid_turn_user_message`（用户在回答进行中插入的话）算用户消息。
    - Mod 发出的提示（`provenance: mod_prompt`）保留为记录，但不用作标题，Qwen 自己生成标题时也排除它。
  - `assistant`：
    - `message.parts` 里相邻的文字部分连起来，算一条助手记录。`thought: true` 的部分跳过。
    - `functionCall` 是工具调用。
    - 同一轮回复可能拆成几行（`uuid` 相同），各行分开解析。
    - 只有占位文字 `(empty content)` 的跳过。
    - 模型名 `model` 记在会话的附加信息里。
  - `tool_result`：
    - `message.parts` 里每个 `functionResponse` 生成一条工具结果。
    - 文字依次取 `response.output`、`error`、其他字段；都没有时，用 `toolCallResult.resultDisplay`（只在它是字符串时）。
    - 工具名取 `functionResponse.name`。没有时，按 `id`（或 `toolCallResult.callId`）找前面对应的调用。
  - `system`：
    - `custom_title` 提供标题。
    - `slash_command` 中，`phase` 为 `invocation`、没隐藏也没发给模型的，记成一条用户记录。发给了模型的另有一条用户记录，所以不重复记。
    - 其余跳过，比如 `chat_compression`、`rewind`、`ui_telemetry`、`file_history_snapshot`、`agent_bootstrap`。
- **工具调用的文字**：
  - 和 Gemini CLI 共用一套规则，涵盖 `run_shell_command`、`read_file`、`write_file`、`edit`、`grep_search`、`glob`、`list_directory`、`web_fetch`、`web_search`。
  - `agent`：说明加提示。
  - 其他工具：每个字段一行。
- **图片**：用户消息和工具结果里的 `inlineData` 图片，以及 `functionResponse.parts` 里的图片，回读时能显示，不进索引。
- **标题**（按优先级）：
  1. 最后一条手动设的 `custom_title`（`titleSource` 不是 `auto`，即 `/rename` 设的）。
  2. 最后一条自动生成的 `custom_title`。
  3. 子 agent 的 `description`。
  4. 第一条用户消息。
  5. 第一条斜杠命令。
- **`/rewind` 和压缩**：两者都只在文件末尾追加。撤回的内容作为废弃的分支（`parentUuid` 链）留在文件里。和 Claude Code 一样，不按 `parentUuid` 链筛选，撤回的内容也会被索引。
- **恢复**：
  - 命令是 `cd '<cwd>' && qwen --resume <会话 id>`。`--resume` 只在当前项目里找，所以要先进入 cwd。
  - 子 agent 恢复的是父会话。
  - 归档的会话能不能直接恢复，还没核实，可能要先取消归档。
- **增量**：文件只追加，和其他 JSONL 来源一样，从上次读到的位置接着读。
- **不支持**：daemon 托管的会话（记录为 `managed_session_*_v1` 的事件日志）格式不同，这些记录直接跳过。会话里没有普通记录时，不出现在列表里。
- **当前会话**：Qwen Code 运行 shell 命令时，会在环境变量里设 `QWEN_CODE_SESSION_ID`。

## GitHub Copilot CLI

本节的规则按 copilot 1.0.124 发布包里的代码整理（`cli-main.js`、`schemas/session-events.schema.json`、原生模块里的字符串），没有用真实会话文件核对过。测试样本在 `tests/fixtures/home/.copilot/`，内容全部虚构。

- **位置**：`$COPILOT_HOME`（开头的 `~` 按家目录展开，和 Copilot 自己一样）或 `~/.copilot` 下的 `session-state/`。
  - 每个会话一个目录 `session-state/<会话 id>/`：`events.jsonl` 是事件日志，`workspace.yaml` 是会话信息。目录里的其他文件（`*.lock`、`plan.md`、`checkpoints/`、`files/` 等）不读。
  - 日志按大小轮换（阈值可以用 `COPILOT_SESSION_EVENT_LOG_ROTATION_BYTES` 改）：旧的部分改名成 `events.<n>.jsonl` 留在目录里，新的 `events.jsonl` 开头是一行 `session.journal_link`（`previousFile` 指向上一部分），接着是重放检查点，也就是带 `"checkpoint": true` 的行，内容是之前事件的副本。新旧几部分都解析，带 `checkpoint` 的行跳过，同一会话 ID 的几个文件合成一个会话。
  - 旧版本把会话写成单个文件 `session-state/<会话 id>.jsonl`（每行的信封相同，没有 `workspace.yaml`）。1.0.124 已经不读它们（日志里提示 "legacy flat session transcripts are no longer supported"），这里照样解析，但不给恢复命令。
- **会话 ID**：会话目录名；单个文件的取文件名。不用 `session.start` 里的 `sessionId`，因为 fork 复制过来的那一行写的是源会话的 ID。
- **每行的信封**：`type`、`data`、`id`、`timestamp`（ISO 8601）、`parentId`，可能还有 `ephemeral`、`agentId`、`checkpoint`、`occurredAt`。
  - 时间取 `occurredAt`（事件在别处发生、后来才抄进这个会话时的原始时间），没有时用 `timestamp`。
  - `ephemeral` 为真的事件不落盘：标题变化 `session.title_changed`、流式增量、`assistant.usage`、`session.idle` 等。万一遇到也跳过。
  - 子 agent 的事件写在主会话的日志里，带 `agentId`（信封或 `data` 里）或 `data.parentToolCallId`。这些行跳过：Copilot 的时间线也不显示它们，主会话里留着调用子 agent 的那次工具调用和它的结果。所以 Copilot 没有 `subagent` 种类的会话。
- **`workspace.yaml`**：Rust 的 serde_yaml 写的。只取顶层的 `key: value`，值可能是普通写法、单引号、双引号或 `|` 块，嵌套的值跳过。不为它加 YAML 依赖，`copilot.rs` 里有一个只认这几种写法的小解析器。
  - `name`：会话名。用户 `/rename` 起的和 Copilot 自动生成的都写在这里，`user_named` 区分两者。旧版本的 `summary` 作为后备。
  - `cwd`；`branch`、`repository` 记在会话的附加信息里。
  - `created_by_session_id`、`created_at`：fork 的来源和建立时间。
  - Copilot 改名只改这个文件，所以判断会话有没有变化时，要把它的修改时间算进去（`ingest.rs` 的 `scan`，同一目录里的每个日志文件都算，因为几部分合成的会话从最早那部分取标题）。只有它变了时，不重新解析日志，只更新会话信息。
- **会话种类**：
  - `fork`：`workspace.yaml` 有 `created_by_session_id`。父会话就是它。fork 的日志开头是从源会话复制来的事件，时间早于 `created_at` 的行跳过。
  - `exec`：`session.start` 的 `data.detachedFromSpawningParentSessionId` 不为空。这是从会话里分出去、在后台单独跑的进程（目前用来整理记忆，`copilot --agent rem-agent -p …`）。父会话是这个 ID。
  - `main`：其余情况。`copilot -p` 跑的单次任务在日志里没有标记，也算 `main`。
- **按 `type` 分派**：
  - `session.start`：cwd 取 `context.cwd`（`workspace.yaml` 里没有时才用），分支和仓库取 `context.branch`、`context.repository`，模型 `selectedModel`，版本 `copilotVersion`，开始时间 `startTime`。
  - `session.resume`、`session.model_change`：更新模型（`selectedModel`、`newModel`）。
  - `user.message`：用户记录，取 `content`（用户看到的原话），不用 `transformedContent`（加了上下文、发给模型的版本）。按 `source` 只留 Copilot 时间线上显示成用户消息的：没有 `source`、`user`、`pr_auto`、`pr_auto_initial`，或者以 `command-`、`schedule-`、`autopilot-` 开头。`skill-…`（技能注入）、`agent-…`（其他 agent 发来的）、`memory` 等跳过；`isAutopilotContinuation` 为真的（autopilot 自动接着干的提示）也跳过。
  - `assistant.message`：`content` 是助手记录；`toolRequests` 里每一项是一条工具调用（`name`、`arguments`，参数通常是对象，`apply_patch` 这类自由文本的工具是字符串）。`reasoningText`、`reasoningOpaque`、`encryptedContent`、`reasoningBlocks` 是思考过程，不用。长回复可能分块（`chunkIndex`/`chunkCount`），每块一行，各是一条记录。
  - `tool.execution_start`：只记下工具名（`toolCallId` 对应 `toolName`），不产生记录。
  - `tool.user_requested`：用户直接运行的命令（`!ls`），记作工具调用。
  - `tool.execution_complete`：工具结果，工具名通过 `toolCallId` 找。取 `result.content`（发给模型的），不用 `detailedContent`（界面上显示的长版本，比如 diff）；没有内容时用 `error.message`。
  - `system.message`、`system.notification`、`hook.*`、`permission.*`、`session.compaction_*`、`session.info`、`session.warning`、`session.error`、`session.journal_link`、`session.binary_asset`、`subagent.*`、`skill.invoked`、`abort` 等都跳过。`session.binary_asset` 是大块的 base64，解析前按行首字节就能跳过。
- **工具调用的文字**：
  - `bash`、`powershell`：`# 说明` 加命令。
  - `view`：路径加 `view_range`；`create`：路径加 `file_text`；`edit`、`str_replace`：路径加 `- 旧` / `+ 新`。
  - `task`：说明、`[agent_type]` 加提示。
  - `grep`、`rg`、`glob`：pattern、path、glob；`web_fetch`：网址；`report_intent`：意图；`update_todo`：待办的文字。
  - 参数是字符串的原样；其他工具每个字段一行 `key: value`。
- **图片**：
  - 用户贴的图：`data.attachments` 里 `type` 为 `blob`、带 `data` 的图片（位置 `/data/attachments/<i>/data`，类型在 `mimeType`）。
  - 工具结果里的图：`data.result.binaryResultsForLlm` 里 `type` 为 `image`、带 `data` 的（位置 `/data/result/binaryResultsForLlm/<i>/data`）。只有图没有文字的结果，文字记作 `[image]`。
  - 新版本落盘时会把图片数据挪到单独的 `session.binary_asset` 行，原处只留 `assetId`。数据不在同一行，这种图片不显示。
- **标题**：`workspace.yaml` 的 `name`（用户起的或 Copilot 生成的，Copilot 自己显示的也是它），没有时用旧的 `summary`，再没有时用第一条用户消息。
- **恢复**：`cd '<cwd>' && copilot --resume=<id>`（Copilot 自己提示用户的就是这种写法）。fork 和 exec 恢复它自己。旧版单个文件的会话不给命令。
- **增量**：日志只追加，轮换时旧的部分改名后不再变化。和其他 JSONL 来源一样按字节偏移接着解析。
- **当前会话**：Copilot 在 agent 运行的 shell 命令里设置 `COPILOT_AGENT_SESSION_ID`（当前会话的 ID），另外还有 `COPILOT_CLI=1`。
- **待核对**（拿到真实会话后）：
  - fork 复制过来的事件是不是保留原来的时间。如果复制时换成了新时间，现在的规则跳不掉它们，fork 里会重复一份源会话的内容。
  - `created_by_session_id` 是不是只有 fork 才写。别的 agent 新建的会话如果也写，会被当成 fork（这种会话没有复制来的历史，不会丢内容）。
  - `occurredAt`、`session.binary_asset` 在真实日志里出现得多不多，每行信封里各字段的先后顺序（跳过 `session.binary_asset` 用的是行首字节）。

## Cursor CLI

规则是对照 cursor-agent 2026.12.10-878bda3 发布包里打包后的代码核对的，没有用真实会话文件核对过。测试样本在 `tests/fixtures/home-db/.cursor/`（生成数据库的 SQL，blob 用 `X'…'` 写出，注释说明每个 blob 是什么）和 `tests/fixtures/home/.cursor/`（`meta.json`），内容全部虚构。

### 位置

- **配置目录**：`$CURSOR_CONFIG_DIR`，没有时用 `$XDG_CONFIG_HOME/cursor`，再没有用 `~/.cursor`。只有空白的值算没设，和 Cursor 自己的规则一致。
- **对话**：`chats/<cwd 的 md5>/<对话 id>/store.db`，旁边有 `meta.json`。目录名是 `path.resolve(cwd)` 的 md5 十六进制，从它看不出 cwd。
- **ACP 会话**（编辑器经 ACP 起的会话）：`acp-sessions/<id>/store.db`，`meta.json` 是 `{schemaVersion, cwd, title?}`。ACP 会话里起的子 agent 存在 `chats/<进程 cwd 的 md5>/` 下。
- **不读**：
  - `projects/<编码后的路径>/agent-transcripts/`（在 `$CURSOR_DATA_DIR` 或 `~/.cursor` 下）。这是写给 agent 自己看的转录，有损，工具结果只留了工具名。
  - `cli-config.json` 等配置。
  - Cursor 编辑器的 `state.vscdb`，那是另一个产品。
- 有 `grok-root` 文件的对话是 Cursor 从它另一个 agent 宿主复制过来的，`store.db` 格式相同，照常解析。

### store.db

- **表结构**：SQLite，WAL 模式，`user_version = 1`。只有两张表：`blobs(id TEXT PRIMARY KEY, data BLOB)` 和 `meta(key TEXT PRIMARY KEY, value TEXT)`。
- **blob**：按内容寻址，id 是 32 字节的 sha256，表里存它的小写十六进制。
- **`meta` 表**：只有 key 为 `0` 的一行，值是 UTF-8 JSON 的十六进制。字段：
  - `agentId`。
  - `latestRootBlobId`：根 blob 的十六进制 id，空串表示还没有对话。
  - `name`：默认 `New Agent`。
  - `mode`。
  - `createdAt`：毫秒。Cursor 也接受秒、微秒、纳秒，按数值大小换算，这里照做。
  - `lastUsedModel`。
  - `subagentInfo`：`{parentAgentId, rootParentAgentId, toolCallId, typeName}`。
  - `blobEncryptionKey`：只在请求服务端时放进请求头，本地的 blob 都是明文。sessift 不读它，也不显示。
- **打开方式**：只读。没有 `-shm` 文件时（Cursor 退出时会删掉）改用 `immutable` 打开，做法和 Antigravity 相同。
- **根 blob** 是 protobuf `agent.v1.ConversationStateStructure`，用到这几个字段：
  - `1 root_prompt_messages_json`：重复字段，每项是一个 JSON blob 的 id。合起来就是当前发给模型的消息列表。
  - `13 summary_archives`：重复字段，每项是一个压缩归档 `ConversationSummaryArchive` 的 blob id。
    - 归档里 `1 summarized_messages` 是被压缩掉的消息（JSON blob id），`2 summary` 是摘要文字，`4 summary_message` 是摘要消息。
  - `8 turns`：重复字段，每轮一个 `ConversationTurnStructure` 的 blob id。
    - 它的 `1 agent_conversation_turn` 是内嵌消息，其中 `1 user_message` 指向一个 `UserMessage` blob。
    - `UserMessage` 里用 `1 text`（长文字放在 `18 text_blob_id` 指向的 blob 里）和 `25 started_at_ms`。
    - `2 shell_conversation_turn` 跳过。
  - `26 conversation_started_timestamp_ms`。
  - `16 subagent_states` 和 `31 subagent_state_refs` 是父对话里嵌的子 agent 状态，不读。子 agent 有自己的 `store.db`，再读会重复。
- **写入方式**：每次变化都写一个新的根，再把 `meta` 指向它，旧 blob 留着不删。

### 会话

- **会话 ID**：一个 `store.db` 是一个会话，ID 是目录名。新建对话时用 `randomUUID` 起这个名字，它也是 `agentId`。
- **没有对话的**：没有根（`latestRootBlobId` 为空）就没有会话，不列出。
- **cwd**：取 `meta.json` 的 `cwd`。
  - Cursor 给新对话写 cwd。旧版留下、由 Cursor 补写的 `meta.json` 没有 cwd，这时 sessift 也不知道 cwd，因为目录名是 md5，反推不出来。
- **会话种类**：
  - `subagent`：`meta` 里有 `subagentInfo`，父会话是 `parentAgentId`。`meta.json` 里还有 `isSubagent: true`。
  - `fork`：`/fork` 把整个对话的所有 blob 复制到新目录，名字改成 `<原名> (forked)`，不记来源。所以只能看名字结尾来判断：改过名就认不出来。开头复制来的历史也没法跳过，搜索时会和原对话一起命中。
  - `main`：其余情况，包括 ACP 会话。

### 记录

- **历史的拼法**：各压缩归档的 `summarized_messages`（按归档顺序），后面接根的 `root_prompt_messages_json`。Cursor 自己导出转录（`agent-transcript`）也是这样拼的。
- **记录的位置**：消息在这个列表里的序号，加上消息内的子序号。缺失或解析不了的 blob 也占一个位置，计为坏行。
- **消息格式**：Vercel AI SDK 的 `{role, content, providerOptions?}`，`content` 是字符串或 part 数组。按角色分：
  - `system`：系统提示，跳过。
  - `providerOptions.cursor.isSummary` 为 true：压缩摘要，跳过。
  - `user`：取 `text` part，分三步处理：
    1. 去掉 Cursor 注入的上下文标签，如 `<user_info>`、`<rules>`、`<open_and_recently_viewed_files>`、`<git_status>`、`<system_reminder>`。一共 24 种，和 Cursor 导出时去掉的一致。
    2. 有 `<user_query>…</user_query>` 时，只取里面的文字。
    3. 剩下的如果以标签开头，就不算用户的话。第一条消息常常整条都是环境信息，就这样去掉。
    - 图片和文件 part 不进记录。
    - Cursor 的导出用另一个办法去掉开头的环境信息：前两条都是用户消息时丢掉第一条。sessift 按内容判断，不按位置。
  - `assistant`：
    - 所有 `text` part 合成一条助手记录，去掉其中的 `<think>…</think>` 和 `<thinking>…</thinking>`。`reasoning` 和 `redacted-reasoning` part 跳过。
    - 每个 `tool-call` part 是一条工具调用，工具名取 `toolName`。参数在 `args`（AI SDK 5 叫 `input`）：有 `command` 时取 `# 说明` 加命令，否则每个字段一行 `key: value`。
  - `tool`：每个 `tool-result` part 是一条工具结果，工具名取 `toolName`。
    - 文字按 AI SDK 的两种形状取：`output: {type, value}`（`type` 为 `text`、`json`、`content` 或 `error-*`），或者 `result`。
    - Cursor 的代码里找不到读结果内容的地方，这条规则是按 AI SDK 的定义写的，没有核对过。
- **时间**：消息里没有时间，按轮次补。
  - 每轮的开始时间来自 `turns`。按顺序把用户记录的文字和 `UserMessage.text` 对上，从这条记录起都用这一轮的时间。
  - 对不上时沿用前一个时间（比如压缩后 `turns` 被清掉了）。对上第一轮之前的记录用 `conversation_started_timestamp_ms`，没有时用 `createdAt`。
- **读回**：重新读出整个历史，按序号取消息、再按子序号取记录，规则和解析时相同。
- **图片**：不进索引，也不支持读回。

### 标题

- 按顺序取第一个有的：
  1. `meta` 的 `name`，不是 `New Agent` 时。`/rename` 改的名字和 Cursor 自动起的名字都存在这个字段里，分不出来。
  2. `meta.json` 的 `title`。
  3. 第一条用户消息。
- 子 agent 一般没有名字，所以标题是它的任务。

### 恢复

- **命令**：`cd '<cwd>' && cursor-agent --resume <对话 id>`。
  - `--resume` 只在当前目录对应的 `chats/<md5>/` 里找，所以要先进 cwd。
  - 安装脚本同时装了 `agent` 和 `cursor-agent` 两个命令，这里用不容易和别的程序混淆的 `cursor-agent`。
- **不知道 cwd 时**：只给 `cursor-agent --resume <id>`，在原目录里执行才有效。
- 子 agent 恢复父对话。
- ACP 会话不在 `chats/` 里，命令行恢复不了，没有恢复命令。

### 增量

- **判断变化**：看 `store.db`、`-wal`、`meta.json` 三个文件的大小和修改时间。提交先写进 WAL；`meta.json` 在改名和换根时重写。
- **重读**：有变化就把整个对话重读一遍，替换原来的记录。每次换根时历史都可能整体变化，比如压缩。

### 当前会话

- Shell 工具给子进程设 `CURSOR_CONVERSATION_ID`，值是对话 id（经 `encodeURIComponent` 后把 `%` 换成 `_`，UUID 不受影响）。同时还设 `CURSOR_REQUEST_ID` 和 `AGENT_TRANSCRIPTS`。
- `CURSOR_AGENT_CHAT_ID` 只在 Cursor 的 zsh 集成脚本里用到，agent 不设它。

## Factory Droid

本节的规则按 droid 1.31.0 发布的二进制整理（Bun 打包，里面的 JavaScript 可以读），没有用真实会话文件核对过。测试样本在 `tests/fixtures/home/.factory/`，内容全部虚构。

- **位置**：`$FACTORY_HOME_OVERRIDE/.factory`（这个变量代替家目录），否则 `~/.factory`，会话在下面的 `sessions/`。
  - 主会话：`sessions/<编码后的 cwd>/<会话 id>.jsonl`。编码方法：cwd 的真实路径去掉开头和结尾的 `/`，连续的 `/` 换成一个 `-`，最前面加 `-`（`/Users/alice/work/shop-api` 变成 `-Users-alice-work-shop-api`）。子 agent 和 `droid exec` 的会话也在这里。
  - 旁聊（`/btw`）：`sessions/btw/<会话 id>.jsonl`。转成正式会话时，Droid 把它移到项目目录。
  - 旧版本：直接在 `sessions/` 下的 `<会话 id>.jsonl`。
  - 每个会话旁边有同名的 `<会话 id>.settings.json`（会话设置），只取元数据。`sessions/` 下的其他目录（导入用的 `.import-tmp` 等）不读。
- **会话 ID**：文件名。
- **第一行 `session_start`**：`id`、`title`、`isSessionTitleManuallySet`、`owner`、`version`、`cwd`、`lastCwd`、`parent`、`callingSessionId`、`callingToolUseId`、`forkedAtMessageId` 等。旧文件里标题的字段名是 `sessionTitle`。这一行没有时间。
  - cwd 取 `lastCwd`（会话里用 `/cwd` 换过目录之后的），没有时用 `cwd`。
  - Droid 改标题、换目录时会改写这一行：整个文件写成一个新文件再改名替换（write-file-atomic），用户手动改名时还会把修改时间恢复成原来的。文件的 inode 变了，入库时整个文件重新解析，所以修改时间没变也能发现。
- **`<id>.settings.json`**：模型 `model` 记在会话的附加信息里；`tags` 里有 `{"name": "exec"}` 的是 `droid exec` 跑的会话。每次解析时重读。它的修改时间不算进会话的变化（Droid 经常为了 token 用量、活跃时长改写它），只在对话记录变化时顺带更新。
- **会话种类**：
  - `subagent`：`callingSessionId` 不为空（由另一个会话的工具调用启动的子 agent；Mission 的 worker 也是这样）。父会话是它。
  - `fork`：`forkedAtMessageId` 不为空（`/fork`、在会话树里回到较早的消息另起分支、旁聊）。父会话取 `parent`，可能没有。
  - `exec`：设置里有 `exec` 标签。
  - `main`：其余情况。`parent` 不为空的普通会话（按代码看是压缩或交接之后接着干的新会话）也算 `main`，不记父会话。
- **fork 的开头**：Droid 把源会话里到 `forkedAtMessageId` 那条消息为止的行复制到新文件，放在第一行后面。所以从第二行起一直跳过，到 `id` 等于 `forkedAtMessageId` 的那一行为止（这一行也跳过）。
- **按 `type` 分派**：
  - `message`：`message.role` 加 `message.content`（字符串，或 Anthropic 格式的块）。时间取行上的 `timestamp`（ISO 字符串或数字）。以下几种整行跳过：`hiddenFromUserViews` 为真、`isUserVisible` 为假、`visibility` 为 `llm_only`、`systemNotice` 为真、带 `hookEventName`（钩子的输出）。
    - `assistant`：`text` 块是助手记录，`tool_use` 块是工具调用；`thinking`、`redacted_thinking` 跳过。
    - `user`（还有替远程客户端跑命令时的 `tool`）：`tool_result` 块是工具结果，工具名通过 `tool_use_id`（也认 `toolUseId`）找，内容里的图片和文档记作 `[image]`、`[document]`。`text` 块是用户消息：去掉 Droid 加进去的 `<system-reminder>`、`<system-notification>`、`<remote-delegation-instructions>`、`<user-delegation-instructions>`、`<slack-thread>`、`<slack-image-manifest>`、`<imessage-attachment-manifest>`、`<teams-conversation>` 段落和 `<[SYSTEM]…>` 标记（和 Droid 自己显示时的处理相同），剩下是空的就跳过。
    - 唯一的文字是 `{"type":"bash_result",…}` 的用户消息，是用户用 `!` 跑的命令：记作工具结果，工具名 `bash`，文字是 `$ 命令` 加 stdout、stderr。
    - `system`：跳过。
  - `compaction_state`：压缩摘要（`summaryText`），跳过。Droid 的文件只追加，压缩前的消息还在文件里，摘要是给模型看的。
  - `message_reaction`、`todo_state` 等其他类型跳过。
- **工具调用的文字**：
  - `Execute`：`# summary` 加命令。
  - `Read`：路径加 `offset`、`limit`；`Create`：路径加内容；`Edit`：路径加 `- old_str` / `+ new_str`；`ApplyPatch`：补丁原文。
  - `Grep`：pattern、path、glob_pattern；`Glob`：patterns 加 folder；`LS`：目录；`WebSearch`：查询词；`FetchUrl`：网址。
  - `Task`：说明、`[subagent_type]` 加提示；`TodoWrite`：待办的文字。
  - 其他工具：每个字段一行 `key: value`。
- **图片**：和 Claude 一样是 Anthropic 格式的 `image` 块（`source.type` 为 `base64`，类型在 `source.media_type`）。用户贴的图在 `/message/content/<i>/source/data`，挂在这一行最后一条用户记录上；工具结果里的在 `/message/content/<i>/content/<j>/source/data`。
- **标题**：第一行的 `title`（用户起的或 Droid 生成的，Droid 自己显示的也是它）。它是占位的（空、`New Session`、`Generating title…`、`untitled`，前面可能还有 `[Fork] `）时，用第一条用户消息；只算 `visibility` 为空或 `both` 的，`!` 命令的输出不算。
- **恢复**：`cd '<cwd>' && droid --resume <id>`。子 agent 恢复父会话。
- **增量**：会话进行中文件只追加，按字节偏移接着解析；第一行被改写时整个文件重新解析（见上）。
- **当前会话**：Droid 在 `Execute` 工具运行的命令里设置 `FACTORY_SESSION_ID`（当前会话的 ID）。`DROID_PARENT_SESSION_ID` 只用在遥测上。
- **待核对**（拿到真实会话后）：
  - fork 复制的最后一行是不是一定带着 `forkedAtMessageId` 那个 `id`。如果那一行被过滤掉了，fork 自己的内容会全部被跳过。
  - 旁聊的 `parent` 写不写源会话的 ID。
  - `droid exec` 的会话是不是都有 `exec` 标签（标签写在设置里，按代码看建会话时就写了）。

## Kimi Code

规则是对照 Kimi Code 的源码（MoonshotAI/kimi-code @ 64ccf85，2.10.0）核对的，没有用真实会话文件核对过。测试样本在 `tests/fixtures/home/.kimi-code/`，内容全部虚构。

### 位置

- **会话目录**：`$KIMI_CODE_HOME` 或 `~/.kimi-code` 下的 `sessions/<项目>/<会话 id>/`。项目目录名形如 `wd_<目录名>_<12 位哈希>`，也可能是 `wm_<uuid>`。
- **会话目录里的文件**：
  - `state.json`：会话信息。
  - `agents/<agent id>/wire.jsonl`：每个 agent 一份日志。`main` 是主对话，`agent-0` 等是子 agent。
  - `agents/<agent id>/blobs/<sha256>`：超过 4KB 的图片等媒体，日志里只写 `blobref:` 引用。
  - 其余（`attachments/`、文件历史等）不读。
- **不读**：旧版 Python Kimi CLI 的 `~/.kimi`。Kimi Code 会把那些会话迁移过来，迁移后的会话照常解析（见下文"没有 `origin` 的消息"）。

### 会话 ID

- 主对话：会话目录名（`session_<uuid>`），和 `state.json` 的 `id` 一致。
- 子 agent：`<会话 id>/<agent id>`。agent id 只在会话内唯一，所以带上会话 id。

### state.json

- **版本**：当前是 version 2。旧文件的 `createdAt`、`updatedAt` 是 ISO 字符串，cwd 叫 `workDir`。
- **cwd**：取 `cwd`，没有时取 `workDir`。
- **时间**：`createdAt` 和 `updatedAt`（毫秒或 ISO 字符串），只用在主对话上，子 agent 用自己日志里的时间。fork 的 `updatedAt` 沿用来源会话的，早于 `createdAt`，这时不用它。
- **其他字段**：`archived` 记在附加信息里。
- **重写时机**：每轮对话后都会重写（`lastPrompt`、`updatedAt`），改标题、归档时也只改它。

### 会话种类

- `subagent`：`agents/` 下名字不是 `main` 的日志，父会话是所在的会话。
- `fork`：`state.json` 有 `forkedFrom`，父会话就是 `forkedFrom`。`/fork` 是这样；`createChild` 起的子会话也是这样，同时 `custom.parent_session_id` 记着同一个值。
- `main`：其余情况。

### 复制来的历史

- **整个会话 fork**：
  - 复制来源会话的日志，再在每个 agent 日志末尾加一行 `{"type":"forked",…}`。按轮次截取的 fork 会改写日志，最后同样是这一行。
  - 第一次解析 fork 会话时，先数日志里有几行 `forked`。最后一行 `forked` 之前的都是复制来的，不产生记录。fork 的 fork 里会有多行。
- **agent 级的 fork**（`agents.<id>.forkedFrom`）：子 agent 开始时，把另一个 agent 的上下文写成一串 `context.append_message`，都在第一条 `turn.prompt` 之前。这些行跳过。
- **从 Claude Code、Codex 导入的会话**（`custom.imported_from`）：
  - 导入的历史整个塞在一条没有 `origin` 的用户消息里（`<imported_conversation>…`），和原来源的会话重复，按"没有 `origin` 的消息"的规则跳过。
  - 导入后在 Kimi Code 里接着聊的部分照常记录。`imported_from` 记在附加信息里。

### 记录

日志每行是 `{type, …, time, agentId?}`，`time` 是毫秒，第一行是 `metadata`。按 `type` 分派：

- **`context.append_message`，`message.role` 为 `user`**：按 `message.origin.kind` 分：
  - `user`：用户的话。取 `text` part，带 `meta.source` 的不算（那是技能正文或 hook 加的内容）。图片记成 `[image]`。
  - `skill_activation`：`trigger` 为 `user-slash` 时记成 `/技能名 参数`。`model-tool`（模型自己调的技能）跳过。
  - `plugin_command`：记成 `/命令名 参数`。
  - `shell_command`：
    - `phase` 为 `input` 时记成 `! 命令`。原文是 `<bash-input>` 里做过 XML 转义的命令，这里还原。
    - `phase` 为 `output` 时是一条工具结果，工具名记作 `shell`，文字取 `<bash-stdout>` 和 `<bash-stderr>` 的内容。
  - `system_trigger` 且 `name` 为 `subagent`：子 agent 的任务。有些子 agent 类型会在开头加 `<git-context>…</git-context>`，去掉。其他 `system_trigger`（目标续跑、stop hook 等）跳过。
  - `injection`（system reminder、plan mode 等）、`compaction_summary`、`task`、`cron_job`、`cron_missed`、`hook_result`、`retry`：都是 Kimi Code 加的，跳过。
  - **没有 `origin` 的消息**：Kimi Code 自己发的，比如 `[hook failed] …` 和异步工具完成的通知，跳过。例外是从旧版 Kimi CLI 迁移来的会话（`custom.imported_from_kimi_cli` 为 true），那里所有消息都没有 `origin`，照常记录。
- **`context.append_message`，`role` 为 `tool`**：工具没开始执行就结束时（比如参数有误），结果走这里，记为工具结果。
- **`context.append_message`，`role` 为 `assistant`**：只出现在 fork 复制的上下文和迁移来的会话里。迁移来的会话里，记成助手记录和工具调用（`toolCalls[].function` 的 `name`、`arguments`）；其他会话里跳过。
- **`context.append_loop_event`**，按 `event.type` 分：
  - `content.part`：一个写完的内容块一行，不是流式片段。`part.type` 为 `text` 的是助手记录，`think` 跳过。
  - `tool.call`：工具调用，取 `name` 和 `args`（解析好的对象，解析失败时是原字符串）。
  - `tool.result`：工具结果，取 `result.output`，是字符串或 part 数组，图片记成 `[image]`。工具名按 `toolCallId` 找。
  - `step.begin`、`step.end` 跳过。
- **`turn.prompt`**：内容和随后的 `context.append_message` 重复，不产生记录，只用来判断 agent 级 fork 复制的部分在哪里结束。
- **`usage.record`**：`model` 记在附加信息里。
- **只影响上下文的行**：`context.undo`、`context.clear`、`context.apply_compaction` 只改变发给模型的内容。日志只追加，之前的记录仍然有效，都保留。压缩摘要（`summary`）不当作记录。
- **其余**：`llm.request`、`llm.tools_snapshot`、`config.update`、`permission.*`、`plan_mode.*`、`turn.ended`、`agent.*` 等跳过。其中 `llm.*` 和 `config.*` 按行首字节就跳过，`llm.request` 带着整个请求，是最大的行。
- **工具调用的文字**：工具名大体和 Claude Code 的一样（Bash、Read、Write、Edit、Grep、Glob、Agent 等），用同样的规则。文件类工具的参数叫 `path`，先换成 `file_path` 再套用。
- **时间**：取每行的 `time`。迁移来的会话里消息行没有时间，沿用前一个。
- **图片**：不进索引，也不支持读回。大图片在 `blobs/` 里，日志里只有 `blobref:` 引用。

### 标题

- **主对话**：看 `state.json` 的 `title` 和 `titleKind`：
  - `custom`（`/rename` 改的）或 `generated`（Kimi Code 生成的）：直接用。
  - `replaceable`（从提示词截出来的）：改用第一条用户消息，没有用户消息时才用它。
  - `New Session` 和空串算没有标题。
  - 旧文件按 Kimi Code 自己的规则换算：`isCustomTitle: true` 算 `custom`；没有 `title`、只有 `customTitle` 时用它，也算 `custom`。
- **fork**：标题是 `Fork: <来源标题>`，`titleKind` 沿用来源的。
- **子 agent**：用第一条用户消息，也就是它的任务。

### 恢复

- **命令**：`cd '<cwd>' && kimi --resume <会话 id>`，和 Kimi Code 自己打印的命令一样。
  - TUI 不恢复在别的目录创建的会话，所以要先进 cwd。
  - `--resume`（`-r`）是 `--session`（`-S`）的隐藏别名。
- 子 agent 恢复所在的会话。

### 增量

- **日志**：只追加（fork 时整个新写），按字节偏移接着解析。
- **`state.json`**：它的修改时间算进同一会话每份日志的修改时间里。只有它变了时（改名、归档），不解析新行，只更新会话信息。
- **fork 的跳过规则**：在第一次读到 `state.json` 时确定。Kimi Code 先写日志再写 `state.json`，所以这时 fork 会话的日志里已经有 `forked` 行。

### 当前会话

- Bash 工具给子进程设 `KIMI_CODE_SESSION_ID`（会话 id；在子 agent 里也是所在会话的 id）和 `KIMI_CODE_WORKSPACE_ID`。

## Goose

规则是对照 Goose 源码（block/goose 提交 1e8021b，版本 1.63.0，schema 版本 18）整理的，没有在真实的数据库上核对过。测试样本是 `tests/fixtures/home-db/.local/share/goose/sessions/sessions.db.sql`，内容全部虚构。

- **位置**：
  - 数据目录：`$GOOSE_PATH_ROOT/data`；否则 `$XDG_DATA_HOME/goose`；否则 `~/.local/share/goose`。两个环境变量都只在是绝对路径时才算数。macOS 也用这个位置（Goose 用 etcetera 的 XDG 规则，不用 `~/Library`）。
  - 读 `<数据目录>/sessions/sessions.db`，SQLite，WAL 模式。1.10 以前的 `sessions/*.jsonl` 已经由 Goose 自己导入数据库，不读。
  - 打开方式：没有 `-wal` 文件时，说明没有进程开着它，也没有没合并的提交，用 `immutable` 打开，目录里什么都不留；有 `-wal` 时只读打开，能看到 WAL 里已提交的数据。都不做 checkpoint。
- **会话**：`sessions` 表一行一个会话，id 形如 `20260305_1`（UTC 日期加当天的序号）。cwd 取 `working_dir`。
  - 旧库缺的列（`name`、`session_type`、`parent_session_id`、`archived_at` 等是后来的迁移加的）当作空值。
  - `created_at`、`updated_at` 一般是 `CURRENT_TIMESTAMP` 写的 `YYYY-MM-DD HH:MM:SS`（UTC），导入的会话也可能是 RFC 3339。
  - **种类**（`session_type`）：
    - `sub_agent`，或者 `parent_session_id` 非空：`subagent`（summon 扩展派出的子 agent），父会话取 `parent_session_id`。
    - `scheduled`：`exec`。定时任务自动跑的，没人在场，和 `codex exec` 一样默认不列出（Goose 自己的会话列表会列出它们）。
    - `hidden`：不索引。这是 Goose 内部用的会话：检查扩展、`--no-session` 运行、给工具调用起标签等。
    - 其余（`user`、`terminal`、`acp`、`gateway`）：`main`。
  - `archived_at` 非空的照常列出，记一个 `archived`。
- **记录**：
  - `messages` 表，按 `created_timestamp, id` 读。`created_timestamp` 是秒。
  - `content_json` 是内容块数组，块的 `type` 是驼峰写法。
  - `metadata_json` 里 `userVisible` 为 false 的消息跳过，没有这一项算可见（和 Goose 一样）。注入的轮次上下文这类只给模型看的消息都是这样。
  - 压缩摘要（`metadata_json` 里 `compactionSummary` 为 true，`userVisible` 同时为 false）：文字作为一条 `summary` 记录。被压缩掉的原消息仍然可见，照常索引。
  - 用户消息：
    - 所有 `text` 块合成一条用户记录，`image` 块（`data` 是 base64，`mimeType`）是它的图片。
    - 每个 `toolResponse` 块是一条工具结果（Goose 把工具结果放在用户消息里），工具名取同一会话里 id 相同的 `toolRequest`。
    - `toolResult.status` 为 `success`：取 `value.content`（旧库里 `value` 本身就是这个数组）里的 `text` 块和 `resource.text`，用换行连起来；`annotations.audience` 里没有 `user` 的块跳过（和 Goose 命令行显示的一致），除非每个块都是这样。`isError` 为 true 时加前缀 `Error: `。数组里的 `image` 块是结果的图片。
    - `status` 为 `error`：`Error: <error>`。
  - 助手消息：所有 `text` 块合成一条助手记录；每个 `toolRequest`（`toolCall.status` 为 `success`）是一条工具调用，工具名是 `toolCall.value.name`（带扩展前缀，如 `developer__shell`），参数有 `command` 时取命令，否则每个参数一行 `键: 值`。
  - `thinking`、`redactedThinking`、`systemNotification`、`toolConfirmationRequest`、`actionRequired`、`document`、`error` 块跳过。
  - **记录的位置**：`messages.id`（自增主键，不会复用）加这条消息里的序号。读回时只查这一行，并核对它属于这个会话。图片可以读回。
- **标题**：
  - 用户起的名字优先：`user_set_name` 为真时的 `name`（来自 `--name` 或 ACP 客户端），和占位名相同也用。
  - 否则 `name` 不是占位名时用它，这是 Goose 生成的名字。占位名：空、`CLI Session`、`New Chat`、`ACP Session`、`Goose Term Session`、`Delegated task`。
  - 否则用 `description`（旧版把名字放在这里），同样排除占位名。
  - 都没有时取第一条用户消息。
- **恢复**：`cd '<working_dir>' && goose session -r --session-id <id>`。在别的目录恢复时 Goose 会先问要不要换目录，所以先 `cd`。子 agent 恢复它的父会话。
- **增量**：
  - 先比较数据库文件和 `-wal` 文件的大小与修改时间，和 OpenCode 一样。
  - 有变化时，每个会话算一个签名：会话行的各列，加上它的消息条数、最大 `id`，以及 `content_json`、`metadata_json` 的总字节数。字节数用 `octet_length()` 算，只读记录头，不读溢出页，和数条数差不多快。
  - 消息会被原地修改：切换可见性改 `metadata_json`，补工具元数据改 `content_json`，编辑和截断会删行。改动前后字节数恰好相同时察觉不到（很少见），要等这个会话下次有别的变化。
  - 签名变了的会话整个重读；数据库里没有了的会话，或者变成 `hidden` 的，删除。
- **当前会话**：Goose 的 shell 工具给子进程设 `AGENT_SESSION_ID=<会话 id>`，同时设 `AGENT=goose`；`goose term` 生成的 shell 脚本也设 `AGENT_SESSION_ID`。这个变量名不是 Goose 专用的，要配合 `AGENT=goose` 判断。

## Crush

规则是对照 Crush 源码（charmbracelet/crush 提交 379d2e5）整理的，没有在真实的数据库上核对过。测试样本是 `tests/fixtures/home-db/work/garden/.crush/crush.db.sql` 和 `tests/fixtures/home/.local/share/crush/projects.json`（里面的 `$HOME` 在测试里换成临时目录），内容全部虚构。

- **位置**：
  - 每个项目一个数据库：`<数据目录>/crush.db`，SQLite，WAL 模式。数据目录默认是项目里的 `.crush`：从当前目录往上找最近的 `.crush`（到项目边界为止），找不到就在当前目录建。也可以用 `-D`/`--data-dir`、`CRUSH_DATA_DIR` 或配置里的 `options.data_directory` 放到别处，几个项目可以共用一个。
  - 项目登记在 `projects.json` 里，它在 `$CRUSH_GLOBAL_DATA`，否则 `$XDG_DATA_HOME/crush`，否则 `~/.local/share/crush`（macOS 也是）。格式是 `{"projects":[{"path","data_dir","last_accessed"}]}`，Crush 每次启动都登记一次，最近用过的在前，`data_dir` 是绝对路径。
  - 只读登记表里列出的数据目录下的 `crush.db`，同一个数据目录只读一次。
  - 打开方式和 Goose 一样：没有 `-wal` 文件时用 `immutable` 打开，目录里什么都不留；有 `-wal` 时只读打开。都不做 checkpoint。
- **会话的 cwd**：会话本身不记目录。数据目录叫 `.crush` 时取它的上一级，除非登记表里用这个数据目录的项目都不是这一级；否则取登记表里用这个数据目录、最近用过的那个项目的 `path`；都没有就不知道 cwd。
- **会话**：`sessions` 表一行一个会话，时间是秒。
  - `parent_session_id` 非空的是 `subagent`：agent 工具派出的子会话，id 是 `<助手消息 id>$$<工具调用 id>`。其余是 `main`，`crush run` 的会话和交互的分不出来。
  - id 以 `title-` 开头且有父会话的跳过，这是旧版生成标题用的会话。
- **记录**：
  - `messages` 表，按 `created_at, rowid` 读，`created_at` 是秒。`parts` 是 `[{"type": …, "data": {…}}]`。
  - `text`：`data.text` 是写下的文字。`hidden` 为 true 的是 Crush 自己生成的继续提示，跳过；`context`（只给模型看的说明）不读。用户消息里的文字合成一条用户记录，助手消息里的合成一条助手记录。
  - 用户消息的 `binary`（`MIMEType` 是 `image/*`，`Data` 是 base64）和 `image_url`（`data:` URL）是这条用户记录的图片。
  - `tool_call`（助手消息）：工具调用，工具名取 `name`。`input` 是 JSON 字符串：有 `command` 时取命令，有 `description` 时前面加一行 `# <说明>`；否则每个字段一行 `键: 值`。时间用 `started_at_ms`。
  - `tool_result`（`tool` 角色的消息）：工具结果，`is_error` 时加前缀 `Error: `；`mime_type` 是图片时，`data` 是结果的图片。时间用 `finished_at_ms`。
  - `shell_command`（用户用 `!` 跑的命令，放在用户消息里）：一条工具结果，工具名记作 `bash`，文字是 `$ <命令>` 加输出，退出码不是 0 时注明。
  - `sub_agent_report`（后台子 agent 或后台任务的回报）：一条工具结果，工具名记作 `sub_agent_report`，文字是 `label` 加输出，`failed` 时加前缀 `Error: `。
  - `is_summary_message` 为 1 的消息（压缩时写的摘要，是一条助手消息）：文字作为一条 `summary` 记录。被压缩的原消息还在，照常索引。
  - `reasoning`、`finish` 和 `system` 角色的消息跳过。
  - **记录的位置**：消息的 `rowid` 加这条消息里的序号。`messages` 的主键是文本 uuid，表有隐含的 `rowid`；Crush 不做 VACUUM，`rowid` 不会变。读回时只查这一行，并核对它属于这个会话。图片可以读回。
- **标题**：用 `sessions.title`。占位标题（空、`New Session`、`Untitled Session`、`non-interactive`、`New Agent Session`、`Generate a title`）改用第一条用户消息。
- **恢复**：`cd '<项目目录>' && crush -s <id>`；数据目录不是 `<项目目录>/.crush` 时加 `-D '<数据目录>'`，不知道项目目录时只用 `-D`。子会话不能继续，恢复它的父会话。
- **增量**：
  - 先比较数据库文件和 `-wal` 文件的大小与修改时间，和 OpenCode 一样。
  - 有变化时，每个会话算一个签名：会话行（标题、父会话、时间、消息数、token、费用、摘要消息 id），推断出的 cwd，加上消息条数、最大 `rowid` 和 `parts` 的总字节数。字节数用 `octet_length()` 算，只读记录头，不读溢出页。
  - 助手消息在生成过程中被反复原地改写（大约 33ms 一次），一步结束时会话行又先于最后一次消息写入保存，所以只看会话行不够，要算 `parts` 的字节数。改写前后字节数恰好相同时察觉不到（很少见）。
  - 签名变了的会话整个重读；数据库里没有了的会话删除。
  - 只有 `projects.json` 变了不会触发重读，cwd 要等这个数据库下次变化才更新。只影响共用或自定义数据目录的情况。
- **当前会话**：Crush 给 bash 工具的子进程只设 `CRUSH=1`、`AGENT=crush`、`AI_AGENT=crush`，不传会话 id。`CRUSH_SESSION_ID` 只传给自定义工具（插件）和 hooks。

## Kilo Code

Kilo Code 7.x 是 OpenCode 的分支，会话表（`session`、`message`、`part`）和 OpenCode 的一样，直接用 OpenCode 的解析器，规则见上面 OpenCode 一节。对照 Kilo-Org/kilocode 提交 ab82cc1 的源码核对过表结构和占位标题，没有用真实数据库核对过。测试样本是 `tests/fixtures/home-db/.local/share/kilo/kilo.db.sql`，内容全部虚构。

- **位置**：`$XDG_DATA_HOME/kilo`，没设时 `~/.local/share/kilo`（macOS 也是）。数据库是 `kilo.db`，测试版渠道是 `kilo-<渠道>.db`，更早的版本叫 `opencode-<渠道>.db`。`KILO_DB` 指定数据库时只读它（相对路径相对于这个目录）。
- **占位标题**：和 OpenCode 一样是 `New session - <时间>`、`Child session - <时间>`，这时用第一条用户消息。
- **恢复**：`cd '<cwd>' && kilo --session <id>`。
- 6.x 及更早的 Kilo 是 Cline 的分支，任务放在 VS Code 的扩展目录里；7.x 第一次启动时把它们导入 `kilo.db`，所以不单独读。

## Cline

Cline 有两种存储。新的会话存储由 Cline SDK 管理，命令行（npm `cline` 3.x）和 VS Code 扩展（4.x）共用。旧版扩展和旧版独立命令行每个任务一个文件夹。下面的规则对照源码核对：cline/cline 提交 271201e（VS Code 扩展 `saoudrizwan.claude-dev` 4.1.28，npm `cline` 3.0.76），任务文件夹的写法另外对照了 v3.89.2。没有用真实会话文件核对过。

- **位置**：
  - 会话存储：`$CLINE_SESSION_DATA_DIR`，没有时用 `<数据目录>/sessions`。数据目录是 `$CLINE_DATA_DIR`，没有时用 `$CLINE_DIR/data`；`CLINE_DIR` 默认 `~/.cline`。三个变量的值都去掉首尾空白。命令行的 `--config` 之类的参数改了目录的，找不到。
  - 每个会话一个文件夹 `<会话 id>/`：清单 `<id>.json`（标题、cwd、模型），对话 `<id>.messages.json`，压缩状态 `<id>.compaction.json`（不读）。子 agent 和团队任务的对话也写在根会话的文件夹里：`<子 id>.messages.json`，它们没有自己的清单。`<数据目录>/db/sessions.db` 是 Cline 自己的会话列表，不读。
  - 任务文件夹：`tasks/<任务 id>/api_conversation_history.json`（Anthropic 消息数组），旁边的 `ui_messages.json`、`context_history.json`、`task_metadata.json` 不读，任务列表 `state/taskHistory.json` 也不读。所在位置：
    - VS Code 一族编辑器的 globalStorage：macOS 是 `~/Library/Application Support/<编辑器>/User/globalStorage/saoudrizwan.claude-dev/`，Linux 是 `~/.config/<编辑器>/User/globalStorage/saoudrizwan.claude-dev/`。编辑器查 `Code`、`Code - Insiders`、`VSCodium`、`Cursor`、`Windsurf`。
    - 数据目录（旧版独立命令行）：`<数据目录>/tasks/`。
- **任务文件夹迁入会话存储**：新版打开旧任务时把它转成会话存储里的会话，id 不变，旧文件夹留着。Cline 自己的列表里，同一个 id 只显示会话存储那一份。sessift 也一样：发现文件时，会话存储里有同名文件夹的任务文件夹不读。
  - 代价：迁移时套用了旧版的上下文截断（`conversationHistoryDeletedRange`），长会话中间被截掉的消息不在会话存储里，所以也搜不到。旧文件夹里有完整的历史，但两份都读会重复。
- **会话 ID**：
  - 会话存储：文件名去掉 `.messages.json`。根会话是 `${Date.now()}_${nanoid(5)}`，和文件夹同名；子 agent 是 `<根 id>__<agent id>`，团队任务是 `<根 id>__teamtask__<agent id>__<6 位 nanoid>`。
  - 任务文件夹：文件夹名，是创建时的毫秒时间戳，所以也拿来当开始时间。
- **会话种类**：
  - `subagent`：会话存储里文件名和文件夹名不同的（子 agent、团队任务）。父会话取对话文件的 `origin.parentThreadId`，没有时用文件夹名。cwd 取根会话清单里的。
  - `fork`：清单的 `metadata.fork.forkedFromSessionId` 非空，父会话就是它。
  - `main`：其余情况，包括所有任务文件夹。
- **会话存储的清单** `<id>.json`：
  - cwd 取 `cwd`，没有时取 `workspace_root`。
  - 开始时间取 `started_at`。`provider`、`model`、`source`（`cli`、`vscode` 等）记在会话的附加信息里。
  - 标题取 `metadata.title`。
- **会话存储的对话** `<id>.messages.json`：`{version, updated_at, agent, sessionId, origin, messages}`，`updated_at` 算作最后活跃时间。`messages` 里每条是 `{id, role, content, ts, metadata, modelInfo, metrics}`，`content` 是字符串或块的数组。
  - `metadata.displayOnly` 为真，或 `metadata.displayRole` 是 `status`、`error` 的，是只给界面看的提示（比如接口报错），跳过。
  - `metadata.kind` 为 `compaction_summary` 的是压缩时写的摘要（正文是 `Context summary:\n\n<摘要>`，摘要也在 `metadata.summary`），记成 `summary`。压缩会删掉被概括的消息，这是它们留下的唯一痕迹。
  - 用户消息：
    - `text` 块按 Cline 界面上的显示规则处理：去掉 `<user_input mode="…">` 标签只留里面的文字，去掉 `<mode_notice>…</mode_notice>`、`<skill-root>…</skill-root>`；整条是 `<user_command slash="x">…</user_command>` 的显示成 `/x …`。
    - Cline 自己加的用户消息跳过：以 `[TASK RESUMPTION]` 或 `<hook_context` 开头的，切换到执行模式时的 `The user approved switching to act mode. Continue with the approved plan now.`，迁移时追加的 `Warning: this is a legacy conversation…`。
    - 同一条消息的 `text` 块合成一条用户记录，`image` 块挂在上面。`file` 块是 `@文件` 带上的文件内容，跳过。
    - `tool_result` 块：工具结果。工具名取块里的 `name`，没有时按 `tool_use_id` 找。内容是字符串或数组；字符串常常是 JSON，形如 `[{"query": …, "result": …}]` 的显示成每项的 query 和 result 各一行。
  - 助手消息：`text` 块是助手记录；`tool_use` 块是工具调用；`thinking`、`redacted_thinking` 跳过。
  - 迁移来的会话：`Warning: this is a legacy conversation…` 那条消息之前的消息来自任务文件夹，按任务文件夹的规则解析。
- **fork 和导入**：开头是复制来的整段历史（fork 复制原会话，导入复制 Claude Code、Codex、OpenCode 的会话，这些 sessift 本来就会索引）。复制的消息保留原来的 `ts`，所以 `ts` 不晚于 `metadata.fork.forkedAt` 或 `metadata.importedFrom.importedAt` 的消息跳过。只复制、没有新消息的会话因此不列出。导入来源的工具名记在附加信息 `imported_from` 里。没有 `ts` 的复制消息分不出来，会重复。
- **任务文件夹的消息**（Roo Code 的任务文件夹同样处理，差别见 Roo Code 一节）：
  - 用户消息里，用户写的话都在几个元素里，开始标签在行首：`<task>`（任务）、`<feedback>`（对结果的意见、批准或拒绝时附的话）、`<answer>`（回答 `ask_followup_question`）、`<user_message>`（任务中断后补的话）。每个元素的内容是一条用户记录。元素外面的文字都是 Cline 写的（`<environment_details>`、`[ERROR]`、`[NOTE]`、`[TASK RESUMPTION]` 等），跳过。
  - 工具结果有三种写法：
    - 原生工具调用：`tool_result` 块，内容开头是 `[<工具> for '<参数>'] Result:`。
    - XML 工具调用：没有 `tool_result` 块，一个文字块写 `[<工具> for '<参数>'] Result:\n<结果>`。
    - 更早的版本：`[<工具> for '<参数>'] Result:` 单独一个文字块，结果是后面的块，直到下一个结果。
    - 工具名取方括号里的第一个词（原生调用优先按 `tool_use_id` 找）。结果里的 `<feedback>`、`<answer>`、`<user_message>` 拿出来，作为结果后面的用户记录。剩下的去掉 `<environment_details>`、`<file_content>`、`<hook_context>`、`<explicit_instructions>`、`<system-reminder>`、`<mode_notice>` 等元素，非空时是工具结果。
  - 图片：工具结果里的图片挂在从结果里拿出来的用户记录上，没有时挂在结果上；其他图片挂在这条消息的第一条用户记录上（比如 `<task>` 后面贴的截图）。
  - 助手消息：`text` 块去掉 `<thinking>…</thinking>` 后是助手记录。XML 工具调用（`<read_file><path>…</path></read_file>` 这样的）留在助手记录的文字里，不拆成工具调用；`tool_use` 块是工具调用。
  - cwd：用户消息里的 `# Current Working Directory (<路径>) Files`。多个工作区时这里写的是 `Primary: <名字>`，不是路径，不用。
  - 时间：消息的 `ts`（新一点的版本才有），没有时沿用前一条的；第一条之前用任务 id。
- **工具调用的文字**：
  - 会话存储的工具：`run_commands` 每条命令一行；`read_files` 每个文件一行（路径加行号范围）；`editor` 路径加 `- old_text` / `+ new_text`；`apply_patch` 取补丁；`search_codebase` 每个查询一行；`fetch_web_content` 每个网址和提示；`ask_question` 问题加选项；`skills` 技能名加参数；`spawn_agent` 取任务；`submit_and_exit` 取摘要。
  - 任务文件夹的工具：`execute_command` 取命令；`read_file`、`list_files` 取路径；`write_to_file` 路径加内容；`replace_in_file` 路径加 diff；`search_files` 路径、正则、文件模式；`ask_followup_question` 问题加选项；`attempt_completion` 取结果；`plan_mode_respond` 取回复；`new_task` 取内容；`use_mcp_tool` 是 `服务名/工具名` 加参数。
  - 其他工具：每个字段一行 `key: value`。
- **标题**：会话存储用清单的 `metadata.title`（Cline 用第一句话生成，用户可以改名，fork 后面带 ` (fork)`），没有时取第一条用户记录。任务文件夹取 `<task>` 的内容（和 `taskHistory.json` 里的 `task` 一样）。
- **记录的位置**：消息在数组里的序号 + 消息内的序号。行长字段存的是这条消息 `role` 和 `content` 的指纹（FNV-1a），读回时消息变了就当作找不到，而不是读出别的内容。
- **图片位置**：

  | 来源 | 记录 | 位置 |
  |---|---|---|
  | Cline 会话存储 | 用户贴的图、工具输出 | 相对于消息：`/content/<i>/data`、`/content/<i>/content/<j>/data`，类型在 `mediaType` |
  | Cline 任务文件夹 | 用户贴的图、工具输出 | 相对于消息：`/content/<i>/source/data`、`/content/<i>/content/<j>/source/data`（`source.type` 为 `base64`），类型在 `source.media_type` |

- **恢复**：
  - 会话存储：`cd '<cwd>' && cline --id <id>`。`cline --id` 在当前目录（或 `--cwd`）启动，不会回到会话的目录，所以先 `cd`。子 agent 和团队任务不能单独恢复，恢复根会话（文件夹名）。
  - 任务文件夹：没有恢复命令（只能在编辑器里打开）。选中时和其他没有恢复命令的会话一样，给出 `sessift read <id> -m <机器> --path <文件>`。
- **当前会话**：Cline 没有把会话 id 交给它运行的命令。VS Code 扩展的终端只设了 `CLINE_ACTIVE=true`；SDK 执行命令时用的是 `process.env` 加配置里的变量；命令行只在恢复会话时给 hook 设 `CLINE_HOOK_AGENT_RESUME=1`。所以 sessift 在 Cline 里运行时排除不了当前会话。
- **增量**：两种文件都是整个重写的 JSON（会话存储用不换文件的 `writeFileSync`），文件一变就整个重新解析，记录全部替换。会话存储判断变化时，把同一文件夹里根会话清单的修改时间也算上：改名只改清单，这时根会话和它的子 agent 都会重新解析。

## Roo Code

Roo Code 是 Cline 的分支，只有 VS Code 扩展（`RooVeterinaryInc.roo-cline`）。每个任务一个文件夹，格式和 Cline 旧版的任务文件夹基本一样，解析代码共用（见 Cline 一节的"任务文件夹的消息"）。下面的规则对照源码核对：RooCodeInc/Roo-Code 提交 b867ec9（扩展 3.53.0）。没有用真实会话文件核对过。

- **位置**：VS Code 一族编辑器的 globalStorage 下的 `rooveterinaryinc.roo-cline/tasks/<任务 id>/`。macOS 是 `~/Library/Application Support/<编辑器>/User/globalStorage/`，Linux 是 `~/.config/<编辑器>/User/globalStorage/`，编辑器查 `Code`、`Code - Insiders`、`VSCodium`、`Cursor`、`Windsurf`。
  - 用户在设置里改了存储位置（`customStoragePath`）的，找不到。
  - 读 `api_conversation_history.json`（Anthropic 消息数组），没有时读旧名字 `claude_messages.json`（Roo 自己也是这样回退的）。
  - 旁边的 `history_item.json` 只取元数据。`ui_messages.json`、`task_metadata.json` 不读，`tasks/_index.json` 是 Roo 自己的任务列表缓存，也不读。
- **会话 ID**：文件夹名（UUID）。
- **`history_item.json`**（Roo 的 `HistoryItem`）：
  - 标题取 `task`（任务的第一句话）。
  - cwd 取 `workspace`；没有时取第一条用户消息里的 `# Current Workspace Directory (<路径>) Files`（Cline 写的是 `Current Working Directory`）。
  - `ts` 是最后活跃时间；`mode`（`code`、`architect` 等）记在会话的附加信息里。
  - 文件不在时照样解析，只是标题取第一条用户记录，种类当 `main`。
- **会话种类**：
  - `subagent`：`parentTaskId` 非空（`new_task` 开的子任务），父会话就是它。
  - `main`：其余情况。
- **消息**：按 Cline 任务文件夹的规则，另外：
  - 用户的话包在 `<user_message>…</user_message>` 里：任务开头、恢复时补的话、`ask_followup_question` 的回答、对 `attempt_completion` 的意见（后两个在工具结果里）。更早的版本任务开头用 `<task>`。
  - 批准或拒绝工具时附的话，Roo 写成工具结果开头的一个 JSON：`{"status":"approved","feedback":"…"}`（拒绝是 `denied`，出错太多时的指导是 `guidance`）。有 `feedback` 的，拿出来作为结果后面的用户记录，剩下的是结果；没有 `feedback` 的（`{"status":"denied","message":"The user denied this operation."}`）原样留在结果里。
  - 推理不当作记录：`type` 为 `reasoning` 的整条消息（OpenAI 的加密推理）和 `content` 里 `type` 为 `reasoning` 的块都跳过。
  - 压缩上下文（condense）不删消息：被概括的消息加上 `condenseParent` 留在文件里，照常索引。摘要是一条 `isSummary: true` 的用户消息，第一个文字块是 `## Conversation Summary\n<摘要>`，后面是 `<system-reminder>`、`<environment_details>`。去掉标题和这些元素后记成 `summary`。
  - 滑动窗口截断同样不删消息，只插一条 `isTruncationMarker: true` 的标记（`[Sliding window truncation: …]`），跳过。
  - 工具基本是原生调用（`tool_use`、`tool_result` 块）；早期版本是 XML 调用，结果写成 `[<工具> for '<参数>'] Result:` 文字块。
  - 时间：每条消息都有 `ts`。
- **工具调用的文字**：和 Cline 任务文件夹相同（`execute_command`、`read_file`、`write_to_file`、`apply_diff`、`ask_followup_question`、`attempt_completion`、`new_task`、`use_mcp_tool` 等），其他工具每个字段一行 `key: value`。
- **图片位置**：和 Cline 任务文件夹相同，相对于消息：`/content/<i>/source/data`、`/content/<i>/content/<j>/source/data`。
- **恢复**：没有恢复命令，Roo Code 只能在编辑器里打开任务。选中时给出 `sessift read <id> -m <机器> --path <文件>`。
- **当前会话**：Roo 没有把任务 id 交给它运行的命令（源码里相关的环境变量只有 `ROO_CLI_RUNTIME`，是 Roo 自己读的开关），排除不了当前会话。
- **增量**：两个文件都用"先写临时文件再改名"整个重写，文件一变就整个重新解析，记录全部替换。判断变化时把 `history_item.json` 的修改时间也算上，只有它变了（改名、状态变化）也重新解析。

## DeepSeek Harness（dsh）

DeepSeek 的开源 agent 框架，主界面是网页（`dsh web`），也有桌面 App 和 `dsh headless`。规则对照源码核对：deepseek-ai/deepseek-harness 提交 c66d095（2026-12-29，开发者预览），会话格式第 4 代。仓库 `snapshots/` 里的会话快照用来核对过事件的样子；2026-12-30 又用一台机器上约 600 个真实会话（第 0、3、4 代都有）核对过，下面的 ticket、定时提示和转发消息的前缀是那时发现的。

- **位置**：`$DSH_HOME/sessions`，默认 `~/.dsh/sessions`（随附的组合包都把会话写在这里；用户自己的配置改了 `root` 的找不到）。
  - 每个会话一个目录：`<项目>/<会话目录>/`。项目目录是 cwd 把 `/` 换成 `-`、两头加 `--`（`--Users-alice-work-shop-api--`），没有 cwd 的在 `_no-cwd/`。会话目录是会话 id，`A-Z a-z 0-9 . _ -` 以外的字符写成 `~XXXX`（UTF-16 码元）。id 有 `session-<UUID>`、`ticket-<9 位>`、`import-<UUID>`，早期的是不带前缀的 UUID。
  - 目录里每一代格式一个文件：`session.jsonl.zstd`（第 0 代）、`session.v1.jsonl.zstd`、`session.v2…`，不压缩时没有 `.zstd`。dsh 只读编号最大的那个，旧的是升级时留下的，不读。
  - 名字里有 `~deleting-` 的目录是删到一半的会话，跳过。`session.lock` 不读。
- **压缩**：默认压缩。文件由多个 zstd 帧接成：第一帧只有头一行，之后每次追加一帧，每帧以换行结尾。崩溃可能留下写了一半的最后一帧，解析到那里为止。
- **头一行**：`{"type":"session","version":4,"id":…,"createdAt":<毫秒>,"cwd":…,"parentSession":…,"isSeeded":…,"origin":…,"agentPreset":…}`。
  - 会话 ID 取 `id`（`session-<UUID>`），没有头时取目录名。
  - `origin`：`subagent` 是子 agent，种类 `subagent`；`side`（旁支对话）和 `rewind`（回退后接着聊）种类是 `fork`；没有 `origin` 但 `isSeeded` 为真的（从某一处分出去的会话）也是 `fork`；其余 `main`。父会话取 `parentSession`。
- **继承的历史**：`isSeeded` 为真的会话，开头是从父会话复制来的事件，到最后一个 `{"type":"session/end-seed","data":{"inherited":true}}` 为止（分出去的会话再分，前面还会有祖先的标记，所以要找最后一个）。开始解析前先读一遍文件找到这个标记的 `seq`，`seq` 不超过它的事件都跳过。标记还没写出来时，读到的全算继承的。
- **事件**：头之后每行一个事件，`{"type":…,"seq":…,"time":<毫秒>,"data":{…}}`，时间取 `time`。
  - `user/message`：`data` 是消息，`source.kind` 区分来源。`user` 是人说的话，`schedule` 是定时任务按时发出的提示（人事先写好的），都记成用户记录。`agent-message` 是别的 agent 发来的（`form` 是 `relay` 时带 `senderSessionId`，发消息的会话），子 agent 的任务就是这样到的，只在子 agent 的会话里记成用户记录；开头单独一块、以冒号结尾的一行说明谁发的（`Agent lead sent a message: `、`Bot message from @name (…):`），去掉。其余（`runtime-context`、`skill-catalog`、`time-context`、`subagent-settled`、`goal` 等）是 dsh 加的上下文，跳过。
  - **ticket**：第一条提示是别的会话转来的 `agent-message`（带 `senderSessionId`）的会话，是 agent 派出去的任务，头里却和普通会话一样（没有 `origin`，`delegationDepth` 是 0）。这种会话的种类改成 `subagent`，父会话取 `senderSessionId`，转来的消息记成用户记录。真实数据里 `ticket-…` 目录都是这样，占了一半会话，不改的话会挤满会话列表。
  - `assistant/message`：`data.message.content` 里的 `text` 块合起来是助手记录，每个 `tool-call` 块（`id`、`name`、`arguments` 是 JSON 字符串）一条工具调用。`reasoning` 块跳过。模型名在 `message.source.model`。
  - `tool/result`：`data.message.content` 的文字块，`toolCallId` 对上前面的调用取工具名。
  - `compaction/summary`：`data.summary` 的文字块记成 `summary`。
  - `tool/call` 和助手消息里的 `tool-call` 块重复，跳过。`agent/inbox/spliced` 是排队中的用户消息，正式进入对话时另有 `user/message`，跳过。`system/message`、`request/*` 是系统提示和请求参数，最大的几种行，不解析 JSON 就跳过。
- **工具调用的文字**：`bash`、`pwsh`、`read`、`write`、`edit`、`glob`、`grep`、`web_fetch`、`todo_write` 的参数和 Claude Code 的同名工具一样，按 Claude 的规则显示；`apply_patch` 显示补丁，`web_search` 每个查询一行，`subagent*` 显示说明和提示词，其他工具每个字段一行 `key: value`。
- **标题**：`session/title` 事件，后写的算数（dsh 先用第一句话截断的，模型起好名字后再写一条）。继承来的标题事件随继承的历史一起跳过，旁支对话自己会写 `Side conversation` 或用户起的名字。没有标题事件时取第一条用户记录。
- **恢复**：没有恢复命令。网页没有直达某个会话的地址；`dsh headless --session-id <id> "<任务>"` 能接着跑，但必须带一个新任务。选中时给出 `sessift read`。
- **当前会话**：dsh 运行命令时设 `DSH_SESSION_ID`。
- **增量**：不压缩的日志按字节偏移接着解析。压缩的日志一变就整个重新解析（追加的帧要从头解压才能接上）。
- **旧格式**：第 0 代的助手消息先分块写增量（`assistant/chunk`、`reasoning-chunks`、`tool-call-chunks`），每一步结束再写一条完整的 `assistant/message`，形状和第 4 代相同，照常读，分块跳过；中途崩溃、没写完整消息的那一步读不到回答。第 3 代和第 4 代的事件一样。dsh 打开旧会话时会升级成新的一代。

## Oh My Pi（omp）

作者的机器上没有 omp 的数据，暂不支持。memex 索引里曾经有的 omp 会话，原文件已经不在了。
