//! Goose (`~/.local/share/goose/sessions/sessions.db`, tables `sessions` and `messages`).
//! Format notes: docs/formats.md.
//!
//! Like OpenCode: the database is opened read-only and never checkpointed, each run compares
//! a cheap per-session signature with the last one and re-reads changed sessions. A record's
//! locator is its message row (`messages.id`) and its place among that row's records, so it
//! reads back from that row alone.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::Connection;
use rusqlite::types::Value as Sql;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{FileParse, ImageRef, Item, Meta, Rec, Role, SessionUpdate, time_ms};

pub const SOURCE: &str = "goose";
pub const VERSION: u32 = 1;

/// Goose's data directory: `$GOOSE_PATH_ROOT/data`, `$XDG_DATA_HOME/goose` (both only when
/// absolute), else `~/.local/share/goose`, macOS included.
pub fn default_root(home: &Path) -> PathBuf {
    let absolute = |var: &str| {
        std::env::var_os(var)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    if let Some(root) = absolute("GOOSE_PATH_ROOT") {
        return root.join("data");
    }
    if let Some(data) = absolute("XDG_DATA_HOME") {
        return data.join("goose");
    }
    home.join(".local/share/goose")
}

/// `<root>/sessions/sessions.db`. The `*.jsonl` files of Goose before 1.10 are not read.
pub fn discover(root: &Path, out: &mut Vec<PathBuf>) {
    let path = root.join("sessions/sessions.db");
    if std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
        out.push(path);
    }
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    /// Session id → signature of what was indexed.
    #[serde(default)]
    sessions: HashMap<String, String>,
}

struct SessionRow {
    id: String,
    name: String,
    description: String,
    user_set_name: bool,
    session_type: String,
    working_dir: String,
    created: Option<i64>,
    updated: Option<i64>,
    archived: bool,
    parent: Option<String>,
}

/// A column of `table`, or NULL under its name when this database predates it.
fn column(cols: &HashSet<String>, name: &str) -> String {
    if cols.contains(name) {
        name.to_string()
    } else {
        format!("NULL AS {name}")
    }
}

fn read_sessions(conn: &Connection) -> Result<Vec<SessionRow>> {
    let cols = super::table_columns(conn, "sessions")?;
    let sql = format!(
        "SELECT id, {}, {}, {}, {}, {}, {}, {}, {}, {} FROM sessions",
        column(&cols, "name"),
        column(&cols, "description"),
        column(&cols, "user_set_name"),
        column(&cols, "session_type"),
        column(&cols, "working_dir"),
        column(&cols, "created_at"),
        column(&cols, "updated_at"),
        column(&cols, "archived_at"),
        column(&cols, "parent_session_id"),
    );
    let mut stmt = conn.prepare(&sql)?;
    let text = |r: &rusqlite::Row, i| -> rusqlite::Result<String> {
        Ok(r.get::<_, Option<String>>(i)?.unwrap_or_default())
    };
    let rows = stmt.query_map([], |r| {
        Ok(SessionRow {
            id: r.get(0)?,
            name: text(r, 1)?,
            description: text(r, 2)?,
            user_set_name: truthy(&r.get(3)?),
            session_type: text(r, 4)?,
            working_dir: text(r, 5)?,
            created: sql_time_ms(&r.get(6)?),
            updated: sql_time_ms(&r.get(7)?),
            archived: !matches!(r.get::<_, Sql>(8)?, Sql::Null),
            parent: r.get::<_, Option<String>>(9)?.filter(|p| !p.is_empty()),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn truthy(v: &Sql) -> bool {
    match v {
        Sql::Integer(n) => *n != 0,
        Sql::Real(x) => *x != 0.0,
        Sql::Text(s) => matches!(s.as_str(), "1" | "true" | "TRUE"),
        _ => false,
    }
}

/// `TIMESTAMP` columns: `CURRENT_TIMESTAMP` text (UTC, `YYYY-MM-DD HH:MM:SS`), RFC 3339 from
/// imports, or an epoch number.
fn sql_time_ms(v: &Sql) -> Option<i64> {
    match v {
        Sql::Integer(n) => time_ms(Some(&Value::from(*n))),
        Sql::Real(x) => time_ms(Some(&Value::from(*x))),
        Sql::Text(s) => s
            .parse::<jiff::Timestamp>()
            .ok()
            .or_else(|| {
                s.parse::<jiff::civil::DateTime>()
                    .ok()?
                    .to_zoned(jiff::tz::TimeZone::UTC)
                    .ok()
                    .map(|z| z.timestamp())
            })
            .map(|t| t.as_millisecond()),
        _ => None,
    }
}

pub fn parse(db: &Path, state: Option<&str>) -> Result<FileParse> {
    let prev: State = state
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let conn = super::open_database(db)?;
    let rows = read_sessions(&conn)?;
    let message_cols = super::table_columns(&conn, "messages")?;
    // Rows are added, deleted (truncation, edits), and updated in place (visibility in
    // `metadata_json`, tool metadata in `content_json`); the byte totals come from the record
    // headers, so they cost no more than the count.
    let metadata_bytes = if message_cols.contains("metadata_json") {
        "TOTAL(octet_length(metadata_json))"
    } else {
        "0"
    };
    let stats: HashMap<String, String> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT session_id, COUNT(*), MAX(id), TOTAL(octet_length(content_json)), {metadata_bytes}
             FROM messages GROUP BY session_id"
        ))?;
        let mapped = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                format!(
                    "{}|{}|{}|{}",
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                    r.get::<_, f64>(3)?,
                    r.get::<_, f64>(4)?
                ),
            ))
        })?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    let has_metadata = message_cols.contains("metadata_json");

    let mut next = State::default();
    let mut sessions = Vec::new();
    let mut bad_lines = 0;
    for row in &rows {
        // Goose's own internal sessions (extension probes, `--no-session` runs, helpers).
        if row.session_type == "hidden" {
            continue;
        }
        let signature = format!(
            "{}|{}|{}|{}|{}|{:?}|{:?}|{}|{}|{}|{}",
            row.name,
            row.description,
            row.user_set_name,
            row.session_type,
            row.working_dir,
            row.created,
            row.updated,
            row.archived,
            row.parent.as_deref().unwrap_or(""),
            stats.get(&row.id).map(String::as_str).unwrap_or(""),
            VERSION
        );
        let changed = prev.sessions.get(&row.id) != Some(&signature);
        next.sessions.insert(row.id.clone(), signature);
        if !changed {
            continue;
        }
        let (update, bad) = read_session(&conn, row, has_metadata)?;
        bad_lines += bad;
        sessions.push(update);
    }
    let gone = prev
        .sessions
        .keys()
        .filter(|id| !next.sessions.contains_key(*id))
        .cloned()
        .collect();
    Ok(FileParse {
        sessions,
        gone,
        full: state.is_none(),
        state: serde_json::to_value(&next)?,
        end: 0,
        bad_lines,
    })
}

/// One `messages` row.
struct MessageRow {
    id: i64,
    role: String,
    /// The content blocks; image pointers start here.
    content: Value,
    metadata: Value,
    ts: i64,
}

fn message_row(r: &rusqlite::Row) -> rusqlite::Result<Option<MessageRow>> {
    let content: String = r.get(2)?;
    let Ok(content) = serde_json::from_str::<Value>(&content) else {
        return Ok(None);
    };
    let metadata = r
        .get::<_, Option<String>>(4)?
        .and_then(|m| serde_json::from_str(&m).ok())
        .unwrap_or(Value::Null);
    Ok(Some(MessageRow {
        id: r.get(0)?,
        role: r.get(1)?,
        content,
        metadata,
        ts: time_ms(Some(&Value::from(r.get::<_, i64>(3)?))).unwrap_or(0),
    }))
}

fn message_columns(has_metadata: bool) -> &'static str {
    if has_metadata {
        "id, role, content_json, created_timestamp, metadata_json"
    } else {
        "id, role, content_json, created_timestamp, NULL"
    }
}

/// Records of one message row. The text depends on the row only; a tool result's tool name
/// comes from its call in `tool_names` (call id → name), when known.
fn items(row: &MessageRow, tool_names: &HashMap<String, String>) -> Vec<Item> {
    let flag = |k: &str| row.metadata.get(k).and_then(Value::as_bool);
    let ts = Some(row.ts);
    let blocks = row
        .content
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    // The summary compaction leaves for the model: hidden from the user, but what the agent
    // wrote about the session so far.
    if flag("compactionSummary") == Some(true) {
        let text = super::text_blocks(&row.content);
        if text.trim().is_empty() {
            return Vec::new();
        }
        return vec![Item::new(Role::Summary, text).at(ts)];
    }
    // Absent means visible, as in Goose.
    if flag("userVisible") == Some(false) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let text = super::text_blocks(&row.content);
    match row.role.as_str() {
        "user" => {
            if !text.trim().is_empty() {
                let images = blocks
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| b.get("type").and_then(Value::as_str) == Some("image"))
                    .map(|(i, b)| {
                        ImageRef::new(
                            format!("/{i}/data"),
                            b.get("mimeType").and_then(Value::as_str),
                        )
                    })
                    .collect();
                out.push(Item::new(Role::User, text).at(ts).images(images));
            }
            for (i, block) in blocks.iter().enumerate() {
                if block.get("type").and_then(Value::as_str) == Some("toolResponse") {
                    let name = block
                        .get("id")
                        .and_then(Value::as_str)
                        .and_then(|id| tool_names.get(id))
                        .cloned();
                    out.extend(tool_result(block, i).map(|item| item.tool(name).at(ts)));
                }
            }
        }
        "assistant" => {
            if !text.trim().is_empty() {
                out.push(Item::new(Role::Assistant, text).at(ts));
            }
            for block in blocks {
                if block.get("type").and_then(Value::as_str) != Some("toolRequest") {
                    continue;
                }
                let Some(call) = block
                    .get("toolCall")
                    .filter(|c| c.get("status").and_then(Value::as_str) == Some("success"))
                    .and_then(|c| c.get("value"))
                else {
                    continue;
                };
                let name = call.get("name").and_then(Value::as_str).map(str::to_string);
                let input = render_arguments(call.get("arguments").unwrap_or(&Value::Null));
                out.push(Item::new(Role::ToolUse, input).tool(name).at(ts));
            }
        }
        _ => {}
    }
    out
}

/// A `toolResponse` block (the `i`th of its message) as a tool result: the text the user
/// sees (blocks for the assistant only are left out, unless that is all there is).
fn tool_result(block: &Value, i: usize) -> Option<Item> {
    let result = block.get("toolResult")?;
    if result.get("status").and_then(Value::as_str) == Some("error") {
        let error = result.get("error").and_then(Value::as_str).unwrap_or("");
        return Some(Item::new(Role::ToolResult, format!("Error: {error}")));
    }
    let value = result.get("value")?;
    // `CallToolResult`, or a bare content array in older databases.
    let (content, base) = match value.get("content") {
        Some(content) => (content, format!("/{i}/toolResult/value/content")),
        None => (value, format!("/{i}/toolResult/value")),
    };
    let blocks = content.as_array()?;
    let for_user = |b: &Value| {
        b.pointer("/annotations/audience")
            .and_then(Value::as_array)
            .is_none_or(|a| a.iter().any(|r| r == "user"))
    };
    let any_for_user = blocks.iter().any(for_user);
    let mut texts = Vec::new();
    let mut images = Vec::new();
    for (j, b) in blocks.iter().enumerate() {
        if any_for_user && !for_user(b) {
            continue;
        }
        match b.get("type").and_then(Value::as_str) {
            Some("text") => texts.extend(b.get("text").and_then(Value::as_str)),
            Some("resource") => texts.extend(b.pointer("/resource/text").and_then(Value::as_str)),
            Some("image") => images.push(ImageRef::new(
                format!("{base}/{j}/data"),
                b.get("mimeType").and_then(Value::as_str),
            )),
            _ => {}
        }
    }
    let mut text = texts
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if value.get("isError").and_then(Value::as_bool) == Some(true) {
        text = format!("Error: {text}");
    }
    if text.trim().is_empty() && images.is_empty() {
        return None;
    }
    Some(Item::new(Role::ToolResult, text).images(images))
}

/// A tool call's arguments: the shell command for command tools, else one `key: value` line
/// per argument.
fn render_arguments(args: &Value) -> String {
    if let Some(command) = args.get("command").and_then(Value::as_str) {
        return command.to_string();
    }
    super::key_values(args)
}

/// Names Goose gives sessions before it has generated one.
fn placeholder_name(name: &str) -> bool {
    matches!(
        name.trim(),
        "" | "CLI Session" | "New Chat" | "ACP Session" | "Goose Term Session" | "Delegated task"
    )
}

fn read_session(
    conn: &Connection,
    row: &SessionRow,
    has_metadata: bool,
) -> Result<(SessionUpdate, u32)> {
    let kind = match row.session_type.as_str() {
        "sub_agent" => "subagent",
        _ if row.parent.is_some() => "subagent",
        // Runs of a schedule, nobody at the keyboard.
        "scheduled" => "exec",
        _ => "main",
    };
    let mut meta = Meta {
        session_id: Some(row.id.clone()),
        cwd: Some(row.working_dir.clone()).filter(|d| !d.is_empty()),
        kind: Some(kind.into()),
        parent: row.parent.clone(),
        ..Meta::default()
    };
    if row.archived {
        meta.extra.insert("archived".into(), Value::Bool(true));
    }
    for ts in [row.created, row.updated].into_iter().flatten() {
        meta.saw_time(ts);
    }
    // A name the user set counts even when it reads like a placeholder.
    if (row.user_set_name && !row.name.trim().is_empty()) || !placeholder_name(&row.name) {
        meta.set_title(&row.name);
    } else if !placeholder_name(&row.description) {
        meta.set_title(&row.description);
    }

    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {} FROM messages WHERE session_id = ?1 ORDER BY created_timestamp, id",
        message_columns(has_metadata)
    ))?;
    let mut rows = stmt.query([&row.id])?;
    let mut records = Vec::new();
    let mut messages = 0;
    let mut bad = 0;
    let mut tool_names: HashMap<String, String> = HashMap::new();
    while let Some(r) = rows.next()? {
        let Some(message) = message_row(r)? else {
            bad += 1;
            continue;
        };
        meta.saw_time(message.ts);
        let blocks = message
            .content
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        for block in blocks {
            if let (Some(id), Some(name)) = (
                block.get("id").and_then(Value::as_str),
                block
                    .pointer("/toolCall/value/name")
                    .and_then(Value::as_str),
            ) {
                tool_names.insert(id.to_string(), name.to_string());
            }
        }
        for (sub, item) in items(&message, &tool_names).into_iter().enumerate() {
            if item.role == Role::User && meta.title.is_none() {
                meta.set_title(&item.text);
            }
            if item.role.is_message() {
                messages += 1;
            }
            let ts = item.ts_ms.unwrap_or(message.ts);
            records.push(Rec {
                seq: records.len() as u32,
                pos: message.id as u64,
                len: 0,
                part: sub as u16,
                ts,
                role: item.role,
                tool: item.tool,
                text: item.text,
            });
        }
    }
    let total = records.len() as u32;
    Ok((
        SessionUpdate {
            meta,
            from_seq: 0,
            records,
            total,
            messages,
        },
        bad,
    ))
}

/// One message row by id: its session and content, with its records (images measured).
fn row_items(conn: &Connection, id: u64) -> Result<Option<(String, Value, Vec<Item>)>> {
    let has_metadata = super::table_columns(conn, "messages")?.contains("metadata_json");
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {}, session_id FROM messages WHERE id = ?1",
        message_columns(has_metadata)
    ))?;
    let mut rows = stmt.query([id as i64])?;
    let Some(r) = rows.next()? else {
        return Ok(None);
    };
    let session: String = r.get(5)?;
    let Some(message) = message_row(r)? else {
        return Ok(None);
    };
    let mut items = items(&message, &HashMap::new());
    super::measure_images(&message.content, &mut items);
    Ok(Some((session, message.content, items)))
}

/// Records by `(message id, _, part)`, each from its own row.
pub fn read_items(
    db: &Path,
    session_id: &str,
    spans: &[(u64, u32, u16)],
) -> Result<Vec<Option<Item>>> {
    let conn = super::open_database(db)?;
    let mut cache: HashMap<u64, Vec<Item>> = HashMap::new();
    let mut out = Vec::with_capacity(spans.len());
    for &(pos, _, part) in spans {
        let items = match cache.entry(pos) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => e.insert(match row_items(&conn, pos)? {
                Some((session, _, items)) if session == session_id => items,
                _ => Vec::new(),
            }),
        };
        out.push(items.get(part as usize).cloned());
    }
    Ok(out)
}

/// One image of a record: its media type and base64 data.
pub fn read_image(
    db: &Path,
    pos: u64,
    part: u16,
    index: usize,
) -> Result<Option<(String, String)>> {
    let conn = super::open_database(db)?;
    let Some((_, content, items)) = row_items(&conn, pos)? else {
        return Ok(None);
    };
    Ok(items
        .get(part as usize)
        .and_then(|item| item.images.get(index))
        .and_then(|image| super::image_payload(&content, image))
        .map(|(media_type, data)| (media_type, data.to_string())))
}

/// `goose session -r --session-id <id>` in the session's directory (Goose asks before
/// resuming elsewhere); a subagent resumes its parent.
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
    let command = format!("goose session -r --session-id {}", super::sh_quote(id));
    Some(match cwd {
        Some(cwd) => format!("cd {} && {command}", super::sh_quote(cwd)),
        None => command,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Build the fixture database at `path` from tests/fixtures/home-db.
    pub fn build_fixture_db(path: &Path) {
        let sql = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/home-db/.local/share/goose/sessions/sessions.db.sql");
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(&std::fs::read_to_string(sql).unwrap())
            .unwrap();
    }

    fn by_id<'a>(parse: &'a FileParse, id: &str) -> Option<&'a SessionUpdate> {
        parse
            .sessions
            .iter()
            .find(|s| s.meta.session_id.as_deref() == Some(id))
    }

    #[test]
    fn timestamps_of_either_shape() {
        let t = |s: &str| sql_time_ms(&Sql::Text(s.into()));
        assert_eq!(t("2026-03-05 08:00:00"), Some(1772697600000));
        assert_eq!(t("2026-03-05T08:00:00Z"), Some(1772697600000));
        assert_eq!(t("2026-03-05T16:00:00+08:00"), Some(1772697600000));
        assert_eq!(sql_time_ms(&Sql::Integer(1772697600)), Some(1772697600000));
        assert_eq!(t("soon"), None);
    }

    #[test]
    fn sessions_records_titles_and_incremental_changes() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("sessions.db");
        build_fixture_db(&db);
        let first = parse(&db, None).unwrap();
        assert!(first.full);
        assert_eq!(first.bad_lines, 0);
        // The hidden session is not indexed.
        assert!(by_id(&first, "20260307_4").is_none());
        assert_eq!(first.sessions.len(), 4);

        let main = by_id(&first, "20260305_1").unwrap();
        assert_eq!(main.meta.kind.as_deref(), Some("main"));
        assert_eq!(main.meta.cwd.as_deref(), Some("/Users/alice/work/garden"));
        assert_eq!(
            main.meta.title.as_deref(),
            Some("灌溉控制器固件升级后阀门不关")
        );
        assert_eq!(main.meta.started_ms, Some(1772697600000));
        let roles: Vec<_> = main.records.iter().map(|r| r.role.as_str()).collect();
        assert_eq!(
            roles,
            [
                "user",
                "assistant",
                "tool_use",
                "tool_result",
                "assistant",
                "tool_use",
                "tool_result",
                "summary",
                "user",
                "assistant"
            ]
        );
        assert_eq!(main.messages, 5);
        assert!(
            main.records
                .iter()
                .any(|r| r.role == Role::Assistant && r.text == "在那之前回滚还来得及")
        );
        let shell = &main.records[2];
        assert_eq!(shell.tool.as_deref(), Some("developer__shell"));
        assert_eq!(shell.text, "git log --oneline -3 firmware/");
        let output = &main.records[3];
        assert_eq!(output.tool.as_deref(), Some("developer__shell"));
        assert!(output.text.starts_with("a1b2c3d 调整阀门时序"));
        assert!(!output.text.contains("assistant only"));
        let edit = &main.records[5];
        assert_eq!(edit.tool.as_deref(), Some("developer__edit"));
        assert!(
            edit.text
                .contains("path: /Users/alice/work/garden/firmware/valve.c")
        );
        assert!(main.records[6].text.starts_with("Error: "));
        // Messages hidden from the user (injected context) and thinking never become records.
        assert!(!main.records.iter().any(|r| r.text.contains("turn context")));
        assert!(!main.records.iter().any(|r| r.text.contains("先想一想")));

        // A user message with an image; its record reads back with the image measured.
        let image_rec = main
            .records
            .iter()
            .find(|r| r.text.contains("这张照片"))
            .unwrap();
        let spans = [(image_rec.pos, image_rec.len, image_rec.part)];
        let item = read_items(&db, "20260305_1", &spans).unwrap()[0]
            .clone()
            .unwrap();
        assert_eq!(item.images.len(), 1);
        assert_eq!(item.images[0].media_type, "image/png");
        assert!(item.images[0].bytes > 0);
        let (media_type, data) = read_image(&db, image_rec.pos, image_rec.part, 0)
            .unwrap()
            .unwrap();
        assert_eq!(media_type, "image/png");
        assert!(data.starts_with("iVBORw0KGgo"));
        assert!(
            read_image(&db, image_rec.pos, image_rec.part, 1)
                .unwrap()
                .is_none()
        );

        let child = by_id(&first, "20260305_2").unwrap();
        assert_eq!(child.meta.kind.as_deref(), Some("subagent"));
        assert_eq!(child.meta.parent.as_deref(), Some("20260305_1"));
        // "Delegated task" is a placeholder: the first user message is the title.
        assert_eq!(
            child.meta.title.as_deref(),
            Some("列出 firmware 目录里最近改过的文件")
        );
        let scheduled = by_id(&first, "20260306_1").unwrap();
        assert_eq!(scheduled.meta.kind.as_deref(), Some("exec"));
        let named = by_id(&first, "20260308_1").unwrap();
        assert_eq!(
            named.meta.title.as_deref(),
            Some("New Chat"),
            "user-set names count"
        );
        assert_eq!(named.meta.extra.get("archived"), Some(&Value::Bool(true)));

        // Every record reads back from its row, from its own session only.
        for s in &first.sessions {
            let id = s.meta.session_id.as_deref().unwrap();
            let spans: Vec<_> = s.records.iter().map(|r| (r.pos, r.len, r.part)).collect();
            let items = read_items(&db, id, &spans).unwrap();
            for (r, item) in s.records.iter().zip(items) {
                assert_eq!(item.map(|i| i.text).as_deref(), Some(r.text.as_str()));
            }
            assert_eq!(read_items(&db, "nope", &spans).unwrap()[0], None);
        }

        // Nothing changed: nothing to re-read.
        let state = first.state.to_string();
        let again = parse(&db, Some(&state)).unwrap();
        assert!(again.sessions.is_empty() && again.gone.is_empty());

        // A new message in one session re-reads only that session; a deleted session is gone;
        // hiding a message in place re-reads its session too.
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "INSERT INTO messages (message_id, session_id, role, content_json, created_timestamp)
             VALUES ('msg_new', '20260306_1', 'assistant',
                     '[{\"type\":\"text\",\"text\":\"zebrafish\"}]', 1772762500);
             DELETE FROM messages WHERE session_id = '20260305_2';
             DELETE FROM sessions WHERE id = '20260305_2';",
        )
        .unwrap();
        let changed = parse(&db, Some(&state)).unwrap();
        assert_eq!(changed.sessions.len(), 1);
        assert_eq!(
            changed.sessions[0].meta.session_id.as_deref(),
            Some("20260306_1")
        );
        assert!(
            changed.sessions[0]
                .records
                .iter()
                .any(|r| r.text == "zebrafish")
        );
        assert_eq!(changed.gone, ["20260305_2"]);
        assert!(!changed.full);

        let state = changed.state.to_string();
        conn.execute_batch(
            "UPDATE messages SET metadata_json = '{\"userVisible\":false,\"agentVisible\":true}'
             WHERE message_id = 'msg_new';",
        )
        .unwrap();
        let hidden = parse(&db, Some(&state)).unwrap();
        assert_eq!(hidden.sessions.len(), 1);
        assert!(
            !hidden.sessions[0]
                .records
                .iter()
                .any(|r| r.text == "zebrafish")
        );
    }

    #[test]
    fn resume_commands() {
        assert_eq!(
            resume_command("20260305_1", Some("main"), Some("/w/my garden"), None).unwrap(),
            "cd '/w/my garden' && goose session -r --session-id 20260305_1"
        );
        assert_eq!(
            resume_command("20260305_2", Some("subagent"), None, Some("20260305_1")).unwrap(),
            "goose session -r --session-id 20260305_1"
        );
        assert!(resume_command("20260305_2", Some("subagent"), None, None).is_none());
    }
}
