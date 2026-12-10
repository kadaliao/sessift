//! Factory Droid (`~/.factory/sessions/<encoded cwd>/<id>.jsonl`, side chats in
//! `sessions/btw/`). The first line is a `session_start` header with the title, working
//! directory and lineage; Droid rewrites it in place (a new file) when the title or the
//! directory changes, so the whole file is parsed again then. `<id>.settings.json` beside
//! it holds the model and the session's tags. Format notes: docs/formats.md.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ImageRef, Item, JsonlFormat, Meta, Role, key_values, plain, str_at, time_ms};

pub struct Droid;

/// Tool-use ids kept to name results; results follow their calls closely.
const TOOL_NAMES_KEPT: usize = 256;

#[derive(Default, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    tools: Vec<(String, String)>,
    /// The session that started this one with a tool call (a subagent).
    #[serde(default)]
    calling: Option<String>,
    #[serde(default)]
    forked: bool,
    /// A fork still in the history copied from its origin, which ends with this message.
    #[serde(default)]
    copied_until: Option<String>,
    /// Tagged `exec` in its settings (`droid exec`).
    #[serde(default)]
    exec: bool,
}

/// The Droid data directory: `$FACTORY_HOME_OVERRIDE/.factory`, else `~/.factory`.
pub fn default_root(home: &Path) -> PathBuf {
    std::env::var_os("FACTORY_HOME_OVERRIDE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.to_path_buf())
        .join(".factory")
}

/// `<root>/sessions/<encoded cwd>/<id>.jsonl` (project directories start with `-`), side
/// chats in `<root>/sessions/btw/`, and flat `<root>/sessions/<id>.jsonl` of older versions.
pub fn discover(root: &Path, out: &mut Vec<PathBuf>) {
    let sessions = root.join("sessions");
    let Ok(entries) = std::fs::read_dir(&sessions) else {
        return;
    };
    let mut dirs = vec![sessions.clone()];
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if (name.starts_with('-') || name == "btw")
            && super::entry_type(&entry).is_some_and(|t| t.is_dir())
        {
            dirs.push(entry.path());
        }
    }
    for dir in dirs {
        let Ok(files) = std::fs::read_dir(&dir) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if path.extension().is_some_and(|e| e == "jsonl")
                && super::entry_type(&file).is_some_and(|t| t.is_file())
            {
                out.push(path);
            }
        }
    }
}

/// `<id>.settings.json` beside a transcript.
fn settings_path(transcript: &Path) -> PathBuf {
    transcript.with_extension("settings.json")
}

/// `cd '<cwd>' && droid --resume <id>`; a subagent reopens the session that started it.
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
        Some(cwd) => format!("cd {} && droid --resume {id}", super::sh_quote(cwd)),
        None => format!("droid --resume {id}"),
    })
}

impl JsonlFormat for Droid {
    const SOURCE: &'static str = "droid";
    const VERSION: u32 = 1;
    type State = State;

    fn begin(&self, path: &Path, state: &mut State, meta: &mut Meta) {
        if let Some(settings) = std::fs::read(settings_path(path))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        {
            if let Some(model) = str_at(&settings, &["model"]).filter(|m| !m.is_empty()) {
                meta.extra.insert("model".into(), Value::from(model));
            }
            state.exec = settings
                .get("tags")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .any(|t| str_at(t, &["name"]) == Some("exec"));
        }
        set_kind(state, meta);
    }

    fn line(&self, v: &Value, state: &mut State, meta: &mut Meta, out: &mut Vec<Item>) {
        let kind = v.get("type").and_then(Value::as_str).unwrap_or_default();
        if kind == "session_start" {
            header(v, state, meta);
            return;
        }
        if let Some(last) = &state.copied_until {
            if str_at(v, &["id"]) == Some(last.as_str()) {
                state.copied_until = None;
            }
            return;
        }
        if kind == "message"
            && let Some(m) = v.get("message")
        {
            message(v, m, state, meta, out);
        }
        // compaction_state (the summary that stands in for earlier messages, which are
        // still in the file), message_reaction, todo_state and anything new.
    }
}

fn header(v: &Value, state: &mut State, meta: &mut Meta) {
    if let Some(cwd) = str_at(v, &["lastCwd"])
        .or(str_at(v, &["cwd"]))
        .filter(|c| !c.is_empty())
    {
        meta.cwd = Some(cwd.to_string());
    }
    let id = |key: &str| {
        str_at(v, &[key])
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    state.calling = id("callingSessionId");
    let forked_at = id("forkedAtMessageId");
    state.forked = forked_at.is_some();
    state.copied_until = forked_at;
    meta.parent = state
        .calling
        .clone()
        .or_else(|| if state.forked { id("parent") } else { None });
    set_kind(state, meta);
    // `sessionTitle` in older files.
    let title = str_at(v, &["title"]).or(str_at(v, &["sessionTitle"]));
    if let Some(title) = title.filter(|t| !placeholder(t)) {
        meta.set_title(title);
    }
}

/// Droid's own placeholders while a title is being made: no title yet, or the first prompt
/// stands in for it.
fn placeholder(title: &str) -> bool {
    let mut t = title.trim();
    while let Some(rest) = t.strip_prefix("[Fork]") {
        t = rest.trim_start();
    }
    t.is_empty()
        || ["New Session", "Generating title…", "untitled"]
            .iter()
            .any(|p| t.eq_ignore_ascii_case(p))
}

/// A subagent (started by a tool call of another session), a fork (`/fork`, a rewind, or
/// a side chat), a `droid exec` run, or a session of its own.
fn set_kind(state: &State, meta: &mut Meta) {
    let kind = if state.calling.is_some() {
        "subagent"
    } else if state.forked {
        "fork"
    } else if state.exec {
        "exec"
    } else {
        "main"
    };
    meta.kind = Some(kind.into());
}

/// Messages hidden from the user, hook output and notices from Droid itself.
fn hidden(m: &Value) -> bool {
    let flag = |key: &str, value: bool| m.get(key).and_then(Value::as_bool) == Some(value);
    flag("hiddenFromUserViews", true)
        || flag("isUserVisible", false)
        || flag("systemNotice", true)
        || str_at(m, &["visibility"]) == Some("llm_only")
        || m.get("hookEventName").is_some_and(|h| !h.is_null())
}

fn content_blocks(m: &Value) -> Vec<Value> {
    match m.get("content") {
        Some(Value::String(s)) => vec![serde_json::json!({"type": "text", "text": s})],
        Some(Value::Array(blocks)) => blocks.clone(),
        _ => Vec::new(),
    }
}

fn message(v: &Value, m: &Value, state: &mut State, meta: &mut Meta, out: &mut Vec<Item>) {
    if hidden(m) {
        return;
    }
    let ts = time_ms(v.get("timestamp"));
    let blocks = content_blocks(m);
    match str_at(m, &["role"]).unwrap_or_default() {
        "assistant" => {
            for block in &blocks {
                match str_at(block, &["type"]) {
                    Some("text") => {
                        let text = str_at(block, &["text"]).unwrap_or_default();
                        if !text.trim().is_empty() {
                            out.push(Item::new(Role::Assistant, text).at(ts));
                        }
                    }
                    Some("tool_use") => {
                        let name = str_at(block, &["name"]).unwrap_or_default();
                        if let Some(id) = str_at(block, &["id"]) {
                            state.tools.push((id.to_string(), name.to_string()));
                            if state.tools.len() > TOOL_NAMES_KEPT {
                                state.tools.remove(0);
                            }
                        }
                        let input = block.get("input").unwrap_or(&Value::Null);
                        out.push(
                            Item::new(Role::ToolUse, render_tool_input(name, input))
                                .tool((!name.is_empty()).then(|| name.to_string()))
                                .at(ts),
                        );
                    }
                    // thinking, redacted_thinking.
                    _ => {}
                }
            }
        }
        // Tool results come back as `user` (and `tool` for commands run for a remote
        // client).
        "user" | "tool" => {
            // What the user ran with `!`: the command and its output, as one JSON text.
            if let Some(text) = bash_result(&blocks) {
                out.push(
                    Item::new(Role::ToolResult, text)
                        .tool(Some("bash".into()))
                        .at(ts),
                );
                return;
            }
            let titled = matches!(str_at(m, &["visibility"]), None | Some("both"));
            let first = out.len();
            for (i, block) in blocks.iter().enumerate() {
                match str_at(block, &["type"]) {
                    Some("tool_result") => {
                        let id = str_at(block, &["tool_use_id"]).or(str_at(block, &["toolUseId"]));
                        let name = id.and_then(|id| {
                            state
                                .tools
                                .iter()
                                .rev()
                                .find(|(t, _)| t == id)
                                .map(|(_, n)| n.clone())
                        });
                        let text = render_tool_result(block);
                        if !text.trim().is_empty() {
                            let images = match block.get("content") {
                                Some(Value::Array(inner)) => {
                                    images_in(inner, &format!("/message/content/{i}/content"))
                                }
                                _ => Vec::new(),
                            };
                            out.push(
                                Item::new(Role::ToolResult, text)
                                    .tool(name)
                                    .at(ts)
                                    .images(images),
                            );
                        }
                    }
                    Some("text") => {
                        let raw = str_at(block, &["text"]).unwrap_or_default();
                        if let Some(text) = user_text(raw) {
                            if titled {
                                meta.set_title(&text);
                            }
                            out.push(Item::new(Role::User, text).at(ts));
                        }
                    }
                    _ => {}
                }
            }
            // Pasted images go with the words typed alongside them.
            if let Some(item) = out[first..].iter_mut().rev().find(|i| i.role == Role::User) {
                item.images = images_in(&blocks, "/message/content");
            }
        }
        // system and anything new.
        _ => {}
    }
}

/// `{"type":"bash_result","command":…,"stdout":…,"stderr":…,"exitCode":…}` as the only text
/// of a user message: `$ command` and the output.
fn bash_result(blocks: &[Value]) -> Option<String> {
    let [block] = blocks else { return None };
    let raw = str_at(block, &["text"]).filter(|_| str_at(block, &["type"]) == Some("text"))?;
    if !raw.starts_with(r#"{"type":"bash_result","#) {
        return None;
    }
    let r: Value = serde_json::from_str(raw).ok()?;
    let part = |key: &str| {
        str_at(&r, &[key])
            .map(|s| s.trim_end().to_string())
            .filter(|s| !s.is_empty())
    };
    let mut lines = vec![format!("$ {}", part("command").unwrap_or_default())];
    lines.extend(part("stdout"));
    lines.extend(part("stderr"));
    Some(lines.join("\n"))
}

/// Tagged blocks Droid adds to what the user typed, removed wherever they are.
const INJECTED: [&str; 8] = [
    "system-reminder",
    "system-notification",
    "remote-delegation-instructions",
    "user-delegation-instructions",
    "slack-thread",
    "slack-image-manifest",
    "imessage-attachment-manifest",
    "teams-conversation",
];

/// The record text of a user text, without what Droid added to it; `None` when nothing
/// typed is left.
pub fn user_text(raw: &str) -> Option<String> {
    let mut s = raw.to_string();
    for tag in INJECTED {
        s = remove_tagged(&s, tag);
    }
    let s = remove_system_markers(&s);
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// `text` without its `<tag>…</tag>` sections (an unclosed one is kept).
fn remove_tagged(text: &str, tag: &str) -> String {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(&open) {
        let Some(end) = rest[start + open.len()..].find(&close) else {
            break;
        };
        out.push_str(&rest[..start]);
        rest = &rest[start + open.len() + end + close.len()..];
    }
    out.push_str(rest);
    out
}

/// `text` without `<[SYSTEM]…>` markers.
fn remove_system_markers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<[SYSTEM]") {
        let Some(end) = rest[start..].find('>') else {
            break;
        };
        out.push_str(&rest[..start]);
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out
}

/// Base64 image blocks among `blocks`, which sit at the JSON pointer `at`.
fn images_in(blocks: &[Value], at: &str) -> Vec<ImageRef> {
    blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            str_at(b, &["type"]) == Some("image")
                && str_at(b, &["source", "type"]) == Some("base64")
        })
        .map(|(j, b)| {
            ImageRef::new(
                format!("{at}/{j}/source/data"),
                str_at(b, &["source", "media_type"]),
            )
        })
        .collect()
}

fn render_tool_result(block: &Value) -> String {
    match block.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|b| match str_at(b, &["type"]) {
                Some("text") => str_at(b, &["text"]).map(str::to_string),
                Some(t @ ("image" | "document")) => Some(format!("[{t}]")),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// A readable rendering of a tool call's input (Droid's tools; others as `key: value`).
pub fn render_tool_input(name: &str, input: &Value) -> String {
    let Some(obj) = input.as_object() else {
        return plain(input);
    };
    let s = |key: &str| obj.get(key).map(plain).unwrap_or_default();
    let has = |key: &str| !s(key).is_empty();
    let list = |key: &str| {
        obj.get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(plain)
            .collect::<Vec<_>>()
    };
    match name {
        "Execute" if has("command") => {
            if has("summary") {
                format!("# {}\n{}", s("summary"), s("command"))
            } else {
                s("command")
            }
        }
        "Read" if has("file_path") => {
            let mut out = s("file_path");
            for key in ["offset", "limit"] {
                if has(key) {
                    out.push_str(&format!(" {key}={}", s(key)));
                }
            }
            out
        }
        "Create" if has("file_path") => format!("{}\n{}", s("file_path"), s("content")),
        "Edit" if has("file_path") => {
            format!("{}\n- {}\n+ {}", s("file_path"), s("old_str"), s("new_str"))
        }
        "ApplyPatch" if has("input") => s("input"),
        "Grep" if has("pattern") => ["pattern", "path", "glob_pattern"]
            .iter()
            .map(|k| s(k))
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        "Glob" => {
            let mut parts = list("patterns");
            parts.extend(has("folder").then(|| s("folder")));
            parts.join(" ")
        }
        "LS" if has("directory_path") => s("directory_path"),
        "WebSearch" if has("query") => s("query"),
        "FetchUrl" if has("url") => s("url"),
        "Task" if has("prompt") => format!(
            "{} [{}]\n{}",
            s("description"),
            s("subagent_type"),
            s("prompt")
        )
        .trim()
        .to_string(),
        "TodoWrite" if obj.get("todos").is_some_and(Value::is_string) => s("todos"),
        _ => key_values(input),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::source::testutil::parse_and_check;
    use crate::index::source::{FileState, items_of_line, parse_jsonl};

    fn fixture_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/home/.factory")
    }

    const MAIN: &str = "9b2d4f60-7c1e-4a3b-8d5f-6e7a8b9c0d01";
    const SUB: &str = "9b2d4f60-7c1e-4a3b-8d5f-6e7a8b9c0d02";
    const EXEC: &str = "9b2d4f60-7c1e-4a3b-8d5f-6e7a8b9c0d03";
    const SIDE: &str = "9b2d4f60-7c1e-4a3b-8d5f-6e7a8b9c0d04";

    fn project() -> PathBuf {
        fixture_root().join("sessions/-Users-alice-work-shop-api")
    }

    fn file(id: &str) -> PathBuf {
        project().join(format!("{id}.jsonl"))
    }

    fn view(parsed: &crate::index::source::Parsed) -> Vec<(Role, Option<&str>, &str)> {
        parsed
            .records
            .iter()
            .map(|r| (r.role, r.tool.as_deref(), r.text.as_str()))
            .collect()
    }

    #[test]
    fn session_records_meta_and_tool_names() {
        let mut found = Vec::new();
        discover(&fixture_root(), &mut found);
        found.sort();
        let side = fixture_root().join(format!("sessions/btw/{SIDE}.jsonl"));
        assert_eq!(found, vec![file(MAIN), file(SUB), file(EXEC), side]);

        let parsed = parse_and_check(&Droid, &file(MAIN));
        let meta = &parsed.state.meta;
        assert_eq!(meta.session_id.as_deref(), Some(MAIN));
        assert_eq!(meta.cwd.as_deref(), Some("/Users/alice/work/shop-api"));
        assert_eq!(meta.kind.as_deref(), Some("main"));
        assert_eq!(meta.parent, None);
        assert_eq!(meta.title.as_deref(), Some("给支付回调加重试"));
        assert_eq!(meta.extra["model"], "example-model-3");
        assert_eq!(meta.started_ms, Some(1_772_960_400_000));
        assert_eq!(
            view(&parsed),
            vec![
                (
                    Role::User,
                    None,
                    "支付回调超时了，改成重试三次会不会有问题？"
                ),
                (Role::Assistant, None, "在那之前回滚还来得及"),
                (Role::ToolUse, Some("Grep"), "handleWebhook src"),
                (
                    Role::ToolResult,
                    Some("Grep"),
                    "src/webhook.ts:12: export async function handleWebhook"
                ),
                (Role::Assistant, None, "重试要保证幂等，先按事件 ID 去重。"),
                (Role::User, None, "好，按事件 ID 去重"),
                (
                    Role::ToolUse,
                    Some("Edit"),
                    "src/webhook.ts\n- await charge(event)\n+ await once(event.id, () => charge(event))"
                ),
                (Role::ToolResult, Some("Edit"), "File edited successfully."),
                (Role::ToolResult, Some("bash"), "$ npm test\n12 passing"),
                (
                    Role::ToolUse,
                    Some("Execute"),
                    "# Run the tests\nnpm test -- webhook"
                ),
                (Role::ToolResult, Some("Execute"), "12 passing"),
            ]
        );
        assert!(parsed.records.iter().all(|r| !r.text.contains("HIDDEN")
            && !r.text.contains("REMINDER")
            && !r.text.contains("THINKING")
            && !r.text.contains("SUMMARY")));
    }

    #[test]
    fn subagents_side_chats_and_exec_runs() {
        let sub = parse_and_check(&Droid, &file(SUB));
        assert_eq!(sub.state.meta.kind.as_deref(), Some("subagent"));
        assert_eq!(sub.state.meta.parent.as_deref(), Some(MAIN));
        assert_eq!(
            sub.state.meta.title.as_deref(),
            Some("Find webhook callers (worker)")
        );
        assert_eq!(
            resume_command(
                SUB,
                Some("subagent"),
                Some("/Users/alice/work/shop-api"),
                Some(MAIN)
            ),
            Some(format!(
                "cd /Users/alice/work/shop-api && droid --resume {MAIN}"
            ))
        );

        // The placeholder title gives way to the first prompt.
        let exec = parse_and_check(&Droid, &file(EXEC));
        assert_eq!(exec.state.meta.kind.as_deref(), Some("exec"));
        assert_eq!(
            exec.state.meta.title.as_deref(),
            Some("Summarize the open TODOs in src/")
        );

        // A side chat copies the history up to the message it was opened at.
        let side = fixture_root().join(format!("sessions/btw/{SIDE}.jsonl"));
        let side = parse_and_check(&Droid, &side);
        assert_eq!(side.state.meta.kind.as_deref(), Some("fork"));
        assert_eq!(side.state.meta.parent.as_deref(), Some(MAIN));
        assert_eq!(
            view(&side),
            vec![
                (Role::User, None, "重试的间隔多长合适？"),
                (Role::Assistant, None, "一秒、五秒、三十秒，逐次拉长。"),
            ]
        );
    }

    #[test]
    fn continuing_a_file_matches_one_pass() {
        let text = std::fs::read_to_string(file(MAIN)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(format!("{MAIN}.jsonl"));
        std::fs::copy(
            settings_path(&file(MAIN)),
            dir.path().join(format!("{MAIN}.settings.json")),
        )
        .unwrap();
        let cut = text.match_indices('\n').nth(4).unwrap().0 + 1;
        std::fs::write(&path, &text[..cut]).unwrap();
        let first = parse_jsonl(&Droid, &path, 0, FileState::default()).unwrap();
        std::fs::write(&path, &text).unwrap();
        let second = parse_jsonl(&Droid, &path, first.end, first.state).unwrap();
        let whole = parse_jsonl(&Droid, &file(MAIN), 0, FileState::default()).unwrap();
        let key = |r: &crate::index::source::Rec| (r.seq, r.role, r.tool.clone(), r.text.clone());
        let joined: Vec<_> = first
            .records
            .iter()
            .chain(&second.records)
            .map(key)
            .collect();
        let once: Vec<_> = whole.records.iter().map(key).collect();
        assert_eq!(joined, once);
        assert_eq!(second.state.meta, whole.state.meta);
    }

    #[test]
    fn images_in_prompts_and_tool_results() {
        let line = r#"{"type":"message","id":"m1","timestamp":"2026-03-08T09:00:00.000Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"screenshot"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgoAAAA="}}]},{"type":"image","source":{"type":"base64","media_type":"image/jpeg","data":"/9j/AAAA"}},{"type":"text","text":"<system-reminder>REMINDER</system-reminder>what is wrong here"}]}}"#;
        let items = items_of_line(&Droid, line.as_bytes());
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].role, Role::ToolResult);
        assert_eq!(items[0].text, "screenshot\n[image]");
        assert_eq!(
            items[0].images[0].at,
            "/message/content/0/content/1/source/data"
        );
        assert_eq!(items[1].text, "what is wrong here");
        assert_eq!(items[1].images[0].at, "/message/content/1/source/data");
        assert_eq!(items[1].images[0].media_type, "image/jpeg");
    }

    #[test]
    fn placeholders_and_injected_text() {
        for t in [
            "New Session",
            "",
            "[Fork] New Session",
            "Generating title…",
            "Untitled",
        ] {
            assert!(placeholder(t), "{t}");
        }
        assert!(!placeholder("[Fork] 给支付回调加重试"));
        assert_eq!(user_text("<system-reminder>x</system-reminder>  "), None);
        assert_eq!(
            user_text("修一下<[SYSTEM] note> 这个<system-notification>n</system-notification>")
                .as_deref(),
            Some("修一下 这个")
        );
    }
}
