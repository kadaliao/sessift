//! Kimi Code (`kimi`, data in `~/.kimi-code`). A session is a directory
//! `sessions/<project>/<session id>/` holding `state.json` (cwd, title, fork source, agents)
//! and one wire log per agent, `agents/<agent id>/wire.jsonl`: `main` is the conversation,
//! the others are its subagents. Format notes: docs/formats.md.
//!
//! The wire log is append-only. User messages are `context.append_message` records; what the
//! model wrote and the tools it ran are `context.append_loop_event` records, one per finished
//! content block, call or result.

use std::io::BufRead;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Item, JsonlFormat, Meta, Role, plain, str_at, time_ms};

pub struct Kimi;

const MAIN_AGENT: &str = "main";

/// Tool-call ids kept to name results; results follow their calls closely.
const TOOL_NAMES_KEPT: usize = 256;

#[derive(Default, Serialize, Deserialize)]
pub struct State {
    /// `state.json` has been read and the fork rules below are settled.
    #[serde(default)]
    checked: bool,
    /// Drop user messages without an `origin` (machine messages in sessions Kimi Code wrote
    /// itself). Off for sessions migrated from the Python Kimi CLI, whose messages have none.
    #[serde(default)]
    strict: bool,
    /// `forked` markers still ahead: a forked session's logs start with a copy of the source
    /// session's, ended by the marker.
    #[serde(default)]
    forks_left: u32,
    /// The agent was started with another agent's history, written before its first
    /// `turn.prompt`.
    #[serde(default)]
    seeded: bool,
    #[serde(default)]
    tools: Vec<(String, String)>,
    /// A title the user set or Kimi Code generated.
    #[serde(default)]
    named: Option<String>,
    /// A title made from a prompt (`titleKind: replaceable`), used when no message is indexed.
    #[serde(default)]
    replaceable: Option<String>,
    #[serde(default)]
    first_prompt: Option<String>,
    #[serde(default)]
    subagent: bool,
}

/// The Kimi Code home: `$KIMI_CODE_HOME` or `~/.kimi-code`.
pub fn default_home(home: &Path) -> PathBuf {
    std::env::var_os("KIMI_CODE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".kimi-code"))
}

/// `<home>/sessions/<project>/<session id>/agents/<agent id>/wire.jsonl`.
pub fn discover(kimi_home: &Path, out: &mut Vec<PathBuf>) {
    let dirs = |path: &Path| -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(path) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter(|e| super::entry_type(e).is_some_and(|t| t.is_dir()))
            .map(|e| e.path())
            .collect()
    };
    for project in dirs(&kimi_home.join("sessions")) {
        for session in dirs(&project) {
            for agent in dirs(&session.join("agents")) {
                let path = agent.join("wire.jsonl");
                if std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
                    out.push(path);
                }
            }
        }
    }
}

/// `state.json` of the session a wire log belongs to. Kimi Code rewrites it on every turn
/// and when the title changes, so a change to it counts as a change to the session.
pub fn state_path(wire: &Path) -> PathBuf {
    session_dir(wire)
        .map(|d| d.join("state.json"))
        .unwrap_or_default()
}

fn session_dir(wire: &Path) -> Option<&Path> {
    wire.parent()?.parent()?.parent()
}

fn agent_id(wire: &Path) -> Option<&str> {
    wire.parent()?.file_name()?.to_str()
}

/// `cd '<cwd>' && kimi --resume <id>` (what Kimi Code itself prints; it only resumes a
/// session from the directory it was created in). A subagent reopens its session.
pub fn resume_command(
    session_id: &str,
    kind: Option<&str>,
    cwd: Option<&str>,
    parent: Option<&str>,
) -> Option<String> {
    let id = if kind == Some("subagent") {
        parent?
    } else {
        session_id
    };
    Some(match cwd {
        Some(cwd) => format!("cd {} && kimi --resume {id}", super::sh_quote(cwd)),
        None => format!("kimi --resume {id}"),
    })
}

impl JsonlFormat for Kimi {
    const SOURCE: &'static str = "kimi";
    const VERSION: u32 = 1;
    type State = State;

    fn skip_raw(&self, line: &[u8]) -> bool {
        // The largest lines, and none of them yields records.
        line.starts_with(br#"{"type":"llm."#) || line.starts_with(br#"{"type":"config."#)
    }

    /// The session directory's name; a subagent's is `<session id>/<agent id>`.
    fn session_id_from_path(&self, path: &Path) -> Option<String> {
        let session = session_dir(path)?.file_name()?.to_str()?;
        let agent = agent_id(path)?;
        if session.is_empty() || agent.is_empty() {
            return None;
        }
        Some(if agent == MAIN_AGENT {
            session.to_string()
        } else {
            format!("{session}/{agent}")
        })
    }

    fn begin(&self, path: &Path, state: &mut State, meta: &mut Meta) {
        let agent = agent_id(path).unwrap_or(MAIN_AGENT);
        let session = session_dir(path)
            .and_then(|d| d.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        state.subagent = agent != MAIN_AGENT;
        let s = std::fs::read(state_path(path))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        let forked_from = s
            .as_ref()
            .and_then(|s| s.get("forkedFrom"))
            .and_then(Value::as_str)
            .filter(|f| !f.is_empty())
            .map(str::to_string);
        if state.subagent {
            meta.kind = Some("subagent".into());
            meta.parent = Some(session);
        } else if let Some(source) = &forked_from {
            meta.kind = Some("fork".into());
            meta.parent = Some(source.clone());
        } else {
            meta.kind = Some("main".into());
        }
        if let Some(s) = &s {
            apply_state(s, agent, state, meta);
            if !state.checked {
                state.checked = true;
                let custom = s.get("custom");
                state.strict = custom
                    .and_then(|c| c.get("imported_from_kimi_cli"))
                    .and_then(Value::as_bool)
                    != Some(true);
                if forked_from.is_some() {
                    state.forks_left = count_fork_markers(path);
                }
                state.seeded = s
                    .get("agents")
                    .and_then(|a| a.get(agent))
                    .and_then(|a| a.get("forkedFrom"))
                    .and_then(Value::as_str)
                    .is_some_and(|f| !f.is_empty());
            }
        } else if !state.checked {
            // No state.json (yet): most likely a session of Kimi Code itself.
            state.strict = true;
        }
        update_title(state, meta);
    }

    fn line(&self, v: &Value, state: &mut State, meta: &mut Meta, out: &mut Vec<Item>) {
        let kind = v.get("type").and_then(Value::as_str).unwrap_or_default();
        if state.forks_left > 0 {
            // Copied from the source session, up to and including its marker.
            if kind == "forked" {
                state.forks_left -= 1;
            }
            return;
        }
        let ts = time_ms(v.get("time"));
        let start = out.len();
        match kind {
            "context.append_message" => {
                if !state.seeded {
                    message(v, state, out);
                }
            }
            "context.append_loop_event" => loop_event(v, state, out),
            "turn.prompt" => state.seeded = false,
            "usage.record" => {
                if let Some(model) = v
                    .get("model")
                    .and_then(Value::as_str)
                    .filter(|m| !m.is_empty())
                {
                    meta.extra.insert("model".into(), Value::from(model));
                }
            }
            _ => {}
        }
        for item in &mut out[start..] {
            item.ts_ms = ts;
            if item.role == Role::User && state.first_prompt.is_none() {
                state.first_prompt = Some(item.text.clone());
                update_title(state, meta);
            }
        }
    }
}

fn apply_state(s: &Value, agent: &str, state: &mut State, meta: &mut Meta) {
    if let Some(cwd) = ["cwd", "workDir"]
        .iter()
        .filter_map(|k| s.get(*k).and_then(Value::as_str))
        .find(|c| !c.is_empty())
    {
        meta.cwd = Some(cwd.to_string());
    }
    // The session's times, for the conversation only (a subagent has its own lines). A fork
    // keeps its source's `updatedAt` until its first turn.
    if agent == MAIN_AGENT {
        let created = time_ms(s.get("createdAt"));
        let updated = time_ms(s.get("updatedAt")).filter(|u| created.is_none_or(|c| *u >= c));
        for ts in [created, updated].into_iter().flatten() {
            meta.saw_time(ts);
        }
    }
    if s.get("archived").and_then(Value::as_bool) == Some(true) {
        meta.extra.insert("archived".into(), Value::Bool(true));
    } else {
        meta.extra.remove("archived");
    }
    if let Some(from) = str_at(s, &["custom", "imported_from"]).filter(|f| !f.is_empty()) {
        meta.extra.insert("imported_from".into(), Value::from(from));
    }
    if agent != MAIN_AGENT {
        return;
    }
    // Kimi Code's own rules for older files: `isCustomTitle`, then `titleKind`, then
    // `customTitle`; a title of unknown kind came from a prompt.
    let title = s
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty() && *t != "New Session");
    let custom_title = s
        .get("customTitle")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let kind = s.get("titleKind").and_then(Value::as_str);
    let is_custom = s.get("isCustomTitle").and_then(Value::as_bool);
    let (named, replaceable) = match (title, is_custom, kind) {
        (Some(t), Some(true), _) | (Some(t), _, Some("custom" | "generated")) => (Some(t), None),
        (Some(t), _, _) => (None, Some(t)),
        (None, _, _) => (custom_title, None),
    };
    state.named = named.map(str::to_string);
    state.replaceable = replaceable.map(str::to_string);
}

/// How many `forked` markers the log holds: everything up to the last one was copied.
fn count_fork_markers(path: &Path) -> u32 {
    let Ok(file) = std::fs::File::open(path) else {
        return 0;
    };
    std::io::BufReader::new(file)
        .split(b'\n')
        .map_while(Result::ok)
        .filter(|line| line.starts_with(br#"{"type":"forked""#))
        .count() as u32
}

fn update_title(state: &State, meta: &mut Meta) {
    let title = if state.subagent {
        state.first_prompt.as_deref()
    } else {
        state
            .named
            .as_deref()
            .or(state.first_prompt.as_deref())
            .or(state.replaceable.as_deref())
    };
    meta.title = title
        .map(|t| crate::text::truncate_chars(&crate::text::collapse_ws(t), 80).0)
        .filter(|t| !t.is_empty());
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

/// `context.append_message`: user turns, tool results of calls that never started, and (in
/// migrated sessions) the whole history.
fn message(v: &Value, state: &mut State, out: &mut Vec<Item>) {
    let Some(m) = v.get("message") else { return };
    let role = m.get("role").and_then(Value::as_str).unwrap_or_default();
    let content = m.get("content").unwrap_or(&Value::Null);
    match role {
        "user" => match m.get("origin").filter(|o| o.is_object()) {
            Some(origin) => {
                if let Some(item) = user_item(origin, content) {
                    out.push(item);
                }
            }
            None if state.strict => {}
            None => {
                let text = content_text(content);
                if !text.is_empty() {
                    out.push(Item::new(Role::User, text));
                }
            }
        },
        "assistant" if !state.strict => {
            let text = content_text(content);
            if !text.is_empty() {
                out.push(Item::new(Role::Assistant, text));
            }
            for call in m
                .get("toolCalls")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let name = str_at(call, &["function", "name"]).unwrap_or_default();
                let args = str_at(call, &["function", "arguments"]).unwrap_or_default();
                let args =
                    serde_json::from_str::<Value>(args).unwrap_or_else(|_| Value::from(args));
                if let Some(id) = call.get("id").and_then(Value::as_str) {
                    remember_tool(state, id, name);
                }
                out.push(
                    Item::new(Role::ToolUse, render_call(name, &args))
                        .tool((!name.is_empty()).then(|| name.to_string())),
                );
            }
        }
        "tool" => {
            let text = content_text(content);
            let name = tool_name(state, m.get("toolCallId").and_then(Value::as_str));
            out.push(Item::new(Role::ToolResult, text).tool(name));
        }
        _ => {}
    }
}

/// A user message by its origin; `None` for what Kimi Code added itself.
fn user_item(origin: &Value, content: &Value) -> Option<Item> {
    let s = |k: &str| origin.get(k).and_then(Value::as_str).unwrap_or_default();
    let slash = |name: &str, args: &str| {
        let args = args.trim();
        if args.is_empty() {
            format!("/{name}")
        } else {
            format!("/{name} {args}")
        }
    };
    let text = match s("kind") {
        "user" => content_text(content),
        "skill_activation" if s("trigger") == "user-slash" => slash(s("skillName"), s("skillArgs")),
        "plugin_command" => slash(s("commandName"), s("commandArgs")),
        "shell_command" => {
            let raw = content_text(content);
            if s("phase") == "output" {
                let text = [tag_body(&raw, "bash-stdout"), tag_body(&raw, "bash-stderr")]
                    .into_iter()
                    .flatten()
                    .map(|t| unescape_xml(t.trim()))
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                return Some(Item::new(Role::ToolResult, text).tool(Some("shell".into())));
            }
            let command = tag_body(&raw, "bash-input").unwrap_or(&raw);
            format!("! {}", unescape_xml(command.trim()))
        }
        // A subagent's task: the prompt, after the git details some profiles put first.
        "system_trigger" if s("name") == "subagent" => {
            let text = content_text(content);
            strip_git_context(&text).to_string()
        }
        // Injections, compaction summaries, task and cron notifications, hook results...
        _ => String::new(),
    };
    let text = text.trim();
    (!text.is_empty()).then(|| Item::new(Role::User, text))
}

/// `context.append_loop_event`: finished assistant blocks, tool calls and results.
fn loop_event(v: &Value, state: &mut State, out: &mut Vec<Item>) {
    let Some(e) = v.get("event") else { return };
    match e.get("type").and_then(Value::as_str).unwrap_or_default() {
        // One finished block per record; `think` blocks are left out.
        "content.part" => {
            let part = e.get("part").unwrap_or(&Value::Null);
            if part.get("type").and_then(Value::as_str) == Some("text") {
                let text = part.get("text").and_then(Value::as_str).unwrap_or_default();
                if !text.trim().is_empty() {
                    out.push(Item::new(Role::Assistant, text));
                }
            }
        }
        "tool.call" => {
            let name = e.get("name").and_then(Value::as_str).unwrap_or_default();
            if let Some(id) = e.get("toolCallId").and_then(Value::as_str) {
                remember_tool(state, id, name);
            }
            let args = e.get("args").unwrap_or(&Value::Null);
            out.push(
                Item::new(Role::ToolUse, render_call(name, args))
                    .tool((!name.is_empty()).then(|| name.to_string())),
            );
        }
        "tool.result" => {
            let name = tool_name(state, e.get("toolCallId").and_then(Value::as_str));
            let output = e
                .get("result")
                .and_then(|r| r.get("output"))
                .unwrap_or(&Value::Null);
            out.push(Item::new(Role::ToolResult, content_text(output)).tool(name));
        }
        _ => {}
    }
}

/// Text of a content value: a string, or the text parts of an array (parts that a hook or a
/// skill added carry `meta.source` and are left out); media become `[image]` and the like.
fn content_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| match p.get("type").and_then(Value::as_str) {
                Some("text") if str_at(p, &["meta", "source"]).is_none() => {
                    p.get("text").and_then(Value::as_str).map(str::to_string)
                }
                Some("image_url") => Some("[image]".into()),
                Some("audio_url") => Some("[audio]".into()),
                Some("video_url") => Some("[video]".into()),
                _ => None,
            })
            .filter(|t| !t.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => plain(other),
    }
}

/// The inside of the first `<tag>…</tag>`.
fn tag_body<'a>(s: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = s.find(&open)? + open.len();
    let end = s[start..].find(&close)? + start;
    Some(&s[start..end])
}

/// Undo Kimi Code's `escapeXml` (`&`, `<`, `>`, `"`).
fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

/// A subagent prompt without the `<git-context>` block some profiles put before it.
fn strip_git_context(text: &str) -> &str {
    let t = text.trim_start();
    if !t.starts_with("<git-context") {
        return text;
    }
    let end = if let Some(i) = t.find("</git-context>") {
        i + "</git-context>".len()
    } else if let Some(i) = t.find("/>") {
        i + 2
    } else {
        return text;
    };
    t[end..].trim_start()
}

/// A tool call's arguments. The tools mostly match Claude Code's, but file tools name their
/// file `path`.
fn render_call(name: &str, args: &Value) -> String {
    if matches!(name, "Read" | "Write" | "Edit")
        && let Some(obj) = args.as_object()
        && !obj.contains_key("file_path")
        && let Some(path) = obj.get("path")
    {
        let mut renamed = serde_json::Map::new();
        renamed.insert("file_path".into(), path.clone());
        for (k, v) in obj {
            if k != "path" {
                renamed.insert(k.clone(), v.clone());
            }
        }
        return super::claude::render_tool_input(name, &Value::Object(renamed));
    }
    super::claude::render_tool_input(name, args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::source::testutil::parse_and_check;
    use crate::index::source::{FileState, parse_jsonl};

    const SESSION: &str = "session_3f2a9c1e-5b7d-4e8f-9a0b-1c2d3e4f5a01";
    const FORK: &str = "session_3f2a9c1e-5b7d-4e8f-9a0b-1c2d3e4f5a02";

    fn fixture_session(id: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/home/.kimi-code/sessions/wd_shop-api_5c1e0a2b7d94")
            .join(id)
    }

    fn wire(id: &str, agent: &str) -> PathBuf {
        fixture_session(id)
            .join("agents")
            .join(agent)
            .join("wire.jsonl")
    }

    #[test]
    fn main_agent_records_meta_and_tool_names() {
        let parsed = parse_and_check(&Kimi, &wire(SESSION, "main"));
        let meta = &parsed.state.meta;
        assert_eq!(meta.session_id.as_deref(), Some(SESSION));
        assert_eq!(meta.cwd.as_deref(), Some("/Users/alice/work/shop-api"));
        assert_eq!(meta.kind.as_deref(), Some("main"));
        // The generated title wins over the first prompt.
        assert_eq!(meta.title.as_deref(), Some("迁移前先给订单表加索引"));
        assert_eq!(
            meta.extra.get("model").and_then(Value::as_str),
            Some("kimi-k2-test")
        );
        let got: Vec<(Role, Option<&str>, &str)> = parsed
            .records
            .iter()
            .map(|r| (r.role, r.tool.as_deref(), r.text.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                (Role::User, None, "orders 表的迁移脚本今晚能直接跑吗？"),
                (Role::Assistant, None, "在那之前回滚还来得及"),
                (
                    Role::ToolUse,
                    Some("Bash"),
                    "# 查看迁移脚本\ncat migrations/0042_orders_index.sql"
                ),
                (
                    Role::ToolResult,
                    Some("Bash"),
                    "CREATE INDEX CONCURRENTLY idx_orders_user ON orders (user_id);"
                ),
                (
                    Role::ToolUse,
                    Some("Edit"),
                    "migrations/0042_orders_index.sql\n- user_id\n+ user_id, created_at"
                ),
                (Role::ToolResult, Some("Edit"), "Edited 1 line."),
                (Role::User, None, "/review migrations"),
                (Role::User, None, "! git status --short"),
                (
                    Role::ToolResult,
                    Some("shell"),
                    "M migrations/0042_orders_index.sql"
                ),
                (
                    Role::ToolUse,
                    Some("Agent"),
                    "检查 down 脚本 [explore]\n确认 0042 有对应的 down 脚本"
                ),
                (Role::ToolResult, Some("Agent"), "有，down 脚本会删掉索引。"),
                (Role::Assistant, None, "好的，可以今晚上线。"),
            ]
        );
        // Records carry the time of their line.
        assert_eq!(parsed.records[1].ts, 1_772_355_605_000);
    }

    #[test]
    fn subagent_follows_its_session() {
        let parsed = parse_and_check(&Kimi, &wire(SESSION, "agent-0"));
        let meta = &parsed.state.meta;
        assert_eq!(
            meta.session_id.as_deref(),
            Some(format!("{SESSION}/agent-0").as_str())
        );
        assert_eq!(meta.kind.as_deref(), Some("subagent"));
        assert_eq!(meta.parent.as_deref(), Some(SESSION));
        assert_eq!(meta.cwd.as_deref(), Some("/Users/alice/work/shop-api"));
        // The task, without the git details before it.
        assert_eq!(meta.title.as_deref(), Some("确认 0042 有对应的 down 脚本"));
        assert_eq!(parsed.records[0].role, Role::User);
        assert_eq!(parsed.records[0].text, "确认 0042 有对应的 down 脚本");
        assert!(
            parsed
                .records
                .iter()
                .all(|r| !r.text.contains("git-context"))
        );
    }

    #[test]
    fn fork_skips_the_copied_history() {
        let parsed = parse_and_check(&Kimi, &wire(FORK, "main"));
        let meta = &parsed.state.meta;
        assert_eq!(meta.kind.as_deref(), Some("fork"));
        assert_eq!(meta.parent.as_deref(), Some(SESSION));
        let texts: Vec<&str> = parsed.records.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, vec!["换成先在预发环境试一次", "好，先在预发跑。"]);
        assert_eq!(meta.title.as_deref(), Some("Fork: 迁移前先给订单表加索引"));
        let state: State = serde_json::from_value(parsed.state.fmt.clone()).unwrap();
        assert_eq!(state.forks_left, 0);
    }

    #[test]
    fn continues_where_the_last_run_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("sessions/wd_x_000000000000").join(SESSION);
        std::fs::create_dir_all(session.join("agents/main")).unwrap();
        std::fs::copy(
            fixture_session(SESSION).join("state.json"),
            session.join("state.json"),
        )
        .unwrap();
        let path = session.join("agents/main/wire.jsonl");
        let full = std::fs::read_to_string(wire(SESSION, "main")).unwrap();
        let lines: Vec<&str> = full.lines().collect();
        let half = lines.len() / 2;
        std::fs::write(&path, format!("{}\n", lines[..half].join("\n"))).unwrap();
        let first = parse_jsonl(&Kimi, &path, 0, FileState::default()).unwrap();
        std::fs::write(&path, &full).unwrap();
        let rest = parse_jsonl(&Kimi, &path, first.end, first.state).unwrap();
        let whole = parse_jsonl(&Kimi, &path, 0, FileState::default()).unwrap();
        let texts = |recs: &[crate::index::source::Rec]| {
            recs.iter().map(|r| r.text.clone()).collect::<Vec<_>>()
        };
        let mut joined = texts(&first.records);
        joined.extend(texts(&rest.records));
        assert_eq!(joined, texts(&whole.records));
        assert_eq!(rest.state.meta.title, whole.state.meta.title);
    }

    #[test]
    fn user_messages_by_origin() {
        let content = |t: &str| serde_json::json!([{"type": "text", "text": t}]);
        let item = |origin: Value, t: &str| user_item(&origin, &content(t)).map(|i| i.text);
        assert_eq!(
            item(serde_json::json!({"kind": "user"}), " 你好 ").as_deref(),
            Some("你好")
        );
        assert_eq!(
            item(
                serde_json::json!({"kind": "skill_activation", "skillName": "plan", "trigger": "model-tool"}),
                "skill body"
            ),
            None
        );
        assert_eq!(
            item(
                serde_json::json!({"kind": "injection", "variant": "plan_mode"}),
                "<system-reminder>x</system-reminder>"
            ),
            None
        );
        assert_eq!(
            item(
                serde_json::json!({"kind": "shell_command", "phase": "input"}),
                "<bash-input>\necho &quot;a &amp;&amp; b&quot; &gt; out\n</bash-input>"
            )
            .as_deref(),
            Some("! echo \"a && b\" > out")
        );
        assert_eq!(
            strip_git_context(
                "<git-context status=\"unavailable\" reason=\"not-a-repo\"/>\n\n任务"
            ),
            "任务"
        );
        // Parts a hook or skill added are not what the user typed.
        let parts = serde_json::json!([
            {"type": "text", "text": "skill body", "meta": {"source": "skill activation"}},
            {"type": "text", "text": "真正的问题"},
            {"type": "image_url", "imageUrl": {"url": "blobref:abc"}}
        ]);
        assert_eq!(content_text(&parts), "真正的问题\n[image]");
    }

    #[test]
    fn migrated_sessions_keep_messages_without_origin() {
        let line = serde_json::json!({
            "type": "context.append_message",
            "message": {"role": "user", "content": [{"type": "text", "text": "旧会话的问题"}]}
        });
        let mut items = Vec::new();
        let mut strict = State {
            strict: true,
            ..State::default()
        };
        Kimi.line(&line, &mut strict, &mut Meta::default(), &mut items);
        assert!(items.is_empty());
        Kimi.line(
            &line,
            &mut State::default(),
            &mut Meta::default(),
            &mut items,
        );
        assert_eq!(items[0].text, "旧会话的问题");
    }

    #[test]
    fn resume_commands() {
        assert_eq!(
            resume_command("session_1", Some("main"), Some("/Users/alice/a b"), None).as_deref(),
            Some("cd '/Users/alice/a b' && kimi --resume session_1")
        );
        assert_eq!(
            resume_command(
                "session_1/agent-0",
                Some("subagent"),
                None,
                Some("session_1")
            )
            .as_deref(),
            Some("kimi --resume session_1")
        );
    }
}
