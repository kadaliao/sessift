//! Cursor CLI (`cursor-agent`, data in `~/.cursor`). Each chat is a directory
//! `chats/<md5 of the cwd>/<chat id>/` holding `store.db` and `meta.json`; sessions started
//! over ACP (editors) live in `acp-sessions/<id>/`. Format notes: docs/formats.md.
//!
//! `store.db` is a content-addressed blob store (SQLite tables `blobs` and `meta`). The meta
//! row names the conversation's root blob, a protobuf message whose fields point at more
//! blobs: the messages sent to the model (JSON, one blob each), older messages moved to
//! summary archives, and the turns with their times. Every change writes a new root, so a
//! changed chat is read again whole. A record's locator is its message's position in the
//! history (archived messages first) and its part within the message.

use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::OptionalExtension;
use serde_json::Value;

use super::pb::{Field, Fields};
use super::{FileParse, Item, Meta, Rec, Role, SessionUpdate, key_values, plain, text_blocks};

pub const SOURCE: &str = "cursor";
pub const VERSION: u32 = 1;

/// Context Cursor puts into user messages (its exporter removes the same tags).
const INJECTED_TAGS: &[&str] = &[
    "user_info",
    "project_layout",
    "rules",
    "always_applied_workspace_rules",
    "agent_requestable_workspace_rules",
    "user_rules",
    "agent_skills",
    "available_skills",
    "cloud_instructions",
    "cloud_task_instructions",
    "open_and_recently_viewed_files",
    "system_reminder",
    "system-reminder",
    "instructions_update",
    "mcp_instructions",
    "mcp_file_system",
    "mcp_file_system_servers",
    "git_status",
    "agent_transcripts",
    "cursor_rules_context",
    "attached_files",
    "system_notification",
    "task_notification",
    "agent_notification",
];

/// The name Cursor gives a chat until it has a real one.
const PLACEHOLDER_NAME: &str = "New Agent";

/// The Cursor config directory: `$CURSOR_CONFIG_DIR`, else `$XDG_CONFIG_HOME/cursor`, else
/// `~/.cursor` (blank values count as unset, as in Cursor).
pub fn default_root(home: &Path) -> PathBuf {
    let var =
        |name: &str| std::env::var_os(name).filter(|v| !v.to_string_lossy().trim().is_empty());
    if let Some(dir) = var("CURSOR_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(xdg) = var("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("cursor");
    }
    home.join(".cursor")
}

/// `<root>/chats/<bucket>/<chat id>/store.db` and `<root>/acp-sessions/<id>/store.db`.
pub fn discover(root: &Path, out: &mut Vec<PathBuf>) {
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
    let mut push = |dir: PathBuf| {
        let db = dir.join("store.db");
        if std::fs::metadata(&db).is_ok_and(|m| m.is_file()) {
            out.push(db);
        }
    };
    for bucket in dirs(&root.join("chats")) {
        for chat in dirs(&bucket) {
            push(chat);
        }
    }
    for session in dirs(&root.join("acp-sessions")) {
        push(session);
    }
}

/// `meta.json` beside a chat's `store.db`: title, cwd and times, rewritten when the chat
/// changes.
pub fn meta_path(db: &Path) -> PathBuf {
    db.with_file_name("meta.json")
}

fn is_acp(db: &Path) -> bool {
    db.parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .is_some_and(|n| n == "acp-sessions")
}

/// `cd '<cwd>' && cursor-agent --resume <chat id>`: `--resume` only finds chats of the
/// current directory. A subagent reopens the chat that started it. Sessions started over
/// ACP cannot be resumed from the command line.
pub fn resume_command(
    session_id: &str,
    kind: Option<&str>,
    cwd: Option<&str>,
    path: &str,
    parent: Option<&str>,
) -> Option<String> {
    if is_acp(Path::new(path)) {
        return None;
    }
    let id = if kind == Some("subagent") {
        parent?
    } else {
        session_id
    };
    Some(match cwd {
        Some(cwd) => format!("cd {} && cursor-agent --resume {id}", super::sh_quote(cwd)),
        None => format!("cursor-agent --resume {id}"),
    })
}

/// What a chat's `store.db` holds, as far as it is read here.
struct Chat {
    /// The `meta` row: name, creation time, subagent details.
    meta: Value,
    /// The history: archived messages, then the current ones. `Null` where a blob is
    /// missing or unreadable, so positions stay put.
    messages: Vec<Value>,
    /// Each agent turn's prompt and when it was sent.
    turns: Vec<(String, i64)>,
    started_ms: Option<i64>,
    bad: u32,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// The chat in a `store.db`; `None` while it has no conversation.
fn load(db: &Path) -> Result<Option<Chat>> {
    let conn = super::open_database(db)?;
    let meta = conn
        .query_row("SELECT value FROM meta WHERE key = '0'", [], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
        .and_then(|h| unhex(&h))
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .unwrap_or(Value::Null);
    let Some(root_id) = meta
        .get("latestRootBlobId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    else {
        return Ok(None);
    };
    let mut stmt = conn.prepare("SELECT data FROM blobs WHERE id = ?1")?;
    let mut blob = |id: &str| -> Option<Vec<u8>> {
        stmt.query_row([id.to_ascii_lowercase()], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    };
    let Some(root) = blob(root_id) else {
        return Ok(None);
    };
    let mut chat = Chat {
        meta: Value::Null,
        messages: Vec::new(),
        turns: Vec::new(),
        started_ms: None,
        bad: 0,
    };
    let mut current = Vec::new();
    let mut archives = Vec::new();
    let mut turns = Vec::new();
    // ConversationStateStructure: 1 messages (JSON blobs), 8 turns, 13 summary archives,
    // 26 conversation started (ms).
    for (number, field) in Fields(&root) {
        match (number, field) {
            (1, Field::Bytes(id)) => current.push(hex(id)),
            (8, Field::Bytes(id)) => turns.push(hex(id)),
            (13, Field::Bytes(id)) => archives.push(hex(id)),
            (26, Field::Varint(ms)) => chat.started_ms = Some(ms as i64),
            _ => {}
        }
    }
    // ConversationSummaryArchive: 1 the messages it replaced (JSON blobs).
    let mut ids = Vec::new();
    for archive in archives {
        let Some(bytes) = blob(&archive) else {
            chat.bad += 1;
            continue;
        };
        for (number, field) in Fields(&bytes) {
            if let (1, Field::Bytes(id)) = (number, field) {
                ids.push(hex(id));
            }
        }
    }
    ids.extend(current);
    for id in ids {
        let message = blob(&id).and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        if message.is_none() {
            chat.bad += 1;
        }
        chat.messages.push(message.unwrap_or(Value::Null));
    }
    // ConversationTurnStructure 1 → AgentConversationTurnStructure 1 → UserMessage blob:
    // 1 text (or 18, a blob with it), 25 sent at (ms).
    for turn in turns {
        let Some(turn) = blob(&turn) else { continue };
        let Some(agent_turn) = Fields(&turn).find_map(|(n, f)| match (n, f) {
            (1, Field::Bytes(b)) => Some(b),
            _ => None,
        }) else {
            continue;
        };
        let Some(user) = Fields(agent_turn).find_map(|(n, f)| match (n, f) {
            (1, Field::Bytes(id)) => Some(hex(id)),
            _ => None,
        }) else {
            continue;
        };
        let Some(user) = blob(&user) else { continue };
        let (mut text, mut sent) = (String::new(), None);
        for (number, field) in Fields(&user) {
            match (number, field) {
                (1, Field::Bytes(b)) => text = String::from_utf8_lossy(b).into_owned(),
                (18, Field::Bytes(id)) if text.is_empty() => {
                    if let Some(b) = blob(&hex(id)) {
                        text = String::from_utf8_lossy(&b).into_owned();
                    }
                }
                (25, Field::Varint(ms)) => sent = Some(ms as i64),
                _ => {}
            }
        }
        if let Some(sent) = sent {
            chat.turns.push((text, sent));
        }
    }
    chat.meta = meta;
    Ok(Some(chat))
}

/// Cursor's reading of a stored creation time: seconds, milliseconds, microseconds or
/// nanoseconds.
fn normalize_ms(v: Option<&Value>) -> Option<i64> {
    let t = v?.as_f64().filter(|t| t.is_finite() && *t > 0.0)?;
    Some(if t < 1e11 {
        t * 1000.0
    } else if (1e14..1e17).contains(&t) {
        t / 1000.0
    } else if t >= 1e17 {
        t / 1e6
    } else {
        t
    } as i64)
}

/// The chat's name, unless it is still the placeholder.
fn chat_name(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty() && *n != PLACEHOLDER_NAME)
        .map(str::to_string)
}

pub fn parse(db: &Path, _state: Option<&str>) -> Result<FileParse> {
    let mut parse = FileParse {
        sessions: Vec::new(),
        gone: Vec::new(),
        full: true,
        state: Value::Null,
        end: 0,
        bad_lines: 0,
    };
    let Some(chat) = load(db)? else {
        return Ok(parse);
    };
    parse.bad_lines = chat.bad;
    let sidecar = std::fs::read(meta_path(db))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .unwrap_or(Value::Null);
    let id = db
        .parent()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut meta = Meta {
        session_id: Some(id),
        cwd: sidecar
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
            .map(str::to_string),
        ..Meta::default()
    };
    let name = chat_name(&chat.meta, "name").or_else(|| chat_name(&sidecar, "title"));
    let parent = chat
        .meta
        .pointer("/subagentInfo/parentAgentId")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty());
    meta.kind = Some(
        if parent.is_some() {
            "subagent"
        } else if name.as_deref().is_some_and(|n| n.ends_with(" (forked)")) {
            // `/fork` copies the whole chat and names the copy so; it keeps no link back.
            "fork"
        } else {
            "main"
        }
        .into(),
    );
    meta.parent = parent.map(str::to_string);
    if let Some(name) = &name {
        meta.set_title(name);
    }
    if let Some(model) = chat
        .meta
        .get("lastUsedModel")
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty())
    {
        meta.extra.insert("model".into(), Value::from(model));
    }
    let created = normalize_ms(chat.meta.get("createdAt"))
        .or_else(|| normalize_ms(sidecar.get("createdAtMs")));
    for ts in [
        created,
        chat.started_ms,
        normalize_ms(sidecar.get("updatedAtMs")),
    ]
    .into_iter()
    .flatten()
    {
        meta.saw_time(ts);
    }

    let mut records = Vec::new();
    let mut messages = 0;
    let mut turn_ms = chat.started_ms.or(created).unwrap_or(0);
    let mut next_turn = 0;
    for (pos, message) in chat.messages.iter().enumerate() {
        for (part, item) in items(message).into_iter().enumerate() {
            if item.role == Role::User {
                // Messages carry no times; a prompt takes its turn's.
                if let Some(k) = chat.turns[next_turn..]
                    .iter()
                    .position(|(text, _)| same_prompt(text, &item.text))
                {
                    turn_ms = chat.turns[next_turn + k].1;
                    next_turn += k + 1;
                }
                if meta.title.is_none() {
                    meta.set_title(&item.text);
                }
            }
            if item.role.is_message() {
                messages += 1;
            }
            meta.saw_time(turn_ms);
            records.push(Rec {
                seq: records.len() as u32,
                pos: pos as u64,
                len: 0,
                part: part.min(u16::MAX as usize) as u16,
                ts: turn_ms,
                role: item.role,
                tool: item.tool,
                text: item.text,
            });
        }
    }
    let total = records.len() as u32;
    parse.sessions.push(SessionUpdate {
        meta,
        from_seq: 0,
        records,
        total,
        messages,
    });
    Ok(parse)
}

fn same_prompt(turn_text: &str, record: &str) -> bool {
    let turn = user_text(turn_text).unwrap_or_else(|| turn_text.trim().to_string());
    crate::text::collapse_ws(&turn) == crate::text::collapse_ws(record)
}

/// Records by `(pos, _, part)`, reading the chat again.
pub fn read_items(
    db: &Path,
    _session_id: &str,
    spans: &[(u64, u32, u16)],
) -> Result<Vec<Option<Item>>> {
    let messages = load(db)?.map(|c| c.messages).unwrap_or_default();
    Ok(spans
        .iter()
        .map(|&(pos, _, part)| {
            let message = messages.get(pos as usize)?;
            items(message).into_iter().nth(part as usize)
        })
        .collect())
}

/// The records of one message. System messages, compaction summaries, reasoning and the
/// context Cursor adds to user messages yield none.
fn items(message: &Value) -> Vec<Item> {
    let mut out = Vec::new();
    if message
        .pointer("/providerOptions/cursor/isSummary")
        .and_then(Value::as_bool)
        == Some(true)
    {
        return out;
    }
    let content = message.get("content").unwrap_or(&Value::Null);
    let parts = || content.as_array().into_iter().flatten();
    let part_type = |p: &Value| p.get("type").and_then(Value::as_str).map(str::to_string);
    match message
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "user" => {
            if let Some(text) = user_text(&text_blocks(content)) {
                out.push(Item::new(Role::User, text));
            }
        }
        "assistant" => {
            let text = strip_tags(&text_blocks(content), &["think", "thinking"]);
            let text = text.trim();
            if !text.is_empty() {
                out.push(Item::new(Role::Assistant, text));
            }
            for part in parts().filter(|p| part_type(p).as_deref() == Some("tool-call")) {
                let name = part.get("toolName").and_then(Value::as_str);
                let args = part
                    .get("args")
                    .or_else(|| part.get("input"))
                    .unwrap_or(&Value::Null);
                out.push(
                    Item::new(Role::ToolUse, render_args(args))
                        .tool(name.filter(|n| !n.is_empty()).map(str::to_string)),
                );
            }
        }
        "tool" => {
            for part in parts().filter(|p| part_type(p).as_deref() == Some("tool-result")) {
                let name = part.get("toolName").and_then(Value::as_str);
                out.push(
                    Item::new(Role::ToolResult, result_text(part))
                        .tool(name.filter(|n| !n.is_empty()).map(str::to_string)),
                );
            }
        }
        _ => {}
    }
    out
}

/// What the user typed: the message without the context Cursor adds, the body of
/// `<user_query>` when there is one; `None` when nothing is left.
fn user_text(raw: &str) -> Option<String> {
    super::grok::user_text(&strip_tags(raw, INJECTED_TAGS))
}

/// `s` without any `<tag …>…</tag>` of the given names.
fn strip_tags(s: &str, tags: &[&str]) -> String {
    let mut out = s.to_string();
    for tag in tags {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        let mut from = 0;
        while let Some(i) = out[from..].find(&open).map(|i| i + from) {
            let after = out[i + open.len()..].chars().next();
            if !after.is_some_and(|c| c == '>' || c.is_whitespace()) {
                from = i + open.len();
                continue;
            }
            let Some(end) = out[i..].find(&close).map(|e| i + e + close.len()) else {
                break;
            };
            out.replace_range(i..end, "");
            from = i;
        }
    }
    out
}

/// A tool call's arguments: the command of a shell call, else one `key: value` per line.
fn render_args(args: &Value) -> String {
    if let Some(command) = args.get("command").and_then(Value::as_str) {
        return match args.get("description").and_then(Value::as_str) {
            Some(d) if !d.is_empty() => format!("# {d}\n{command}"),
            _ => command.to_string(),
        };
    }
    key_values(args)
}

/// A tool result's text, whichever AI SDK shape it has: `output: {type, value}` or `result`.
fn result_text(part: &Value) -> String {
    let value_text = |v: &Value| match v {
        Value::Array(_) => {
            let text = text_blocks(v);
            if text.is_empty() { plain(v) } else { text }
        }
        other => plain(other),
    };
    if let Some(output) = part.get("output") {
        let value = output.get("value").unwrap_or(&Value::Null);
        return match output.get("type").and_then(Value::as_str) {
            Some("text" | "error-text" | "json" | "error-json" | "content") => value_text(value),
            _ => value_text(output),
        };
    }
    part.get("result")
        .or_else(|| part.get("content"))
        .map(value_text)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: &str = "4b8e2f10-6c3d-4a1e-9f20-7d5c3b1a0e01";
    const CHILD: &str = "4b8e2f10-6c3d-4a1e-9f20-7d5c3b1a0e02";
    const ACP: &str = "4b8e2f10-6c3d-4a1e-9f20-7d5c3b1a0e03";
    /// md5 of `/Users/alice/work/garden`, Cursor's directory for chats started there.
    const BUCKET: &str = "11935ad31c3dac0ccf81b30cfe7b7ca7";

    /// The fixture config directory, its databases built from the SQL in
    /// tests/fixtures/home-db and its `meta.json` files copied.
    fn fixture_root() -> (tempfile::TempDir, PathBuf) {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(".cursor");
        for chat in [
            format!("chats/{BUCKET}/{MAIN}"),
            format!("chats/{BUCKET}/{CHILD}"),
            format!("acp-sessions/{ACP}"),
        ] {
            let to = root.join(&chat);
            std::fs::create_dir_all(&to).unwrap();
            let sql = std::fs::read_to_string(manifest.join(format!(
                "tests/fixtures/home-db/.cursor/{chat}/store.db.sql"
            )))
            .unwrap();
            rusqlite::Connection::open(to.join("store.db"))
                .unwrap()
                .execute_batch(&sql)
                .unwrap();
            std::fs::copy(
                manifest.join(format!("tests/fixtures/home/.cursor/{chat}/meta.json")),
                to.join("meta.json"),
            )
            .unwrap();
        }
        (dir, root)
    }

    fn only(parse: FileParse) -> SessionUpdate {
        assert!(parse.full);
        assert_eq!(parse.bad_lines, 0);
        let mut sessions = parse.sessions;
        assert_eq!(sessions.len(), 1);
        sessions.pop().unwrap()
    }

    /// Every record reads back the same.
    fn check_read_back(db: &Path, update: &SessionUpdate) {
        let spans: Vec<_> = update
            .records
            .iter()
            .map(|r| (r.pos, r.len, r.part))
            .collect();
        let items = read_items(db, "", &spans).unwrap();
        for (rec, item) in update.records.iter().zip(items) {
            let item = item.expect("record reads back");
            assert_eq!(
                (item.role, item.text.as_str()),
                (rec.role, rec.text.as_str())
            );
            assert_eq!(item.tool, rec.tool);
        }
    }

    #[test]
    fn discovers_chats_and_acp_sessions() {
        let (_dir, root) = fixture_root();
        let mut found = Vec::new();
        discover(&root, &mut found);
        found.sort();
        let ids: Vec<_> = found
            .iter()
            .map(|p| p.parent().unwrap().file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(ids, vec![ACP, MAIN, CHILD]);
    }

    #[test]
    fn chat_records_meta_and_times() {
        let (_dir, root) = fixture_root();
        let db = root.join(format!("chats/{BUCKET}/{MAIN}/store.db"));
        let update = only(parse(&db, None).unwrap());
        let meta = &update.meta;
        assert_eq!(meta.session_id.as_deref(), Some(MAIN));
        assert_eq!(meta.cwd.as_deref(), Some("/Users/alice/work/garden"));
        assert_eq!(meta.kind.as_deref(), Some("main"));
        assert_eq!(meta.title.as_deref(), Some("整理花园传感器的告警阈值"));
        assert_eq!(
            meta.extra.get("model").and_then(Value::as_str),
            Some("test-model")
        );
        let got: Vec<(Role, Option<&str>, &str)> = update
            .records
            .iter()
            .map(|r| (r.role, r.tool.as_deref(), r.text.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                (Role::User, None, "湿度告警的阈值改成多少合适？"),
                (Role::Assistant, None, "在那之前回滚还来得及"),
                (
                    Role::ToolUse,
                    Some("Shell"),
                    "grep -n HUMIDITY sensors/alerts.py"
                ),
                (Role::ToolResult, Some("Shell"), "12:HUMIDITY_ALERT = 85"),
                (Role::Assistant, None, "建议改成 80。"),
                (Role::User, None, "好，顺便把温度的也看看"),
                (Role::ToolUse, Some("Read"), "path: sensors/thresholds.toml"),
                (Role::ToolResult, Some("Read"), "temperature = 35"),
                (Role::Assistant, None, "温度阈值 35 度是合理的。"),
            ]
        );
        assert_eq!(update.messages, 5);
        // Each prompt's records take the time its turn was sent.
        let times: Vec<i64> = update.records.iter().map(|r| r.ts).collect();
        assert_eq!(times[..5], [1_772_442_060_000; 5]);
        assert_eq!(times[5..], [1_772_442_300_000; 4]);
        assert_eq!(meta.started_ms, Some(1_772_442_000_000));
        assert_eq!(meta.last_ms, Some(1_772_442_400_000));
        check_read_back(&db, &update);
    }

    #[test]
    fn subagent_and_acp_sessions() {
        let (_dir, root) = fixture_root();
        let db = root.join(format!("chats/{BUCKET}/{CHILD}/store.db"));
        let child = only(parse(&db, None).unwrap());
        assert_eq!(child.meta.kind.as_deref(), Some("subagent"));
        assert_eq!(child.meta.parent.as_deref(), Some(MAIN));
        // Still "New Agent": the task is the title.
        assert_eq!(
            child.meta.title.as_deref(),
            Some("找出所有读取 HUMIDITY_ALERT 的地方")
        );
        check_read_back(&db, &child);

        let db = root.join(format!("acp-sessions/{ACP}/store.db"));
        let acp = only(parse(&db, None).unwrap());
        assert_eq!(acp.meta.kind.as_deref(), Some("main"));
        assert_eq!(acp.meta.title.as_deref(), Some("给 README 加一段安装说明"));
        assert_eq!(acp.meta.cwd.as_deref(), Some("/Users/alice/work/garden"));
        assert_eq!(
            resume_command(ACP, Some("main"), None, &db.to_string_lossy(), None),
            None
        );
    }

    #[test]
    fn a_chat_without_conversation_has_no_session() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("store.db");
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(&format!(
                "CREATE TABLE blobs (id TEXT PRIMARY KEY, data BLOB);
                 CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
                 INSERT INTO meta VALUES ('0', '{}');",
                hex(br#"{"agentId":"x","latestRootBlobId":"","name":"New Agent"}"#)
            ))
            .unwrap();
        let parse = parse(&db, None).unwrap();
        assert!(parse.full && parse.sessions.is_empty());
    }

    #[test]
    fn message_items() {
        let texts = |m: Value| -> Vec<(Role, String)> {
            items(&m).into_iter().map(|i| (i.role, i.text)).collect()
        };
        // Context only: no record.
        assert!(
            texts(serde_json::json!({"role": "user", "content": [
                {"type": "text", "text": "<user_info>\nOS: darwin\n</user_info>\n\n<rules>\nr\n</rules>"}
            ]}))
            .is_empty()
        );
        assert_eq!(
            texts(serde_json::json!({"role": "user", "content": [
                {"type": "text", "text": "<git_status>\nM a\n</git_status>\n<user_query>\n修一下\n</user_query>"},
                {"type": "image", "image": "iVBORw0KGgo="}
            ]})),
            vec![(Role::User, "修一下".to_string())]
        );
        assert!(
            texts(serde_json::json!({"role": "user", "content": "s",
                "providerOptions": {"cursor": {"isSummary": true}}}))
            .is_empty()
        );
        assert!(texts(serde_json::json!({"role": "system", "content": "s"})).is_empty());
        assert_eq!(
            texts(serde_json::json!({"role": "assistant", "content": [
                {"type": "reasoning", "text": "hmm"},
                {"type": "text", "text": "<thinking>x</thinking>好的"},
                {"type": "tool-call", "toolCallId": "c", "toolName": "Shell",
                 "input": {"command": "ls", "description": "列目录"}}
            ]})),
            vec![
                (Role::Assistant, "好的".to_string()),
                (Role::ToolUse, "# 列目录\nls".to_string())
            ]
        );
        assert_eq!(
            texts(serde_json::json!({"role": "tool", "content": [
                {"type": "tool-result", "toolCallId": "c", "toolName": "Shell",
                 "output": {"type": "text", "value": "a.txt"}},
                {"type": "tool-result", "toolCallId": "d", "toolName": "Read",
                 "output": {"type": "content", "value": [{"type": "text", "text": "line"}]}}
            ]})),
            vec![
                (Role::ToolResult, "a.txt".to_string()),
                (Role::ToolResult, "line".to_string())
            ]
        );
        assert_eq!(
            strip_tags("a<rules_x>k</rules_x><rules a=1>b</rules>c", &["rules"]),
            "a<rules_x>k</rules_x>c"
        );
    }

    #[test]
    fn names_times_and_resume_commands() {
        assert_eq!(
            normalize_ms(Some(&Value::from(1_772_442_000))),
            Some(1_772_442_000_000)
        );
        assert_eq!(
            normalize_ms(Some(&Value::from(1_772_442_000_000_000u64))),
            Some(1_772_442_000_000)
        );
        assert_eq!(
            chat_name(&serde_json::json!({"name": " New Agent "}), "name"),
            None
        );
        assert_eq!(
            resume_command(
                MAIN,
                Some("main"),
                Some("/Users/alice/work/garden"),
                "/x/chats/b/c/store.db",
                None
            )
            .as_deref(),
            Some(format!("cd /Users/alice/work/garden && cursor-agent --resume {MAIN}").as_str())
        );
        assert_eq!(
            resume_command(
                CHILD,
                Some("subagent"),
                None,
                "/x/chats/b/c/store.db",
                Some(MAIN)
            )
            .as_deref(),
            Some(format!("cursor-agent --resume {MAIN}").as_str())
        );
        assert_eq!(unhex("0aFf"), Some(vec![0x0a, 0xff]));
        assert_eq!(unhex("abc"), None);
    }
}
