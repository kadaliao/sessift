//! Cline. The CLI and the VS Code extension (4.x) share one session store,
//! `~/.cline/data/sessions/<id>/`: a manifest `<id>.json` with the title and directory, and
//! the conversation `<id>.messages.json`, both pretty-printed JSON rewritten whole. Subagents
//! and team tasks write `<child>.messages.json` into their root session's folder.
//!
//! Older versions kept a folder per task, `tasks/<id>/api_conversation_history.json` (an
//! array of Anthropic messages), in the extension's globalStorage or in `~/.cline/data`.
//! Roo Code, a fork of Cline, still writes these folders, so their parsing lives here too.
//!
//! Records are located by message index (`pos`) and item index within it (`part`); `len`
//! holds a fingerprint of the message, so reading back a message that has since changed
//! finds nothing rather than the wrong text.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::Value;

use super::{
    FileParse, ImageRef, Item, Kind, Meta, Rec, Role, SessionUpdate, entry_type, image_payload,
    key_values, plain, sh_quote, str_at, time_ms,
};

pub const SOURCE: &str = "cline";
/// Bump to re-parse every Cline file.
pub const VERSION: u32 = 1;

const MESSAGES_SUFFIX: &str = ".messages.json";
/// A task folder's conversation.
pub(crate) const HISTORY_FILE: &str = "api_conversation_history.json";

/// VS Code and the editors built on it, whose globalStorage holds extension data.
const EDITORS: [&str; 5] = ["Code", "Code - Insiders", "VSCodium", "Cursor", "Windsurf"];

/// An extension's globalStorage folder in every VS Code-family editor.
pub(crate) fn editor_storage(home: &Path, extension: &str) -> Vec<PathBuf> {
    let base = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.join(".config")
    };
    EDITORS
        .iter()
        .map(|app| base.join(app).join("User/globalStorage").join(extension))
        .collect()
}

fn env_dir(var: &str) -> Option<PathBuf> {
    let value = std::env::var(var).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| PathBuf::from(value))
}

/// `CLINE_DATA_DIR`, else `<CLINE_DIR or ~/.cline>/data`.
fn data_dir(home: &Path) -> PathBuf {
    env_dir("CLINE_DATA_DIR").unwrap_or_else(|| {
        env_dir("CLINE_DIR")
            .unwrap_or_else(|| home.join(".cline"))
            .join("data")
    })
}

/// The session store: `CLINE_SESSION_DATA_DIR`, else `<data>/sessions`.
pub fn sessions_root(home: &Path) -> PathBuf {
    env_dir("CLINE_SESSION_DATA_DIR").unwrap_or_else(|| data_dir(home).join("sessions"))
}

/// Folders holding `tasks/`: the extension's globalStorage in each editor, and the data
/// directory, where the old standalone CLI kept them.
pub fn task_roots(home: &Path) -> Vec<PathBuf> {
    let mut roots = vec![data_dir(home)];
    roots.extend(editor_storage(home, "saoudrizwan.claude-dev"));
    roots
}

/// `<root>/<id>/*.messages.json`: a session and its subagents and team tasks.
pub fn discover_sessions(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(dirs) = std::fs::read_dir(root) else {
        return;
    };
    for dir in dirs.flatten() {
        if !entry_type(&dir).is_some_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(files) = std::fs::read_dir(dir.path()) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name();
            let sdk = name
                .to_str()
                .is_some_and(|n| n.len() > MESSAGES_SUFFIX.len() && n.ends_with(MESSAGES_SUFFIX));
            if sdk && entry_type(&file).is_some_and(|t| t.is_file()) {
                out.push(file.path());
            }
        }
    }
}

/// `<root>/tasks/<id>/api_conversation_history.json`.
pub fn discover_tasks(root: &Path, out: &mut Vec<PathBuf>) {
    discover_task_files(root, &[HISTORY_FILE], out);
}

/// `<root>/tasks/<id>/<name>`, the first of `names` that exists in each task folder.
pub(crate) fn discover_task_files(root: &Path, names: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(dirs) = std::fs::read_dir(root.join("tasks")) else {
        return;
    };
    for dir in dirs.flatten() {
        if !entry_type(&dir).is_some_and(|t| t.is_dir()) {
            continue;
        }
        let path = dir.path();
        if let Some(file) = names.iter().map(|n| path.join(n)).find(|p| p.is_file()) {
            out.push(file);
        }
    }
}

fn is_sdk(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(MESSAGES_SUFFIX))
}

/// Name of the folder a file sits in: the root session id or the task id.
fn folder_name(path: &Path) -> Option<&str> {
    path.parent()?.file_name()?.to_str()
}

/// The manifest of the session whose folder holds `path` (an SDK messages file), which
/// carries the title and directory and changes without the messages file.
pub fn manifest_path(path: &Path) -> Option<PathBuf> {
    if !is_sdk(path) {
        return None;
    }
    let name = folder_name(path)?;
    Some(path.parent()?.join(format!("{name}.json")))
}

/// Leave out task folders that were moved into the session store. The move keeps the id,
/// the session store has the conversation since, and Cline itself lists only that one.
pub fn drop_migrated(found: &mut Vec<(Kind, PathBuf)>) {
    let sessions: HashSet<String> = found
        .iter()
        .filter(|(kind, path)| *kind == Kind::Cline && is_sdk(path))
        .filter_map(|(_, path)| folder_name(path).map(str::to_string))
        .collect();
    if sessions.is_empty() {
        return;
    }
    found.retain(|(kind, path)| {
        *kind != Kind::Cline
            || is_sdk(path)
            || !folder_name(path).is_some_and(|id| sessions.contains(id))
    });
}

pub fn parse(path: &Path) -> Result<FileParse> {
    Ok(doc(path)?.into_parse())
}

pub fn read_items(path: &Path, spans: &[(u64, u32, u16)]) -> Result<Vec<Option<Item>>> {
    Ok(doc(path)?.read_items(spans))
}

pub fn read_image(
    path: &Path,
    span: (u64, u32, u16),
    index: usize,
) -> Result<Option<(String, String)>> {
    Ok(doc(path)?.image(span, index))
}

fn doc(path: &Path) -> Result<Doc> {
    if is_sdk(path) {
        sdk_doc(path)
    } else {
        let mut doc = task_doc(path, TaskFlavor::Cline, Meta::default())?;
        doc.meta.kind = Some("main".into());
        Ok(doc)
    }
}

/// Task ids of older Cline versions are the creation time in milliseconds.
fn task_id_time(path: &Path) -> Option<i64> {
    folder_name(path)?
        .parse::<i64>()
        .ok()
        .filter(|ms| *ms > 1_000_000_000_000)
}

/// Shell command that resumes a session. Only the session store can be resumed (with the
/// CLI, which starts in the current directory); task folders cannot.
pub fn resume_command(
    session_id: &str,
    session_kind: Option<&str>,
    cwd: Option<&str>,
    path: &str,
) -> Option<String> {
    let path = Path::new(path);
    if !is_sdk(path) {
        return None;
    }
    // Subagents and team tasks live in their root session; resuming opens that.
    let id = match session_kind {
        Some("subagent") => folder_name(path)?,
        _ => session_id,
    };
    Some(match cwd {
        Some(cwd) => format!("cd {} && cline --id {}", sh_quote(cwd), sh_quote(id)),
        None => format!("cline --id {}", sh_quote(id)),
    })
}

// ----- one transcript, read whole -----

/// A transcript's metadata, its messages and the records they yield.
pub(crate) struct Doc {
    pub meta: Meta,
    messages: Vec<Value>,
    entries: Vec<Entry>,
    last_ts: i64,
}

struct Entry {
    pos: u32,
    part: u16,
    check: u32,
    item: Item,
}

impl Doc {
    fn new(meta: Meta, messages: Vec<Value>) -> Doc {
        let last_ts = meta.started_ms.unwrap_or_default();
        Doc {
            meta,
            messages,
            entries: Vec::new(),
            last_ts,
        }
    }

    /// Add the records of message `pos`. A message without a time takes the last one seen.
    fn push(&mut self, pos: usize, items: Vec<Item>) {
        let msg = &self.messages[pos];
        let ts = time_ms(msg.get("ts")).filter(|t| *t > 0);
        if let Some(ts) = ts {
            self.last_ts = self.last_ts.max(ts);
        }
        let ts = ts.unwrap_or(self.last_ts);
        let check = fingerprint(msg);
        for (part, mut item) in items.into_iter().enumerate() {
            if item.text.trim().is_empty() && item.images.is_empty() {
                continue;
            }
            item.ts_ms = Some(ts);
            if ts > 0 {
                self.meta.saw_time(ts);
            }
            if item.role == Role::User {
                self.meta.set_title(&item.text);
            }
            self.entries.push(Entry {
                pos: pos as u32,
                part: part.min(u16::MAX as usize) as u16,
                check,
                item,
            });
        }
    }

    pub(crate) fn into_parse(self) -> FileParse {
        let mut messages = 0;
        let records: Vec<Rec> = self
            .entries
            .into_iter()
            .enumerate()
            .map(|(seq, e)| {
                if e.item.role.is_message() {
                    messages += 1;
                }
                Rec {
                    seq: seq as u32,
                    pos: e.pos as u64,
                    len: e.check,
                    part: e.part,
                    ts: e.item.ts_ms.unwrap_or_default(),
                    role: e.item.role,
                    tool: e.item.tool,
                    text: e.item.text,
                }
            })
            .collect();
        FileParse {
            sessions: vec![SessionUpdate {
                meta: self.meta,
                from_seq: 0,
                total: records.len() as u32,
                records,
                messages,
            }],
            gone: Vec::new(),
            full: true,
            state: Value::Null,
            end: 0,
            bad_lines: 0,
        }
    }

    fn find(&self, (pos, check, part): (u64, u32, u16)) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|e| e.pos as u64 == pos && e.part == part && e.check == check)
    }

    pub(crate) fn read_items(&self, spans: &[(u64, u32, u16)]) -> Vec<Option<Item>> {
        spans
            .iter()
            .map(|&span| {
                let entry = self.find(span)?;
                let msg = &self.messages[entry.pos as usize];
                let mut item = entry.item.clone();
                item.images
                    .retain_mut(|image| match image_payload(msg, image) {
                        Some((media_type, data)) => {
                            image.media_type = media_type;
                            image.bytes = data.len() as u64 / 4 * 3;
                            true
                        }
                        None => false,
                    });
                Some(item)
            })
            .collect()
    }

    pub(crate) fn image(&self, span: (u64, u32, u16), index: usize) -> Option<(String, String)> {
        let entry = self.find(span)?;
        let image = entry.item.images.get(index)?;
        image_payload(&self.messages[entry.pos as usize], image)
            .map(|(media_type, data)| (media_type, data.to_string()))
    }
}

/// FNV-1a of a message's role and content.
fn fingerprint(msg: &Value) -> u32 {
    let role = str_at(msg, &["role"]).unwrap_or_default();
    let content = msg.get("content").map(Value::to_string).unwrap_or_default();
    let mut hash: u32 = 0x811c_9dc5;
    for b in role.bytes().chain([0]).chain(content.bytes()) {
        hash ^= b as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

pub(crate) fn read_json(path: &Path) -> Result<Value> {
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))
}

// ----- the session store -----

/// The prompt the CLI adds when the user approves switching to act mode.
const ACT_MODE_CONTINUATION: &str =
    "The user approved switching to act mode. Continue with the approved plan now.";
/// Appended to a task folder's history when it moves into the session store.
const LEGACY_RESUME_WARNING: &str = "Warning: this is a legacy conversation, which means tool names may have changed. Please use the most up-to-date tools you are aware of.";

fn sdk_doc(path: &Path) -> Result<Doc> {
    let mut file = read_json(path)?;
    let manifest = manifest_path(path)
        .and_then(|p| read_json(&p).ok())
        .unwrap_or(Value::Null);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let id = name.strip_suffix(MESSAGES_SUFFIX).unwrap_or(name);
    let root = folder_name(path) == Some(id);
    let mut meta = Meta {
        session_id: Some(id.to_string()),
        cwd: ["cwd", "workspace_root"]
            .into_iter()
            .filter_map(|k| str_at(&manifest, &[k]))
            .find(|v| !v.is_empty())
            .map(str::to_string),
        ..Meta::default()
    };
    let metadata = manifest.get("metadata").unwrap_or(&Value::Null);
    // A fork or an import starts with a copy of another conversation, up to this time.
    let mut copied_until = None;
    if root {
        let fork = str_at(metadata, &["fork", "forkedFromSessionId"]);
        meta.kind = Some(if fork.is_some() { "fork" } else { "main" }.into());
        meta.parent = fork.map(str::to_string);
        if let Some(title) = str_at(metadata, &["title"]) {
            meta.set_title(title);
        }
        if let Some(t) = time_ms(manifest.get("started_at")) {
            meta.saw_time(t);
        }
        copied_until = time_ms(metadata.pointer("/fork/forkedAt"))
            .or_else(|| time_ms(metadata.pointer("/importedFrom/importedAt")));
        if let Some(tool) = str_at(metadata, &["importedFrom", "tool"]) {
            meta.extra.insert("imported_from".into(), tool.into());
        }
    } else {
        meta.kind = Some("subagent".into());
        meta.parent = str_at(&file, &["origin", "parentThreadId"])
            .filter(|p| !p.is_empty())
            .or(folder_name(path))
            .map(str::to_string);
    }
    for key in ["provider", "model", "source"] {
        if let Some(v) = str_at(&manifest, &[key]).filter(|v| !v.is_empty()) {
            meta.extra.insert(key.into(), v.into());
        }
    }
    if let Some(t) = time_ms(file.get("updated_at")) {
        meta.saw_time(t);
    }
    let messages = match file.get_mut("messages").map(Value::take) {
        Some(Value::Array(messages)) => messages,
        _ => Vec::new(),
    };
    // Messages up to the warning came from a task folder and follow its conventions.
    let legacy_until = messages
        .iter()
        .position(|m| text_blocks_of(m).any(|t| t.contains(LEGACY_RESUME_WARNING)))
        .unwrap_or(0);
    let names = tool_names(&messages);
    let mut doc = Doc::new(meta, messages);
    for pos in 0..doc.messages.len() {
        let msg = &doc.messages[pos];
        if let (Some(until), Some(ts)) = (copied_until, time_ms(msg.get("ts")))
            && ts <= until
        {
            continue;
        }
        let items = if pos < legacy_until {
            task_items(msg, &names)
        } else {
            sdk_items(msg, &names)
        };
        doc.push(pos, items);
    }
    Ok(doc)
}

fn sdk_items(msg: &Value, names: &HashMap<String, String>) -> Vec<Item> {
    let metadata = msg.get("metadata").unwrap_or(&Value::Null);
    let display_only = metadata.get("displayOnly").and_then(Value::as_bool) == Some(true);
    if display_only || matches!(str_at(metadata, &["displayRole"]), Some("status" | "error")) {
        return Vec::new();
    }
    if str_at(metadata, &["kind"]) == Some("compaction_summary") {
        // Compaction drops the messages it summarises; this is all that is left of them.
        let text = str_at(metadata, &["summary"])
            .map(str::to_string)
            .unwrap_or_else(|| {
                let text = text_blocks_of(msg).collect::<Vec<_>>().join("\n");
                text.strip_prefix("Context summary:")
                    .unwrap_or(&text)
                    .trim()
                    .to_string()
            });
        return vec![Item::new(Role::Summary, text)];
    }
    match str_at(msg, &["role"]) {
        Some("assistant") => assistant_items(msg),
        Some("user") => {
            let mut out = Vec::new();
            let mut texts = Vec::new();
            let mut images = Vec::new();
            for (j, block) in blocks(msg) {
                match block_type(block) {
                    Some("text") => {
                        if let Some(text) = block_text(block)
                            && let Some(text) = display_input(text)
                        {
                            texts.push(text);
                        }
                    }
                    Some("image") => images.extend(image_ref(block, &format!("/content/{j}"))),
                    Some("tool_result") => {
                        let (text, images) = render_result(block, &format!("/content/{j}"));
                        let body = xml_result(&text).map_or(text.clone(), |(_, body)| body);
                        out.push(
                            Item::new(Role::ToolResult, body)
                                .tool(result_tool(block, names))
                                .images(images),
                        );
                    }
                    _ => {}
                }
            }
            if !texts.is_empty() || !images.is_empty() {
                out.push(Item::new(Role::User, texts.join("\n\n")).images(images));
            }
            out
        }
        _ => Vec::new(),
    }
}

/// What the user typed, as Cline shows it: without the `user_input` wrapper and mode
/// notices, a slash command as `/name …`. `None` for text Cline adds itself.
fn display_input(text: &str) -> Option<String> {
    let t = text.trim();
    let synthetic = t.is_empty()
        || t.starts_with("[TASK RESUMPTION]")
        || t.starts_with("<hook_context")
        || t == ACT_MODE_CONTINUATION
        || t.contains(LEGACY_RESUME_WARNING);
    if synthetic {
        return None;
    }
    let slash = t
        .strip_prefix("<user_command")
        .filter(|_| t.ends_with("</user_command>"))
        .and_then(|rest| rest.split_once('>'))
        .and_then(|(attrs, _)| attrs.split_once("slash=\""))
        .and_then(|(_, v)| v.split_once('"'))
        .map(|(slash, _)| slash.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut body = t.to_string();
    for tag in ["user_input", "user_command"] {
        body = remove_tag_markers(&body, tag);
    }
    let body = strip_elements(&body, &["mode_notice", "skill-root", "hook_context"]);
    let body = body.trim();
    let shown = match slash {
        Some(slash) if body.is_empty() => format!("/{slash}"),
        Some(slash) => format!("/{slash} {body}"),
        None => body.to_string(),
    };
    (!shown.is_empty()).then_some(shown)
}

/// `<tag …>` and `</tag>` removed, the text between them kept.
fn remove_tag_markers(s: &str, tag: &str) -> String {
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = find_open(rest, tag) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        rest = match rest.find('>') {
            Some(end) => &rest[end + 1..],
            None => "",
        };
    }
    out.push_str(rest);
    out.replace(&close, "")
}

// ----- task folders (older Cline, Roo Code) -----

/// Which tool wrote a task folder: they differ in where the directory appears.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskFlavor {
    Cline,
    Roo,
}

/// A task folder's conversation, with `meta` filled in by the caller. The id is the folder
/// name; the directory, unless given, comes from the environment details.
pub(crate) fn task_doc(path: &Path, flavor: TaskFlavor, mut meta: Meta) -> Result<Doc> {
    let messages = match read_json(path)? {
        Value::Array(messages) => messages,
        _ => Vec::new(),
    };
    let marker = match flavor {
        TaskFlavor::Cline => "# Current Working Directory (",
        TaskFlavor::Roo => "# Current Workspace Directory (",
    };
    let cwd = messages
        .iter()
        .filter(|m| str_at(m, &["role"]) == Some("user"))
        .flat_map(text_blocks_of)
        .find_map(|t| {
            let (_, rest) = t.split_once(marker)?;
            let (dir, _) = rest.split_once(") Files")?;
            // Several workspace folders show the primary one's name, not a path.
            (!dir.starts_with("Primary:") && !dir.is_empty()).then(|| dir.to_string())
        });
    meta.session_id = folder_name(path).map(str::to_string);
    if meta.cwd.is_none() {
        meta.cwd = cwd;
    }
    if let Some(t) = task_id_time(path) {
        meta.saw_time(t);
    }
    let names = tool_names(&messages);
    let mut doc = Doc::new(meta, messages);
    for pos in 0..doc.messages.len() {
        let items = task_items(&doc.messages[pos], &names);
        doc.push(pos, items);
    }
    Ok(doc)
}

/// Elements the user typed, in the text a task folder sends as the user: the task, answers,
/// feedback and messages added later. Everything else there is written by the tool.
const HUMAN_TAGS: [&str; 4] = ["task", "user_message", "feedback", "answer"];
/// Context the tool attaches to results and messages.
const NOISE_TAGS: [&str; 7] = [
    "environment_details",
    "file_content",
    "hook_context",
    "explicit_instructions",
    "system-reminder",
    "mode_notice",
    "thinking",
];

fn task_items(msg: &Value, names: &HashMap<String, String>) -> Vec<Item> {
    // Roo keeps reasoning as messages of their own and hides old ones behind markers.
    if str_at(msg, &["type"]) == Some("reasoning")
        || msg.get("isTruncationMarker").and_then(Value::as_bool) == Some(true)
    {
        return Vec::new();
    }
    match str_at(msg, &["role"]) {
        Some("assistant") => assistant_items(msg),
        Some("user") if msg.get("isSummary").and_then(Value::as_bool) == Some(true) => {
            // Roo's condensing: the summary is a user message; what it replaces stays.
            let text = text_blocks_of(msg).collect::<Vec<_>>().join("\n");
            let text = strip_elements(&text, &NOISE_TAGS);
            let text = text.trim();
            let text = text.strip_prefix("## Conversation Summary").unwrap_or(text);
            vec![Item::new(Role::Summary, text.trim())]
        }
        Some("user") => task_user_items(msg, names),
        _ => Vec::new(),
    }
}

/// A result being collected: older versions write `[tool for 'x'] Result:` as a text block
/// of its own, followed by the result's blocks.
struct OpenResult {
    tool: Option<String>,
    text: String,
    images: Vec<ImageRef>,
}

fn task_user_items(msg: &Value, names: &HashMap<String, String>) -> Vec<Item> {
    let mut out = Vec::new();
    let mut open: Option<OpenResult> = None;
    let mut loose_images = Vec::new();
    for (j, block) in blocks(msg) {
        let at = format!("/content/{j}");
        match block_type(block) {
            Some("text") => {
                let text = block_text(block).unwrap_or_default();
                if let Some((tool, body)) = xml_result(text) {
                    flush(&mut open, &mut out);
                    open = Some(OpenResult {
                        tool: Some(tool),
                        text: body,
                        images: Vec::new(),
                    });
                } else if let Some(result) = open.as_mut() {
                    result.text.push('\n');
                    result.text.push_str(text);
                } else {
                    let (humans, _) = human_parts(text);
                    out.extend(humans.into_iter().map(|h| Item::new(Role::User, h)));
                }
            }
            Some("image") => match open.as_mut() {
                Some(result) => result.images.extend(image_ref(block, &at)),
                None => loose_images.extend(image_ref(block, &at)),
            },
            Some("tool_result") => {
                // A result block is complete; later text blocks are not part of it.
                flush(&mut open, &mut out);
                let (text, images) = render_result(block, &at);
                let (tool, text) = match xml_result(&text) {
                    Some((tool, body)) => (result_tool(block, names).or(Some(tool)), body),
                    None => (result_tool(block, names), text),
                };
                open = Some(OpenResult { tool, text, images });
                flush(&mut open, &mut out);
            }
            _ => {}
        }
    }
    flush(&mut open, &mut out);
    // Pasted images go with the first thing the user wrote in the message.
    if !loose_images.is_empty()
        && let Some(item) = out.iter_mut().find(|i| i.role == Role::User)
    {
        item.images.append(&mut loose_images);
    }
    out
}

/// A collected result as records: the result, then what the user wrote into it (feedback
/// and answers arrive inside tool results).
fn flush(open: &mut Option<OpenResult>, out: &mut Vec<Item>) {
    let Some(result) = open.take() else {
        return;
    };
    let (mut humans, rest) = human_parts(&result.text);
    let (feedback, rest) = json_feedback(&rest);
    humans.extend(feedback);
    let rest = strip_elements(&rest, &NOISE_TAGS);
    let rest = rest.trim();
    // Images go with what the user wrote, when there is something.
    let mut images = Some(result.images);
    if !rest.is_empty() || humans.is_empty() {
        let mut item = Item::new(Role::ToolResult, rest).tool(result.tool);
        if humans.is_empty() {
            item.images = images.take().unwrap_or_default();
        }
        out.push(item);
    }
    for human in humans {
        out.push(Item::new(Role::User, human).images(images.take().unwrap_or_default()));
    }
}

/// `[tool for 'x'] Result:` at the start of a result's text: the tool and the rest.
fn xml_result(text: &str) -> Option<(String, String)> {
    let first = text.lines().next()?;
    let desc = first.strip_prefix('[')?;
    let at = desc.find("] Result:")?;
    let tool = desc[..at]
        .split(|c: char| c.is_whitespace() || c == ']')
        .next()
        .filter(|t| !t.is_empty())?;
    let body = text[1 + at + "] Result:".len()..].trim();
    Some((tool.to_string(), body.to_string()))
}

/// Roo's approval answers: `{"status":"approved","feedback":"…"}` before a result.
fn json_feedback(text: &str) -> (Option<String>, String) {
    let trimmed = text.trim_start();
    if !trimmed.starts_with('{') {
        return (None, text.to_string());
    }
    let mut stream = serde_json::Deserializer::from_str(trimmed).into_iter::<Value>();
    let Some(Ok(v)) = stream.next() else {
        return (None, text.to_string());
    };
    let feedback = v
        .get("status")
        .and_then(Value::as_str)
        .and(v.get("feedback").and_then(Value::as_str))
        .map(str::trim)
        .filter(|f| !f.is_empty());
    match feedback {
        Some(f) => (
            Some(f.to_string()),
            trimmed[stream.byte_offset()..].to_string(),
        ),
        None => (None, text.to_string()),
    }
}

/// Bodies of the human elements in `text` whose opening tag starts a line, and the text
/// with them cut out.
fn human_parts(text: &str) -> (Vec<String>, String) {
    let mut humans = Vec::new();
    let mut rest = String::new();
    let mut cur = text;
    loop {
        let next = HUMAN_TAGS
            .iter()
            .filter_map(|tag| line_start_element(cur, tag).map(|span| (span, *tag)))
            .min_by_key(|(span, _)| span.0);
        let Some(((start, body, end), _)) = next else {
            rest.push_str(cur);
            break;
        };
        rest.push_str(&cur[..start]);
        let body = cur[body.0..body.1].trim();
        if !body.is_empty() {
            humans.push(body.to_string());
        }
        cur = &cur[end..];
    }
    (humans, rest)
}

/// The first `<tag>` element starting a line: its start, body range and end.
fn line_start_element(s: &str, tag: &str) -> Option<(usize, (usize, usize), usize)> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut from = 0;
    loop {
        let at = from + s[from..].find(&open)?;
        if at == 0 || s.as_bytes()[at - 1] == b'\n' {
            let body = at + open.len();
            return Some(match s[body..].find(&close) {
                Some(len) => (at, (body, body + len), body + len + close.len()),
                None => (at, (body, s.len()), s.len()),
            });
        }
        from = at + open.len();
    }
}

/// Where `<tag` opens an element (followed by `>` or whitespace).
fn find_open(s: &str, tag: &str) -> Option<usize> {
    let open = format!("<{tag}");
    let mut from = 0;
    loop {
        let at = from + s[from..].find(&open)?;
        let after = s[at + open.len()..].chars().next();
        if matches!(after, Some('>') | Some(' ') | Some('\n') | Some('\t')) {
            return Some(at);
        }
        from = at + open.len();
    }
}

/// `text` without the elements named in `tags`, attributes or not. An element left open
/// runs to the end.
fn strip_elements(text: &str, tags: &[&str]) -> String {
    let mut s = text.to_string();
    for tag in tags {
        let close = format!("</{tag}>");
        while let Some(at) = find_open(&s, tag) {
            let end = s[at..]
                .find(&close)
                .map_or(s.len(), |len| at + len + close.len());
            s.replace_range(at..end, "");
        }
    }
    s
}

// ----- shared by both stores -----

/// Content blocks with their index; a string content is one text block.
fn blocks(msg: &Value) -> Box<dyn Iterator<Item = (usize, &Value)> + '_> {
    match msg.get("content") {
        Some(Value::Array(blocks)) => Box::new(blocks.iter().enumerate()),
        Some(content @ Value::String(_)) => Box::new(std::iter::once((usize::MAX, content))),
        _ => Box::new(std::iter::empty()),
    }
}

/// Type of a block; a bare string is text.
fn block_type(block: &Value) -> Option<&str> {
    match block {
        Value::String(_) => Some("text"),
        _ => str_at(block, &["type"]),
    }
}

/// Text of the text blocks of a message.
fn text_blocks_of(msg: &Value) -> impl Iterator<Item = &str> {
    blocks(msg)
        .filter(|(_, b)| block_type(b) == Some("text"))
        .filter_map(|(_, b)| block_text(b))
}

/// Text of a text block (or of a bare string).
fn block_text(block: &Value) -> Option<&str> {
    match block {
        Value::String(s) => Some(s),
        _ => block.get("text").and_then(Value::as_str),
    }
}

fn assistant_items(msg: &Value) -> Vec<Item> {
    let mut out = Vec::new();
    for (_, block) in blocks(msg) {
        match block_type(block) {
            Some("text") => {
                let text = block_text(block).unwrap_or_default();
                // Older models write their reasoning into the text.
                let text = strip_elements(text, &["thinking"]);
                out.push(Item::new(Role::Assistant, text.trim()));
            }
            Some("tool_use") => {
                let name = str_at(block, &["name"]).unwrap_or_default();
                let input = block.get("input").unwrap_or(&Value::Null);
                out.push(
                    Item::new(Role::ToolUse, render_input(name, input))
                        .tool(Some(name.to_string()).filter(|n| !n.is_empty())),
                );
            }
            _ => {}
        }
    }
    out
}

/// Tool names by call id, for results that do not name their tool.
fn tool_names(messages: &[Value]) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for msg in messages {
        for (_, block) in blocks(msg) {
            if block_type(block) == Some("tool_use")
                && let (Some(id), Some(name)) = (str_at(block, &["id"]), str_at(block, &["name"]))
            {
                names.insert(id.to_string(), name.to_string());
            }
        }
    }
    names
}

fn result_tool(block: &Value, names: &HashMap<String, String>) -> Option<String> {
    str_at(block, &["name"])
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .or_else(|| str_at(block, &["tool_use_id"]).and_then(|id| names.get(id).cloned()))
}

/// An image block: `{type, data, mediaType}` (session store) or `{type, source: {type:
/// "base64", data, media_type}}` (Anthropic), at JSON pointer `at` within its message.
fn image_ref(block: &Value, at: &str) -> Option<ImageRef> {
    if block.get("data").is_some_and(Value::is_string) {
        return Some(ImageRef::new(
            format!("{at}/data"),
            str_at(block, &["mediaType"]),
        ));
    }
    (str_at(block, &["source", "type"]) == Some("base64")).then(|| {
        ImageRef::new(
            format!("{at}/source/data"),
            str_at(block, &["source", "media_type"]),
        )
    })
}

/// A tool result's text and images. Structured results (lists of `{query, result}`) read
/// as their queries and results.
fn render_result(block: &Value, at: &str) -> (String, Vec<ImageRef>) {
    let mut images = Vec::new();
    let text = match block.get("content") {
        Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
            Ok(v @ (Value::Array(_) | Value::Object(_))) if is_operations(&v) => operations(&v),
            _ => s.clone(),
        },
        Some(Value::Array(items)) => {
            let mut parts = Vec::new();
            for (k, item) in items.iter().enumerate() {
                match block_type(item) {
                    Some("text") => parts.push(plain(item.get("text").unwrap_or(item))),
                    Some("image") => {
                        images.extend(image_ref(item, &format!("{at}/content/{k}")));
                        parts.push("[image]".into());
                    }
                    _ if is_operations(item) => parts.push(operations(item)),
                    _ => parts.push(plain(item)),
                }
            }
            parts.join("\n")
        }
        Some(other) => plain(other),
        None => String::new(),
    };
    (text, images)
}

fn is_operations(v: &Value) -> bool {
    let op = |o: &Value| o.get("query").is_some() && o.get("result").is_some();
    match v {
        Value::Array(items) => !items.is_empty() && items.iter().all(op),
        other => op(other),
    }
}

fn operations(v: &Value) -> String {
    let one = |o: &Value| {
        [o.get("query"), o.get("result"), o.get("error")]
            .into_iter()
            .flatten()
            .map(plain)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    };
    match v {
        Value::Array(items) => items.iter().map(one).collect::<Vec<_>>().join("\n\n"),
        other => one(other),
    }
}

/// A readable rendering of a tool call: the session store's tools, and those of older
/// Cline and Roo Code. Others as `key: value` lines.
pub(crate) fn render_input(name: &str, input: &Value) -> String {
    let Some(obj) = input.as_object() else {
        return plain(input);
    };
    let s = |key: &str| obj.get(key).map(plain).unwrap_or_default();
    let list = |key: &str, field: &str| -> Vec<String> {
        obj.get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|v| match v.get(field) {
                Some(f) => plain(f),
                None => plain(v),
            })
            .collect()
    };
    let join = |parts: Vec<String>| {
        parts
            .into_iter()
            .filter(|p| !p.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    };
    match name {
        "run_commands" => join(
            obj.get("commands")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|c| match c {
                    Value::Object(o) => {
                        std::iter::once(o.get("command").map(plain).unwrap_or_default())
                            .chain(
                                o.get("args")
                                    .and_then(Value::as_array)
                                    .into_iter()
                                    .flatten()
                                    .map(plain),
                            )
                            .collect::<Vec<_>>()
                            .join(" ")
                    }
                    other => plain(other),
                })
                .collect(),
        ),
        "execute_command" => s("command"),
        "read_file" | "list_files" | "list_code_definition_names" if obj.contains_key("path") => {
            s("path")
        }
        "search_files" => join(vec![s("path"), s("regex"), s("file_pattern")]),
        "read_files" | "read_file" if obj.contains_key("files") => join(
            obj["files"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|f| {
                    let path = f.get("path").map(plain).unwrap_or_else(|| plain(f));
                    match (f.get("start_line"), f.get("end_line")) {
                        (Some(a), Some(b)) => format!("{path} {}-{}", plain(a), plain(b)),
                        _ => path,
                    }
                })
                .collect(),
        ),
        "search_codebase" => join(list("queries", "query")),
        "fetch_web_content" => join(
            obj.get("requests")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|r| join(vec![plain(&r["url"]), plain(&r["prompt"])]))
                .collect(),
        ),
        "editor" => {
            let mut out = s("path");
            if obj.contains_key("old_text") {
                out.push_str(&format!("\n- {}", s("old_text")));
            }
            if obj.contains_key("new_text") {
                out.push_str(&format!("\n+ {}", s("new_text")));
            }
            out
        }
        "write_to_file" => join(vec![s("path"), s("content")]),
        "replace_in_file" | "apply_diff" => join(vec![s("path"), s("diff")]),
        "apply_patch" => join(vec![s("input"), s("patch")]),
        "skills" => format!("{} {}", s("skill"), s("args")).trim().to_string(),
        "ask_question" | "ask_followup_question" => {
            let mut parts = vec![s("question")];
            parts.extend(list("options", "text"));
            parts.extend(list("follow_up", "text"));
            join(parts)
        }
        "attempt_completion" => join(vec![s("result"), s("command")]),
        "submit_and_exit" => s("summary"),
        "plan_mode_respond" => s("response"),
        "spawn_agent" => s("task"),
        "new_task" => join(vec![s("mode"), s("message"), s("context")]),
        "use_mcp_tool" => join(vec![
            format!("{}/{}", s("server_name"), s("tool_name")),
            s("arguments"),
        ]),
        _ => key_values(input),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A 1x1 PNG.
    pub const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGD4DwABBAEAX+XDSwAAAABJRU5ErkJggg==";

    /// Parse a file, then read every record back from it.
    fn parse_and_check(path: &Path) -> FileParse {
        let parsed = parse(path).unwrap();
        check_read_back(&parsed, |spans| read_items(path, spans).unwrap());
        parsed
    }

    /// Every record of a parse reads back the same.
    pub fn check_read_back(
        parsed: &FileParse,
        read: impl Fn(&[(u64, u32, u16)]) -> Vec<Option<Item>>,
    ) {
        let session = &parsed.sessions[0];
        let spans: Vec<_> = session
            .records
            .iter()
            .map(|r| (r.pos, r.len, r.part))
            .collect();
        let items = read(&spans);
        assert_eq!(items.len(), spans.len());
        for (rec, item) in session.records.iter().zip(items) {
            let item = item.unwrap_or_else(|| panic!("record {} reads back", rec.seq));
            assert_eq!(
                item.text, rec.text,
                "record {} re-reads differently",
                rec.seq
            );
            assert_eq!(item.role, rec.role);
            assert_eq!(item.tool, rec.tool);
        }
    }

    pub fn write(path: &Path, v: &Value) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_string_pretty(v).unwrap()).unwrap();
    }

    fn texts(parsed: &FileParse) -> Vec<(Role, String)> {
        parsed.sessions[0]
            .records
            .iter()
            .map(|r| (r.role, r.text.clone()))
            .collect()
    }

    fn session(dir: &Path) -> PathBuf {
        let root = dir.join("sessions/1781000000000_abcde");
        write(
            &root.join("1781000000000_abcde.json"),
            &serde_json::json!({
                "version": 1, "session_id": "1781000000000_abcde", "source": "cli",
                "started_at": "2026-06-09T10:13:20.000Z", "status": "completed",
                "interactive": true, "provider": "anthropic", "model": "claude-x",
                "cwd": "/Users/alice/work/shop", "workspace_root": "/Users/alice/work/shop",
                "metadata": {"title": "修复结账页"},
                "messages_path": root.join("1781000000000_abcde.messages.json"),
            }),
        );
        let path = root.join("1781000000000_abcde.messages.json");
        write(
            &path,
            &serde_json::json!({
                "version": 1, "updated_at": "2026-06-09T10:13:26.000Z", "agent": "lead",
                "sessionId": "1781000000000_abcde",
                "messages": [
                    {"id": "m1", "role": "user", "ts": 1781000001000i64, "content": [
                        {"type": "text", "text": "<mode_notice>The user switched from plan mode to act mode before sending this message.</mode_notice>\n<user_input mode=\"act\">结账页的总价算错了</user_input>"},
                        {"type": "image", "data": PNG, "mediaType": "image/png"},
                        {"type": "file", "path": "/Users/alice/work/shop/cart.ts", "content": "export {}"}
                    ]},
                    {"id": "m2", "role": "assistant", "ts": 1781000002000i64, "content": [
                        {"type": "thinking", "thinking": "hmm"},
                        {"type": "text", "text": "先看看 cart.ts。"},
                        {"type": "tool_use", "id": "t1", "name": "read_files", "input": {"files": [{"path": "/Users/alice/work/shop/cart.ts", "start_line": 1, "end_line": 40}]}},
                        {"type": "tool_use", "id": "t2", "name": "run_commands", "input": {"commands": ["npm test", {"command": "git", "args": ["status"]}]}}
                    ]},
                    {"id": "m3", "role": "user", "ts": 1781000003000i64, "content": [
                        {"type": "tool_result", "tool_use_id": "t1", "name": "read_files", "content": "[{\"query\":\"/Users/alice/work/shop/cart.ts:1-40\",\"result\":\"1 | export const total = 0\"}]"},
                        {"type": "tool_result", "tool_use_id": "t2", "content": [{"type": "text", "text": "2 passing"}]}
                    ]},
                    {"id": "m4", "role": "assistant", "ts": 1781000004000i64, "content": "改好了。",
                     "metadata": {}},
                    {"id": "m5", "role": "assistant", "content": "Request failed", "metadata": {"displayOnly": true, "displayRole": "error"}},
                    {"id": "m6", "role": "user", "content": "The user approved switching to act mode. Continue with the approved plan now."},
                    {"id": "m7", "role": "user", "ts": 1781000005000i64, "content": "Context summary:\n\n用户修了总价。", "metadata": {"kind": "compaction_summary", "summary": "用户修了总价。"}},
                    {"id": "m8", "role": "user", "ts": 1781000006000i64, "content": [{"type": "text", "text": "<user_command slash=\"deploy\">Deploy the app.</user_command>"}]}
                ]
            }),
        );
        path
    }

    #[test]
    fn session_store_records_titles_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = session(dir.path());
        let parsed = parse_and_check(&path);
        assert!(parsed.full);
        let s = &parsed.sessions[0];
        assert_eq!(s.meta.session_id.as_deref(), Some("1781000000000_abcde"));
        assert_eq!(s.meta.title.as_deref(), Some("修复结账页"));
        assert_eq!(s.meta.cwd.as_deref(), Some("/Users/alice/work/shop"));
        assert_eq!(s.meta.kind.as_deref(), Some("main"));
        assert_eq!(s.meta.extra["model"], "claude-x");
        assert_eq!(s.meta.last_ms, Some(1_781_000_006_000));
        assert_eq!(
            texts(&parsed),
            [
                (Role::User, "结账页的总价算错了".to_string()),
                (Role::Assistant, "先看看 cart.ts。".into()),
                (Role::ToolUse, "/Users/alice/work/shop/cart.ts 1-40".into()),
                (Role::ToolUse, "npm test\ngit status".into()),
                (
                    Role::ToolResult,
                    "/Users/alice/work/shop/cart.ts:1-40\n1 | export const total = 0".into()
                ),
                (Role::ToolResult, "2 passing".into()),
                (Role::Assistant, "改好了。".into()),
                (Role::Summary, "用户修了总价。".into()),
                (Role::User, "/deploy Deploy the app.".into()),
            ]
        );
        assert_eq!(
            s.records[5].tool.as_deref(),
            Some("run_commands"),
            "named by call id"
        );
        assert_eq!(s.messages, 4);
        // The pasted image comes back with the user's words.
        let first = &s.records[0];
        let items = read_items(&path, &[(first.pos, first.len, first.part)]).unwrap();
        let item = items[0].as_ref().unwrap();
        assert_eq!(item.images.len(), 1);
        assert_eq!(item.images[0].media_type, "image/png");
        let (media_type, data) = read_image(&path, (first.pos, first.len, first.part), 0)
            .unwrap()
            .unwrap();
        assert_eq!((media_type.as_str(), data.as_str()), ("image/png", PNG));
        assert_eq!(
            resume_command(
                "1781000000000_abcde",
                Some("main"),
                s.meta.cwd.as_deref(),
                &path.to_string_lossy()
            ),
            Some("cd /Users/alice/work/shop && cline --id 1781000000000_abcde".into())
        );
    }

    #[test]
    fn rewritten_shorter_reads_back_only_what_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let path = session(dir.path());
        let before = parse(&path).unwrap();
        let spans: Vec<_> = before.sessions[0]
            .records
            .iter()
            .map(|r| (r.pos, r.len, r.part))
            .collect();
        let mut file = read_json(&path).unwrap();
        let messages = file["messages"].as_array_mut().unwrap();
        messages.truncate(2);
        messages[1]["content"][1]["text"] = "换个思路。".into();
        write(&path, &file);
        let after = parse_and_check(&path);
        assert_eq!(after.sessions[0].records.len(), 4);
        let items = read_items(&path, &spans).unwrap();
        assert_eq!(items[0].as_ref().unwrap().text, "结账页的总价算错了");
        assert!(
            items[1].is_none(),
            "a changed message is not read as the old one"
        );
        assert!(
            items[4..].iter().all(Option::is_none),
            "removed messages are gone"
        );
    }

    #[test]
    fn subagents_forks_and_migrated_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("sessions/1781000000000_abcde");
        // A subagent of the session: no manifest of its own.
        let child = root.join("1781000000000_abcde__worker.messages.json");
        write(
            &child,
            &serde_json::json!({"version": 1, "agent": "subagent", "sessionId": "1781000000000_abcde__worker",
            "origin": {"source": "cli", "mode": "act", "sessionId": "1781000000000_abcde__worker", "parentThreadId": "1781000000000_abcde"},
            "messages": [
                {"id": "c1", "role": "user", "ts": 1781000002000i64, "content": "列出所有测试文件"},
                {"id": "c2", "role": "assistant", "ts": 1781000003000i64, "content": "共 12 个。"}
            ]}),
        );
        write(
            &root.join("1781000000000_abcde.json"),
            &serde_json::json!({"session_id": "1781000000000_abcde", "cwd": "/Users/alice/work/shop", "started_at": "2026-06-09T10:13:20.000Z"}),
        );
        let parsed = parse_and_check(&child);
        let meta = &parsed.sessions[0].meta;
        assert_eq!(
            meta.session_id.as_deref(),
            Some("1781000000000_abcde__worker")
        );
        assert_eq!(meta.kind.as_deref(), Some("subagent"));
        assert_eq!(meta.parent.as_deref(), Some("1781000000000_abcde"));
        assert_eq!(meta.cwd.as_deref(), Some("/Users/alice/work/shop"));
        assert_eq!(meta.title.as_deref(), Some("列出所有测试文件"));
        assert_eq!(
            resume_command(
                "1781000000000_abcde__worker",
                Some("subagent"),
                meta.cwd.as_deref(),
                &child.to_string_lossy()
            ),
            Some("cd /Users/alice/work/shop && cline --id 1781000000000_abcde".into())
        );

        // A fork starts with a copy of the conversation it came from.
        let fork_dir = dir.path().join("sessions/1781000009000_fghij");
        write(
            &fork_dir.join("1781000009000_fghij.json"),
            &serde_json::json!({"session_id": "1781000009000_fghij", "cwd": "/Users/alice/work/shop",
                "started_at": "2026-06-09T10:20:00.000Z",
                "metadata": {"fork": {"forkedFromSessionId": "1781000000000_abcde", "forkedAt": "2026-06-09T10:20:00.000Z", "source": "cli"}}}),
        );
        let fork = fork_dir.join("1781000009000_fghij.messages.json");
        write(
            &fork,
            &serde_json::json!({"messages": [
                {"id": "c1", "role": "user", "ts": 1781000002000i64, "content": "列出所有测试文件"},
                {"id": "f1", "role": "user", "ts": 1781000700000i64, "content": "<user_input mode=\"plan\">换成只看 e2e</user_input>"}
            ]}),
        );
        let parsed = parse_and_check(&fork);
        assert_eq!(texts(&parsed), [(Role::User, "换成只看 e2e".to_string())]);
        assert_eq!(parsed.sessions[0].meta.kind.as_deref(), Some("fork"));
        assert_eq!(
            parsed.sessions[0].meta.parent.as_deref(),
            Some("1781000000000_abcde")
        );

        // A task folder moved into the store keeps its conventions until the warning.
        let moved_dir = dir.path().join("sessions/1780000000000");
        let moved = moved_dir.join("1780000000000.messages.json");
        write(
            &moved,
            &serde_json::json!({"messages": [
                {"role": "user", "content": [{"type": "text", "text": "<task>\n加一个暗色主题\n</task>"}, {"type": "text", "text": "<environment_details>\n# Current Working Directory (/Users/alice/work/site) Files\n</environment_details>"}]},
                {"role": "assistant", "content": [{"type": "text", "text": "<thinking>先看样式</thinking>\n好的。"}]},
                {"role": "user", "content": LEGACY_RESUME_WARNING},
                {"role": "user", "content": "<user_input mode=\"act\">继续</user_input>"}
            ]}),
        );
        assert_eq!(
            texts(&parse_and_check(&moved)),
            [
                (Role::User, "加一个暗色主题".to_string()),
                (Role::Assistant, "好的。".into()),
                (Role::User, "继续".into()),
            ]
        );

        // Discovery leaves out the task folder of a moved session.
        let mut found = vec![
            (Kind::Cline, moved.clone()),
            (
                Kind::Cline,
                dir.path().join("tasks/1780000000000").join(HISTORY_FILE),
            ),
            (
                Kind::Cline,
                dir.path().join("tasks/1779000000000").join(HISTORY_FILE),
            ),
            (
                Kind::Roo,
                dir.path()
                    .join("roo/tasks/1780000000000")
                    .join(HISTORY_FILE),
            ),
        ];
        drop_migrated(&mut found);
        assert_eq!(found.len(), 3);
        assert!(!found.iter().any(|(k, p)| *k == Kind::Cline
            && p.ends_with("tasks/1780000000000/api_conversation_history.json")));
    }

    #[test]
    fn task_folders_keep_what_the_user_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks/1780000000000").join(HISTORY_FILE);
        write(
            &path,
            &serde_json::json!([
                {"role": "user", "content": [
                    {"type": "text", "text": "<task>\n把 README 翻译成中文\n</task>"},
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": PNG}},
                    {"type": "text", "text": "<environment_details>\n# Current Working Directory (/Users/alice/work/docs) Files\nREADME.md\n</environment_details>"}
                ]},
                {"role": "assistant", "content": [{"type": "text", "text": "<thinking>\n先读文件\n</thinking>\n\n<read_file>\n<path>README.md</path>\n</read_file>"}]},
                {"role": "user", "content": [
                    {"type": "text", "text": "[read_file for 'README.md'] Result:"},
                    {"type": "text", "text": "# Demo\nA demo project."},
                    {"type": "text", "text": "<environment_details>\n# VSCode Visible Files\n</environment_details>"}
                ]},
                {"role": "assistant", "ts": 1780000005000i64, "content": [{"type": "tool_use", "id": "toolu_1", "name": "ask_followup_question", "input": {"question": "要保留英文标题吗？", "options": ["保留", "不保留"]}}]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "toolu_1", "content": "[ask_followup_question for '要保留英文标题吗？'] Result:\n<answer>\n不保留\n</answer>"},
                    {"type": "text", "text": "[ERROR] You did not use a tool in your previous response!"}
                ]},
                {"role": "user", "content": [
                    {"type": "text", "text": "[attempt_completion] Result:\nThe user has provided feedback on the results.\n<feedback>\n标题也要翻译\n</feedback>"}
                ]}
            ]),
        );
        let parsed = parse_and_check(&path);
        let meta = &parsed.sessions[0].meta;
        assert_eq!(meta.session_id.as_deref(), Some("1780000000000"));
        assert_eq!(meta.cwd.as_deref(), Some("/Users/alice/work/docs"));
        assert_eq!(meta.title.as_deref(), Some("把 README 翻译成中文"));
        assert_eq!(
            meta.started_ms,
            Some(1_780_000_000_000),
            "the id is the creation time"
        );
        assert_eq!(
            texts(&parsed),
            [
                (Role::User, "把 README 翻译成中文".to_string()),
                (
                    Role::Assistant,
                    "<read_file>\n<path>README.md</path>\n</read_file>".into()
                ),
                (Role::ToolResult, "# Demo\nA demo project.".into()),
                (Role::ToolUse, "要保留英文标题吗？\n保留\n不保留".into()),
                (Role::User, "不保留".into()),
                (
                    Role::ToolResult,
                    "The user has provided feedback on the results.".into()
                ),
                (Role::User, "标题也要翻译".into()),
            ]
        );
        let s = &parsed.sessions[0];
        assert_eq!(s.records[2].tool.as_deref(), Some("read_file"));
        assert_eq!(s.records[4].ts, 1_780_000_005_000, "times carry forward");
        let first = &s.records[0];
        let item = read_items(&path, &[(first.pos, first.len, first.part)]).unwrap()[0]
            .clone()
            .unwrap();
        assert_eq!(item.images.len(), 1);
        assert!(
            read_image(&path, (first.pos, first.len, first.part), 0)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            resume_command(
                "1780000000000",
                Some("main"),
                meta.cwd.as_deref(),
                &path.to_string_lossy()
            ),
            None
        );
    }

    #[test]
    fn helpers() {
        assert_eq!(
            human_parts("x\n<task>\na\n</task>\n<feedback>b</feedback> <answer>no</answer>"),
            (
                vec!["a".to_string(), "b".into()],
                "x\n\n <answer>no</answer>".into()
            )
        );
        assert_eq!(
            strip_elements(
                "a<file_content path=\"x\">body</file_content>b<environment_details>open",
                &NOISE_TAGS
            ),
            "ab"
        );
        assert_eq!(
            json_feedback("{\"status\":\"approved\",\"feedback\":\"用 pnpm\"}\n\nok"),
            (Some("用 pnpm".to_string()), "\n\nok".into())
        );
        assert_eq!(
            json_feedback(
                "{\"status\":\"denied\",\"message\":\"The user denied this operation.\"}"
            )
            .0,
            None
        );
        assert_eq!(
            xml_result("[execute_command for 'ls'] Result:\nok"),
            Some(("execute_command".into(), "ok".into()))
        );
        assert_eq!(xml_result("[ERROR] oops"), None);
        assert_eq!(
            display_input("[TASK RESUMPTION] This task was interrupted"),
            None
        );
        assert_eq!(
            display_input("<user_command slash=\"team\">x</user_command>").as_deref(),
            Some("/team x")
        );
    }
}
