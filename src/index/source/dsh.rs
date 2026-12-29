//! DeepSeek Harness (`dsh`, data in `~/.dsh`). Every session is a directory
//! `sessions/<project>/<session id>/` holding its log, one file per format generation:
//! `session.jsonl.zstd`, then `session.v1.jsonl.zstd`, `session.v2…` (`.jsonl` without
//! compression). Only the highest generation is current. Format notes: docs/formats.md.
//!
//! The first line is the session header; every later line is one event with its `seq` and
//! `time`. A compressed log is a run of zstd frames, one per append, each ending with a
//! newline; a crash can leave the last frame torn (see [`super::parse_jsonl`]).

use std::io::BufRead;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Item, JsonlFormat, Meta, Role, plain, str_at, text_blocks, time_ms};

pub struct Dsh;

/// Tool-call ids kept to name results; results follow their calls closely.
const TOOL_NAMES_KEPT: usize = 256;

#[derive(Default, Serialize, Deserialize)]
pub struct State {
    /// The header has been read and the rules below are settled.
    #[serde(default)]
    checked: bool,
    /// Events up to this `seq` were copied from the parent session (a fork, side chat or
    /// rewind): its history up to the last `session/end-seed` marker tagged `inherited`.
    #[serde(default)]
    inherited_to: Option<u64>,
    /// The header says the session was seeded, but no tagged marker has been written yet:
    /// everything so far is inherited.
    #[serde(default)]
    seed_pending: bool,
    /// Drop messages from other agents: in a conversation they are notices, while a
    /// subagent's task arrives as one.
    #[serde(default)]
    drop_agent_messages: bool,
    /// A prompt has come: what the person typed, a scheduled one, or another agent's.
    #[serde(default)]
    prompted: bool,
    /// The first prompt was relayed from another session: an agent started this one (a
    /// ticket), which its header does not say.
    #[serde(default)]
    relayed: bool,
    /// A title from a `session/title` event (latest wins), else the first prompt.
    #[serde(default)]
    titled: bool,
    #[serde(default)]
    tools: Vec<(String, String)>,
}

/// The DeepSeek Harness home: `$DSH_HOME` or `~/.dsh`.
pub fn default_home(home: &Path) -> PathBuf {
    std::env::var_os("DSH_HOME")
        .filter(|v| !v.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".dsh"))
}

/// `<home>/sessions/<project>/<session id>/`, the highest generation of each session's log.
/// Directories being deleted (renamed with `~deleting-`) are skipped.
pub fn discover(dsh_home: &Path, out: &mut Vec<PathBuf>) {
    let dirs = |path: &Path| -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(path) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter(|e| super::entry_type(e).is_some_and(|t| t.is_dir()))
            .filter(|e| !e.file_name().to_string_lossy().contains("~deleting-"))
            .map(|e| e.path())
            .collect()
    };
    for project in dirs(&dsh_home.join("sessions")) {
        for session in dirs(&project) {
            if let Some(log) = current_log(&session) {
                out.push(log);
            }
        }
    }
}

/// The log of the highest format generation in a session directory.
fn current_log(session: &Path) -> Option<PathBuf> {
    let mut best: Option<(u32, PathBuf)> = None;
    for entry in std::fs::read_dir(session).ok()?.flatten() {
        let name = entry.file_name();
        let Some(version) = generation(&name.to_string_lossy()) else {
            continue;
        };
        if !super::entry_type(&entry).is_some_and(|t| t.is_file()) {
            continue;
        }
        if best.as_ref().is_none_or(|(v, _)| version > *v) {
            best = Some((version, entry.path()));
        }
    }
    best.map(|(_, path)| path)
}

/// The format generation a log's name gives: `session.jsonl[.zstd]` is 0,
/// `session.v<N>.jsonl[.zstd]` is N (no leading zeros, lowercase).
fn generation(name: &str) -> Option<u32> {
    let stem = name
        .strip_suffix(".zstd")
        .unwrap_or(name)
        .strip_suffix(".jsonl")?;
    if stem == "session" {
        return Some(0);
    }
    let digits = stem.strip_prefix("session.v")?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// A session directory's name back to the session id: other characters than
/// `A-Z a-z 0-9 . _ -` are written `~XXXX` (a UTF-16 code unit in hex).
fn decode_segment(name: &str) -> String {
    let mut units: Vec<u16> = Vec::with_capacity(name.len());
    let mut rest = name;
    while let Some(c) = rest.chars().next() {
        if c == '~'
            && let Some(hex) = rest.get(1..5)
            && let Ok(unit) = u16::from_str_radix(hex, 16)
        {
            units.push(unit);
            rest = &rest[5..];
            continue;
        }
        let mut buf = [0u16; 2];
        units.extend_from_slice(c.encode_utf16(&mut buf));
        rest = &rest[c.len_utf8()..];
    }
    String::from_utf16_lossy(&units)
}

/// The header line and the `seq` of the last `session/end-seed` marker tagged `inherited`.
fn read_header(path: &Path) -> Option<(Value, Option<u64>)> {
    let stream = super::reader::open_stream(path).ok()?;
    let mut lines = stream.split(b'\n').map_while(Result::ok);
    let header: Value = serde_json::from_slice(&lines.next()?).ok()?;
    if header.get("isSeeded").and_then(Value::as_bool) != Some(true) {
        return Some((header, None));
    }
    let mut cut = None;
    for line in lines {
        if !line
            .windows(b"session/end-seed".len())
            .any(|w| w == b"session/end-seed")
        {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if v.get("type").and_then(Value::as_str) == Some("session/end-seed")
            && v.pointer("/data/inherited").and_then(Value::as_bool) == Some(true)
            && let Some(seq) = v.get("seq").and_then(Value::as_u64)
        {
            cut = Some(cut.map_or(seq, |c: u64| c.max(seq)));
        }
    }
    Some((header, cut))
}

impl JsonlFormat for Dsh {
    const SOURCE: &'static str = "dsh";
    const VERSION: u32 = 1;
    type State = State;

    fn skip_raw(&self, line: &[u8]) -> bool {
        // The largest lines (system prompts, tool schemas), and none of them yields records.
        line.starts_with(br#"{"type":"system/message""#)
            || line.starts_with(br#"{"type":"request/"#)
            || line.starts_with(br#"{"type":"agent/inbox/"#)
    }

    /// The session directory's name, decoded.
    fn session_id_from_path(&self, path: &Path) -> Option<String> {
        let name = path.parent()?.file_name()?.to_str()?;
        let id = decode_segment(name);
        (!id.is_empty()).then_some(id)
    }

    fn begin(&self, path: &Path, state: &mut State, _meta: &mut Meta) {
        if state.checked && !state.seed_pending {
            return;
        }
        let Some((header, cut)) = read_header(path) else {
            return;
        };
        state.checked = true;
        let seeded = header.get("isSeeded").and_then(Value::as_bool) == Some(true);
        state.inherited_to = cut;
        state.seed_pending = seeded && cut.is_none();
        state.drop_agent_messages =
            header.get("origin").and_then(Value::as_str) != Some("subagent") && !state.relayed;
    }

    fn line(&self, v: &Value, state: &mut State, meta: &mut Meta, out: &mut Vec<Item>) {
        let kind = v.get("type").and_then(Value::as_str).unwrap_or_default();
        if kind == "session" {
            header(v, meta);
            return;
        }
        let seq = v.get("seq").and_then(Value::as_u64);
        if state.seed_pending || seq.zip(state.inherited_to).is_some_and(|(s, cut)| s <= cut) {
            return;
        }
        let data = v.get("data").unwrap_or(&Value::Null);
        let ts = time_ms(v.get("time"));
        let start = out.len();
        match kind {
            "user/message" => {
                let source = str_at(data, &["source", "kind"]);
                if !state.prompted && matches!(source, Some("user" | "schedule" | "agent-message"))
                {
                    state.prompted = true;
                    let sender =
                        str_at(data, &["source", "senderSessionId"]).filter(|s| !s.is_empty());
                    if let (Some("agent-message"), Some(sender), Some("main")) =
                        (source, sender, meta.kind.as_deref())
                    {
                        meta.kind = Some("subagent".into());
                        meta.parent = Some(sender.to_string());
                        state.relayed = true;
                        state.drop_agent_messages = false;
                    }
                }
                if let Some(item) = user_item(data, state) {
                    out.push(item);
                }
            }
            "assistant/message" => {
                let message = data.get("message").unwrap_or(&Value::Null);
                if let Some(model) = str_at(message, &["source", "model"]).filter(|m| !m.is_empty())
                {
                    meta.extra.insert("model".into(), Value::from(model));
                }
                assistant(message, state, out);
            }
            "tool/result" => {
                let message = data.get("message").unwrap_or(&Value::Null);
                let text = text_blocks(message.get("content").unwrap_or(&Value::Null));
                let name = tool_name(state, message.get("toolCallId").and_then(Value::as_str));
                out.push(Item::new(Role::ToolResult, text).tool(name));
            }
            "compaction/summary" => {
                let text = text_blocks(data.get("summary").unwrap_or(&Value::Null));
                if !text.trim().is_empty() {
                    out.push(Item::new(Role::Summary, text));
                }
            }
            "session/title" => {
                if let Some(title) = data
                    .get("title")
                    .and_then(Value::as_str)
                    .map(crate::text::collapse_ws)
                    .filter(|t| !t.is_empty())
                {
                    meta.title = Some(crate::text::truncate_chars(&title, 80).0);
                    state.titled = true;
                }
            }
            _ => {}
        }
        for item in &mut out[start..] {
            item.ts_ms = ts;
            if item.role == Role::User && !state.titled {
                meta.set_title(&item.text);
            }
        }
    }
}

fn header(v: &Value, meta: &mut Meta) {
    if let Some(id) = v
        .get("id")
        .and_then(Value::as_str)
        .filter(|i| !i.is_empty())
    {
        meta.session_id = Some(id.to_string());
    }
    if let Some(cwd) = v
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
    {
        meta.cwd = Some(cwd.to_string());
    }
    if let Some(created) = time_ms(v.get("createdAt")) {
        meta.saw_time(created);
    }
    let parent = v
        .get("parentSession")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty());
    let seeded = v.get("isSeeded").and_then(Value::as_bool) == Some(true);
    meta.kind = Some(
        match v.get("origin").and_then(Value::as_str) {
            Some("subagent") => "subagent",
            Some("side" | "rewind") => "fork",
            _ if seeded => "fork",
            _ => "main",
        }
        .into(),
    );
    meta.parent = parent.map(str::to_string);
    if let Some(preset) = v
        .get("agentPreset")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
    {
        meta.extra
            .insert("agent_preset".into(), Value::from(preset));
    }
}

/// A user-role message by its source: what the person typed or scheduled, or a
/// subagent's task. The rest (runtime context, skill catalogs, reminders, notices) is what
/// the harness added.
fn user_item(data: &Value, state: &State) -> Option<Item> {
    let content = data.get("content").unwrap_or(&Value::Null);
    let text = match str_at(data, &["source", "kind"]) {
        Some("user" | "schedule") => text_blocks(content),
        Some("agent-message") if !state.drop_agent_messages => agent_message(content),
        _ => return None,
    };
    (!text.trim().is_empty()).then(|| Item::new(Role::User, text))
}

/// Who sent it comes as a line of its own before the message: `Agent lead sent a message: `,
/// `Bot message from @name (…):`.
fn agent_message(content: &Value) -> String {
    let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
    let skip = blocks.len() > 1
        && blocks[0]
            .get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|t| t.ends_with(':') && !t.contains('\n') && t.chars().count() <= 200);
    let rest = if skip { &blocks[1..] } else { blocks };
    text_blocks(&Value::Array(rest.to_vec()))
}

/// Text first, then one record per tool call. Reasoning is left out.
fn assistant(message: &Value, state: &mut State, out: &mut Vec<Item>) {
    let content = message.get("content").unwrap_or(&Value::Null);
    let text = text_blocks(content);
    if !text.trim().is_empty() {
        out.push(Item::new(Role::Assistant, text));
    }
    for block in content.as_array().into_iter().flatten() {
        if block.get("type").and_then(Value::as_str) != Some("tool-call") {
            continue;
        }
        let name = block
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let raw = block
            .get("arguments")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let args = serde_json::from_str::<Value>(raw).unwrap_or_else(|_| Value::from(raw));
        if let Some(id) = block.get("id").and_then(Value::as_str) {
            remember_tool(state, id, name);
        }
        out.push(
            Item::new(Role::ToolUse, render_call(name, &args))
                .tool((!name.is_empty()).then(|| name.to_string())),
        );
    }
}

fn remember_tool(state: &mut State, id: &str, name: &str) {
    state.tools.push((id.to_string(), name.to_string()));
    if state.tools.len() > TOOL_NAMES_KEPT {
        state.tools.remove(0);
    }
}

fn tool_name(state: &State, id: Option<&str>) -> Option<String> {
    let id = id?;
    state
        .tools
        .iter()
        .rev()
        .find(|(i, _)| i == id)
        .map(|(_, n)| n.clone())
}

/// A tool call's arguments. The file and shell tools take Claude Code's arguments under
/// lowercase names.
fn render_call(name: &str, args: &Value) -> String {
    let s = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or_default();
    let claude = match name {
        "bash" | "pwsh" => "Bash",
        "read" => "Read",
        "write" => "Write",
        "edit" => "Edit",
        "glob" => "Glob",
        "grep" => "Grep",
        "web_fetch" => "WebFetch",
        "todo_write" => "TodoWrite",
        "ask_user_question" => "AskUserQuestion",
        "exit_plan_mode" => "ExitPlanMode",
        "apply_patch" if !s("input").is_empty() => return s("input").to_string(),
        "skill" if !s("name").is_empty() => return s("name").to_string(),
        "web_search" => {
            if let Some(queries) = args.get("queries").and_then(Value::as_array) {
                return queries.iter().map(plain).collect::<Vec<_>>().join("\n");
            }
            name
        }
        _ if name.starts_with("subagent") && !s("prompt").is_empty() => {
            return format!("{}\n{}", s("description"), s("prompt"))
                .trim()
                .to_string();
        }
        _ => name,
    };
    super::claude::render_tool_input(claude, args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::source::testutil::parse_and_check;
    use crate::index::source::{FileState, parse_jsonl};

    const MAIN: &str = "session-6d2f9a10-3b4c-4e5f-8a9b-0c1d2e3f4a01";
    const SIDE: &str = "session-6d2f9a10-3b4c-4e5f-8a9b-0c1d2e3f4a02";
    const SUB: &str = "session-6d2f9a10-3b4c-4e5f-8a9b-0c1d2e3f4a03";

    fn home() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/home/.dsh")
    }

    fn session(id: &str) -> PathBuf {
        home()
            .join("sessions/--Users-alice-work-shop-api--")
            .join(id)
    }

    fn texts(parsed: &super::super::Parsed, role: Role) -> Vec<&str> {
        parsed
            .records
            .iter()
            .filter(|r| r.role == role)
            .map(|r| r.text.as_str())
            .collect()
    }

    #[test]
    fn finds_the_current_generation_of_each_session() {
        let mut found = Vec::new();
        discover(&home(), &mut found);
        found.sort();
        let names: Vec<String> = found
            .iter()
            .map(|p| {
                let dir = p.parent().unwrap().file_name().unwrap().to_string_lossy();
                format!("{dir}/{}", p.file_name().unwrap().to_string_lossy())
            })
            .collect();
        assert_eq!(
            names,
            [
                format!("{MAIN}/session.v4.jsonl.zstd"),
                format!("{SIDE}/session.v4.jsonl"),
                format!("{SUB}/session.v4.jsonl"),
                "session-6d2f9a10-3b4c-4e5f-8a9b-0c1d2e3f4a05/session.v4.jsonl".into(),
                "ticket-k7m2p9q4x/session.v4.jsonl".into(),
            ],
            "older generations and sessions being deleted are left out"
        );
        assert_eq!(generation("session.jsonl.zstd"), Some(0));
        assert_eq!(generation("session.v12.jsonl"), Some(12));
        assert_eq!(generation("session.v01.jsonl"), None);
        assert_eq!(generation("session.V2.jsonl"), None);
        assert_eq!(generation("session.lock"), None);
    }

    #[test]
    fn decodes_session_directory_names() {
        assert_eq!(decode_segment("session-abc"), "session-abc");
        assert_eq!(decode_segment("a~002Fb~007Ec"), "a/b~c");
        assert_eq!(decode_segment("~4F60~597D"), "你好");
    }

    #[test]
    fn parses_a_conversation_from_zstd_frames() {
        let path = session(MAIN).join("session.v4.jsonl.zstd");
        let parsed = parse_and_check(&Dsh, &path);
        let meta = &parsed.state.meta;
        assert_eq!(meta.session_id.as_deref(), Some(MAIN));
        assert_eq!(meta.cwd.as_deref(), Some("/Users/alice/work/shop-api"));
        assert_eq!(meta.kind.as_deref(), Some("main"));
        assert_eq!(meta.title.as_deref(), Some("orders 索引迁移上线检查"));
        assert_eq!(meta.extra["model"], "deepseek-v4-flash");
        assert_eq!(meta.started_ms, Some(1772442000000));
        assert_eq!(
            texts(&parsed, Role::User),
            [
                "orders 表的迁移脚本今晚能直接跑吗？",
                "顺便看看这张监控截图",
                "down 脚本会不会把索引删掉？"
            ],
            "injected context and the queued copy are left out"
        );
        assert_eq!(parsed.records[1].text, "在那之前回滚还来得及");
        assert_eq!(parsed.records[1].ts, 1772442005000);
        let tools: Vec<(Role, Option<&str>, &str)> = parsed
            .records
            .iter()
            .filter(|r| matches!(r.role, Role::ToolUse | Role::ToolResult))
            .map(|r| (r.role, r.tool.as_deref(), r.text.as_str()))
            .collect();
        assert_eq!(
            tools[..4],
            [
                (
                    Role::ToolUse,
                    Some("bash"),
                    "# 查看迁移脚本\ncat migrations/0042_orders_index.sql"
                ),
                (
                    Role::ToolResult,
                    Some("bash"),
                    "CREATE INDEX CONCURRENTLY idx_orders_user ON orders (user_id);"
                ),
                (
                    Role::ToolUse,
                    Some("edit"),
                    "migrations/0042_orders_index.sql\n- CREATE INDEX\n+ CREATE INDEX IF NOT EXISTS"
                ),
                (Role::ToolResult, Some("edit"), "Edited 1 line."),
            ]
        );
        assert_eq!(
            texts(&parsed, Role::Summary),
            ["交接：orders 索引迁移已经可以上线。"]
        );
        assert_eq!(parsed.bad_lines, 0);
    }

    #[test]
    fn a_side_chat_skips_the_history_it_copied() {
        let path = session(SIDE).join("session.v4.jsonl");
        let parsed = parse_and_check(&Dsh, &path);
        let meta = &parsed.state.meta;
        assert_eq!(meta.kind.as_deref(), Some("fork"));
        assert_eq!(meta.parent.as_deref(), Some(MAIN));
        assert_eq!(meta.title.as_deref(), Some("回滚演练"));
        assert_eq!(
            texts(&parsed, Role::User),
            ["回滚脚本要不要先在预发跑一遍？"]
        );
        assert_eq!(
            texts(&parsed, Role::Assistant),
            ["要，先在预发跑一遍 down 再跑 up。"]
        );
    }

    #[test]
    fn a_subagent_keeps_its_task() {
        let path = session(SUB).join("session.v4.jsonl");
        let parsed = parse_and_check(&Dsh, &path);
        let meta = &parsed.state.meta;
        assert_eq!(meta.kind.as_deref(), Some("subagent"));
        assert_eq!(meta.parent.as_deref(), Some(MAIN));
        assert_eq!(texts(&parsed, Role::User), ["看看 down 脚本会不会删掉索引"]);
        assert_eq!(meta.title.as_deref(), Some("看看 down 脚本会不会删掉索引"));
    }

    fn rows(lines: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for line in lines {
            out.extend_from_slice(line.as_bytes());
            out.push(b'\n');
        }
        out
    }

    const HEADER: &str = r#"{"type":"session","version":4,"id":"s1","createdAt":1772442000000,"cwd":"/w","isSeeded":false,"delegationDepth":0}"#;
    const ASK: &str = r#"{"type":"user/message","seq":0,"time":1772442001000,"data":{"id":"m1","role":"user","content":[{"type":"text","text":"first"}],"source":{"kind":"user"}},"surfaceOp":"append"}"#;
    const ANSWER: &str = r#"{"type":"assistant/message","seq":1,"time":1772442002000,"data":{"turn":1,"step":1,"message":{"id":"m2","role":"assistant","content":[{"type":"text","text":"second"}],"source":{"kind":"model","model":"m"}},"stream":[]},"surfaceOp":"append"}"#;

    #[test]
    fn a_torn_last_frame_ends_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.v4.jsonl.zstd");
        let mut bytes = zstd::encode_all(&rows(&[HEADER])[..], 3).unwrap();
        bytes.extend(zstd::encode_all(&rows(&[ASK])[..], 3).unwrap());
        let torn = zstd::encode_all(&rows(&[ANSWER])[..], 3).unwrap();
        bytes.extend_from_slice(&torn[..torn.len() / 2]);
        std::fs::write(&path, &bytes).unwrap();
        let parsed = parse_jsonl(&Dsh, &path, 0, FileState::default()).unwrap();
        assert_eq!(texts(&parsed, Role::User), ["first"]);
        assert!(texts(&parsed, Role::Assistant).is_empty());

        // Repaired and appended: read again from the start.
        let mut bytes = zstd::encode_all(&rows(&[HEADER])[..], 3).unwrap();
        bytes.extend(zstd::encode_all(&rows(&[ASK])[..], 3).unwrap());
        bytes.extend(torn);
        std::fs::write(&path, &bytes).unwrap();
        let parsed = parse_jsonl(&Dsh, &path, 0, FileState::default()).unwrap();
        assert_eq!(texts(&parsed, Role::Assistant), ["second"]);
    }

    #[test]
    fn a_seed_still_being_written_counts_as_inherited() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.v4.jsonl");
        let header = HEADER.replace(r#""isSeeded":false"#, r#""isSeeded":true"#);
        std::fs::write(&path, rows(&[&header, ASK])).unwrap();
        let first = parse_jsonl(&Dsh, &path, 0, FileState::default()).unwrap();
        assert!(first.records.is_empty());

        let marker =
            r#"{"type":"session/end-seed","seq":1,"time":1772442001500,"data":{"inherited":true}}"#;
        let answer = ANSWER.replace(r#""seq":1"#, r#""seq":2"#);
        std::fs::write(&path, rows(&[&header, ASK, marker, &answer])).unwrap();
        let next = parse_jsonl(&Dsh, &path, first.end, first.state).unwrap();
        assert_eq!(texts(&next, Role::Assistant), ["second"]);
        assert!(texts(&next, Role::User).is_empty());
    }
}
