//! Transcript formats. Each JSONL source turns one line into zero or more records; a shared
//! driver handles files, incremental offsets and parser state.
//!
//! Contract for [`JsonlFormat::line`]: which records a kept line yields, their order and
//! their text must depend on the line alone. State may drop a whole line or fill in metadata
//! (tool names, session fields), nothing else. Reading a record back re-runs `line` on that
//! one line with fresh state and takes the record at the stored part index.

use std::io::BufRead;
use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::reader;

pub mod antigravity;
pub mod claude;
pub mod cline;
pub mod codex;
pub mod copilot;
pub mod crush;
pub mod cursor;
pub mod droid;
pub mod dsh;
pub mod gemini;
pub mod goose;
pub mod grok;
pub mod kimi;
pub mod opencode;
mod pb;
pub mod pi;
pub mod qwen;
pub mod roo;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Role {
    User = 0,
    Assistant = 1,
    ToolUse = 2,
    ToolResult = 3,
    /// What the agent wrote about the session itself, such as Claude Code's recaps.
    Summary = 4,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::ToolUse => "tool_use",
            Role::ToolResult => "tool_result",
            Role::Summary => "summary",
        }
    }

    pub fn from_u8(v: u8) -> Role {
        match v {
            0 => Role::User,
            1 => Role::Assistant,
            2 => Role::ToolUse,
            4 => Role::Summary,
            _ => Role::ToolResult,
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        Some(match s {
            "user" => Role::User,
            "assistant" => Role::Assistant,
            "tool_use" | "tool_call" => Role::ToolUse,
            "tool_result" | "tool_output" => Role::ToolResult,
            "summary" => Role::Summary,
            _ => return None,
        })
    }

    pub fn is_message(self) -> bool {
        matches!(self, Role::User | Role::Assistant)
    }
}

/// One record as a format produces it.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub role: Role,
    pub tool: Option<String>,
    pub text: String,
    pub ts_ms: Option<i64>,
    /// Images that belong to the record. Only reading uses them; the index keeps none.
    pub images: Vec<ImageRef>,
}

/// Where an image sits in the line a record comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef {
    /// JSON pointer, from the line's root, to a string: base64 data or a base64 `data:` URL.
    pub at: String,
    /// `image/png` and so on; empty when the transcript does not say.
    pub media_type: String,
    /// Decoded size, filled in when a record is read back ([`items_of_line`]).
    pub bytes: u64,
}

impl ImageRef {
    pub fn new(at: impl Into<String>, media_type: Option<&str>) -> Self {
        Self {
            at: at.into(),
            media_type: media_type.unwrap_or_default().to_string(),
            bytes: 0,
        }
    }
}

impl Item {
    pub fn new(role: Role, text: impl Into<String>) -> Self {
        Self {
            role,
            tool: None,
            text: text.into(),
            ts_ms: None,
            images: Vec::new(),
        }
    }

    pub fn images(mut self, images: Vec<ImageRef>) -> Self {
        self.images = images;
        self
    }

    pub fn tool(mut self, name: Option<String>) -> Self {
        self.tool = name;
        self
    }

    pub fn at(mut self, ts: Option<i64>) -> Self {
        self.ts_ms = ts;
        self
    }
}

/// Session metadata accumulated while parsing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Source-specific values (model, branch, ...), kept for the resume command and display.
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub extra: serde_json::Map<String, Value>,
}

impl Meta {
    pub fn saw_time(&mut self, ts: i64) {
        if ts <= 0 {
            return;
        }
        self.started_ms = Some(self.started_ms.map_or(ts, |s| s.min(ts)));
        self.last_ms = Some(self.last_ms.map_or(ts, |l| l.max(ts)));
    }

    pub fn set_title(&mut self, text: &str) {
        if self.title.is_none() {
            let flat = crate::text::collapse_ws(text);
            if !flat.is_empty() {
                self.title = Some(crate::text::truncate_chars(&flat, 80).0);
            }
        }
    }
}

pub trait JsonlFormat: Sync {
    const SOURCE: &'static str;
    /// Bump to re-parse every file of this source.
    const VERSION: u32;
    type State: Default + Serialize + DeserializeOwned;

    /// Lines that can be dropped from their raw bytes alone, before JSON parsing (a cheap
    /// filter for large files; must never drop a line that yields records).
    fn skip_raw(&self, _line: &[u8]) -> bool {
        false
    }

    /// Called before each parse run with the file being parsed.
    fn begin(&self, _path: &Path, _state: &mut Self::State, _meta: &mut Meta) {}

    /// Records of one line, appended to `out`; also updates state and metadata.
    fn line(&self, v: &Value, state: &mut Self::State, meta: &mut Meta, out: &mut Vec<Item>);

    /// Session id when the content does not name one.
    fn session_id_from_path(&self, path: &Path) -> Option<String> {
        let name = path.file_name()?.to_str()?;
        let stem = name.split('.').next()?;
        (!stem.is_empty()).then(|| stem.to_string())
    }
}

/// Everything needed to continue parsing a file where the last run stopped.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FileState {
    pub meta: Meta,
    #[serde(default)]
    pub fmt: Value,
    #[serde(default)]
    pub next_seq: u32,
    #[serde(default)]
    pub last_ts: i64,
    #[serde(default)]
    pub messages: u64,
    /// Fingerprint of the bytes before the parsed offset (plain files), to notice rewrites.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<u64>,
}

/// A record with its place in the transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct Rec {
    pub seq: u32,
    pub pos: u64,
    pub len: u32,
    pub part: u16,
    pub ts: i64,
    pub role: Role,
    pub tool: Option<String>,
    pub text: String,
}

pub struct Parsed {
    pub records: Vec<Rec>,
    pub state: FileState,
    /// Bytes consumed; the next run starts here.
    pub end: u64,
    pub bad_lines: u32,
}

/// Parse `path` from byte `start` (of the decompressed stream), continuing `state`.
pub fn parse_jsonl<F: JsonlFormat>(
    fmt: &F,
    path: &Path,
    start: u64,
    state: FileState,
) -> Result<Parsed> {
    let compressed = reader::is_compressed(path);
    let framed = reader::is_framed(path);
    let mut stream = reader::open_stream(path)?;
    if start > 0 {
        let skipped = std::io::copy(
            &mut std::io::Read::take(&mut stream, start),
            &mut std::io::sink(),
        )?;
        if skipped < start {
            anyhow::bail!("{} is shorter than the parsed offset", path.display());
        }
    }
    let mut fstate: F::State = serde_json::from_value(state.fmt.clone()).unwrap_or_default();
    let mut state = state;
    if state.meta.session_id.is_none() {
        state.meta.session_id = fmt.session_id_from_path(path);
    }
    fmt.begin(path, &mut fstate, &mut state.meta);
    let mut records = Vec::new();
    let mut items = Vec::new();
    let mut pos = start;
    let mut bad_lines = 0;
    let mut line = Vec::with_capacity(64 * 1024);
    loop {
        line.clear();
        let n = match stream.read_until(b'\n', &mut line) {
            Ok(n) => n,
            // A torn last frame: what came before it stands.
            Err(_) if framed => break,
            Err(err) => return Err(err.into()),
        };
        if n == 0 {
            break;
        }
        // A plain file's unterminated last line may still be being written: leave it for
        // the next run. Codex's compressed files are finished, so their last line counts;
        // every frame of a framed log ends with a newline.
        if line.last() != Some(&b'\n') && (!compressed || framed) {
            break;
        }
        let body = trim_line(&line);
        let value = if body.is_empty() || fmt.skip_raw(body) {
            None
        } else {
            match serde_json::from_slice::<Value>(body) {
                Ok(v) => Some(v),
                Err(_) => {
                    bad_lines += 1;
                    None
                }
            }
        };
        if let Some(v) = value {
            items.clear();
            fmt.line(&v, &mut fstate, &mut state.meta, &mut items);
            for (part, item) in items.drain(..).enumerate() {
                let ts = item.ts_ms.filter(|t| *t > 0).unwrap_or(state.last_ts);
                state.last_ts = state.last_ts.max(ts);
                state.meta.saw_time(ts);
                if item.role.is_message() {
                    state.messages += 1;
                }
                records.push(Rec {
                    seq: state.next_seq,
                    pos,
                    len: body.len() as u32,
                    part: part.min(u16::MAX as usize) as u16,
                    ts,
                    role: item.role,
                    tool: item.tool,
                    text: item.text,
                });
                state.next_seq += 1;
            }
        }
        pos += n as u64;
    }
    state.fmt = serde_json::to_value(&fstate)?;
    Ok(Parsed {
        records,
        state,
        end: pos,
        bad_lines,
    })
}

/// Line bytes without the trailing newline (and `\r`), as stored in a record's span.
fn trim_line(line: &[u8]) -> &[u8] {
    let mut end = line.len();
    while end > 0 && matches!(line[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &line[..end]
}

/// Re-extract the records of one stored line (see the module contract).
pub fn items_of_line<F: JsonlFormat>(fmt: &F, bytes: &[u8]) -> Vec<Item> {
    let Ok(v) = serde_json::from_slice::<Value>(bytes) else {
        return Vec::new();
    };
    items_in(fmt, &v)
}

/// The records of one parsed line, with their images checked and measured: an image whose
/// data is missing or not base64 is dropped.
fn items_in<F: JsonlFormat>(fmt: &F, v: &Value) -> Vec<Item> {
    let mut out = Vec::new();
    fmt.line(v, &mut F::State::default(), &mut Meta::default(), &mut out);
    measure_images(v, &mut out);
    out
}

/// Check and measure the images of records read back from `v` (the value their pointers
/// start from): an image whose data is missing or not base64 is dropped.
pub(crate) fn measure_images(v: &Value, items: &mut [Item]) {
    for item in items {
        item.images
            .retain_mut(|image| match image_payload(v, image) {
                Some((media_type, data)) => {
                    image.media_type = media_type;
                    image.bytes = data.len() as u64 / 4 * 3;
                    true
                }
                None => false,
            });
    }
}

/// An image's media type and base64 data, from the string its pointer names.
pub fn image_payload<'a>(v: &'a Value, image: &ImageRef) -> Option<(String, &'a str)> {
    let s = v.pointer(&image.at)?.as_str()?;
    let (media_type, data) = match s.strip_prefix("data:") {
        Some(rest) => {
            let (head, data) = rest.split_once(',')?;
            (head.strip_suffix(";base64")?.to_string(), data)
        }
        None => (image.media_type.clone(), s),
    };
    if data.is_empty() {
        return None;
    }
    let media_type = if media_type.is_empty() {
        sniff_image(data)?.to_string()
    } else {
        media_type
    };
    Some((media_type, data))
}

/// The image format from the first base64 characters, which encode its magic bytes.
fn sniff_image(base64: &str) -> Option<&'static str> {
    [
        ("iVBORw0KGgo", "image/png"),
        ("/9j/", "image/jpeg"),
        ("R0lGOD", "image/gif"),
        ("UklGR", "image/webp"),
    ]
    .into_iter()
    .find(|(magic, _)| base64.starts_with(magic))
    .map(|(_, media_type)| media_type)
}

// ----- registry -----

/// A transcript source we can parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Claude,
    Codex,
    Pi,
    OpenCode,
    Grok,
    Antigravity,
    Copilot,
    Droid,
    Gemini,
    Qwen,
    Cursor,
    Kimi,
    Goose,
    Crush,
    Kilo,
    Cline,
    Roo,
    Dsh,
}

impl Kind {
    pub const ALL: &'static [Kind] = &[
        Kind::Claude,
        Kind::Codex,
        Kind::Pi,
        Kind::OpenCode,
        Kind::Grok,
        Kind::Antigravity,
        Kind::Copilot,
        Kind::Droid,
        Kind::Gemini,
        Kind::Qwen,
        Kind::Cursor,
        Kind::Kimi,
        Kind::Goose,
        Kind::Crush,
        Kind::Kilo,
        Kind::Cline,
        Kind::Roo,
        Kind::Dsh,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Claude => claude::Claude::SOURCE,
            Kind::Codex => codex::Codex::SOURCE,
            Kind::Pi => pi::Pi::SOURCE,
            Kind::OpenCode => opencode::SOURCE,
            Kind::Grok => grok::Grok::SOURCE,
            Kind::Antigravity => antigravity::Antigravity::SOURCE,
            Kind::Copilot => copilot::Copilot::SOURCE,
            Kind::Droid => droid::Droid::SOURCE,
            Kind::Gemini => gemini::Gemini::SOURCE,
            Kind::Qwen => qwen::Qwen::SOURCE,
            Kind::Cursor => cursor::SOURCE,
            Kind::Kimi => kimi::Kimi::SOURCE,
            Kind::Goose => goose::SOURCE,
            Kind::Crush => crush::SOURCE,
            Kind::Kilo => opencode::KILO_SOURCE,
            Kind::Cline => cline::SOURCE,
            Kind::Roo => roo::SOURCE,
            Kind::Dsh => dsh::Dsh::SOURCE,
        }
    }

    pub fn parse(name: &str) -> Option<Kind> {
        Kind::ALL.iter().copied().find(|k| k.name() == name)
    }

    /// Line-oriented transcripts, parsed incrementally by byte offset. Gemini CLI's lines are
    /// changes to messages, so its files are replayed whole (see [`gemini`]).
    pub fn is_jsonl(self) -> bool {
        !(self.is_database() || matches!(self, Kind::Gemini | Kind::Cline | Kind::Roo))
    }

    /// SQLite databases, re-read session by session; their commits land in a `-wal`
    /// file first.
    pub fn is_database(self) -> bool {
        matches!(
            self,
            Kind::OpenCode | Kind::Kilo | Kind::Goose | Kind::Crush | Kind::Cursor
        )
    }

    /// Parser version; files parsed by another version are parsed again.
    pub fn version(self) -> u32 {
        match self {
            Kind::Claude => claude::Claude::VERSION,
            Kind::Codex => codex::Codex::VERSION,
            Kind::Pi => pi::Pi::VERSION,
            Kind::OpenCode => opencode::VERSION,
            Kind::Grok => grok::Grok::VERSION,
            Kind::Antigravity => antigravity::Antigravity::VERSION,
            Kind::Copilot => copilot::Copilot::VERSION,
            Kind::Droid => droid::Droid::VERSION,
            Kind::Gemini => gemini::Gemini::VERSION,
            Kind::Qwen => qwen::Qwen::VERSION,
            Kind::Cursor => cursor::VERSION,
            Kind::Kimi => kimi::Kimi::VERSION,
            Kind::Goose => goose::VERSION,
            Kind::Crush => crush::VERSION,
            Kind::Kilo => opencode::VERSION,
            Kind::Cline => cline::VERSION,
            Kind::Roo => roo::VERSION,
            Kind::Dsh => dsh::Dsh::VERSION,
        }
    }
}

/// Where each source keeps its transcripts.
#[derive(Debug, Clone, Default)]
pub struct Roots {
    pub claude: Vec<std::path::PathBuf>,
    /// Codex homes (`~/.codex`), holding `sessions/` and `archived_sessions/`.
    pub codex: Vec<std::path::PathBuf>,
    pub pi: Vec<std::path::PathBuf>,
    /// OpenCode data directories, holding `opencode*.db`.
    pub opencode: Vec<std::path::PathBuf>,
    /// Grok homes (`~/.grok`), holding `sessions/`.
    pub grok: Vec<std::path::PathBuf>,
    /// Antigravity CLI data directories (`~/.gemini/antigravity-cli`), holding `brain/` and
    /// `conversations/`.
    pub antigravity: Vec<std::path::PathBuf>,
    /// Copilot CLI homes (`~/.copilot`), holding `session-state/`.
    pub copilot: Vec<std::path::PathBuf>,
    /// Droid data directories (`~/.factory`), holding `sessions/`.
    pub droid: Vec<std::path::PathBuf>,
    /// Gemini CLI runtime directories (`~/.gemini`), holding `tmp/<project>/chats/`.
    pub gemini: Vec<std::path::PathBuf>,
    /// Qwen Code runtime directories (`~/.qwen`), holding `projects/<project>/`.
    pub qwen: Vec<std::path::PathBuf>,
    /// Cursor CLI config directories (`~/.cursor`), holding `chats/` and `acp-sessions/`.
    pub cursor: Vec<std::path::PathBuf>,
    /// Kimi Code homes (`~/.kimi-code`), holding `sessions/`.
    pub kimi: Vec<std::path::PathBuf>,
    /// Goose data directories (`~/.local/share/goose`), holding `sessions/sessions.db`.
    pub goose: Vec<std::path::PathBuf>,
    /// Crush global data directories (`~/.local/share/crush`), holding `projects.json`, the
    /// list of projects whose data directories hold a `crush.db` each.
    pub crush: Vec<std::path::PathBuf>,
    /// Kilo Code data directories (`~/.local/share/kilo`), holding `kilo.db`; or the database
    /// itself when `KILO_DB` names one.
    pub kilo: Vec<std::path::PathBuf>,
    /// Cline session stores (`~/.cline/data/sessions`), holding a folder per session.
    pub cline: Vec<std::path::PathBuf>,
    /// Folders holding Cline's older `tasks/`: the extension's globalStorage in each
    /// VS Code-family editor, and `~/.cline/data`.
    pub cline_tasks: Vec<std::path::PathBuf>,
    /// Roo Code's globalStorage in each VS Code-family editor, holding `tasks/`.
    pub roo: Vec<std::path::PathBuf>,
    /// DeepSeek Harness homes (`~/.dsh`), holding `sessions/`.
    pub dsh: Vec<std::path::PathBuf>,
}

impl Roots {
    /// The default locations under `home`, honouring each tool's own environment variables.
    pub fn standard(home: &Path) -> Roots {
        Roots {
            claude: vec![claude::default_root(home)],
            codex: vec![codex::default_home(home)],
            pi: vec![pi::default_root(home)],
            opencode: opencode::default_roots(home),
            grok: vec![grok::default_home(home)],
            antigravity: vec![antigravity::default_root(home)],
            copilot: vec![copilot::default_root(home)],
            droid: vec![droid::default_root(home)],
            gemini: gemini::default_roots(home),
            qwen: qwen::default_roots(home),
            cursor: vec![cursor::default_root(home)],
            kimi: vec![kimi::default_home(home)],
            goose: vec![goose::default_root(home)],
            crush: vec![crush::default_root(home)],
            kilo: opencode::kilo_roots(home),
            cline: vec![cline::sessions_root(home)],
            cline_tasks: cline::task_roots(home),
            roo: roo::default_roots(home),
            dsh: vec![dsh::default_home(home)],
        }
    }

    pub fn from_env() -> Roots {
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        Roots::standard(&home)
    }
}

/// The type of a directory entry, following symlinks.
pub(crate) fn entry_type(entry: &std::fs::DirEntry) -> Option<std::fs::FileType> {
    let t = entry.file_type().ok()?;
    if t.is_symlink() {
        std::fs::metadata(entry.path()).ok().map(|m| m.file_type())
    } else {
        Some(t)
    }
}

/// Every transcript file under the roots (sources are walked in parallel).
pub fn discover(roots: &Roots) -> Vec<(Kind, std::path::PathBuf)> {
    use rayon::prelude::*;
    type Walk = fn(&Path, &mut Vec<std::path::PathBuf>);
    let mut jobs: Vec<(Kind, &std::path::PathBuf, Walk)> = Vec::new();
    jobs.extend(
        roots
            .claude
            .iter()
            .map(|r| (Kind::Claude, r, claude::discover as Walk)),
    );
    jobs.extend(
        roots
            .codex
            .iter()
            .map(|r| (Kind::Codex, r, codex::discover as Walk)),
    );
    jobs.extend(roots.pi.iter().map(|r| (Kind::Pi, r, pi::discover as Walk)));
    jobs.extend(
        roots
            .opencode
            .iter()
            .map(|r| (Kind::OpenCode, r, opencode::discover as Walk)),
    );
    jobs.extend(
        roots
            .grok
            .iter()
            .map(|r| (Kind::Grok, r, grok::discover as Walk)),
    );
    jobs.extend(
        roots
            .antigravity
            .iter()
            .map(|r| (Kind::Antigravity, r, antigravity::discover as Walk)),
    );
    jobs.extend(
        roots
            .copilot
            .iter()
            .map(|r| (Kind::Copilot, r, copilot::discover as Walk)),
    );
    jobs.extend(
        roots
            .droid
            .iter()
            .map(|r| (Kind::Droid, r, droid::discover as Walk)),
    );
    jobs.extend(
        roots
            .gemini
            .iter()
            .map(|r| (Kind::Gemini, r, gemini::discover as Walk)),
    );
    jobs.extend(
        roots
            .qwen
            .iter()
            .map(|r| (Kind::Qwen, r, qwen::discover as Walk)),
    );
    jobs.extend(
        roots
            .cursor
            .iter()
            .map(|r| (Kind::Cursor, r, cursor::discover as Walk)),
    );
    jobs.extend(
        roots
            .kimi
            .iter()
            .map(|r| (Kind::Kimi, r, kimi::discover as Walk)),
    );
    jobs.extend(
        roots
            .goose
            .iter()
            .map(|r| (Kind::Goose, r, goose::discover as Walk)),
    );
    jobs.extend(
        roots
            .crush
            .iter()
            .map(|r| (Kind::Crush, r, crush::discover as Walk)),
    );
    jobs.extend(
        roots
            .kilo
            .iter()
            .map(|r| (Kind::Kilo, r, opencode::discover_kilo as Walk)),
    );
    jobs.extend(
        roots
            .cline
            .iter()
            .map(|r| (Kind::Cline, r, cline::discover_sessions as Walk)),
    );
    jobs.extend(
        roots
            .cline_tasks
            .iter()
            .map(|r| (Kind::Cline, r, cline::discover_tasks as Walk)),
    );
    jobs.extend(
        roots
            .roo
            .iter()
            .map(|r| (Kind::Roo, r, roo::discover as Walk)),
    );
    jobs.extend(
        roots
            .dsh
            .iter()
            .map(|r| (Kind::Dsh, r, dsh::discover as Walk)),
    );
    let mut found: Vec<_> = jobs
        .par_iter()
        .flat_map_iter(|(kind, root, walk)| {
            let mut paths = Vec::new();
            walk(root, &mut paths);
            paths.into_iter().map(move |p| (*kind, p))
        })
        .collect();
    cline::drop_migrated(&mut found);
    found
}

/// What parsing one transcript file produced.
pub struct FileParse {
    pub sessions: Vec<SessionUpdate>,
    /// Session ids that are no longer in the file.
    pub gone: Vec<String>,
    /// Replace every session of the file: those not in `sessions` are dropped.
    pub full: bool,
    /// Kept in the index and handed back on the next run.
    pub state: Value,
    /// Bytes consumed (JSONL sources); the next run starts here.
    pub end: u64,
    pub bad_lines: u32,
}

/// New records for one session.
pub struct SessionUpdate {
    pub meta: Meta,
    /// Records from this sequence number on are replaced (0: the whole session).
    pub from_seq: u32,
    pub records: Vec<Rec>,
    /// Records in the session after the update.
    pub total: u32,
    pub messages: u64,
}

/// Parse a transcript of `kind`. JSONL sources continue from byte `start` with the state
/// the previous run left (`None` or `start == 0`: from scratch). `roots` are where it was
/// found (Crush looks up a database's project directory there).
pub fn parse_file(
    kind: Kind,
    path: &Path,
    start: u64,
    state: Option<&str>,
    roots: &Roots,
) -> Result<FileParse> {
    match kind {
        Kind::OpenCode | Kind::Kilo => return opencode::parse(path, state),
        Kind::Cline => return cline::parse(path),
        Kind::Roo => return roo::parse(path),
        Kind::Gemini => return gemini::parse(path, state),
        Kind::Cursor => return cursor::parse(path, state),
        Kind::Goose => return goose::parse(path, state),
        Kind::Crush => return crush::parse(path, state, &roots.crush),
        _ => {}
    }
    let prev: FileState = match state {
        Some(s) if start > 0 => serde_json::from_str(s).unwrap_or_default(),
        _ => FileState::default(),
    };
    let from_seq = prev.next_seq;
    let parsed = match kind {
        Kind::Claude => parse_jsonl(&claude::Claude, path, start, prev),
        Kind::Codex => parse_jsonl(&codex::Codex, path, start, prev),
        Kind::Pi => parse_jsonl(&pi::Pi, path, start, prev),
        Kind::Grok => parse_jsonl(&grok::Grok, path, start, prev),
        Kind::Antigravity => parse_jsonl(&antigravity::Antigravity, path, start, prev),
        Kind::Copilot => parse_jsonl(&copilot::Copilot, path, start, prev),
        Kind::Droid => parse_jsonl(&droid::Droid, path, start, prev),
        Kind::Qwen => parse_jsonl(&qwen::Qwen, path, start, prev),
        Kind::Kimi => parse_jsonl(&kimi::Kimi, path, start, prev),
        Kind::Dsh => parse_jsonl(&dsh::Dsh, path, start, prev),
        Kind::OpenCode
        | Kind::Kilo
        | Kind::Gemini
        | Kind::Cursor
        | Kind::Goose
        | Kind::Crush
        | Kind::Cline
        | Kind::Roo => {
            unreachable!("handled above")
        }
    }?;
    Ok(FileParse {
        sessions: vec![SessionUpdate {
            meta: parsed.state.meta.clone(),
            from_seq,
            records: parsed.records,
            total: parsed.state.next_seq,
            messages: parsed.state.messages,
        }],
        gone: Vec::new(),
        full: start == 0,
        state: serde_json::to_value(&parsed.state)?,
        end: parsed.end,
        bad_lines: parsed.bad_lines,
    })
}

/// The records one stored line yields (JSONL sources; for Gemini CLI, one message object).
pub fn items_of(kind: Kind, line: &[u8]) -> Vec<Item> {
    match kind {
        Kind::Claude => items_of_line(&claude::Claude, line),
        Kind::Codex => items_of_line(&codex::Codex, line),
        Kind::Pi => items_of_line(&pi::Pi, line),
        Kind::Grok => items_of_line(&grok::Grok, line),
        Kind::Antigravity => items_of_line(&antigravity::Antigravity, line),
        Kind::Copilot => items_of_line(&copilot::Copilot, line),
        Kind::Droid => items_of_line(&droid::Droid, line),
        Kind::Gemini => items_of_line(&gemini::Gemini, line),
        Kind::Qwen => items_of_line(&qwen::Qwen, line),
        Kind::Kimi => items_of_line(&kimi::Kimi, line),
        Kind::Dsh => items_of_line(&dsh::Dsh, line),
        Kind::OpenCode
        | Kind::Kilo
        | Kind::Cursor
        | Kind::Goose
        | Kind::Crush
        | Kind::Cline
        | Kind::Roo => Vec::new(),
    }
}

/// The records one parsed line yields (JSONL sources), with their images.
fn items_of_value(kind: Kind, v: &Value) -> Vec<Item> {
    match kind {
        Kind::Claude => items_in(&claude::Claude, v),
        Kind::Codex => items_in(&codex::Codex, v),
        Kind::Pi => items_in(&pi::Pi, v),
        Kind::Grok => items_in(&grok::Grok, v),
        Kind::Antigravity => items_in(&antigravity::Antigravity, v),
        Kind::Copilot => items_in(&copilot::Copilot, v),
        Kind::Droid => items_in(&droid::Droid, v),
        Kind::Gemini => items_in(&gemini::Gemini, v),
        Kind::Qwen => items_in(&qwen::Qwen, v),
        Kind::Kimi => items_in(&kimi::Kimi, v),
        Kind::Dsh => items_in(&dsh::Dsh, v),
        Kind::OpenCode
        | Kind::Kilo
        | Kind::Cursor
        | Kind::Goose
        | Kind::Crush
        | Kind::Cline
        | Kind::Roo => Vec::new(),
    }
}

/// Texts of stored records, read back from their transcript. One entry per
/// `(pos, len, part)`; `None` when the transcript no longer has it.
pub fn read_texts(
    kind: Kind,
    path: &Path,
    session_id: &str,
    spans: &[(u64, u32, u16)],
) -> Result<Vec<Option<String>>> {
    Ok(read_items(kind, path, session_id, spans)?
        .into_iter()
        .map(|item| item.map(|item| item.text))
        .collect())
}

/// One image of a stored record: its media type and base64 data. `None` when the record or
/// the image is no longer there.
pub fn read_image(
    kind: Kind,
    path: &Path,
    (pos, len, part): (u64, u32, u16),
    index: usize,
) -> Result<Option<(String, String)>> {
    match kind {
        // Gemini is not read line by line, but each record still sits in one line.
        Kind::OpenCode | Kind::Kilo | Kind::Cursor => return Ok(None),
        Kind::Goose => return goose::read_image(path, pos, part, index),
        Kind::Crush => return crush::read_image(path, pos, part, index),
        Kind::Cline => return cline::read_image(path, (pos, len, part), index),
        Kind::Roo => return roo::read_image(path, (pos, len, part), index),
        _ => {}
    }
    let Some(line) = reader::read_spans(path, &[(pos, len)])?.pop().flatten() else {
        return Ok(None);
    };
    let Ok(v) = serde_json::from_slice::<Value>(&line) else {
        return Ok(None);
    };
    let items = items_of_value(kind, &v);
    Ok(items
        .get(part as usize)
        .and_then(|item| item.images.get(index))
        .and_then(|image| image_payload(&v, image))
        .map(|(media_type, data)| (media_type, data.to_string())))
}

/// Stored records read back from their transcript, images included. One entry per
/// `(pos, len, part)`; `None` when the transcript no longer has it.
pub fn read_items(
    kind: Kind,
    path: &Path,
    session_id: &str,
    spans: &[(u64, u32, u16)],
) -> Result<Vec<Option<Item>>> {
    match kind {
        Kind::OpenCode | Kind::Kilo => return opencode::read_items(path, session_id, spans),
        Kind::Cursor => return cursor::read_items(path, session_id, spans),
        Kind::Goose => return goose::read_items(path, session_id, spans),
        Kind::Crush => return crush::read_items(path, session_id, spans),
        Kind::Cline => return cline::read_items(path, spans),
        Kind::Roo => return roo::read_items(path, spans),
        _ => {}
    }
    let lines = reader::read_spans(
        path,
        &spans
            .iter()
            .map(|&(pos, len, _)| (pos, len))
            .collect::<Vec<_>>(),
    )?;
    // Several records can share a line; parse each line once.
    let mut parsed: std::collections::HashMap<u64, Vec<Item>> = std::collections::HashMap::new();
    Ok(spans
        .iter()
        .zip(lines)
        .map(|(&(pos, _, part), line)| {
            let items = parsed
                .entry(pos)
                .or_insert_with(|| line.map(|l| items_of(kind, &l)).unwrap_or_default());
            items.get(part as usize).cloned()
        })
        .collect())
}

/// Shell command that resumes a session, if its tool can.
pub fn resume_command(
    kind: Kind,
    session_id: &str,
    session_kind: Option<&str>,
    cwd: Option<&str>,
    path: &str,
    parent: Option<&str>,
) -> Option<String> {
    match kind {
        Kind::Claude => claude::resume_command(session_id, cwd, parent),
        Kind::Codex => codex::resume_command(session_id, session_kind, cwd, parent),
        Kind::Pi => Some(format!("pi --session {}", sh_quote(path))),
        Kind::OpenCode => Some(match cwd {
            Some(cwd) => format!("cd {} && opencode --session {session_id}", sh_quote(cwd)),
            None => format!("opencode --session {session_id}"),
        }),
        Kind::Kilo => Some(match cwd {
            Some(cwd) => format!("cd {} && kilo --session {session_id}", sh_quote(cwd)),
            None => format!("kilo --session {session_id}"),
        }),
        Kind::Grok => grok::resume_command(session_id, session_kind, cwd, parent),
        Kind::Antigravity => antigravity::resume_command(session_id, session_kind, cwd, parent),
        Kind::Copilot => copilot::resume_command(session_id, cwd, path),
        Kind::Droid => droid::resume_command(session_id, session_kind, cwd, parent),
        Kind::Gemini => gemini::resume_command(session_id, session_kind, cwd, parent),
        Kind::Qwen => qwen::resume_command(session_id, session_kind, cwd, parent),
        Kind::Cursor => cursor::resume_command(session_id, session_kind, cwd, path, parent),
        Kind::Kimi => kimi::resume_command(session_id, session_kind, cwd, parent),
        Kind::Goose => goose::resume_command(session_id, session_kind, cwd, parent),
        Kind::Crush => crush::resume_command(session_id, session_kind, cwd, path, parent),
        Kind::Cline => cline::resume_command(session_id, session_kind, cwd, path),
        // Roo Code runs only inside the editor; nothing resumes a task from a shell.
        Kind::Roo => None,
        // DeepSeek Harness is used through its web page, which has no address for one
        // session; `dsh headless --session-id` needs a new task to run.
        Kind::Dsh => None,
    }
}

/// Quote for POSIX shells and fish alike: bare when safe, else single quotes.
pub fn sh_quote(s: &str) -> String {
    let safe = !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-+=:,@%".contains(&b));
    if safe {
        s.to_string()
    } else if s.contains(['\'', '\\']) {
        // fish and POSIX disagree on escapes inside single quotes; double quotes with only
        // `"` `$` `\` and backquote escaped mean the same in both for ordinary paths.
        let mut out = String::from("\"");
        for c in s.chars() {
            if matches!(c, '"' | '$' | '\\' | '`') {
                out.push('\\');
            }
            out.push(c);
        }
        out.push('"');
        out
    } else {
        format!("'{s}'")
    }
}

/// Session identity, stable across runs: the source, the session id and the transcript path
/// (without a compression suffix, so compressing a file keeps its sessions).
pub fn session_key(kind: Kind, session_id: &str, path: &Path) -> i64 {
    use sha2::Digest;
    let path = path.to_string_lossy();
    let path = path.strip_suffix(".zst").unwrap_or(&path);
    let mut hasher = sha2::Sha256::new();
    hasher.update(kind.name().as_bytes());
    hasher.update([0]);
    hasher.update(session_id.as_bytes());
    hasher.update([0]);
    hasher.update(path.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    // Positive and non-zero, so it fits SQLite's INTEGER PRIMARY KEY and reads well in hex.
    (u64::from_be_bytes(bytes) >> 1).max(1) as i64
}

// ----- helpers shared by formats -----

/// The write-ahead log beside a SQLite database; commits land there before the database
/// file changes.
pub fn wal_path(db: &Path) -> std::path::PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push("-wal");
    std::path::PathBuf::from(name)
}

/// Open another tool's SQLite database read-only, leaving nothing beside it.
///
/// A database in WAL mode without its `-wal` file has no connection open and nothing
/// uncommitted (the last connection checkpoints and removes the file); a plain read-only
/// open would create `-wal` and `-shm` files in the tool's directory, so it is read as
/// immutable. Otherwise it is opened read-only, which sees what is committed in the WAL;
/// should that fail (no `-shm` and a directory that cannot take one), immutable again.
pub(crate) fn open_database(path: &Path) -> Result<rusqlite::Connection> {
    use anyhow::Context;
    use rusqlite::{Connection, OpenFlags};
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let immutable = || -> Result<Connection> {
        let mut uri = String::from("file:");
        for c in path.to_string_lossy().chars() {
            match c {
                '%' | '?' | '#' => uri.push_str(&format!("%{:02X}", c as u32)),
                c => uri.push(c),
            }
        }
        uri.push_str("?immutable=1");
        Connection::open_with_flags(&uri, flags | OpenFlags::SQLITE_OPEN_URI)
            .with_context(|| format!("open {}", path.display()))
    };
    if is_wal_mode(path)? && !wal_path(path).exists() {
        return immutable();
    }
    let opened = Connection::open_with_flags(path, flags).and_then(|conn| {
        conn.busy_timeout(std::time::Duration::from_secs(1))?;
        conn.pragma_update(None, "query_only", "ON")?;
        conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
            r.get::<_, i64>(0)
        })?;
        Ok(conn)
    });
    match opened {
        Ok(conn) => Ok(conn),
        Err(_) => immutable(),
    }
}

/// Whether a database file's header says WAL mode (format versions 2).
fn is_wal_mode(path: &Path) -> Result<bool> {
    use std::os::unix::fs::FileExt;
    let file = std::fs::File::open(path)?;
    let mut versions = [0u8; 2];
    Ok(file.read_exact_at(&mut versions, 18).is_ok() && versions == [2, 2])
}

/// Column names of a table, to read databases written by older versions of a tool.
pub(crate) fn table_columns(
    conn: &rusqlite::Connection,
    table: &str,
) -> Result<std::collections::HashSet<String>> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
    let names = stmt.query_map([table], |r| r.get(0))?;
    Ok(names.collect::<rusqlite::Result<_>>()?)
}

/// Text of a message content value: a string, or the text blocks of an array joined by
/// newlines. Images, thinking and tool blocks are left out.
pub fn text_blocks(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => {
            let mut out = String::new();
            for block in blocks {
                let text = match block {
                    Value::String(s) => Some(s.as_str()),
                    Value::Object(o) => match o.get("type").and_then(Value::as_str) {
                        None | Some("text" | "input_text" | "output_text") => {
                            o.get("text").and_then(Value::as_str)
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(text) = text.filter(|t| !t.is_empty()) {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(text);
                }
            }
            out
        }
        _ => String::new(),
    }
}

/// One `key: value` line per field of an object; anything else as itself.
pub(crate) fn key_values(v: &Value) -> String {
    match v.as_object() {
        Some(obj) => obj
            .iter()
            .map(|(k, v)| format!("{k}: {}", plain(v)))
            .collect::<Vec<_>>()
            .join("\n"),
        None => plain(v),
    }
}

/// Strings as themselves, null as nothing, anything else as compact JSON.
pub(crate) fn plain(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// `%XX` escapes decoded (invalid UTF-8 replaced).
pub(crate) fn percent_decode(s: &str) -> String {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(hi << 4 | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut cur = v;
    for key in path {
        cur = cur.get(key)?;
    }
    cur.as_str()
}

/// RFC 3339 string or epoch number (seconds or milliseconds) to milliseconds.
pub fn time_ms(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => {
            let x = n.as_f64()?;
            Some(if x > 1e12 {
                x as i64
            } else {
                (x * 1000.0) as i64
            })
        }
        Value::String(s) => s
            .parse::<jiff::Timestamp>()
            .ok()
            .map(|t| t.as_millisecond()),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    use super::*;

    /// Parse a whole file, then check the module contract: every record's text comes back
    /// from its line alone.
    pub fn parse_and_check<F: JsonlFormat>(fmt: &F, path: &Path) -> Parsed {
        let parsed = parse_jsonl(fmt, path, 0, FileState::default()).unwrap();
        let spans: Vec<(u64, u32)> = parsed.records.iter().map(|r| (r.pos, r.len)).collect();
        let lines = reader::read_spans(path, &spans).unwrap();
        for (rec, line) in parsed.records.iter().zip(lines) {
            let items = items_of_line(fmt, &line.expect("line readable"));
            let item = items
                .get(rec.part as usize)
                .expect("part exists on re-read");
            assert_eq!(
                item.text, rec.text,
                "record {} re-reads differently",
                rec.seq
            );
            assert_eq!(item.role, rec.role);
        }
        parsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal format: `{"role": "...", "text": "..."}` per line.
    struct Toy;

    impl JsonlFormat for Toy {
        const SOURCE: &'static str = "toy";
        const VERSION: u32 = 1;
        type State = u32;

        fn line(&self, v: &Value, state: &mut u32, meta: &mut Meta, out: &mut Vec<Item>) {
            *state += 1;
            let Some(role) = v.get("role").and_then(Value::as_str).and_then(Role::parse) else {
                return;
            };
            let text = v.get("text").and_then(Value::as_str).unwrap_or_default();
            if role == Role::User {
                meta.set_title(text);
            }
            for piece in text.split('|') {
                out.push(Item::new(role, piece).at(time_ms(v.get("ts"))));
            }
        }
    }

    #[test]
    fn incremental_parse_resumes_after_partial_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("abc-123.jsonl");
        let first = "{\"role\":\"user\",\"text\":\"部署 to prod\",\"ts\":1700000000000}\nnot json\n{\"role\":\"assistant\",\"text\":\"a|b\"}\n{\"role\":\"user\",\"te";
        std::fs::write(&path, first).unwrap();
        let p1 = parse_jsonl(&Toy, &path, 0, FileState::default()).unwrap();
        assert_eq!(p1.records.len(), 3);
        assert_eq!(p1.bad_lines, 1);
        assert_eq!(p1.records[2].part, 1);
        assert_eq!(
            p1.records[2].ts, 1_700_000_000_000,
            "missing times inherit the last one"
        );
        assert_eq!(p1.state.meta.session_id.as_deref(), Some("abc-123"));
        assert_eq!(p1.state.meta.title.as_deref(), Some("部署 to prod"));
        assert!(p1.end < first.len() as u64);

        let rest = "xt\":\"again\",\"ts\":1700000005000}\n";
        std::fs::write(&path, format!("{first}{rest}")).unwrap();
        let p2 = parse_jsonl(&Toy, &path, p1.end, p1.state).unwrap();
        assert_eq!(p2.records.len(), 1);
        assert_eq!(p2.records[0].seq, 3);
        assert_eq!(p2.records[0].text, "again");
        assert_eq!(p2.state.messages, 4);
        assert_eq!(p2.state.meta.last_ms, Some(1_700_000_005_000));
        assert_eq!(p2.state.meta.title.as_deref(), Some("部署 to prod"));
        assert_eq!(
            serde_json::from_value::<u32>(p2.state.fmt.clone()).unwrap(),
            3
        );
        testutil::parse_and_check(&Toy, &path);
    }

    #[test]
    fn compressed_files_parse_to_the_same_offsets() {
        let dir = tempfile::tempdir().unwrap();
        let text = "{\"role\":\"user\",\"text\":\"x\"}\n{\"role\":\"assistant\",\"text\":\"y\"}\n";
        let plain = dir.path().join("s.jsonl");
        let packed = dir.path().join("s.jsonl.zst");
        std::fs::write(&plain, text).unwrap();
        std::fs::write(&packed, zstd::encode_all(text.as_bytes(), 3).unwrap()).unwrap();
        let a = parse_jsonl(&Toy, &plain, 0, FileState::default()).unwrap();
        let b = parse_and_check(&Toy, &packed);
        assert_eq!(a.records, b.records);
        assert_eq!(b.state.meta.session_id.as_deref(), Some("s"));
    }

    #[test]
    fn databases_open_without_leaving_files_beside_them() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("t.db");
        let side = |suffix: &str| dir.path().join(format!("t.db{suffix}")).exists();
        let count = |conn: &rusqlite::Connection| -> i64 {
            conn.query_row("SELECT count(*) FROM t", [], |r| r.get(0))
                .unwrap()
        };
        let writer = rusqlite::Connection::open(&db).unwrap();
        writer
            .execute_batch(
                "PRAGMA journal_mode = WAL; CREATE TABLE t (x); INSERT INTO t VALUES (1);",
            )
            .unwrap();
        drop(writer);
        assert!(!side("-wal") && !side("-shm"));
        // Nobody has it open: read as immutable, nothing created.
        assert_eq!(count(&open_database(&db).unwrap()), 1);
        assert!(!side("-wal") && !side("-shm"));
        // Open for writing: what is committed in the WAL is seen.
        let writer = rusqlite::Connection::open(&db).unwrap();
        writer.execute("INSERT INTO t VALUES (2)", []).unwrap();
        assert!(side("-wal"));
        assert_eq!(count(&open_database(&db).unwrap()), 2);
        drop(writer);
        // A database in rollback-journal mode opens as usual.
        let plain = dir.path().join("plain.db");
        rusqlite::Connection::open(&plain)
            .unwrap()
            .execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES (1);")
            .unwrap();
        assert_eq!(count(&open_database(&plain).unwrap()), 1);
        assert_eq!(wal_path(&plain), dir.path().join("plain.db-wal"));
    }

    use testutil::parse_and_check;
}
