//! Gemini CLI. Transcripts live in `<runtime>/tmp/<project>/chats/`: `session-<time>-<id
//! prefix>.jsonl` per session, `<parent session id>/<agent id>.jsonl` per subagent, and
//! `session-*.json` (one JSON object, written whole) from versions before JSONL.
//!
//! A JSONL transcript is a log of changes rather than of messages: a message is written again
//! in full each time it changes (its tool calls, their results, its token counts),
//! `$rewindTo` drops a message and everything after it, `$set` changes session fields and
//! `$patch` edits or removes messages. So the whole file is replayed on every change, keeping
//! each message's last copy in the order messages first appeared, and a record is located by
//! the byte span of that copy's JSON object. Records are replaced from the first message
//! whose copy moved, so a growing session costs only its new messages.
//!
//! `$patch` is ignored. It restates a reply's text in another shape, masks large tool output
//! or removes what compression summarised; like the other sources, we keep the full history.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;

use super::{
    FileParse, ImageRef, Item, JsonlFormat, Meta, Rec, Role, SessionUpdate, key_values, plain,
    time_ms,
};

pub struct Gemini;

impl JsonlFormat for Gemini {
    const SOURCE: &'static str = "gemini";
    const VERSION: u32 = 1;
    type State = ();

    /// The records of one message object: a whole line, or an element of a `messages` list.
    /// Only reading records back goes through here; [`parse`] replays the file.
    fn line(&self, v: &Value, _: &mut (), _: &mut Meta, out: &mut Vec<Item>) {
        message_items(v, out);
    }
}

/// Runtime directories: `~/.gemini`, and `~/.cache/.gemini`, where the CLI keeps them under
/// the macOS sandbox (`SANDBOX=sandbox-exec`). `GEMINI_CLI_HOME` replaces the home directory.
pub fn default_roots(home: &Path) -> Vec<PathBuf> {
    let base = std::env::var_os("GEMINI_CLI_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.to_path_buf());
    vec![base.join(".gemini"), base.join(".cache/.gemini")]
}

/// `<root>/tmp/<project>/chats/session-*.jsonl` (or a legacy `.json` with no `.jsonl` beside
/// it) and `<root>/tmp/<project>/chats/<session id>/*.jsonl`.
pub fn discover(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root.join("tmp")) else {
        return;
    };
    let projects: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| super::entry_type(e).is_some_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    // Directories named by the hash of the project path are copied, not moved, to the named
    // ones: skip what the named copy has too.
    let named: HashMap<String, &PathBuf> = projects
        .iter()
        .filter(|p| !is_hash(dir_name(p)))
        .filter_map(|p| Some((sha256_hex(&marker(p)?), p)))
        .collect();
    for project in &projects {
        let twin = named.get(dir_name(project)).map(|p| p.join("chats"));
        chats(&project.join("chats"), twin.as_deref(), out);
    }
}

fn chats(dir: &Path, twin: Option<&Path>, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(file_type) = super::entry_type(&entry) else {
            continue;
        };
        if file_type.is_dir() {
            let Ok(agents) = std::fs::read_dir(entry.path()) else {
                continue;
            };
            let twin = twin.map(|t| t.join(entry.file_name()));
            for agent in agents.flatten() {
                if super::entry_type(&agent).is_some_and(|t| t.is_file()) {
                    keep(agent.path(), twin.as_deref(), out);
                }
            }
        } else if file_type.is_file() && entry.file_name().to_string_lossy().starts_with("session-")
        {
            keep(entry.path(), twin, out);
        }
    }
}

/// A transcript, unless it is a legacy `.json` that resuming rewrote to a `.jsonl` beside it
/// (the `.json` stays), or the named copy of a hash directory has it too.
fn keep(path: PathBuf, twin: Option<&Path>, out: &mut Vec<PathBuf>) {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    let legacy = name.ends_with(".json");
    if !legacy && !name.ends_with(".jsonl") {
        return;
    }
    let jsonl = if legacy {
        format!("{name}l")
    } else {
        name.to_string()
    };
    if legacy && path.with_file_name(&jsonl).exists() {
        return;
    }
    if twin.is_some_and(|t| t.join(name).exists() || t.join(&jsonl).exists()) {
        return;
    }
    out.push(path);
}

fn dir_name(path: &Path) -> &str {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
}

/// Old project directories are named by the SHA-256 of the project path.
fn is_hash(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

fn sha256_hex(s: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The project path a project directory's `.project_root` names.
fn marker(project: &Path) -> Option<String> {
    let text = std::fs::read_to_string(project.join(".project_root")).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// The project a transcript belongs to: its directory's `.project_root`, else the registry
/// (`<runtime>/projects.json`, project path to directory name) entry for the directory, or
/// for the hash the directory or the session is named by.
fn project_cwd(path: &Path, project_hash: Option<&str>) -> Option<String> {
    let chats = path
        .ancestors()
        .skip(1)
        .take(2)
        .find(|a| a.file_name().is_some_and(|n| n == "chats"))?;
    let project = chats.parent()?;
    if let Some(root) = marker(project) {
        return Some(root);
    }
    let dir = dir_name(project);
    let registry = project.parent()?.parent()?.join("projects.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(registry).ok()?).ok()?;
    let projects = v.get("projects")?.as_object()?;
    if let Some((root, _)) = projects.iter().find(|(_, slug)| slug.as_str() == Some(dir)) {
        return Some(root.clone());
    }
    projects
        .keys()
        .find(|root| {
            let hash = sha256_hex(root);
            hash == dir || Some(hash.as_str()) == project_hash
        })
        .cloned()
}

/// `cd '<cwd>' && gemini --resume <id>`; a subagent reopens the session that started it.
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
        Some(cwd) => format!("cd {} && gemini --resume {id}", super::sh_quote(cwd)),
        None => format!("gemini --resume {id}"),
    })
}

// ----- replaying the log -----

/// The fields of a line that decide what it does, read without parsing the rest.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Fields<'a> {
    #[serde(rename = "$rewindTo", borrow)]
    rewind_to: Option<&'a RawValue>,
    #[serde(rename = "$patch", borrow)]
    patch: Option<&'a RawValue>,
    #[serde(rename = "$set", borrow)]
    set: Option<&'a RawValue>,
    #[serde(borrow)]
    id: Option<&'a RawValue>,
    #[serde(rename = "sessionId", borrow)]
    session_id: Option<&'a RawValue>,
    #[serde(rename = "projectHash", borrow)]
    project_hash: Option<&'a RawValue>,
    #[serde(rename = "startTime", borrow)]
    start_time: Option<&'a RawValue>,
    #[serde(rename = "lastUpdated", borrow)]
    last_updated: Option<&'a RawValue>,
    #[serde(borrow)]
    summary: Option<&'a RawValue>,
    #[serde(borrow)]
    kind: Option<&'a RawValue>,
    #[serde(borrow)]
    messages: Option<&'a RawValue>,
}

fn string(raw: Option<&RawValue>) -> Option<String> {
    serde_json::from_str(raw?.get()).ok()
}

fn is_object(raw: &RawValue) -> bool {
    raw.get().starts_with('{')
}

/// Where a value sits in the buffer it was parsed from.
fn span(base: &[u8], raw: &RawValue) -> (u64, u32) {
    let s = raw.get();
    (
        (s.as_ptr() as usize - base.as_ptr() as usize) as u64,
        s.len() as u32,
    )
}

/// A message's last copy.
struct Kept {
    id: String,
    pos: u64,
    len: u32,
}

/// The session as the CLI loads it, `$patch` aside.
#[derive(Default)]
struct Log {
    msgs: Vec<Kept>,
    at: HashMap<String, usize>,
    session_id: Option<String>,
    project_hash: Option<String>,
    start: Option<i64>,
    last: Option<i64>,
    summary: Option<String>,
    kind: Option<String>,
}

impl Log {
    /// One line, in the CLI's order of precedence. `whole` is the line's span.
    fn line(&mut self, base: &[u8], f: &Fields, whole: (u64, u32)) {
        if let Some(target) = string(f.rewind_to) {
            self.rewind(&target);
        } else if f.patch.is_some_and(is_object) {
            // Ignored: see the module notes.
        } else if let (Some(id), None) = (string(f.id), f.patch) {
            self.upsert(id, whole);
        } else if let Some(set) = f.set.filter(|s| is_object(s)) {
            if let Ok(set) = serde_json::from_str::<Fields>(set.get()) {
                self.fields(base, &set);
            }
        } else if string(f.session_id).is_some() && string(f.project_hash).is_some() {
            self.fields(base, f);
        }
    }

    /// Session fields, and messages listed in full (legacy files and checkpoints). Listed
    /// messages are added to the ones before rather than replacing them, like `$patch`'s
    /// removals are ignored.
    fn fields(&mut self, base: &[u8], f: &Fields) {
        let take = |slot: &mut Option<String>, raw: Option<&RawValue>| {
            if let Some(s) = string(raw) {
                *slot = Some(s);
            }
        };
        take(&mut self.session_id, f.session_id);
        take(&mut self.project_hash, f.project_hash);
        take(&mut self.summary, f.summary);
        take(&mut self.kind, f.kind);
        let time = |raw: Option<&RawValue>| time_ms(Some(&Value::String(string(raw)?)));
        if let Some(t) = time(f.start_time) {
            self.start = Some(t);
        }
        if let Some(t) = time(f.last_updated) {
            self.last = Some(t);
        }
        let Some(list) = f.messages else {
            return;
        };
        let Ok(list) = serde_json::from_str::<Vec<&RawValue>>(list.get()) else {
            return;
        };
        for m in list {
            if let Ok(mf) = serde_json::from_str::<Fields>(m.get())
                && mf.patch.is_none()
                && let Some(id) = string(mf.id)
            {
                self.upsert(id, span(base, m));
            }
        }
    }

    /// A message keeps the place it first had; its copy is the latest.
    fn upsert(&mut self, id: String, (pos, len): (u64, u32)) {
        match self.at.get(&id) {
            Some(&i) => {
                self.msgs[i].pos = pos;
                self.msgs[i].len = len;
            }
            None => {
                self.at.insert(id.clone(), self.msgs.len());
                self.msgs.push(Kept { id, pos, len });
            }
        }
    }

    /// Drop a message and everything after it; an unknown one drops everything.
    fn rewind(&mut self, id: &str) {
        let from = self.at.get(id).copied().unwrap_or(0);
        for m in self.msgs.drain(from..) {
            self.at.remove(&m.id);
        }
    }
}

/// What the next run needs to keep the records of messages that did not change.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    sid: Option<String>,
    /// Per kept message, in order: a fingerprint of its copy, its first record's sequence
    /// number and the messages (user and assistant records) before it.
    #[serde(default)]
    msgs: Vec<(u64, u32, u64)>,
    #[serde(default)]
    total: u32,
    #[serde(default)]
    messages: u64,
    #[serde(default)]
    found: Found,
}

/// What the records of kept messages said about the session.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Found {
    /// The first prompt and the message it is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt: Option<(usize, String)>,
    /// The first slash command and the message it is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<(usize, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first_ts: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_ts: Option<i64>,
}

/// FNV-1a of a message's copy and where it is.
fn fingerprint(bytes: &[u8], pos: u64) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes.iter().chain(&pos.to_le_bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The line without surrounding whitespace, and where it starts.
fn trimmed(line: &[u8]) -> (usize, &[u8]) {
    let start = line
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(line.len());
    let end = line
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(start, |e| e + 1);
    (start, &line[start..end])
}

/// Replay a transcript and give its session, keeping the records of messages that did not
/// change since the run that left `state`.
pub fn parse(path: &Path, state: Option<&str>) -> Result<FileParse> {
    let bytes = std::fs::read(path)?;
    let mut log = Log::default();
    let mut bad_lines = 0;
    if path.extension().is_some_and(|e| e == "json") {
        // Written whole on every change: a half-written file fails and is read next time.
        let f: Fields = serde_json::from_slice(&bytes)?;
        log.fields(&bytes, &f);
    } else {
        let mut pos = 0;
        // An unterminated last line may still be being written.
        while let Some(n) = bytes[pos..].iter().position(|&b| b == b'\n') {
            let (start, body) = trimmed(&bytes[pos..pos + n]);
            if !body.is_empty() {
                match serde_json::from_slice::<Fields>(body) {
                    Ok(f) => log.line(&bytes, &f, ((pos + start) as u64, body.len() as u32)),
                    Err(_) => bad_lines += 1,
                }
            }
            pos += n + 1;
        }
    }

    let prev: State = state
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let session_id = log.session_id.clone().or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_string)
    });
    let marks: Vec<u64> = log
        .msgs
        .iter()
        .map(|m| fingerprint(&bytes[m.pos as usize..][..m.len as usize], m.pos))
        .collect();
    let same = if prev.sid == session_id {
        prev.msgs
            .iter()
            .zip(&marks)
            .take_while(|(p, m)| p.0 == **m)
            .count()
    } else {
        0
    };
    let (from_seq, mut messages) = if same == 0 {
        (0, 0)
    } else {
        match prev.msgs.get(same) {
            Some(&(_, seq, before)) => (seq, before),
            None => (prev.total, prev.messages),
        }
    };
    let mut found = if same == 0 {
        Found::default()
    } else {
        prev.found
    };
    // Found again if their message changed.
    found.prompt = found.prompt.filter(|(i, _)| *i < same);
    found.command = found.command.filter(|(i, _)| *i < same);

    let mut msgs = prev.msgs;
    msgs.truncate(same);
    let mut records = Vec::new();
    let mut seq = from_seq;
    let mut items = Vec::new();
    for (i, m) in log.msgs.iter().enumerate().skip(same) {
        msgs.push((marks[i], seq, messages));
        let Ok(v) = serde_json::from_slice::<Value>(&bytes[m.pos as usize..][..m.len as usize])
        else {
            continue;
        };
        if let Some(model) = v
            .get("model")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            found.model = Some(model.to_string());
        }
        items.clear();
        message_items(&v, &mut items);
        for (part, item) in items.drain(..).enumerate() {
            if item.role == Role::User {
                let slot = if item.text.starts_with(['/', '?']) {
                    &mut found.command
                } else {
                    &mut found.prompt
                };
                slot.get_or_insert_with(|| (i, item.text.clone()));
            }
            let ts = item.ts_ms.filter(|t| *t > 0).or(found.last_ts).unwrap_or(0);
            if ts > 0 {
                found.first_ts = Some(found.first_ts.map_or(ts, |f| f.min(ts)));
                found.last_ts = Some(found.last_ts.map_or(ts, |l| l.max(ts)));
            }
            if item.role.is_message() {
                messages += 1;
            }
            records.push(Rec {
                seq,
                pos: m.pos,
                len: m.len,
                part: part.min(u16::MAX as usize) as u16,
                ts,
                role: item.role,
                tool: item.tool,
                text: item.text,
            });
            seq += 1;
        }
    }

    let mut meta = Meta {
        session_id: session_id.clone(),
        cwd: project_cwd(path, log.project_hash.as_deref()),
        ..Meta::default()
    };
    let parent_dir = path.parent().map(dir_name).filter(|n| *n != "chats");
    let subagent = parent_dir.is_some() || log.kind.as_deref() == Some("subagent");
    meta.kind = Some(if subagent { "subagent" } else { "main" }.into());
    meta.parent = parent_dir.map(str::to_string);
    // A subagent's summary is its result, so its task names it better.
    let summary = log.summary.as_deref();
    let prompt = found.prompt.as_ref().map(|(_, t)| t.as_str());
    let command = found.command.as_ref().map(|(_, t)| t.as_str());
    let titles = if subagent {
        [prompt, summary, command]
    } else {
        [summary, prompt, command]
    };
    for title in titles.into_iter().flatten() {
        meta.set_title(title);
    }
    for t in [log.start, log.last, found.first_ts, found.last_ts]
        .into_iter()
        .flatten()
    {
        meta.saw_time(t);
    }
    if let Some(model) = &found.model {
        meta.extra
            .insert("model".into(), Value::from(model.as_str()));
    }

    let state = State {
        sid: session_id,
        msgs,
        total: seq,
        messages,
        found,
    };
    Ok(FileParse {
        sessions: vec![SessionUpdate {
            meta,
            from_seq,
            records,
            total: seq,
            messages,
        }],
        gone: Vec::new(),
        full: true,
        state: serde_json::to_value(&state)?,
        end: 0,
        bad_lines,
    })
}

// ----- messages -----

/// Replies the CLI makes up itself.
const SYNTHETIC_REPLIES: &[&str] = &[
    "[The previous response was interrupted before it completed.]",
    "Got it. Thanks for the additional context!",
    "[Continuing from previous AI thoughts...]",
];

fn message_items(v: &Value, out: &mut Vec<Item>) {
    let ts = time_ms(v.get("timestamp"));
    match v.get("type").and_then(Value::as_str) {
        Some("user") => {
            if let Some(item) = user_item(v) {
                out.push(item.at(ts));
            }
        }
        Some("gemini") => {
            let text = joined_text(&parts(v.get("content"), "/content"));
            if !text.trim().is_empty() && !SYNTHETIC_REPLIES.contains(&text.trim()) {
                out.push(Item::new(Role::Assistant, text).at(ts));
            }
            let calls = v.get("toolCalls").and_then(Value::as_array);
            for (j, call) in calls.into_iter().flatten().enumerate() {
                let name = call
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|n| !n.is_empty());
                let args = call.get("args").unwrap_or(&Value::Null);
                let tool = name.map(str::to_string);
                out.push(
                    Item::new(Role::ToolUse, render_call(name.unwrap_or_default(), args))
                        .tool(tool.clone())
                        .at(ts),
                );
                let (mut text, images) =
                    tool_output(call.get("result"), &format!("/toolCalls/{j}/result"));
                if text.is_empty()
                    && let Some(shown) = call.get("resultDisplay").and_then(Value::as_str)
                {
                    text = shown.to_string();
                }
                if !text.is_empty() || !images.is_empty() {
                    out.push(
                        Item::new(Role::ToolResult, text)
                            .tool(tool)
                            .at(time_ms(call.get("timestamp")).or(ts))
                            .images(images),
                    );
                }
            }
        }
        // info, error and warning: the CLI's own notices.
        _ => {}
    }
}

/// What the user typed (`displayContent`, without expanded `@file` contents), with the
/// images they attached. Tool responses sent back as user turns, the session context, the
/// compression summary and the CLI's "Please continue." are not the user's.
fn user_item(v: &Value) -> Option<Item> {
    let content = parts(v.get("content"), "/content");
    if content
        .iter()
        .any(|(_, p)| p.get("functionResponse").is_some())
    {
        return None;
    }
    let typed = |list: &[(String, &Value)]| {
        let kept: Vec<(String, &Value)> = list
            .iter()
            .filter(|(_, p)| {
                !part_text(p).is_some_and(|t| {
                    let t = t.trim_start();
                    t.starts_with("<session_context>") || t.starts_with("<hook_context>")
                })
            })
            .cloned()
            .collect();
        joined_text(&kept)
    };
    let shown = typed(&parts(v.get("displayContent"), "/displayContent"));
    let text = if shown.trim().is_empty() {
        typed(&content)
    } else {
        shown
    };
    if text.contains("<state_snapshot>") || text.trim() == "Please continue." {
        return None;
    }
    let images: Vec<ImageRef> = content
        .iter()
        .filter_map(|(at, p)| inline_image(p, at))
        .collect();
    if text.trim().is_empty() && images.is_empty() {
        return None;
    }
    Some(Item::new(Role::User, text).images(images))
}

// ----- parts, shared with Qwen Code (a fork of this CLI) -----

/// The parts of a `PartListUnion` (a string, a part, or a list of either), each with its
/// JSON pointer.
pub(crate) fn parts<'a>(content: Option<&'a Value>, at: &str) -> Vec<(String, &'a Value)> {
    match content {
        Some(Value::Array(list)) => list
            .iter()
            .enumerate()
            .map(|(i, p)| (format!("{at}/{i}"), p))
            .collect(),
        Some(v @ (Value::Object(_) | Value::String(_))) => vec![(at.to_string(), v)],
        _ => Vec::new(),
    }
}

/// A part's text; thoughts have none.
pub(crate) fn part_text(p: &Value) -> Option<&str> {
    match p {
        Value::String(s) => Some(s),
        Value::Object(o) if o.get("thought").and_then(Value::as_bool) != Some(true) => {
            o.get("text").and_then(Value::as_str)
        }
        _ => None,
    }
}

/// The text parts joined as the CLI streams them: with nothing between.
pub(crate) fn joined_text(list: &[(String, &Value)]) -> String {
    list.iter().filter_map(|(_, p)| part_text(p)).collect()
}

/// An inline image part (`inlineData` with an image type).
pub(crate) fn inline_image(p: &Value, at: &str) -> Option<ImageRef> {
    let data = p.get("inlineData")?;
    data.get("data")?.as_str()?;
    let media_type = data.get("mimeType").and_then(Value::as_str);
    if media_type.is_some_and(|m| !m.starts_with("image/")) {
        return None;
    }
    Some(ImageRef::new(format!("{at}/inlineData/data"), media_type))
}

/// The text of a `functionResponse`: its `output`, else its `error`, else its other fields;
/// images it carries go to `images`.
pub(crate) fn function_output(fr: &Value, at: &str, images: &mut Vec<ImageRef>) -> String {
    let media = fr.get("parts").and_then(Value::as_array);
    for (m, p) in media.into_iter().flatten().enumerate() {
        images.extend(inline_image(p, &format!("{at}/parts/{m}")));
    }
    let Some(response) = fr.get("response") else {
        return String::new();
    };
    let Some(obj) = response.as_object() else {
        return plain(response);
    };
    // Binary parts a tool returned, moved into the next turn by the CLI.
    let injected = obj.get("__binary_injection__").and_then(Value::as_array);
    for (k, p) in injected.into_iter().flatten().enumerate() {
        images.extend(inline_image(
            p,
            &format!("{at}/response/__binary_injection__/{k}"),
        ));
    }
    let said: Vec<&str> = ["output", "error"]
        .iter()
        .filter_map(|k| obj.get(*k).and_then(Value::as_str))
        .filter(|s| !s.is_empty())
        .collect();
    if !said.is_empty() {
        return said.join("\n");
    }
    obj.iter()
        .filter(|(k, _)| *k != "__binary_injection__")
        .map(|(k, v)| format!("{k}: {}", plain(v)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A tool call's result parts: function responses, text and images.
fn tool_output(result: Option<&Value>, at: &str) -> (String, Vec<ImageRef>) {
    let mut texts = Vec::new();
    let mut images = Vec::new();
    for (at, p) in parts(result, at) {
        if let Some(fr) = p.get("functionResponse") {
            texts.push(function_output(
                fr,
                &format!("{at}/functionResponse"),
                &mut images,
            ));
        } else if let Some(image) = inline_image(p, &at) {
            images.push(image);
        } else if let Some(text) = part_text(p) {
            texts.push(text.to_string());
        }
    }
    texts.retain(|t| !t.is_empty());
    (texts.join("\n"), images)
}

/// A readable rendering of a tool call's arguments (Gemini CLI's and Qwen Code's tools).
pub(crate) fn render_call(name: &str, args: &Value) -> String {
    let Some(obj) = args.as_object() else {
        return plain(args);
    };
    let s = |key: &str| obj.get(key).and_then(Value::as_str).unwrap_or_default();
    let joined = |keys: &[&str], sep: &str| {
        keys.iter()
            .map(|k| s(k))
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join(sep)
    };
    let path = joined(&["file_path", "absolute_path"], " ");
    let shown = match name {
        "run_shell_command" if s("description").is_empty() => s("command").to_string(),
        "run_shell_command" if !s("command").is_empty() => {
            format!("# {}\n{}", s("description"), s("command"))
        }
        "read_file" if !path.is_empty() => {
            let mut out = path;
            for key in ["start_line", "end_line", "offset", "limit"] {
                if let Some(v) = obj.get(key).filter(|v| !v.is_null()) {
                    out.push_str(&format!(" {key}={}", plain(v)));
                }
            }
            out
        }
        "write_file" if !path.is_empty() => format!("{path}\n{}", s("content")),
        "replace" | "edit" if !path.is_empty() => {
            format!("{path}\n- {}\n+ {}", s("old_string"), s("new_string"))
        }
        "grep_search" | "search_file_content" | "glob" => joined(
            &[
                "pattern",
                "dir_path",
                "path",
                "include_pattern",
                "include",
                "glob",
            ],
            " ",
        ),
        "list_directory" => joined(&["dir_path", "path"], " "),
        "web_fetch" => joined(&["url", "prompt"], "\n"),
        "google_web_search" | "web_search" => s("query").to_string(),
        "agent" | "task" => joined(&["description", "prompt"], "\n"),
        _ => String::new(),
    };
    if shown.is_empty() {
        key_values(args)
    } else {
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::source::{Kind, read_image, read_items};

    const MAIN: &str = "5d1e2f3a-6b7c-4d8e-9f01-23456789abcd";
    const AGENT: &str = "codebase_investigator-8f3a2c";
    const LEGACY: &str = "1b2c3d4e-5f60-4a71-8b92-a3b4c5d6e7f8";
    const PROJECT: &str = "/Users/alice/work/billing";

    fn fixture_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/home/.gemini")
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap().flatten() {
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), &target).unwrap();
            }
        }
    }

    /// A copy of the fixture runtime directory (only what Gemini CLI writes).
    fn copy_root() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(".gemini");
        copy_dir(&fixture_root().join("tmp"), &root.join("tmp"));
        std::fs::copy(
            fixture_root().join("projects.json"),
            root.join("projects.json"),
        )
        .unwrap();
        (dir, root)
    }

    fn chats(root: &Path) -> PathBuf {
        root.join("tmp/billing/chats")
    }

    fn main_file(root: &Path) -> PathBuf {
        chats(root).join("session-2026-11-20T09-15-5d1e2f3a.jsonl")
    }

    fn agent_file(root: &Path) -> PathBuf {
        chats(root).join(MAIN).join(format!("{AGENT}.jsonl"))
    }

    fn legacy_file(root: &Path) -> PathBuf {
        chats(root).join("session-2026-10-02T14-03-1b2c3d4e.json")
    }

    fn append(path: &Path, line: &str) {
        let mut text = std::fs::read_to_string(path).unwrap();
        text.push_str(line);
        text.push('\n');
        std::fs::write(path, text).unwrap();
    }

    /// Parse, then check that every record reads back the same from its span.
    fn parse_and_check(path: &Path, state: Option<&str>) -> FileParse {
        let parsed = parse(path, state).unwrap();
        let update = &parsed.sessions[0];
        let spans: Vec<_> = update
            .records
            .iter()
            .map(|r| (r.pos, r.len, r.part))
            .collect();
        let sid = update.meta.session_id.clone().unwrap();
        let items = read_items(Kind::Gemini, path, &sid, &spans).unwrap();
        for (rec, item) in update.records.iter().zip(items) {
            let item = item.expect("record reads back");
            assert_eq!(
                item.text, rec.text,
                "record {} reads back differently",
                rec.seq
            );
            assert_eq!(item.role, rec.role);
        }
        parsed
    }

    fn view(update: &SessionUpdate) -> Vec<(u32, &str, Option<&str>, &str)> {
        update
            .records
            .iter()
            .map(|r| (r.seq, r.role.as_str(), r.tool.as_deref(), r.text.as_str()))
            .collect()
    }

    #[test]
    fn finds_sessions_subagents_and_legacy_files() {
        let (_dir, root) = copy_root();
        let mut found = Vec::new();
        discover(&root, &mut found);
        found.sort();
        let mut want = vec![main_file(&root), agent_file(&root), legacy_file(&root)];
        want.sort();
        assert_eq!(found, want);

        // A legacy file that resuming rewrote to JSONL counts once, as the JSONL.
        let resumed = chats(&root).join("session-2026-10-02T14-03-1b2c3d4e.jsonl");
        std::fs::write(&resumed, "").unwrap();
        // The old hash-named directory the CLI copied to the named one.
        let hashed = root.join("tmp").join(sha256_hex(PROJECT)).join("chats");
        std::fs::create_dir_all(hashed.join(MAIN)).unwrap();
        for name in [
            "session-2026-11-20T09-15-5d1e2f3a.jsonl",
            "session-2026-09-01T08-00-0a0b0c0d.json",
        ] {
            std::fs::write(hashed.join(name), "").unwrap();
        }
        std::fs::write(hashed.join(MAIN).join(format!("{AGENT}.jsonl")), "").unwrap();
        // Not transcripts.
        std::fs::write(chats(&root).join("session-x.jsonl.tmp-123"), "").unwrap();
        std::fs::write(chats(&root).join("notes.jsonl"), "").unwrap();
        let mut found = Vec::new();
        discover(&root, &mut found);
        found.sort();
        let mut want = vec![
            main_file(&root),
            agent_file(&root),
            resumed,
            hashed.join("session-2026-09-01T08-00-0a0b0c0d.json"),
        ];
        want.sort();
        assert_eq!(found, want);
    }

    #[test]
    fn replays_the_log_into_records() {
        let (_dir, root) = copy_root();
        let parsed = parse_and_check(&main_file(&root), None);
        assert_eq!(parsed.bad_lines, 0);
        assert!(parsed.full);
        let update = &parsed.sessions[0];
        assert_eq!(update.from_seq, 0);
        assert_eq!(
            view(update),
            vec![
                (0, "user", None, "迁移账单表之前要准备什么？ @db/schema.sql"),
                (1, "assistant", None, "在那之前回滚还来得及"),
                (
                    2,
                    "tool_use",
                    Some("run_shell_command"),
                    "# 备份账单库\npg_dump billing > /tmp/billing.sql"
                ),
                (
                    3,
                    "tool_result",
                    Some("run_shell_command"),
                    "Command: pg_dump billing\nOutput: 已导出 42 张表"
                ),
                (4, "user", None, "再检查一下 invoices 的外键"),
                (
                    5,
                    "assistant",
                    None,
                    "外键都指向 customers 表，可以放心迁移。"
                ),
                (
                    6,
                    "tool_use",
                    Some("read_file"),
                    "db/schema.sql start_line=1"
                ),
                (
                    7,
                    "tool_result",
                    Some("read_file"),
                    "CREATE TABLE invoices (customer_id int REFERENCES customers(id));"
                ),
            ]
        );
        assert_eq!(update.total, 8);
        assert_eq!(update.messages, 4);
        let meta = &update.meta;
        assert_eq!(meta.session_id.as_deref(), Some(MAIN));
        assert_eq!(meta.cwd.as_deref(), Some(PROJECT));
        assert_eq!(meta.kind.as_deref(), Some("main"));
        assert_eq!(meta.parent, None);
        assert_eq!(meta.title.as_deref(), Some("账单表迁移前的备份与外键检查"));
        assert_eq!(meta.extra["model"], "gemini-3-pro-preview");
        assert_eq!(meta.started_ms, Some(1_795_166_100_000));
        assert_eq!(meta.last_ms, Some(1_795_166_190_000));
    }

    #[test]
    fn a_subagent_is_named_by_its_task() {
        let (_dir, root) = copy_root();
        let parsed = parse_and_check(&agent_file(&root), None);
        let update = &parsed.sessions[0];
        let meta = &update.meta;
        assert_eq!(meta.session_id.as_deref(), Some(AGENT));
        assert_eq!(meta.kind.as_deref(), Some("subagent"));
        assert_eq!(meta.parent.as_deref(), Some(MAIN));
        assert_eq!(meta.cwd.as_deref(), Some(PROJECT));
        assert_eq!(
            meta.title.as_deref(),
            Some("找出所有引用 invoices 表的外键")
        );
        assert_eq!(update.messages, 2);
        assert_eq!(
            resume_command(AGENT, Some("subagent"), Some(PROJECT), Some(MAIN)).as_deref(),
            Some(format!("cd {PROJECT} && gemini --resume {MAIN}").as_str())
        );
    }

    #[test]
    fn legacy_files_locate_records_inside_the_object() {
        let (_dir, root) = copy_root();
        let path = legacy_file(&root);
        let parsed = parse_and_check(&path, None);
        let update = &parsed.sessions[0];
        assert_eq!(update.meta.session_id.as_deref(), Some(LEGACY));
        assert_eq!(
            update.meta.title.as_deref(),
            Some("给 invoices 加一个 paid_at 字段")
        );
        assert_eq!(
            view(update).iter().map(|r| r.1).collect::<Vec<_>>(),
            ["user", "assistant", "tool_use", "tool_result"]
        );
        // Each record's span is its message object, not the file.
        let text = std::fs::read_to_string(&path).unwrap();
        let (user, reply) = (&update.records[0], &update.records[1]);
        assert!(user.pos > 0 && user.pos + u64::from(user.len) < reply.pos);
        assert!(text[user.pos as usize..].starts_with('{'));
        assert_eq!(
            &text[(reply.pos + u64::from(reply.len) - 1) as usize..][..1],
            "}"
        );

        // A half-written file is an error, so the last good parse stays.
        std::fs::write(&path, "{\"sessionId\": \"x\", \"messages\": [").unwrap();
        assert!(parse(&path, None).is_err());
    }

    #[test]
    fn only_changed_messages_are_parsed_again() {
        let (_dir, root) = copy_root();
        let path = main_file(&root);
        let first = parse(&path, None).unwrap();
        let state = first.state.to_string();

        // Nothing new: nothing to replace.
        let again = parse(&path, Some(&state)).unwrap();
        assert_eq!(again.sessions[0].from_seq, 8);
        assert!(again.sessions[0].records.is_empty());
        assert_eq!(again.sessions[0].meta, first.sessions[0].meta);

        // The last reply written again (its token counts), then a new prompt.
        let text = std::fs::read_to_string(&path).unwrap();
        let last = text
            .lines()
            .rfind(|l| l.contains("\"id\":\"b7e1c2d3-0005\""))
            .unwrap()
            .replace("\"total\":2400", "\"total\":2500");
        append(&path, &last);
        append(
            &path,
            r#"{"id":"b7e1c2d3-0006","timestamp":"2026-11-20T09:17:00.000Z","type":"user","content":[{"text":"pelican 表也要迁移吗"}]}"#,
        );
        let next = parse_and_check(&path, Some(&state));
        let update = &next.sessions[0];
        assert_eq!(update.from_seq, 5, "from the reply written again");
        assert_eq!(
            view(update).iter().map(|r| r.0).collect::<Vec<_>>(),
            [5, 6, 7, 8]
        );
        assert_eq!(update.records[3].text, "pelican 表也要迁移吗");
        assert_eq!(update.total, 9);
        assert_eq!(update.messages, 5);
        assert_eq!(
            update.meta.title.as_deref(),
            Some("账单表迁移前的备份与外键检查")
        );

        // A rewind drops the prompt again; the records before it stay.
        append(&path, r#"{"$rewindTo":"b7e1c2d3-0006"}"#);
        let rewound = parse(&path, Some(&next.state.to_string())).unwrap();
        let update = &rewound.sessions[0];
        assert_eq!(update.from_seq, 8);
        assert!(update.records.is_empty());
        assert_eq!(update.total, 8);
        assert_eq!(update.messages, 4);

        // Without the state, the same records from scratch.
        let fresh = parse(&path, None).unwrap();
        assert_eq!(fresh.sessions[0].total, 8);
        assert_eq!(fresh.sessions[0].records.len(), 8);
    }

    #[test]
    fn notices_context_and_synthetic_turns_are_not_records() {
        let mut out = Vec::new();
        for line in [
            r#"{"id":"1","type":"info","content":"Request cancelled."}"#,
            r#"{"id":"2","type":"user","content":[{"text":"<session_context>\nToday is Monday.\n</session_context>"}]}"#,
            r#"{"id":"3","type":"user","content":[{"functionResponse":{"name":"x","response":{"output":"y"}}}]}"#,
            r#"{"id":"4","type":"user","content":[{"text":"<state_snapshot>\n<overall_goal>迁移</overall_goal>\n</state_snapshot>"}]}"#,
            r#"{"id":"5","type":"gemini","content":"Got it. Thanks for the additional context!"}"#,
            r#"{"id":"6","type":"gemini","content":[{"text":"先想一想","thought":true}],"thoughts":[{"subject":"s","description":"d"}]}"#,
            r#"{"id":"7","type":"user","content":"Please continue."}"#,
        ] {
            message_items(&serde_json::from_str(line).unwrap(), &mut out);
        }
        assert!(out.is_empty(), "{out:#?}");

        // A prompt with a hook's context and an image; the context is not the user's.
        let v: Value = serde_json::from_str(
            r#"{"id":"8","type":"user","content":[{"text":"看看这张图"},{"inlineData":{"mimeType":"image/png","data":"iVBORw0KGgoAAAA"}},{"text":"<hook_context>lint ok</hook_context>"}]}"#,
        )
        .unwrap();
        message_items(&v, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "看看这张图");
        assert_eq!(out[0].images[0].at, "/content/1/inlineData/data");
    }

    #[test]
    fn tool_results_keep_their_images() {
        let (_dir, root) = copy_root();
        let path = main_file(&root);
        append(
            &path,
            r#"{"id":"b7e1c2d3-0009","timestamp":"2026-11-20T09:18:00.000Z","type":"gemini","content":"","toolCalls":[{"id":"read_file-3","name":"read_file","args":{"file_path":"docs/er.png"},"result":[{"functionResponse":{"id":"read_file-3","name":"read_file","response":{"output":"Binary content provided (1 item(s))."},"parts":[{"inlineData":{"mimeType":"image/png","data":"iVBORw0KGgoAAAA"}}]}}],"status":"success","timestamp":"2026-11-20T09:18:01.000Z"}]}"#,
        );
        let parsed = parse(&path, None).unwrap();
        let update = &parsed.sessions[0];
        let rec = update.records.last().unwrap();
        assert_eq!(rec.text, "Binary content provided (1 item(s)).");
        let items = read_items(Kind::Gemini, &path, MAIN, &[(rec.pos, rec.len, rec.part)]).unwrap();
        let image = &items[0].as_ref().unwrap().images[0];
        assert_eq!(
            image.at,
            "/toolCalls/0/result/0/functionResponse/parts/0/inlineData/data"
        );
        let (media_type, data) = read_image(Kind::Gemini, &path, (rec.pos, rec.len, rec.part), 0)
            .unwrap()
            .unwrap();
        assert_eq!(media_type, "image/png");
        assert_eq!(data, "iVBORw0KGgoAAAA");
    }

    #[test]
    fn tool_calls_render_readably() {
        let call = |name: &str, args: &str| render_call(name, &serde_json::from_str(args).unwrap());
        assert_eq!(
            call("run_shell_command", r#"{"command":"ls -la"}"#),
            "ls -la"
        );
        assert_eq!(
            call(
                "replace",
                r#"{"file_path":"a.rs","old_string":"x","new_string":"y"}"#
            ),
            "a.rs\n- x\n+ y"
        );
        assert_eq!(
            call("grep_search", r#"{"pattern":"TODO","dir_path":"src"}"#),
            "TODO src"
        );
        assert_eq!(
            call("codebase_investigator", r#"{"objective":"找外键"}"#),
            "objective: 找外键"
        );
    }
}
