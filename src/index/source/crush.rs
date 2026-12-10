//! Crush (one `crush.db` per project data directory, usually `<project>/.crush`, listed in
//! `~/.local/share/crush/projects.json`; tables `sessions` and `messages`).
//! Format notes: docs/formats.md.
//!
//! Like OpenCode: each database is opened read-only and never checkpointed, each run compares
//! a cheap per-session signature with the last one and re-reads changed sessions. A record's
//! locator is its message row (`rowid`) and its place among that row's records, so it reads
//! back from that row alone.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{FileParse, ImageRef, Item, Meta, Rec, Role, SessionUpdate};

pub const SOURCE: &str = "crush";
pub const VERSION: u32 = 1;

const REGISTRY: &str = "projects.json";

/// Crush's global data directory, which holds the project registry: `$CRUSH_GLOBAL_DATA`,
/// `$XDG_DATA_HOME/crush`, else `~/.local/share/crush` (macOS included).
pub fn default_root(home: &Path) -> PathBuf {
    let set = |var: &str| std::env::var_os(var).filter(|v| !v.is_empty());
    if let Some(dir) = set("CRUSH_GLOBAL_DATA") {
        return PathBuf::from(dir);
    }
    if let Some(data) = set("XDG_DATA_HOME") {
        return PathBuf::from(data).join("crush");
    }
    home.join(".local/share/crush")
}

/// A project as `projects.json` lists it (most recently used first).
#[derive(Deserialize)]
struct Project {
    #[serde(default)]
    path: String,
    #[serde(default)]
    data_dir: String,
}

#[derive(Deserialize)]
struct Registry {
    #[serde(default)]
    projects: Vec<Project>,
}

/// Projects of the registry in `root`: (working directory, data directory), both absolute.
fn projects(root: &Path) -> Vec<(PathBuf, PathBuf)> {
    let Ok(bytes) = std::fs::read(root.join(REGISTRY)) else {
        return Vec::new();
    };
    let Ok(registry) = serde_json::from_slice::<Registry>(&bytes) else {
        return Vec::new();
    };
    registry
        .projects
        .into_iter()
        .filter_map(|p| {
            let path = PathBuf::from(&p.path);
            if !path.is_absolute() || p.data_dir.is_empty() {
                return None;
            }
            // Crush writes it absolute; a relative one would be relative to the project.
            let data_dir = clean(&path.join(&p.data_dir));
            Some((clean(&path), data_dir))
        })
        .collect()
}

/// `.` and `..` resolved lexically, as Go's `filepath.Clean`.
fn clean(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// `<data dir>/crush.db` of every project in `<root>/projects.json` (each data directory
/// once; several projects can share one).
pub fn discover(root: &Path, out: &mut Vec<PathBuf>) {
    for (_, data_dir) in projects(root) {
        let db = data_dir.join("crush.db");
        if !out.contains(&db) && std::fs::metadata(&db).is_ok_and(|m| m.is_file()) {
            out.push(db);
        }
    }
}

/// The working directory of the sessions in `<data dir>/crush.db`. Sessions do not record
/// one: a `.crush` data directory belongs to the directory holding it (Crush looks for the
/// nearest `.crush` upwards), any other to the project the registry lists with it last.
fn project_dir(db: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    let data_dir = clean(db.parent()?);
    let listed: Vec<PathBuf> = roots
        .iter()
        .flat_map(|root| projects(root))
        .filter(|(_, d)| *d == data_dir)
        .map(|(path, _)| path)
        .collect();
    if data_dir.file_name().is_some_and(|n| n == ".crush") {
        let parent = data_dir.parent()?.to_path_buf();
        if listed.is_empty() || listed.contains(&parent) {
            return Some(parent);
        }
    }
    listed.into_iter().next()
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    /// Session id → signature of what was indexed.
    #[serde(default)]
    sessions: HashMap<String, String>,
}

struct SessionRow {
    id: String,
    parent: Option<String>,
    title: String,
    created: i64,
    updated: i64,
    /// Values that change with the session's progress (counts, tokens, summaries).
    progress: String,
}

pub fn parse(db: &Path, state: Option<&str>, roots: &[PathBuf]) -> Result<FileParse> {
    let prev: State = state
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let cwd = project_dir(db, roots).map(|p| p.to_string_lossy().into_owned());
    let conn = super::open_database(db)?;
    let cols = super::table_columns(&conn, "sessions")?;
    let summary = if cols.contains("summary_message_id") {
        "summary_message_id"
    } else {
        "NULL"
    };
    let mut rows = Vec::new();
    {
        let mut stmt = conn.prepare(&format!(
            "SELECT id, parent_session_id, title, created_at, updated_at,
                    message_count, prompt_tokens, completion_tokens, cost, {summary}
             FROM sessions"
        ))?;
        let mapped = stmt.query_map([], |r| {
            Ok(SessionRow {
                id: r.get(0)?,
                parent: r.get::<_, Option<String>>(1)?.filter(|p| !p.is_empty()),
                title: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                created: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                updated: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                progress: format!(
                    "{:?}|{:?}|{:?}|{:?}|{:?}",
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, Option<i64>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                    r.get::<_, Option<f64>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                ),
            })
        })?;
        for row in mapped {
            rows.push(row?);
        }
    }
    // Messages are rewritten in place while they stream (and the session row is saved
    // before the last write), so the signature takes the total size of the parts too; it
    // comes from the record headers and costs no more than the count.
    let stats: HashMap<String, String> = {
        let mut stmt = conn.prepare(
            "SELECT session_id, COUNT(*), MAX(rowid), TOTAL(octet_length(parts))
             FROM messages GROUP BY session_id",
        )?;
        let mapped = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                format!(
                    "{}|{}|{}",
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                    r.get::<_, f64>(3)?
                ),
            ))
        })?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    let has_summary = super::table_columns(&conn, "messages")?.contains("is_summary_message");

    let mut next = State::default();
    let mut sessions = Vec::new();
    let mut bad_lines = 0;
    for row in &rows {
        // Title generation in older versions ran in a session of its own.
        if row.id.starts_with("title-") && row.parent.is_some() {
            continue;
        }
        let signature = format!(
            "{}|{}|{}|{}|{}|{}|{}|{}",
            row.title,
            row.parent.as_deref().unwrap_or(""),
            row.created,
            row.updated,
            row.progress,
            cwd.as_deref().unwrap_or(""),
            stats.get(&row.id).map(String::as_str).unwrap_or(""),
            VERSION
        );
        let changed = prev.sessions.get(&row.id) != Some(&signature);
        next.sessions.insert(row.id.clone(), signature);
        if !changed {
            continue;
        }
        let (update, bad) = read_session(&conn, row, cwd.as_deref(), has_summary)?;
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
    rowid: i64,
    role: String,
    /// `[{"type": …, "data": {…}}, …]`; image pointers start here.
    parts: Value,
    summary: bool,
    ts: i64,
}

fn message_columns(has_summary: bool) -> &'static str {
    if has_summary {
        "rowid, role, parts, created_at, is_summary_message"
    } else {
        "rowid, role, parts, created_at, 0"
    }
}

fn message_row(r: &rusqlite::Row) -> rusqlite::Result<Option<MessageRow>> {
    let parts: String = r.get(2)?;
    let Ok(parts) = serde_json::from_str::<Value>(&parts) else {
        return Ok(None);
    };
    Ok(Some(MessageRow {
        rowid: r.get(0)?,
        role: r.get(1)?,
        parts,
        summary: r.get::<_, Option<i64>>(4)?.unwrap_or(0) != 0,
        ts: r
            .get::<_, Option<i64>>(3)?
            .unwrap_or(0)
            .saturating_mul(1000),
    }))
}

/// Records of one message row; they depend on the row only.
fn items(row: &MessageRow) -> Vec<Item> {
    let ts = Some(row.ts);
    let parts = row.parts.as_array().map(Vec::as_slice).unwrap_or_default();
    fn kind(p: &Value) -> &str {
        p.get("type").and_then(Value::as_str).unwrap_or_default()
    }
    let data = |p: &Value| p.get("data").cloned().unwrap_or(Value::Null);
    let str_of = |v: &Value, k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let millis = |v: &Value, k: &str| v.get(k).and_then(Value::as_i64).filter(|&ms| ms > 0);
    // `text` holds what was written; model-only notes are in `context`, and generated
    // continuations are `hidden`.
    let text = parts
        .iter()
        .filter(|p| kind(p) == "text")
        .map(data)
        .filter(|d| d.get("hidden").and_then(Value::as_bool) != Some(true))
        .map(|d| str_of(&d, "text"))
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    let mut out = Vec::new();
    if row.summary {
        if !text.trim().is_empty() {
            out.push(Item::new(Role::Summary, text).at(ts));
        }
        return out;
    }
    match row.role.as_str() {
        "user" => {
            if !text.trim().is_empty() {
                let images = parts
                    .iter()
                    .enumerate()
                    .filter_map(|(i, p)| match kind(p) {
                        "binary" => {
                            let mime = p.pointer("/data/MIMEType").and_then(Value::as_str);
                            mime.is_some_and(|m| m.starts_with("image/"))
                                .then(|| ImageRef::new(format!("/{i}/data/Data"), mime))
                        }
                        "image_url" => Some(ImageRef::new(format!("/{i}/data/url"), None)),
                        _ => None,
                    })
                    .collect();
                out.push(Item::new(Role::User, text).at(ts).images(images));
            }
        }
        "assistant" => {
            if !text.trim().is_empty() {
                out.push(Item::new(Role::Assistant, text).at(ts));
            }
        }
        _ => {}
    }
    for (i, part) in parts.iter().enumerate() {
        let d = data(part);
        match (row.role.as_str(), kind(part)) {
            ("assistant", "tool_call") => {
                let name = Some(str_of(&d, "name")).filter(|n| !n.is_empty());
                let input = render_input(&str_of(&d, "input"));
                let at = millis(&d, "started_at_ms").or(ts);
                out.push(Item::new(Role::ToolUse, input).tool(name).at(at));
            }
            ("tool", "tool_result") => {
                let name = Some(str_of(&d, "name")).filter(|n| !n.is_empty());
                let mut text = str_of(&d, "content");
                if d.get("is_error").and_then(Value::as_bool) == Some(true) {
                    text = format!("Error: {text}");
                }
                let mime = d.get("mime_type").and_then(Value::as_str);
                let images = if mime.is_some_and(|m| m.starts_with("image/"))
                    && !str_of(&d, "data").is_empty()
                {
                    vec![ImageRef::new(format!("/{i}/data/data"), mime)]
                } else {
                    Vec::new()
                };
                if text.trim().is_empty() && images.is_empty() {
                    continue;
                }
                let at = millis(&d, "finished_at_ms").or(ts);
                out.push(
                    Item::new(Role::ToolResult, text)
                        .tool(name)
                        .at(at)
                        .images(images),
                );
            }
            // A command the user ran with `!` and its output.
            (_, "shell_command") => {
                let mut text = format!("$ {}\n{}", str_of(&d, "command"), str_of(&d, "output"));
                let code = d.get("exit_code").and_then(Value::as_i64).unwrap_or(0);
                if code != 0 {
                    text.push_str(&format!("\n(exit code {code})"));
                }
                out.push(
                    Item::new(Role::ToolResult, text)
                        .tool(Some("bash".into()))
                        .at(ts),
                );
            }
            // What a detached subagent or a background job reported back.
            (_, "sub_agent_report") => {
                let label = str_of(&d, "label");
                let mut text = str_of(&d, "output");
                if !label.is_empty() {
                    text = format!("{label}\n{text}");
                }
                if d.get("failed").and_then(Value::as_bool) == Some(true) {
                    text = format!("Error: {text}");
                }
                out.push(
                    Item::new(Role::ToolResult, text)
                        .tool(Some("sub_agent_report".into()))
                        .at(ts),
                );
            }
            _ => {}
        }
    }
    out
}

/// A tool call's input (a JSON string): the command for command tools, else one
/// `key: value` line per field.
fn render_input(input: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(input) else {
        return input.to_string();
    };
    if let Some(command) = v.get("command").and_then(Value::as_str) {
        return match v.get("description").and_then(Value::as_str) {
            Some(d) if !d.is_empty() => format!("# {d}\n{command}"),
            _ => command.to_string(),
        };
    }
    super::key_values(&v)
}

/// Titles Crush gives sessions before it has generated one.
fn placeholder_title(title: &str) -> bool {
    matches!(
        title.trim(),
        "" | "New Session"
            | "Untitled Session"
            | "non-interactive"
            | "New Agent Session"
            | "Generate a title"
    )
}

fn read_session(
    conn: &Connection,
    row: &SessionRow,
    cwd: Option<&str>,
    has_summary: bool,
) -> Result<(SessionUpdate, u32)> {
    let mut meta = Meta {
        session_id: Some(row.id.clone()),
        cwd: cwd.map(str::to_string),
        kind: Some(
            if row.parent.is_some() {
                "subagent"
            } else {
                "main"
            }
            .into(),
        ),
        parent: row.parent.clone(),
        ..Meta::default()
    };
    meta.saw_time(row.created.saturating_mul(1000));
    meta.saw_time(row.updated.saturating_mul(1000));
    if !placeholder_title(&row.title) {
        meta.set_title(&row.title);
    }
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {} FROM messages WHERE session_id = ?1 ORDER BY created_at, rowid",
        message_columns(has_summary)
    ))?;
    let mut rows = stmt.query([&row.id])?;
    let mut records = Vec::new();
    let mut messages = 0;
    let mut bad = 0;
    while let Some(r) = rows.next()? {
        let Some(message) = message_row(r)? else {
            bad += 1;
            continue;
        };
        meta.saw_time(message.ts);
        for (sub, item) in items(&message).into_iter().enumerate() {
            if item.role == Role::User && meta.title.is_none() {
                meta.set_title(&item.text);
            }
            if item.role.is_message() {
                messages += 1;
            }
            let ts = item.ts_ms.unwrap_or(message.ts);
            meta.saw_time(ts);
            records.push(Rec {
                seq: records.len() as u32,
                pos: message.rowid as u64,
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

/// One message row: its session and parts, with its records (images measured).
fn row_items(conn: &Connection, rowid: u64) -> Result<Option<(String, Value, Vec<Item>)>> {
    let has_summary = super::table_columns(conn, "messages")?.contains("is_summary_message");
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {}, session_id FROM messages WHERE rowid = ?1",
        message_columns(has_summary)
    ))?;
    let mut rows = stmt.query([rowid as i64])?;
    let Some(r) = rows.next()? else {
        return Ok(None);
    };
    let session: String = r.get(5)?;
    let Some(message) = message_row(r)? else {
        return Ok(None);
    };
    let mut items = items(&message);
    super::measure_images(&message.parts, &mut items);
    Ok(Some((session, message.parts, items)))
}

/// Records by `(message rowid, _, part)`, each from its own row.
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
    let Some((_, parts, items)) = row_items(&conn, pos)? else {
        return Ok(None);
    };
    Ok(items
        .get(part as usize)
        .and_then(|item| item.images.get(index))
        .and_then(|image| super::image_payload(&parts, image))
        .map(|(media_type, data)| (media_type, data.to_string())))
}

/// `crush -s <id>` in the project directory, with `-D <data dir>` unless that is the
/// project's own `.crush`; a subagent resumes its parent (Crush cannot continue a child
/// session).
pub fn resume_command(
    session_id: &str,
    kind: Option<&str>,
    cwd: Option<&str>,
    path: &str,
    parent: Option<&str>,
) -> Option<String> {
    let id = if kind == Some("subagent") {
        parent?
    } else {
        session_id
    };
    let data_dir = Path::new(path).parent()?;
    let own = cwd.is_some_and(|cwd| Path::new(cwd).join(".crush") == data_dir);
    let mut command = String::from("crush");
    if !own {
        command.push_str(&format!(
            " -D {}",
            super::sh_quote(&data_dir.to_string_lossy())
        ));
    }
    command.push_str(&format!(" -s {}", super::sh_quote(id)));
    Some(match cwd {
        Some(cwd) => format!("cd {} && {command}", super::sh_quote(cwd)),
        None => command,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const MAIN: &str = "9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01";
    const CHILD: &str = "c0ffee00-0000-4000-8000-000000000002$$toolu_c9";

    /// Build the fixture database at `<dir>/work/garden/.crush/crush.db` and a registry in
    /// `<dir>/crush`; returns (database, registry root).
    pub fn build_fixture(dir: &Path) -> (PathBuf, PathBuf) {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let data_dir = dir.join("work/garden/.crush");
        std::fs::create_dir_all(&data_dir).unwrap();
        let db = data_dir.join("crush.db");
        let sql = std::fs::read_to_string(fixtures.join("home-db/work/garden/.crush/crush.db.sql"))
            .unwrap();
        Connection::open(&db).unwrap().execute_batch(&sql).unwrap();
        let root = dir.join("crush");
        std::fs::create_dir_all(&root).unwrap();
        let registry =
            std::fs::read_to_string(fixtures.join("home/.local/share/crush/projects.json"))
                .unwrap()
                .replace("$HOME", &dir.to_string_lossy());
        std::fs::write(root.join(REGISTRY), registry).unwrap();
        (db, root)
    }

    fn by_id<'a>(parse: &'a FileParse, id: &str) -> Option<&'a SessionUpdate> {
        parse
            .sessions
            .iter()
            .find(|s| s.meta.session_id.as_deref() == Some(id))
    }

    #[test]
    fn registry_finds_databases_and_their_projects() {
        let dir = tempfile::tempdir().unwrap();
        let (db, root) = build_fixture(dir.path());
        let mut found = Vec::new();
        discover(&root, &mut found);
        assert_eq!(found, std::slice::from_ref(&db));
        let garden = dir.path().join("work/garden");
        assert_eq!(
            project_dir(&db, std::slice::from_ref(&root)),
            Some(garden.clone())
        );
        // Without a registry entry, a `.crush` directory still names its project.
        assert_eq!(project_dir(&db, &[]), Some(garden.clone()));

        // A shared data directory elsewhere belongs to the project that used it last.
        let shared = dir.path().join("crush-data/notes/crush.db");
        std::fs::write(
            root.join(REGISTRY),
            format!(
                r#"{{"projects":[
                    {{"path":"{0}/work/b","data_dir":"{0}/crush-data/notes","last_accessed":"2026-03-09T10:00:00Z"}},
                    {{"path":"{0}/work/a","data_dir":"{0}/crush-data/notes","last_accessed":"2026-03-08T10:00:00Z"}},
                    {{"path":"relative","data_dir":"x"}}]}}"#,
                dir.path().display()
            ),
        )
        .unwrap();
        assert_eq!(
            project_dir(&shared, std::slice::from_ref(&root)),
            Some(dir.path().join("work/b"))
        );
        let mut found = Vec::new();
        discover(&root, &mut found);
        assert!(found.is_empty(), "no database there: {found:?}");
    }

    #[test]
    fn sessions_records_titles_and_incremental_changes() {
        let dir = tempfile::tempdir().unwrap();
        let (db, root) = build_fixture(dir.path());
        let roots = [root];
        let first = parse(&db, None, &roots).unwrap();
        assert!(first.full);
        assert_eq!(first.bad_lines, 0);
        assert!(by_id(&first, &format!("title-{MAIN}")).is_none());
        assert_eq!(first.sessions.len(), 2);

        let garden = dir
            .path()
            .join("work/garden")
            .to_string_lossy()
            .into_owned();
        let main = by_id(&first, MAIN).unwrap();
        assert_eq!(main.meta.kind.as_deref(), Some("main"));
        assert_eq!(main.meta.cwd.as_deref(), Some(garden.as_str()));
        assert_eq!(
            main.meta.title.as_deref(),
            Some("修复传感器数据导出的时间列")
        );
        let roles: Vec<_> = main.records.iter().map(|r| r.role.as_str()).collect();
        assert_eq!(
            roles,
            [
                "user",
                "assistant",
                "tool_use",
                "tool_result",
                "user",
                "assistant",
                "tool_use",
                "tool_result",
                "tool_result",
                "summary",
                "user",
                "assistant"
            ]
        );
        assert_eq!(main.messages, 6);
        assert!(
            main.records
                .iter()
                .any(|r| r.role == Role::Assistant && r.text == "在那之前回滚还来得及")
        );
        let bash = &main.records[2];
        assert_eq!(bash.tool.as_deref(), Some("bash"));
        assert_eq!(bash.text, "# 看最近一次改动\ngit diff HEAD~1 -- export.py");
        assert_eq!(bash.ts, 1773043210500);
        assert_eq!(main.records[3].tool.as_deref(), Some("bash"));
        assert!(
            main.records[6]
                .text
                .contains("file_path: /Users/alice/work/garden/export.py")
        );
        assert!(main.records[7].text.starts_with("Error: "));
        assert_eq!(
            main.records[8].text,
            "$ python export.py --check\nok: 120 rows"
        );
        // Reasoning and hidden continuations never become records.
        assert!(!main.records.iter().any(|r| r.text.contains("先看看")));
        assert!(!main.records.iter().any(|r| r.text.contains("Continue")));

        let shot = &main.records[4];
        let item = read_items(&db, MAIN, &[(shot.pos, shot.len, shot.part)]).unwrap()[0]
            .clone()
            .unwrap();
        assert_eq!(item.images.len(), 1);
        assert_eq!(item.images[0].media_type, "image/png");
        assert!(item.images[0].bytes > 0);
        let (media_type, data) = read_image(&db, shot.pos, shot.part, 0).unwrap().unwrap();
        assert_eq!(media_type, "image/png");
        assert!(data.starts_with("iVBORw0KGgo"));

        let child = by_id(&first, CHILD).unwrap();
        assert_eq!(child.meta.kind.as_deref(), Some("subagent"));
        assert_eq!(child.meta.parent.as_deref(), Some(MAIN));
        // "New Agent Session" is a placeholder: the first user message is the title.
        assert_eq!(
            child.meta.title.as_deref(),
            Some("找出所有调用 export.py 的地方")
        );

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
        let again = parse(&db, Some(&state), &roots).unwrap();
        assert!(again.sessions.is_empty() && again.gone.is_empty());

        // A message streamed in place re-reads only its session; a deleted session is gone.
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(&format!(
            "UPDATE messages SET parts = '[{{\"type\":\"text\",\"data\":{{\"text\":\"zebrafish\"}}}}]'
             WHERE id = 'c0ffee00-0000-4000-8000-000000000011';
             DELETE FROM messages WHERE session_id = '{CHILD}';
             DELETE FROM sessions WHERE id = '{CHILD}';"
        ))
        .unwrap();
        let changed = parse(&db, Some(&state), &roots).unwrap();
        assert_eq!(changed.sessions.len(), 1);
        assert_eq!(changed.sessions[0].meta.session_id.as_deref(), Some(MAIN));
        assert!(
            changed.sessions[0]
                .records
                .iter()
                .any(|r| r.text == "zebrafish")
        );
        assert_eq!(changed.gone, [CHILD]);
        assert!(!changed.full);
    }

    #[test]
    fn resume_commands() {
        let db = "/w/my garden/.crush/crush.db";
        assert_eq!(
            resume_command("abc", Some("main"), Some("/w/my garden"), db, None).unwrap(),
            "cd '/w/my garden' && crush -s abc"
        );
        assert_eq!(
            resume_command(
                "m$$t",
                Some("subagent"),
                Some("/w/my garden"),
                db,
                Some("abc")
            )
            .unwrap(),
            "cd '/w/my garden' && crush -s abc"
        );
        assert_eq!(
            resume_command(
                "abc",
                Some("main"),
                Some("/w/b"),
                "/data/notes/crush.db",
                None
            )
            .unwrap(),
            "cd /w/b && crush -D /data/notes -s abc"
        );
        assert_eq!(
            resume_command("abc", Some("main"), None, db, None).unwrap(),
            "crush -D '/w/my garden/.crush' -s abc"
        );
    }
}
