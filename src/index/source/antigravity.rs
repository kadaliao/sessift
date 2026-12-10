//! Antigravity CLI (`agy`, data in `~/.gemini/antigravity-cli`). Each conversation keeps its
//! steps in `conversations/<id>.db` (SQLite, one protobuf row per step) and also writes them
//! as JSON lines to `brain/<id>/.system_generated/logs/transcript_full.jsonl`, which is what
//! is parsed here. The workspace and the parent conversation come from the conversation's
//! database (`trajectory_metadata_blob`); titles are kept apart, in
//! `conversation_summaries.db`, and the ingest applies them as names. Format notes:
//! docs/formats.md.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::pb::{Field, Fields};
use super::{Item, JsonlFormat, Meta, Role, key_values, percent_decode, plain, time_ms};

pub struct Antigravity;

/// Where a conversation's transcript sits under its `brain/<id>` directory.
const TRANSCRIPT: &str = ".system_generated/logs/transcript_full.jsonl";

#[derive(Default, Serialize, Deserialize)]
pub struct State {
    /// Tools the last response called whose results have not come yet, in call order: the
    /// `GENERIC` steps after a response are its calls' results, one each, in the same order.
    #[serde(default)]
    pending: VecDeque<String>,
}

/// The CLI's data directory.
pub fn default_root(home: &Path) -> PathBuf {
    home.join(".gemini/antigravity-cli")
}

/// `<root>/brain/<conversation id>/.system_generated/logs/transcript_full.jsonl`.
pub fn discover(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root.join("brain")) else {
        return;
    };
    for entry in entries.flatten() {
        if !super::entry_type(&entry).is_some_and(|t| t.is_dir()) {
            continue;
        }
        let path = entry.path().join(TRANSCRIPT);
        if std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
            out.push(path);
        }
    }
}

/// The data directory a transcript belongs to.
fn root_of(transcript: &Path) -> Option<&Path> {
    // transcript_full.jsonl, logs, .system_generated, <id>, brain, root.
    transcript.ancestors().nth(5)
}

/// `conversation_summaries.db`: the list of conversations the CLI shows, with their titles.
pub fn names_path(root: &Path) -> PathBuf {
    root.join("conversation_summaries.db")
}

/// `(conversation id, title)` of every titled conversation in `conversation_summaries.db`.
pub fn read_names(db: &Path) -> Result<Vec<(String, String)>> {
    let conn = super::open_database(db)?;
    let mut stmt = conn.prepare(
        "SELECT conversation_id, title FROM conversation_summaries
         WHERE conversation_id != '' AND title != ''",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// What a conversation's database says about it.
#[derive(Debug, Default, PartialEq)]
struct Info {
    cwd: Option<String>,
    parent: Option<String>,
    created_ms: Option<i64>,
}

fn conversation_info(db: &Path) -> Option<Info> {
    let conn = super::open_database(db).ok()?;
    let blob: Vec<u8> = conn
        .query_row(
            "SELECT data FROM trajectory_metadata_blob WHERE id = 'main'",
            [],
            |r| r.get(0),
        )
        .optional()
        .ok()??;
    Some(decode_info(&blob))
}

/// `CortexTrajectoryMetadata`: 1 workspaces (1 folder URI), 2 created_at, 5 parent
/// conversation id, 7 workspace URIs.
fn decode_info(blob: &[u8]) -> Info {
    let mut info = Info::default();
    let mut uris = Vec::new();
    let mut folders = Vec::new();
    for (number, field) in Fields(blob) {
        let Field::Bytes(bytes) = field else { continue };
        match number {
            7 => uris.extend(std::str::from_utf8(bytes).ok()),
            1 => folders.extend(Fields(bytes).find_map(|(n, f)| match (n, f) {
                (1, Field::Bytes(b)) => std::str::from_utf8(b).ok(),
                _ => None,
            })),
            5 => {
                info.parent = std::str::from_utf8(bytes)
                    .ok()
                    .filter(|p| !p.is_empty())
                    .map(str::to_string)
            }
            2 => info.created_ms = timestamp_ms(bytes),
            _ => {}
        }
    }
    info.cwd = uris
        .into_iter()
        .chain(folders)
        .find_map(|uri| uri.strip_prefix("file://").map(percent_decode))
        .filter(|cwd| !cwd.is_empty());
    info
}

/// `google.protobuf.Timestamp` (1 seconds, 2 nanos) in milliseconds.
fn timestamp_ms(bytes: &[u8]) -> Option<i64> {
    let (mut secs, mut nanos) = (None, 0);
    for (number, field) in Fields(bytes) {
        match (number, field) {
            (1, Field::Varint(v)) => secs = Some(v as i64),
            (2, Field::Varint(v)) => nanos = v as i64,
            _ => {}
        }
    }
    secs.map(|s| s * 1000 + nanos / 1_000_000)
}

/// `cd '<cwd>' && agy --conversation <id>`; a subagent reopens the conversation that
/// started it.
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
        Some(cwd) => format!("cd {} && agy --conversation {id}", super::sh_quote(cwd)),
        None => format!("agy --conversation {id}"),
    })
}

impl JsonlFormat for Antigravity {
    const SOURCE: &'static str = "antigravity";
    const VERSION: u32 = 2;
    type State = State;

    /// The `brain/<id>` directory's name.
    fn session_id_from_path(&self, path: &Path) -> Option<String> {
        let dir = path.ancestors().nth(3)?.file_name()?.to_str()?;
        (!dir.is_empty()).then(|| dir.to_string())
    }

    fn begin(&self, path: &Path, _state: &mut State, meta: &mut Meta) {
        let info = match (root_of(path), self.session_id_from_path(path)) {
            (Some(root), Some(id)) => {
                conversation_info(&root.join("conversations").join(format!("{id}.db")))
            }
            _ => None,
        };
        if let Some(info) = info {
            if info.cwd.is_some() {
                meta.cwd = info.cwd;
            }
            meta.parent = info.parent;
            if let Some(ts) = info.created_ms {
                meta.saw_time(ts);
            }
        }
        meta.kind = Some(
            if meta.parent.is_some() {
                "subagent"
            } else {
                "main"
            }
            .into(),
        );
    }

    fn line(&self, v: &Value, state: &mut State, meta: &mut Meta, out: &mut Vec<Item>) {
        let ts = time_ms(v.get("created_at"));
        let content = v.get("content").and_then(Value::as_str);
        match v.get("type").and_then(Value::as_str).unwrap_or_default() {
            "USER_INPUT" => {
                if let Some(text) = content.and_then(user_text) {
                    meta.set_title(&text);
                    out.push(Item::new(Role::User, text).at(ts));
                }
            }
            "PLANNER_RESPONSE" => {
                if let Some(model) = v
                    .get("model")
                    .and_then(Value::as_str)
                    .filter(|m| !m.is_empty())
                {
                    meta.extra.insert("model".into(), Value::from(model));
                }
                if let Some(text) = content.filter(|t| !t.trim().is_empty()) {
                    out.push(Item::new(Role::Assistant, text).at(ts));
                }
                state.pending.clear();
                for call in v
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let name = call.get("name").and_then(Value::as_str).unwrap_or_default();
                    let args = call.get("args").unwrap_or(&Value::Null);
                    state.pending.push_back(name.to_string());
                    out.push(
                        Item::new(Role::ToolUse, render_call(name, args))
                            .tool((!name.is_empty()).then(|| name.to_string()))
                            .at(ts),
                    );
                }
            }
            "GENERIC" => {
                let tool = state.pending.pop_front().filter(|t| !t.is_empty());
                let text = content.map(result_text).unwrap_or_default();
                if !text.trim().is_empty() {
                    out.push(Item::new(Role::ToolResult, text).tool(tool).at(ts));
                }
            }
            "SYSTEM_MESSAGE" => {
                // Messages from another conversation: the task a subagent starts with (in
                // its first two steps; the first is sometimes an empty system step), later a
                // subagent's report to the conversation that started it, which comes after
                // a prompt and the call that started the subagent. Notices from the CLI and
                // from background tasks are left out.
                if let Some(text) = content.and_then(from_conversation) {
                    let task = v
                        .get("step_index")
                        .and_then(Value::as_u64)
                        .is_some_and(|i| i <= 1);
                    if task {
                        meta.set_title(&text);
                        out.push(Item::new(Role::User, text).at(ts));
                    } else {
                        out.push(
                            Item::new(Role::ToolResult, text)
                                .tool(Some("message".into()))
                                .at(ts),
                        );
                    }
                }
            }
            // ERROR_MESSAGE (API errors) and anything new.
            _ => {}
        }
    }
}

/// What the user typed: the body of `<USER_REQUEST>` (the CLI wraps every prompt and adds
/// `<ADDITIONAL_METADATA>`, `<USER_SETTINGS_CHANGE>` and the like after it).
fn user_text(content: &str) -> Option<String> {
    const OPEN: &str = "<USER_REQUEST>";
    const CLOSE: &str = "</USER_REQUEST>";
    let body = match content.find(OPEN) {
        Some(start) => {
            let rest = &content[start + OPEN.len()..];
            rest.rfind(CLOSE).map_or(rest, |end| &rest[..end])
        }
        // Something injected rather than typed.
        None if content.trim_start().starts_with('<') => return None,
        None => content,
    };
    let body = body.trim();
    (!body.is_empty()).then(|| body.to_string())
}

/// The body of a message another conversation sent: `[Message] timestamp=… sender=<id>
/// priority=… content=<body>` inside `<SYSTEM_MESSAGE>`. `None` for anything else, such as
/// notices from `system` or from background tasks (`sender=<id>/task-<n>`).
fn from_conversation(content: &str) -> Option<String> {
    let header = &content[content.find("[Message] ")?..];
    let sender = header
        .split_whitespace()
        .find_map(|w| w.strip_prefix("sender="))?;
    let is_id = sender.len() == 36 && sender.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    if !is_id {
        return None;
    }
    let body = &header[header.find(" content=")? + " content=".len()..];
    let body = body
        .rfind("</SYSTEM_MESSAGE>")
        .map_or(body, |end| &body[..end]);
    let body = body.trim();
    (!body.is_empty()).then(|| body.to_string())
}

/// A tool's output without the `Created At:` / `Completed At:` lines the CLI puts first.
fn result_text(content: &str) -> &str {
    let mut rest = content;
    for prefix in ["Created At: ", "Completed At: "] {
        if let Some(after) = rest.strip_prefix(prefix) {
            rest = after.split_once('\n').map_or("", |(_, r)| r);
        }
    }
    rest
}

/// A readable rendering of a tool call's arguments.
pub fn render_call(name: &str, args: &Value) -> String {
    let Some(obj) = args.as_object() else {
        return plain(args);
    };
    let s = |key: &str| obj.get(key).map(plain).unwrap_or_default();
    let has = |key: &str| !s(key).is_empty();
    let list = |key: &str| obj.get(key).and_then(Value::as_array).into_iter().flatten();
    let with_summary = |body: String| {
        if has("toolSummary") {
            format!("# {}\n{body}", s("toolSummary"))
        } else {
            body
        }
    };
    match name {
        "run_command" if has("CommandLine") => with_summary(s("CommandLine")),
        "read_file" if has("Path") => {
            let mut out = s("Path");
            if has("StartLine") || has("EndLine") {
                out.push_str(&format!(" {}-{}", s("StartLine"), s("EndLine")));
            }
            out
        }
        "write_file" if has("Path") => format!("{}\n{}", s("Path"), s("Content")),
        "edit_file" if has("Path") => {
            let mut out = s("Path");
            let edit = |out: &mut String, e: &Value| {
                let f = |k: &str| e.get(k).map(plain).unwrap_or_default();
                out.push_str(&format!("\n- {}\n+ {}", f("Target"), f("Replacement")));
            };
            if has("Target") || has("Replacement") {
                edit(&mut out, args);
            }
            for e in list("Edits") {
                edit(&mut out, e);
            }
            out
        }
        "search_web" if has("query") => [s("query"), s("domain")]
            .into_iter()
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        "call_mcp_tool" if has("ToolName") => {
            let input = obj.get("Arguments").map(key_values).unwrap_or_default();
            format!("{}/{}\n{input}", s("ServerName"), s("ToolName"))
                .trim()
                .to_string()
        }
        "invoke_subagent" => format!("{}\n{}", s("TypeName"), s("Prompt"))
            .trim()
            .to_string(),
        "send_message" => format!("{}\n{}", s("Recipient"), s("Message"))
            .trim()
            .to_string(),
        "generate_image" | "schedule" if has("Prompt") => s("Prompt"),
        "update_steps" => list("steps")
            .map(|t| {
                let f = |k: &str| t.get(k).map(plain).unwrap_or_default();
                format!("[{}] {}", f("status"), f("title"))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        "ask_question" => {
            let mut lines = Vec::new();
            for q in list("questions") {
                lines.push(q.get("question").map(plain).unwrap_or_default());
                for o in q
                    .get("options")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    lines.push(format!("- {}", plain(o)));
                }
            }
            lines.join("\n")
        }
        _ => {
            let mut rest = obj.clone();
            rest.remove("toolSummary");
            with_summary(key_values(&Value::Object(rest)))
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::index::source::testutil::parse_and_check;
    use crate::index::source::{FileState, parse_jsonl};

    /// The fixture data directory (its databases are built from SQL by [`build_dbs`]).
    fn fixture_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/home/.gemini/antigravity-cli")
    }

    pub const MAIN: &str = "7a1c0e52-3b4d-4e6f-8a9b-0c1d2e3f4a01";
    pub const CHILD: &str = "7a1c0e52-3b4d-4e6f-8a9b-0c1d2e3f4a02";

    /// Build the databases under `root` from the SQL in tests/fixtures/home-db.
    pub fn build_dbs(root: &Path) {
        let sql = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/home-db/.gemini/antigravity-cli");
        let files = [
            format!("conversations/{MAIN}.db"),
            format!("conversations/{CHILD}.db"),
            "conversation_summaries.db".to_string(),
        ];
        for file in files {
            let db = root.join(&file);
            std::fs::create_dir_all(db.parent().unwrap()).unwrap();
            let script = std::fs::read_to_string(sql.join(format!("{file}.sql"))).unwrap();
            rusqlite::Connection::open(db)
                .unwrap()
                .execute_batch(&script)
                .unwrap();
        }
    }

    fn copy_root() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("antigravity-cli");
        for id in [MAIN, CHILD] {
            let from = fixture_root().join("brain").join(id).join(TRANSCRIPT);
            let to = root.join("brain").join(id).join(TRANSCRIPT);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(from, to).unwrap();
        }
        build_dbs(&root);
        (dir, root)
    }

    fn transcript(root: &Path, id: &str) -> PathBuf {
        root.join("brain").join(id).join(TRANSCRIPT)
    }

    #[test]
    fn conversation_records_meta_and_tool_names() {
        let (_dir, root) = copy_root();
        let mut found = Vec::new();
        discover(&root, &mut found);
        found.sort();
        assert_eq!(
            found,
            vec![transcript(&root, MAIN), transcript(&root, CHILD)]
        );

        let parsed = parse_and_check(&Antigravity, &transcript(&root, MAIN));
        let meta = &parsed.state.meta;
        assert_eq!(meta.session_id.as_deref(), Some(MAIN));
        assert_eq!(meta.cwd.as_deref(), Some("/Users/alice/work/blog posts"));
        assert_eq!(meta.kind.as_deref(), Some("main"));
        assert_eq!(meta.parent, None);
        assert_eq!(
            meta.title.as_deref(),
            Some("把博客的发布脚本改成先备份再上传")
        );
        assert_eq!(meta.extra["model"], "example-model-1");
        // Created before its first step.
        assert_eq!(meta.started_ms, Some(1_772_355_599_000));

        let view: Vec<_> = parsed
            .records
            .iter()
            .map(|r| (r.role, r.tool.as_deref(), r.text.as_str()))
            .collect();
        assert_eq!(
            view,
            vec![
                (Role::User, None, "把博客的发布脚本改成先备份再上传"),
                (Role::Assistant, None, "先看看现在的脚本。"),
                (
                    Role::ToolUse,
                    Some("read_file"),
                    "/Users/alice/work/blog posts/deploy.sh"
                ),
                (
                    Role::ToolUse,
                    Some("run_command"),
                    "# List backups\nls backups/"
                ),
                (
                    Role::ToolResult,
                    Some("read_file"),
                    "1: rsync -a public/ host:/srv/blog/"
                ),
                (
                    Role::ToolResult,
                    Some("run_command"),
                    "Command exited with code 0."
                ),
                (Role::User, None, "如果上传到一半失败怎么办？"),
                (Role::Assistant, None, "在那之前回滚还来得及"),
                (
                    Role::ToolUse,
                    Some("edit_file"),
                    "/Users/alice/work/blog posts/deploy.sh\n- rsync -a\n+ cp -r public backups/ && rsync -a"
                ),
                (
                    Role::ToolResult,
                    Some("edit_file"),
                    "Made 1 replacement in deploy.sh."
                ),
                // The subagent's report; the background task's notice is left out.
                (
                    Role::ToolResult,
                    Some("message"),
                    "说明写好了：备份放在 backups/ 下，按日期命名。"
                ),
            ]
        );
        // Two prompts and two replies.
        assert_eq!(parsed.state.messages, 4);
    }

    #[test]
    fn subagent_follows_its_parent() {
        let (_dir, root) = copy_root();
        let parsed = parse_and_check(&Antigravity, &transcript(&root, CHILD));
        let meta = &parsed.state.meta;
        assert_eq!(meta.kind.as_deref(), Some("subagent"));
        assert_eq!(meta.parent.as_deref(), Some(MAIN));
        // Its task, sent by the parent, is its prompt.
        assert_eq!(
            meta.title.as_deref(),
            Some("为发布脚本写一段说明，讲清楚备份放在哪里")
        );
        assert_eq!(parsed.records[0].role, Role::User);
        assert_eq!(parsed.records.len(), 2);
        assert_eq!(
            resume_command(CHILD, meta.kind.as_deref(), meta.cwd.as_deref(), Some(MAIN)),
            Some(format!(
                "cd '/Users/alice/work/blog posts' && agy --conversation {MAIN}"
            ))
        );
        assert_eq!(
            resume_command(MAIN, Some("main"), None, None),
            Some(format!("agy --conversation {MAIN}"))
        );
    }

    #[test]
    fn titles_come_from_the_summaries() {
        let (_dir, root) = copy_root();
        let names = read_names(&names_path(&root)).unwrap();
        assert_eq!(
            names,
            vec![(MAIN.to_string(), "博客发布前先备份".to_string())]
        );
    }

    #[test]
    fn without_its_database_the_transcript_still_parses() {
        let (_dir, root) = copy_root();
        std::fs::remove_dir_all(root.join("conversations")).unwrap();
        let parsed = parse_and_check(&Antigravity, &transcript(&root, MAIN));
        assert_eq!(parsed.state.meta.cwd, None);
        assert_eq!(parsed.state.meta.kind.as_deref(), Some("main"));
        assert_eq!(parsed.records.len(), 11);
    }

    #[test]
    fn continues_where_the_last_run_stopped() {
        let (_dir, root) = copy_root();
        let path = transcript(&root, MAIN);
        let text = std::fs::read_to_string(&path).unwrap();
        // Stop right after the response with two calls: their results come in the next run.
        let cut = text.match_indices('\n').nth(1).unwrap().0 + 1;
        std::fs::write(&path, &text[..cut]).unwrap();
        let first = parse_jsonl(&Antigravity, &path, 0, FileState::default()).unwrap();
        std::fs::write(&path, &text).unwrap();
        let saved: FileState =
            serde_json::from_value(serde_json::to_value(&first.state).unwrap()).unwrap();
        let second = parse_jsonl(&Antigravity, &path, first.end, saved).unwrap();
        let whole = parse_jsonl(&Antigravity, &path, 0, FileState::default()).unwrap();
        let both: Vec<_> = first
            .records
            .iter()
            .chain(&second.records)
            .map(|r| (r.role, r.tool.clone(), r.text.clone()))
            .collect();
        let all: Vec<_> = whole
            .records
            .iter()
            .map(|r| (r.role, r.tool.clone(), r.text.clone()))
            .collect();
        assert_eq!(both, all);
    }

    #[test]
    fn user_text_and_results() {
        assert_eq!(
            user_text("<USER_REQUEST>\n修一下 </USER_REQUEST> 这个标签\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nx\n</ADDITIONAL_METADATA>")
                .as_deref(),
            Some("修一下 </USER_REQUEST> 这个标签")
        );
        assert_eq!(user_text("<SKILL>\nbody\n</SKILL>"), None);
        assert_eq!(user_text("plain"), Some("plain".into()));
        assert_eq!(user_text("<USER_REQUEST>\n \n</USER_REQUEST>"), None);
        assert_eq!(
            result_text("Created At: a\nCompleted At: b\nCommand exited with code 0."),
            "Command exited with code 0."
        );
        assert_eq!(result_text("OK"), "OK");
    }

    #[test]
    fn messages_between_conversations() {
        let wrap = |sender: &str, body: &str| {
            format!(
                "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp=2026-03-01T09:01:40Z sender={sender} priority=MESSAGE_PRIORITY_HIGH content={body}\n</SYSTEM_MESSAGE>"
            )
        };
        assert_eq!(
            from_conversation(&wrap(MAIN, "写一段说明\n第二行")).as_deref(),
            Some("写一段说明\n第二行")
        );
        assert_eq!(
            from_conversation(&wrap(&format!("{MAIN}/task-3"), "done")),
            None
        );
        assert_eq!(
            from_conversation(&wrap("system", "[Notice] restarted")),
            None
        );
        assert_eq!(from_conversation("plain text"), None);

        // A subagent whose first step is an empty system message gets its task in step 1;
        // later messages are reports.
        let step = |i: u64, content: &str| {
            serde_json::json!({"step_index": i, "type": "SYSTEM_MESSAGE", "status": "DONE",
                "created_at": "2026-03-01T09:01:40Z", "content": content})
        };
        let mut meta = Meta::default();
        let mut out = Vec::new();
        let mut state = State::default();
        Antigravity.line(&step(0, ""), &mut state, &mut meta, &mut out);
        Antigravity.line(
            &step(1, &wrap(MAIN, "上传两段视频")),
            &mut state,
            &mut meta,
            &mut out,
        );
        Antigravity.line(
            &step(7, &wrap(MAIN, "再传一段")),
            &mut state,
            &mut meta,
            &mut out,
        );
        let roles: Vec<_> = out.iter().map(|i| (i.role, i.text.as_str())).collect();
        assert_eq!(
            roles,
            [(Role::User, "上传两段视频"), (Role::ToolResult, "再传一段")]
        );
        assert_eq!(meta.title.as_deref(), Some("上传两段视频"));
    }

    #[test]
    fn call_rendering() {
        let r = |name: &str, args: &str| render_call(name, &serde_json::from_str(args).unwrap());
        assert_eq!(
            r("read_file", r#"{"Path":"/a.rs","StartLine":3,"EndLine":9}"#),
            "/a.rs 3-9"
        );
        assert_eq!(
            r(
                "edit_file",
                r#"{"Path":"/a.rs","Edits":[{"Target":"x","Replacement":"y"},{"Target":"1","Replacement":"2"}]}"#
            ),
            "/a.rs\n- x\n+ y\n- 1\n+ 2"
        );
        assert_eq!(
            r(
                "call_mcp_tool",
                r#"{"ServerName":"notes","ToolName":"find","Arguments":{"q":"rsync"}}"#
            ),
            "notes/find\nq: rsync"
        );
        assert_eq!(
            r(
                "update_steps",
                r#"{"steps":[{"status":"pending","title":"Back up"}]}"#
            ),
            "[pending] Back up"
        );
        assert_eq!(
            r(
                "manage_task",
                r#"{"Action":"kill","TaskId":"task-3","toolSummary":"Stop it"}"#
            ),
            "# Stop it\nAction: kill\nTaskId: task-3"
        );
    }

    #[test]
    fn metadata_blob() {
        // 7: two workspace URIs, 5: parent, 2: created_at {1: seconds, 2: nanos}.
        let mut blob = Vec::new();
        let mut field = |n: u8, bytes: &[u8]| {
            blob.push(n << 3 | 2);
            blob.push(bytes.len() as u8);
            blob.extend_from_slice(bytes);
        };
        field(7, b"file:///Users/alice/a%20b");
        field(7, b"file:///Users/alice/c");
        field(5, b"parent-1");
        field(
            2,
            &[
                0x08, 0x80, 0xfd, 0x8f, 0xcd, 0x06, 0x10, 0x80, 0x84, 0xaf, 0x5f,
            ],
        );
        let info = decode_info(&blob);
        assert_eq!(info.cwd.as_deref(), Some("/Users/alice/a b"));
        assert_eq!(info.parent.as_deref(), Some("parent-1"));
        assert_eq!(info.created_ms, Some(1_772_355_200_200));
        // Malformed bytes end the fields instead of failing.
        assert_eq!(decode_info(&[0x3a, 0x7f, 0x61]), Info::default());
    }
}
