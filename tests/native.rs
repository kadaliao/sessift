//! The native index end to end, over the synthetic transcripts in tests/fixtures/home.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sessift::index::IndexPaths;
use sessift::index::ingest::Options;
use sessift::index::query::NativeIndex;
use sessift::index::source::Roots;
use sessift::model::{ContextRequest, Filters, ReadRequest, SearchRequest, SessionsRequest};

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

/// Build the SQLite databases of the fixture home: `tests/fixtures/home-db/<path>.sql`
/// becomes `<home>/<path>`.
fn build_dbs(from: &Path, home: &Path) {
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().unwrap().is_dir() {
            build_dbs(&entry.path(), &home.join(&name));
        } else if let Some(db) = name.strip_suffix(".sql") {
            std::fs::create_dir_all(home).unwrap();
            let sql = std::fs::read_to_string(entry.path()).unwrap();
            rusqlite::Connection::open(home.join(db))
                .unwrap()
                .execute_batch(&sql)
                .unwrap();
        }
    }
}

struct Env {
    _dir: tempfile::TempDir,
    home: PathBuf,
    index: NativeIndex,
}

/// A copy of the fixture home (so tests can change transcripts) and an empty index.
fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/home"),
        &home,
    );
    build_dbs(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/home-db"),
        &home,
    );
    // Crush's project registry holds absolute paths; the fixture has `$HOME` in their place.
    let registry = home.join(".local/share/crush/projects.json");
    let text = std::fs::read_to_string(&registry).unwrap();
    std::fs::write(&registry, text.replace("$HOME", &home.to_string_lossy())).unwrap();
    // OpenCode keeps its sessions in SQLite; build the fixture database from SQL.
    let opencode = home.join(".local/share/opencode");
    std::fs::create_dir_all(&opencode).unwrap();
    let conn = rusqlite::Connection::open(opencode.join("opencode.db")).unwrap();
    for file in ["schema.sql", "insert.sql"] {
        let sql = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/opencode")
                .join(file),
        )
        .unwrap();
        conn.execute_batch(&sql).unwrap();
    }
    drop(conn);
    let index = NativeIndex::new(
        IndexPaths::new(dir.path().join("index")),
        Roots::standard(&home),
        Some(Duration::ZERO),
    );
    Env {
        _dir: dir,
        home,
        index,
    }
}

fn pi_dir(home: &Path) -> PathBuf {
    home.join(".pi/agent/sessions/--Users-alice-work-blog--")
}

fn pi_file(home: &Path, prefix: &str) -> PathBuf {
    std::fs::read_dir(pi_dir(home))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().unwrap().to_string_lossy().starts_with(prefix))
        .unwrap()
}

fn search(index: &NativeIndex, query: &str) -> Vec<sessift::model::SearchHit> {
    index.search(&SearchRequest::new(query)).unwrap()
}

#[test]
fn chinese_word_mid_sentence_is_found_and_shown_in_place() {
    let env = env();
    // Every source has a hit; more than the default number of results.
    let mut req = SearchRequest::new("回滚");
    req.limit = 100;
    let hits = env.index.search(&req).unwrap();
    for source in [
        "claude",
        "codex",
        "pi",
        "opencode",
        "grok",
        "antigravity",
        "copilot",
        "droid",
        "gemini",
        "qwen",
        "cursor",
        "kimi",
        "goose",
        "crush",
        "kilo",
        "cline",
        "roo",
        "dsh",
    ] {
        let hit = hits
            .iter()
            .find(|h| h.source == source && h.snippet.contains("在那之前回滚还来得及"))
            .unwrap_or_else(|| panic!("no {source} hit for 回滚: {hits:#?}"));
        assert_eq!(hit.role, "assistant");

        let mut req = ContextRequest::new(&hit.record_id);
        req.before = 1;
        req.after = 1;
        let page = env.index.context(&req).unwrap();
        let anchor = page
            .records
            .iter()
            .position(|r| r.record_id == hit.record_id)
            .unwrap();
        assert_eq!(anchor, 1, "one record before the hit");
        assert!(page.records[anchor].text.contains("在那之前回滚还来得及"));
    }
    let pi = hits.iter().find(|h| h.source == "pi").unwrap();
    assert_eq!(pi.project, "blog");
    assert_eq!(pi.session_id, "0190f3a2-1c00-7000-8000-00000000a001");
}

/// Every session of a source, whatever its kind.
fn sessions_of(index: &NativeIndex, source: &str) -> Vec<sessift::model::SessionSummary> {
    index
        .sessions(&SessionsRequest {
            filters: Filters {
                source: Some(source.into()),
                kind: Some("all".into()),
                ..Filters::default()
            },
            ..SessionsRequest::default()
        })
        .unwrap()
}

#[test]
fn sessions_list_with_titles_kinds_and_resume_commands() {
    let env = env();
    let all = env.index.sessions(&SessionsRequest::default()).unwrap();
    assert!(all.windows(2).all(|w| w[0].last_ms >= w[1].last_ms));
    // By default only conversations: no subagents, nothing without messages.
    assert!(!all.is_empty());
    assert!(all.iter().all(|s| matches!(
        s.kind.as_deref(),
        None | Some("main" | "fork" | "background")
    ) && s.message_count.unwrap_or(0) > 0));

    let sessions = sessions_of(&env.index, "pi");
    assert_eq!(sessions.len(), 3, "{sessions:#?}");
    let main = sessions
        .iter()
        .find(|s| s.kind.as_deref() == Some("main"))
        .unwrap();
    assert_eq!(
        main.title.as_deref(),
        Some("/skill:blog-deploy 把发布脚本改成先备份再上传")
    );
    assert_eq!(main.cwd.as_deref(), Some("/Users/alice/work/blog"));
    let resume = main.resume_cmd.clone().unwrap();
    assert!(resume.starts_with("pi --session "), "{resume}");
    assert!(
        sessions
            .iter()
            .any(|s| s.kind.as_deref() == Some("subagent"))
    );

    let claude = sessions_of(&env.index, "claude");
    assert_eq!(claude.len(), 4, "{claude:#?}");
    let shop = claude
        .iter()
        .find(|s| s.session_id == "5f0c6a1e-8b2d-4e7f-a913-2c4d6e8f0a1b")
        .unwrap();
    assert_eq!(shop.project, "shop-api");
    assert_eq!(
        shop.resume_cmd.as_deref(),
        Some(
            "cd /Users/alice/work/shop-api && claude --resume 5f0c6a1e-8b2d-4e7f-a913-2c4d6e8f0a1b"
        )
    );
    assert_eq!(
        shop.message_count,
        Some(9),
        "5 user and 4 assistant messages"
    );

    let filtered = env
        .index
        .sessions(&SessionsRequest {
            filters: Filters {
                session_id: Some(main.session_id.clone()),
                ..Filters::default()
            },
            ..SessionsRequest::default()
        })
        .unwrap();
    assert_eq!(filtered.len(), 1);
}

#[test]
fn read_pages_through_a_session() {
    let env = env();
    let mut req = ReadRequest::new("0190f3a2-1c00-7000-8000-00000000a001");
    req.limit = 4;
    let first = env.index.read(&req).unwrap();
    assert_eq!(first.records.len(), 4);
    assert_eq!(first.records[0].role, "user");
    let total = first.total.unwrap();
    assert!(total > 8);
    assert_eq!(first.next_offset, Some(4));
    req.offset = total - 1;
    let last = env.index.read(&req).unwrap();
    assert_eq!(last.records.len(), 1);
    assert_eq!(last.next_offset, None);
    let missing = env.index.read(&ReadRequest::new("nope")).unwrap();
    assert_eq!(missing.total, Some(0));
}

#[test]
fn appended_rewritten_and_deleted_transcripts_are_picked_up() {
    let env = env();
    assert!(search(&env.index, "zebrafish").is_empty());
    let main = pi_file(&env.home, "2026-03-01T09-00-00");

    // Appended: only the new line is parsed, and it is searchable.
    let line = r#"{"type":"message","id":"a1000099","parentId":"a1000020","timestamp":"2026-03-01T10:31:00.000Z","message":{"role":"user","content":[{"type":"text","text":"what about zebrafish"}],"timestamp":1772361060000}}"#;
    let mut text = std::fs::read_to_string(&main).unwrap();
    text.push_str(line);
    text.push('\n');
    std::fs::write(&main, &text).unwrap();
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.files_parsed, 1);
    assert!(report.bytes_parsed < line.len() as u64 + 2, "{report:?}");
    assert_eq!(search(&env.index, "zebrafish").len(), 1);

    // Unchanged: nothing to do.
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert!(!report.changed(), "{report:?}");

    // Rewritten in place (same length or longer, different bytes before the offset).
    let rewritten = text.replacen("zebrafish", "starfish!", 1);
    std::fs::write(&main, format!("{rewritten}\n")).unwrap();
    env.index.refresh(&Options::default()).unwrap().unwrap();
    assert!(search(&env.index, "zebrafish").is_empty());
    assert_eq!(search(&env.index, "starfish").len(), 1);
    let pi_hits = search(&env.index, "回滚还来得及")
        .into_iter()
        .filter(|h| h.source == "pi")
        .count();
    assert_eq!(pi_hits, 1, "no duplicates after re-parse");

    // Deleted: its session goes away.
    std::fs::remove_file(&main).unwrap();
    env.index.refresh(&Options::default()).unwrap().unwrap();
    assert!(search(&env.index, "starfish").is_empty());
    assert_eq!(sessions_of(&env.index, "pi").len(), 2);
}

#[test]
fn rebuild_starts_from_scratch() {
    let env = env();
    let first = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(first.files_parsed, 49);
    let again = env
        .index
        .refresh(&Options {
            rebuild: true,
            ..Options::default()
        })
        .unwrap()
        .unwrap();
    assert!(again.rebuilt);
    assert_eq!(again.files_parsed, 49);
    assert!(!search(&env.index, "回滚").is_empty());
}

#[test]
fn compressing_a_rollout_keeps_its_records_without_parsing_again() {
    let env = env();
    let codex = |env: &Env| {
        env.index
            .search(&SearchRequest {
                filters: Filters {
                    source: Some("codex".into()),
                    ..Filters::default()
                },
                ..SearchRequest::new("回滚")
            })
            .unwrap()
    };
    let before = codex(&env);
    let hit = before
        .iter()
        .find(|h| h.source == "codex")
        .expect("codex hit")
        .clone();
    let plain = PathBuf::from(&hit.source_path);
    assert!(plain.extension().is_some_and(|e| e == "jsonl"));

    // What codex's compression worker does: write `x.jsonl.zst`, remove `x.jsonl`.
    let packed = PathBuf::from(format!("{}.zst", plain.display()));
    let bytes = std::fs::read(&plain).unwrap();
    std::fs::write(&packed, zstd::encode_all(&bytes[..], 3).unwrap()).unwrap();
    std::fs::remove_file(&plain).unwrap();

    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.files_moved, 1, "{report:?}");
    assert_eq!(report.files_parsed, 0, "{report:?}");

    let after = codex(&env);
    let moved = after.iter().find(|h| h.source == "codex").unwrap();
    assert_eq!(
        moved.record_id, hit.record_id,
        "record ids survive compression"
    );
    assert_eq!(moved.source_path, packed.display().to_string());
    assert!(moved.snippet.contains("回滚"), "{}", moved.snippet);
    let page = env
        .index
        .context(&ContextRequest::new(&moved.record_id))
        .unwrap();
    assert!(
        page.records
            .iter()
            .any(|r| r.text.contains("在那之前回滚还来得及"))
    );
}

#[test]
fn codex_sessions_have_kinds_and_resume_commands() {
    let env = env();
    let codex = sessions_of(&env.index, "codex");
    let kinds: Vec<&str> = codex.iter().filter_map(|s| s.kind.as_deref()).collect();
    assert_eq!(codex.len(), 3, "{codex:#?}");
    for kind in ["main", "subagent", "exec"] {
        assert!(kinds.contains(&kind), "{kinds:?}");
    }
    let main = codex
        .iter()
        .find(|s| s.kind.as_deref() == Some("main"))
        .unwrap();
    let sub = codex
        .iter()
        .find(|s| s.kind.as_deref() == Some("subagent"))
        .unwrap();
    assert_eq!(
        main.resume_cmd.as_deref(),
        Some(
            format!(
                "cd /Users/alice/work/infra-notes && codex resume {}",
                main.session_id
            )
            .as_str()
        )
    );
    // A subagent thread reopens its parent.
    assert_eq!(sub.resume_cmd, main.resume_cmd);
}

#[test]
fn opencode_sessions_follow_the_database() {
    let env = env();
    let sessions = sessions_of(&env.index, "opencode");
    assert_eq!(sessions.len(), 3, "{sessions:#?}");
    let main = sessions
        .iter()
        .find(|s| s.session_id == "ses_8a1f0c2b3ffeQwErTyUiOpAsDf")
        .unwrap();
    assert_eq!(
        main.resume_cmd.as_deref(),
        Some("cd /Users/alice/work/blog && opencode --session ses_8a1f0c2b3ffeQwErTyUiOpAsDf")
    );

    // New content in the database is found after the next refresh, without re-reading the
    // other sessions.
    let db = env.home.join(".local/share/opencode/opencode.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
         SELECT 'prt_zzzz', message_id, session_id, time_created + 1, time_updated + 1,
                '{\"type\":\"text\",\"text\":\"zebrafish\"}'
         FROM part WHERE session_id = 'ses_8a1f0c2b3ffeQwErTyUiOpAsDf'
         ORDER BY id DESC LIMIT 1;",
    )
    .unwrap();
    drop(conn);
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.files_parsed, 1);
    assert_eq!(report.records_added as usize, {
        let page = env
            .index
            .read(&ReadRequest::new("ses_8a1f0c2b3ffeQwErTyUiOpAsDf"))
            .unwrap();
        page.total.unwrap() as usize
    });
    let hits = search(&env.index, "zebrafish");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].source, "opencode");
    assert!(hits[0].snippet.contains("zebrafish"));
}

const AGY_MAIN: &str = "7a1c0e52-3b4d-4e6f-8a9b-0c1d2e3f4a01";
const AGY_CHILD: &str = "7a1c0e52-3b4d-4e6f-8a9b-0c1d2e3f4a02";

#[test]
fn antigravity_conversations_take_titles_from_the_summaries() {
    let env = env();
    let sessions = sessions_of(&env.index, "antigravity");
    assert_eq!(sessions.len(), 2, "{sessions:#?}");
    let main = sessions.iter().find(|s| s.session_id == AGY_MAIN).unwrap();
    // The generated title, not the first prompt.
    assert_eq!(main.title.as_deref(), Some("博客发布前先备份"));
    assert_eq!(main.project, "blog posts");
    assert_eq!(main.kind.as_deref(), Some("main"));
    assert_eq!(main.message_count, Some(4));
    assert_eq!(
        main.resume_cmd.as_deref(),
        Some(
            format!("cd '/Users/alice/work/blog posts' && agy --conversation {AGY_MAIN}").as_str()
        )
    );
    let child = sessions.iter().find(|s| s.session_id == AGY_CHILD).unwrap();
    assert_eq!(child.kind.as_deref(), Some("subagent"));
    assert_eq!(
        child.title.as_deref(),
        Some("为发布脚本写一段说明，讲清楚备份放在哪里")
    );

    // A new title in conversation_summaries.db alone: no transcript is parsed.
    let root = env.home.join(".gemini/antigravity-cli");
    rusqlite::Connection::open(root.join("conversation_summaries.db"))
        .unwrap()
        .execute(
            "UPDATE conversation_summaries SET title = '发布脚本的备份和回滚' WHERE conversation_id = ?1",
            [AGY_MAIN],
        )
        .unwrap();
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.files_parsed, 0, "{report:?}");
    let renamed = sessions_of(&env.index, "antigravity")
        .into_iter()
        .find(|s| s.session_id == AGY_MAIN)
        .unwrap();
    assert_eq!(renamed.title.as_deref(), Some("发布脚本的备份和回滚"));

    // A new step: only it is parsed, and the title stays.
    append(
        &root.join(format!(
            "brain/{AGY_MAIN}/.system_generated/logs/transcript_full.jsonl"
        )),
        r#"{"step_index":10,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-03-01T09:05:00Z","content":"<USER_REQUEST>\nzebrafish 也备份吗\n</USER_REQUEST>"}"#,
    );
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.records_added, 1, "{report:?}");
    let hits = search(&env.index, "zebrafish");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].source, "antigravity");
    assert_eq!(hits[0].title.as_deref(), Some("发布脚本的备份和回滚"));
}

const GEMINI_MAIN: &str = "5d1e2f3a-6b7c-4d8e-9f01-23456789abcd";

fn gemini_session(home: &Path) -> PathBuf {
    home.join(".gemini/tmp/billing/chats/session-2026-11-20T09-15-5d1e2f3a.jsonl")
}

#[test]
fn gemini_sessions_replay_their_change_log() {
    let env = env();
    let sessions = sessions_of(&env.index, "gemini");
    assert_eq!(sessions.len(), 3, "{sessions:#?}");
    let resume = format!("cd /Users/alice/work/billing && gemini --resume {GEMINI_MAIN}");
    let main = sessions
        .iter()
        .find(|s| s.session_id == GEMINI_MAIN)
        .unwrap();
    // The generated summary, not the first prompt.
    assert_eq!(main.title.as_deref(), Some("账单表迁移前的备份与外键检查"));
    assert_eq!(main.project, "billing");
    assert_eq!(main.cwd.as_deref(), Some("/Users/alice/work/billing"));
    assert_eq!(main.kind.as_deref(), Some("main"));
    // The reply that was rewound is gone.
    assert_eq!(main.message_count, Some(4));
    assert_eq!(main.resume_cmd.as_deref(), Some(resume.as_str()));
    let child = sessions
        .iter()
        .find(|s| s.kind.as_deref() == Some("subagent"))
        .unwrap();
    assert_eq!(child.session_id, "codebase_investigator-8f3a2c");
    assert_eq!(
        child.title.as_deref(),
        Some("找出所有引用 invoices 表的外键")
    );
    assert_eq!(child.resume_cmd.as_deref(), Some(resume.as_str()));
    // A file from before the JSONL format.
    let legacy = sessions
        .iter()
        .find(|s| s.session_id == "1b2c3d4e-5f60-4a71-8b92-a3b4c5d6e7f8")
        .unwrap();
    assert_eq!(
        legacy.title.as_deref(),
        Some("给 invoices 加一个 paid_at 字段")
    );
    assert_eq!(legacy.kind.as_deref(), Some("main"));

    // The last reply written again (its token counts), then a new prompt: the reply's
    // records are replaced and the prompt added; nothing before them is touched.
    let path = gemini_session(&env.home);
    let text = std::fs::read_to_string(&path).unwrap();
    let reply = text
        .lines()
        .rfind(|l| l.contains(r#""id":"b7e1c2d3-0005""#))
        .unwrap()
        .replace(r#""total":2400"#, r#""total":2500"#);
    append(&path, &reply);
    append(
        &path,
        r#"{"id":"b7e1c2d3-0006","timestamp":"2026-11-20T09:17:00.000Z","type":"user","content":[{"text":"pelican 表也要迁移吗"}]}"#,
    );
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.files_parsed, 1, "{report:?}");
    assert_eq!(report.records_added, 4, "{report:?}");
    let hits = search(&env.index, "pelican");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].source, "gemini");
    assert_eq!(
        hits[0].title.as_deref(),
        Some("账单表迁移前的备份与外键检查")
    );
    let count = |index: &NativeIndex| {
        sessions_of(index, "gemini")
            .into_iter()
            .find(|s| s.session_id == GEMINI_MAIN)
            .unwrap()
            .message_count
    };
    assert_eq!(count(&env.index), Some(5));

    // Rewinding to the prompt takes it back out.
    append(&path, r#"{"$rewindTo":"b7e1c2d3-0006"}"#);
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.records_added, 0, "{report:?}");
    assert!(search(&env.index, "pelican").is_empty());
    assert_eq!(count(&env.index), Some(4));
}

const QWEN_MAIN: &str = "3c4d5e6f-7a8b-4c9d-8e0f-1a2b3c4d5e6f";

#[test]
fn qwen_sessions_take_titles_from_title_records() {
    let env = env();
    let sessions = sessions_of(&env.index, "qwen");
    assert_eq!(sessions.len(), 2, "{sessions:#?}");
    let resume = format!("cd /Users/alice/work/ledger && qwen --resume {QWEN_MAIN}");
    let main = sessions.iter().find(|s| s.session_id == QWEN_MAIN).unwrap();
    assert_eq!(main.title.as_deref(), Some("月结脚本失败后的回滚"));
    assert_eq!(main.project, "ledger");
    assert_eq!(main.cwd.as_deref(), Some("/Users/alice/work/ledger"));
    assert_eq!(main.kind.as_deref(), Some("main"));
    assert_eq!(main.message_count, Some(3));
    assert_eq!(main.resume_cmd.as_deref(), Some(resume.as_str()));
    let child = sessions
        .iter()
        .find(|s| s.session_id == "agent-a1b2c3d4")
        .unwrap();
    assert_eq!(child.kind.as_deref(), Some("subagent"));
    // The task from the subagent's .meta.json.
    assert_eq!(child.title.as_deref(), Some("检查月结脚本的幂等性"));
    assert_eq!(child.resume_cmd.as_deref(), Some(resume.as_str()));

    // A new prompt: only it is parsed.
    let path = env
        .home
        .join(".qwen/projects/-Users-alice-work-ledger/chats")
        .join(format!("{QWEN_MAIN}.jsonl"));
    append(
        &path,
        &format!(
            r#"{{"uuid":"q10","parentUuid":"q9","sessionId":"{QWEN_MAIN}","timestamp":"2026-11-21T10:05:00.000Z","type":"user","cwd":"/Users/alice/work/ledger","message":{{"role":"user","parts":[{{"text":"narwhal 账户也回滚了吗"}}]}}}}"#
        ),
    );
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.records_added, 1, "{report:?}");
    let hits = search(&env.index, "narwhal");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].source, "qwen");
    assert_eq!(hits[0].title.as_deref(), Some("月结脚本失败后的回滚"));

    // Renamed by the user: the new title wins over the generated one.
    append(
        &path,
        &format!(
            r#"{{"uuid":"q11","parentUuid":"q10","sessionId":"{QWEN_MAIN}","timestamp":"2026-11-21T10:06:00.000Z","type":"system","subtype":"custom_title","cwd":"/Users/alice/work/ledger","systemPayload":{{"customTitle":"月结回滚记录","titleSource":"manual"}}}}"#
        ),
    );
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.files_parsed, 1, "{report:?}");
    assert_eq!(report.records_added, 0, "{report:?}");
    let renamed = sessions_of(&env.index, "qwen")
        .into_iter()
        .find(|s| s.session_id == QWEN_MAIN)
        .unwrap();
    assert_eq!(renamed.title.as_deref(), Some("月结回滚记录"));
}

const GROK_MAIN: &str = "01a2c3d4-0000-7000-8000-00000000e001";

fn grok_session(home: &Path) -> PathBuf {
    home.join(".grok/sessions/%2FUsers%2Falice%2Fwork%2Fweather-cli")
        .join(GROK_MAIN)
}

fn append(path: &Path, line: &str) {
    let mut text = std::fs::read_to_string(path).unwrap();
    text.push_str(line);
    text.push('\n');
    std::fs::write(path, text).unwrap();
}

#[test]
fn grok_sessions_follow_their_transcript_and_summary() {
    let env = env();
    let sessions = sessions_of(&env.index, "grok");
    assert_eq!(
        sessions.len(),
        3,
        "a session without a prompt is not listed: {sessions:#?}"
    );
    let main = sessions.iter().find(|s| s.session_id == GROK_MAIN).unwrap();
    assert_eq!(main.title.as_deref(), Some("Cache forecast responses"));
    assert_eq!(main.project, "weather-cli");
    assert_eq!(main.kind.as_deref(), Some("main"));
    assert_eq!(main.message_count, Some(7));
    assert_eq!(main.started_ms, Some(1_772_697_600_000));
    assert_eq!(main.last_ms, 1_772_698_350_000);
    assert_eq!(
        main.resume_cmd.as_deref(),
        Some(format!("cd /Users/alice/work/weather-cli && grok --resume {GROK_MAIN}").as_str())
    );
    assert!(
        sessions
            .iter()
            .any(|s| s.kind.as_deref() == Some("exec") && s.title.is_some())
    );

    // Grok renames a session in summary.json alone: picked up without parsing the transcript.
    let dir = grok_session(&env.home);
    let summary = std::fs::read_to_string(dir.join("summary.json"))
        .unwrap()
        .replace(
            "\"session_summary\": \"Cache forecast responses\"",
            "\"session_summary\": \"天气缓存\"",
        );
    std::fs::write(dir.join("summary.json"), summary).unwrap();
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(
        (report.files_parsed, report.records_added),
        (1, 0),
        "{report:?}"
    );
    let renamed = sessions_of(&env.index, "grok")
        .into_iter()
        .find(|s| s.session_id == GROK_MAIN)
        .unwrap();
    assert_eq!(renamed.title.as_deref(), Some("天气缓存"));

    // A new prompt: only it is parsed, and its time comes from updates.jsonl.
    append(
        &dir.join("updates.jsonl"),
        r#"{"timestamp":1772699000,"method":"session/update","params":{"sessionId":"01a2c3d4-0000-7000-8000-00000000e001","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"zebrafish 的数据也缓存吗"},"_meta":{"promptIndex":4}},"_meta":{"agentTimestampMs":1772699000000}}}"#,
    );
    append(
        &dir.join("chat_history.jsonl"),
        r#"{"type":"user","content":[{"type":"text","text":"<user_query>\nzebrafish 的数据也缓存吗\n</user_query>"}],"prompt_index":4}"#,
    );
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.records_added, 1, "{report:?}");
    assert_eq!(search(&env.index, "zebrafish").len(), 1);
    let mut req = ReadRequest::new(GROK_MAIN);
    req.offset = 19;
    let page = env.index.read(&req).unwrap();
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].text, "zebrafish 的数据也缓存吗");
    assert_eq!(page.records[0].ts_ms, 1_772_699_000_000);

    // Compaction rewrites the transcript: it is parsed again, and what it dropped leaves
    // the index (the summary that replaces it is searchable).
    std::fs::write(
        dir.join("chat_history.jsonl"),
        concat!(
            r#"{"type":"system","content":"You are Grok."}"#,
            "\n",
            r#"{"type":"user","content":[{"type":"text","text":"This session is being continued from a previous conversation. Summary: forecast caching is done; starfish data is next."}],"synthetic_reason":"compaction_meta"}"#,
            "\n",
        ),
    )
    .unwrap();
    env.index.refresh(&Options::default()).unwrap().unwrap();
    let grok_hits = |query: &str| {
        search(&env.index, query)
            .into_iter()
            .filter(|h| h.source == "grok")
            .collect::<Vec<_>>()
    };
    assert!(grok_hits("zebrafish").is_empty());
    assert!(grok_hits("回滚").is_empty());
    let hits = grok_hits("starfish");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].role, "assistant");
}

#[test]
fn a_machine_without_transcripts_answers_with_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let index = NativeIndex::new(
        IndexPaths::new(dir.path().join("index")),
        Roots::standard(&home),
        Some(Duration::ZERO),
    );
    assert!(search(&index, "回滚").is_empty());
    let sessions = index.sessions(&SessionsRequest::default()).unwrap();
    assert!(sessions.is_empty());
}

#[test]
fn a_codex_session_split_over_files_reads_as_one() {
    let env = env();
    // Codex continues a long session in a new file with the same id and a `_<id>` suffix.
    let day = env.home.join(".codex/sessions/2026/03/14");
    let first = day.join("rollout-2026-03-14T09-30-05-019cf1a2-7b3c-7d10-9e21-4a5b6c7d8e9f.jsonl");
    std::fs::copy(
        &first,
        day.join(
            "rollout-2026-03-14T09-30-05-019cf1a2-7b3c-7d10-9e21-4a5b6c7d8e9f_019cf1a2-0000-7000-8000-000000000000.jsonl",
        ),
    )
    .unwrap();
    env.index.refresh(&Options::default()).unwrap();
    let sid = "019cf1a2-7b3c-7d10-9e21-4a5b6c7d8e9f";

    let files: Vec<_> = sessions_of(&env.index, "codex")
        .into_iter()
        .filter(|s| s.session_id == sid)
        .collect();
    assert_eq!(files.len(), 1, "one row for both files");
    let single = files[0].message_count.unwrap();

    let mut req = SearchRequest::new("回滚");
    req.unique_sessions = true;
    let hits = env.index.search(&req).unwrap();
    assert_eq!(hits.iter().filter(|h| h.session_id == sid).count(), 1);

    let mut read = ReadRequest::new(sid);
    read.limit = 500;
    read.max_chars = 200_000;
    let page = env.index.read(&read).unwrap();
    let total = page.total.unwrap() as usize;
    assert_eq!(page.records.len(), total);
    assert!(
        single > 0 && total.is_multiple_of(2),
        "both files, one after the other"
    );
    let half = total / 2;
    assert_eq!(page.records[0].text, page.records[half].text);
    assert_ne!(page.records[0].record_id, page.records[half].record_id);
    let all = page.records.clone();
    // Paging crosses from one file into the next.
    read.offset = half as u32 - 1;
    read.limit = 2;
    let page = env.index.read(&read).unwrap();
    assert_eq!(page.records.len(), 2);
    assert_eq!(page.next_offset, Some(half as u32 + 1));

    // Around a record of the second file, offsets count from the start of the first, so
    // reading on with `next_offset` continues right after the window.
    let mut context = ContextRequest::new(all[half + 1].record_id.clone());
    context.session_id = Some(sid.into());
    context.before = 1;
    context.after = 1;
    let window = env.index.context(&context).unwrap();
    assert_eq!(window.offset, half as u32);
    assert_eq!(window.total, Some(total as u32));
    let ids: Vec<_> = window.records.iter().map(|r| &r.record_id).collect();
    let want: Vec<_> = all[half..half + 3].iter().map(|r| &r.record_id).collect();
    assert_eq!(ids, want);
    assert_eq!(window.next_offset, Some(half as u32 + 3));

    // A record id names an internal session number; asking for another session finds nothing
    // instead of that number's records.
    context.session_id = Some("some-other-session".into());
    assert!(env.index.context(&context).is_err());
}

#[test]
fn excluding_a_session_drops_its_subagents_too() {
    let env = env();
    let shop = "5f0c6a1e-8b2d-4e7f-a913-2c4d6e8f0a1b";
    let claude = |exclude: Vec<String>| {
        env.index
            .sessions(&SessionsRequest {
                filters: Filters {
                    source: Some("claude".into()),
                    kind: Some("all".into()),
                    exclude_sessions: exclude,
                    ..Filters::default()
                },
                ..SessionsRequest::default()
            })
            .unwrap()
    };
    let all = claude(Vec::new());
    let left = claude(vec![shop.into(), "not-a-session".into()]);
    assert_eq!(left.len(), all.len() - 2, "the session and its subagent");
    assert!(
        left.iter()
            .all(|s| s.session_id != shop && s.project != "shop-api")
    );

    // The subagent's review mentions the idempotency key.
    let mut req = SearchRequest::new("idempotency");
    let hits = env.index.search(&req).unwrap();
    assert!(hits.iter().any(|h| h.project == "shop-api"), "{hits:#?}");
    req.filters.exclude_sessions = vec![shop.into()];
    let hits = env.index.search(&req).unwrap();
    assert!(hits.iter().all(|h| h.project != "shop-api"), "{hits:#?}");
}

#[test]
fn codex_thread_names_title_their_sessions() {
    let env = env();
    let main = |env: &Env| {
        sessions_of(&env.index, "codex")
            .into_iter()
            .find(|s| s.kind.as_deref() == Some("main"))
            .unwrap()
    };
    let before = main(&env);
    let names = env.home.join(".codex/session_index.jsonl");
    std::fs::write(&names, "").unwrap();
    let line = |name: &str| {
        format!(
            r#"{{"id":"{}","thread_name":"{name}","updated_at":"2026-03-14T09:31:00Z"}}"#,
            before.session_id
        )
    };
    append(&names, &line("整理  基础设施笔记"));
    let named = main(&env);
    assert_eq!(named.title.as_deref(), Some("整理 基础设施笔记"));
    assert_ne!(before.title, named.title);
    let hit = search(&env.index, "schema migration")
        .into_iter()
        .find(|h| h.session_id == before.session_id)
        .expect("a hit in the named session");
    assert_eq!(hit.title.as_deref(), Some("整理 基础设施笔记"));

    // A rename appends another line; an unfinished one waits for its newline.
    append(&names, &line("基础设施笔记 v2"));
    let mut text = std::fs::read_to_string(&names).unwrap();
    text.push_str(r#"{"id":"x","thread_na"#);
    std::fs::write(&names, text).unwrap();
    assert_eq!(main(&env).title.as_deref(), Some("基础设施笔记 v2"));

    // The name outlives parsing the transcript again.
    env.index
        .refresh(&Options {
            rebuild: true,
            ..Options::default()
        })
        .unwrap()
        .unwrap();
    assert_eq!(main(&env).title.as_deref(), Some("基础设施笔记 v2"));
}

#[test]
fn sessions_are_found_by_their_titles() {
    let env = env();
    let session = sessions_of(&env.index, "codex")
        .into_iter()
        .find(|s| s.kind.as_deref() == Some("main"))
        .unwrap();
    let names = env.home.join(".codex/session_index.jsonl");
    let name = |name: &str| {
        std::fs::write(
            &names,
            format!(
                "{{\"id\":\"{}\",\"thread_name\":\"{name}\",\"updated_at\":\"2026-03-14T09:31:00Z\"}}\n",
                session.session_id
            ),
        )
        .unwrap();
    };
    // No transcript mentions these words; only the title does.
    name("灯塔计划 lighthouse rollout");
    let first = env
        .index
        .read(&ReadRequest::new(&session.session_id))
        .unwrap()
        .records
        .into_iter()
        .find(|r| r.role == "user")
        .unwrap();
    let request = |query: &str, edit: &dyn Fn(&mut SearchRequest)| {
        let mut req = SearchRequest::new(query);
        edit(&mut req);
        env.index.search(&req).unwrap()
    };
    let ours = |hits: &[sessift::model::SearchHit]| {
        hits.iter()
            .filter(|h| h.session_id == session.session_id)
            .count()
    };

    // Record by record, the session shows as its first message.
    let hits = request("lighthouse", &|_| {});
    assert_eq!(hits.len(), 1, "{hits:#?}");
    assert_eq!(hits[0].session_id, session.session_id);
    assert_eq!(hits[0].role, "user");
    assert_eq!(
        hits[0].title.as_deref(),
        Some("灯塔计划 lighthouse rollout")
    );
    let opening: String = first.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let shown = hits[0].snippet.trim_end_matches('…');
    assert!(opening.starts_with(shown), "{shown:?} / {opening:?}");
    // Once per session, whole words of the title in Chinese and English, a word still being
    // typed, a stemmed word.
    for (query, prefix) in [
        ("灯塔", false),
        ("灯塔计划 rollout", false),
        ("lighthou", true),
        ("rollouts", false),
    ] {
        let hits = request(query, &|r| {
            r.unique_sessions = true;
            r.prefix = prefix;
        });
        assert_eq!(ours(&hits), 1, "{query}: {hits:#?}");
    }
    // Every term must be in the title.
    assert_eq!(ours(&request("lighthouse 港口", &|_| {})), 0);
    assert_eq!(ours(&request("lighthou", &|_| {})), 0, "only when typing");
    // Titles are not records of a role; the other filters apply.
    let filtered: [&dyn Fn(&mut SearchRequest); 4] = [
        &|r| r.filters.role = Some("user".into()),
        &|r| r.filters.exclude_sessions = vec![session.session_id.clone()],
        &|r| r.filters.source = Some("claude".into()),
        &|r| r.filters.since_ms = Some(session.last_ms + 1),
    ];
    for edit in filtered {
        assert_eq!(ours(&request("lighthouse", edit)), 0);
    }

    // A new name is searched as soon as the index has it.
    name("海港 harbor");
    assert_eq!(ours(&request("lighthouse", &|_| {})), 0);
    assert_eq!(ours(&request("harbor", &|_| {})), 1);
}

#[test]
fn claude_recaps_are_summary_records() {
    let env = env();
    let hits = env
        .index
        .search(&SearchRequest {
            filters: Filters {
                role: Some("summary".into()),
                ..Filters::default()
            },
            ..SearchRequest::new("regression")
        })
        .unwrap();
    assert_eq!(hits.len(), 1, "{hits:#?}");
    assert_eq!(hits[0].role, "summary");
    assert_eq!(hits[0].title.as_deref(), Some("订单接口 502 排查"));
}

#[test]
fn images_are_listed_with_their_records_and_read_back() {
    use sessift::model::ImageRequest;
    const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let env = env();
    env.index.refresh(&Options::default()).unwrap();
    // A pasted screenshot (Claude), a tool result's image (Pi), a data URL (Grok), images
    // in database rows (Goose, Crush).
    for (source, role) in [
        ("claude", "user"),
        ("pi", "tool_result"),
        ("grok", "tool_result"),
        ("goose", "user"),
        ("crush", "user"),
    ] {
        let mut found = None;
        for session in sessions_of(&env.index, source) {
            let mut req = ReadRequest::new(&session.session_id);
            req.limit = 500;
            let page = env.index.read(&req).unwrap();
            if let Some(record) = page.records.into_iter().find(|r| !r.images.is_empty()) {
                found = Some((session.session_id, record));
                break;
            }
        }
        let (session_id, record) = found.unwrap_or_else(|| panic!("{source}: no image"));
        assert_eq!(record.role, role, "{source}");
        assert_eq!(record.images.len(), 1, "{source}");
        assert_eq!(record.images[0].media_type, "image/png", "{source}");
        assert!(record.images[0].bytes > 0, "{source}");
        assert!(
            !record.text.contains(PNG_1X1),
            "{source}: data stays out of the text"
        );
        let image = env
            .index
            .image(&ImageRequest {
                record_id: record.record_id.clone(),
                session_id: Some(session_id.clone()),
                index: 0,
            })
            .unwrap();
        if source != "pi" {
            assert_eq!(image.data, PNG_1X1, "{source}");
        }
        assert!(image.data.starts_with("iVBORw0KGgo"), "{source}");
        assert_eq!(image.media_type, "image/png");
        // A second image that is not there, and a record of another session.
        let missing = ImageRequest {
            record_id: record.record_id.clone(),
            session_id: Some(session_id),
            index: 1,
        };
        assert!(env.index.image(&missing).is_err(), "{source}");
        let elsewhere = ImageRequest {
            session_id: Some("another-session".into()),
            index: 0,
            ..missing
        };
        assert!(env.index.image(&elsewhere).is_err(), "{source}");
    }
}

const COPILOT_MAIN: &str = "3c9e1f20-5a4b-4c8d-9e0f-1a2b3c4d5e01";

#[test]
fn copilot_sessions_take_names_from_their_workspace() {
    let env = env();
    let sessions = sessions_of(&env.index, "copilot");
    assert_eq!(sessions.len(), 3, "{sessions:#?}");
    let main = sessions
        .iter()
        .find(|s| s.session_id == COPILOT_MAIN)
        .unwrap();
    // The name in workspace.yaml, not the first prompt.
    assert_eq!(main.title.as_deref(), Some("发布脚本：先备份再上传"));
    assert_eq!(main.project, "blog");
    assert_eq!(main.kind.as_deref(), Some("main"));
    assert_eq!(main.message_count, Some(4));
    assert_eq!(
        main.resume_cmd.as_deref(),
        Some(format!("cd /Users/alice/work/blog && copilot --resume={COPILOT_MAIN}").as_str())
    );
    let fork = sessions
        .iter()
        .find(|s| s.kind.as_deref() == Some("fork"))
        .unwrap();
    assert_eq!(
        fork.message_count,
        Some(2),
        "the copied history is left out"
    );
    assert!(sessions.iter().any(|s| s.kind.as_deref() == Some("exec")));

    // A new name in workspace.yaml alone: the log is read again, no record is added.
    let dir = env.home.join(".copilot/session-state").join(COPILOT_MAIN);
    let ws = std::fs::read_to_string(dir.join("workspace.yaml"))
        .unwrap()
        .replace("name: 发布脚本：先备份再上传", "name: 发布前先备份");
    std::fs::write(dir.join("workspace.yaml"), ws).unwrap();
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(
        (report.files_parsed, report.records_added),
        (1, 0),
        "{report:?}"
    );
    let renamed = sessions_of(&env.index, "copilot")
        .into_iter()
        .find(|s| s.session_id == COPILOT_MAIN)
        .unwrap();
    assert_eq!(renamed.title.as_deref(), Some("发布前先备份"));

    // A new event: only it is parsed, and the name stays.
    append(
        &dir.join("events.jsonl"),
        r#"{"type":"user.message","data":{"content":"zebrafish 的图片也备份吗","source":"user"},"id":"3c9e1f20-0000-4000-8000-000000000099","timestamp":"2026-03-01T09:05:00.000Z","parentId":"3c9e1f20-0000-4000-8000-000000000018"}"#,
    );
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.records_added, 1, "{report:?}");
    let hits = search(&env.index, "zebrafish");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].source, "copilot");
    assert_eq!(hits[0].title.as_deref(), Some("发布前先备份"));
}

const DROID_MAIN: &str = "9b2d4f60-7c1e-4a3b-8d5f-6e7a8b9c0d01";
const DROID_SUB: &str = "9b2d4f60-7c1e-4a3b-8d5f-6e7a8b9c0d02";

#[test]
fn droid_sessions_follow_their_header() {
    let env = env();
    let sessions = sessions_of(&env.index, "droid");
    assert_eq!(sessions.len(), 4, "{sessions:#?}");
    let main = sessions
        .iter()
        .find(|s| s.session_id == DROID_MAIN)
        .unwrap();
    assert_eq!(main.title.as_deref(), Some("给支付回调加重试"));
    assert_eq!(main.project, "shop-api");
    assert_eq!(main.kind.as_deref(), Some("main"));
    assert_eq!(main.message_count, Some(4));
    assert_eq!(
        main.resume_cmd.as_deref(),
        Some(format!("cd /Users/alice/work/shop-api && droid --resume {DROID_MAIN}").as_str())
    );
    let sub = sessions.iter().find(|s| s.session_id == DROID_SUB).unwrap();
    assert_eq!(sub.kind.as_deref(), Some("subagent"));
    assert_eq!(
        sub.resume_cmd.as_deref(),
        Some(format!("cd /Users/alice/work/shop-api && droid --resume {DROID_MAIN}").as_str())
    );
    let exec = sessions
        .iter()
        .find(|s| s.kind.as_deref() == Some("exec"))
        .unwrap();
    // "New Session" is Droid's placeholder: the first prompt stands in.
    assert_eq!(
        exec.title.as_deref(),
        Some("Summarize the open TODOs in src/")
    );
    let side = sessions
        .iter()
        .find(|s| s.kind.as_deref() == Some("fork"))
        .unwrap();
    assert_eq!(
        side.message_count,
        Some(2),
        "the copied history is left out"
    );

    // A new message: only it is parsed.
    let path = env
        .home
        .join(".factory/sessions/-Users-alice-work-shop-api")
        .join(format!("{DROID_MAIN}.jsonl"));
    append(
        &path,
        r#"{"type":"message","id":"6f1a2b3c-0000-4000-8000-000000000099","timestamp":"2026-03-08T09:10:00.000Z","message":{"role":"user","content":[{"type":"text","text":"zebrafish 订单也要去重吗"}]}}"#,
    );
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.records_added, 1, "{report:?}");
    assert_eq!(search(&env.index, "zebrafish").len(), 1);

    // Droid renames a session by writing a new file with the header changed, and puts the
    // old modification time back.
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    let text = std::fs::read_to_string(&path).unwrap().replacen(
        r#""title":"给支付回调加重试""#,
        r#""title":"支付回调重试与去重","isSessionTitleManuallySet":true"#,
        1,
    );
    let tmp = path.with_extension("jsonl.tmp");
    std::fs::write(&tmp, text).unwrap();
    std::fs::rename(&tmp, &path).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.files_parsed, 1, "{report:?}");
    let renamed = sessions_of(&env.index, "droid")
        .into_iter()
        .find(|s| s.session_id == DROID_MAIN)
        .unwrap();
    assert_eq!(renamed.title.as_deref(), Some("支付回调重试与去重"));
    let hits = search(&env.index, "zebrafish");
    assert_eq!(hits.len(), 1, "no duplicates after the re-parse");
    assert_eq!(hits[0].title.as_deref(), Some("支付回调重试与去重"));
}

const CURSOR_MAIN: &str = "4b8e2f10-6c3d-4a1e-9f20-7d5c3b1a0e01";
const CURSOR_CHILD: &str = "4b8e2f10-6c3d-4a1e-9f20-7d5c3b1a0e02";
const CURSOR_ACP: &str = "4b8e2f10-6c3d-4a1e-9f20-7d5c3b1a0e03";

#[test]
fn cursor_chats_follow_their_store() {
    let env = env();
    let sessions = sessions_of(&env.index, "cursor");
    assert_eq!(sessions.len(), 3, "{sessions:#?}");
    let main = sessions
        .iter()
        .find(|s| s.session_id == CURSOR_MAIN)
        .unwrap();
    assert_eq!(main.title.as_deref(), Some("整理花园传感器的告警阈值"));
    assert_eq!(main.project, "garden");
    assert_eq!(main.cwd.as_deref(), Some("/Users/alice/work/garden"));
    assert_eq!(main.kind.as_deref(), Some("main"));
    assert_eq!(main.message_count, Some(5));
    assert_eq!(
        main.resume_cmd.as_deref(),
        Some(
            format!("cd /Users/alice/work/garden && cursor-agent --resume {CURSOR_MAIN}").as_str()
        )
    );
    let child = sessions
        .iter()
        .find(|s| s.session_id == CURSOR_CHILD)
        .unwrap();
    assert_eq!(child.kind.as_deref(), Some("subagent"));
    assert_eq!(
        child.resume_cmd.as_deref(),
        main.resume_cmd.as_deref(),
        "a subagent reopens its chat"
    );
    let acp = sessions
        .iter()
        .find(|s| s.session_id == CURSOR_ACP)
        .unwrap();
    assert_eq!(acp.title.as_deref(), Some("给 README 加一段安装说明"));
    assert_eq!(acp.resume_cmd, None);

    // A new message and a new name: Cursor writes the blobs and a new root, then points the
    // meta row at it. Only that chat is read again.
    let bucket = "11935ad31c3dac0ccf81b30cfe7b7ca7";
    let db = env
        .home
        .join(format!(".cursor/chats/{bucket}/{CURSOR_MAIN}/store.db"));
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let unhex = |s: &str| {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect::<Vec<u8>>()
    };
    let conn = rusqlite::Connection::open(&db).unwrap();
    let meta_hex: String = conn
        .query_row("SELECT value FROM meta WHERE key = '0'", [], |r| r.get(0))
        .unwrap();
    let mut meta: serde_json::Value = serde_json::from_slice(&unhex(&meta_hex)).unwrap();
    let root_id = meta["latestRootBlobId"].as_str().unwrap().to_string();
    let mut root: Vec<u8> = conn
        .query_row("SELECT data FROM blobs WHERE id = ?1", [&root_id], |r| {
            r.get(0)
        })
        .unwrap();
    let message =
        r#"{"role":"assistant","content":[{"type":"text","text":"zebrafish 传感器也一样处理。"}]}"#;
    let message_id = [0xab_u8; 32];
    // Field 1 (a message), length 32.
    root.extend_from_slice(&[0x0a, 32]);
    root.extend_from_slice(&message_id);
    let new_root = [0xcd_u8; 32];
    conn.execute(
        "INSERT INTO blobs VALUES (?1, ?2), (?3, ?4)",
        rusqlite::params![hex(&message_id), message.as_bytes(), hex(&new_root), root],
    )
    .unwrap();
    meta["latestRootBlobId"] = hex(&new_root).into();
    meta["name"] = "花园告警阈值".into();
    conn.execute(
        "UPDATE meta SET value = ?1 WHERE key = '0'",
        [hex(meta.to_string().as_bytes())],
    )
    .unwrap();
    drop(conn);
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.files_parsed, 1, "{report:?}");
    let hits = search(&env.index, "zebrafish");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].source, "cursor");
    assert_eq!(hits[0].role, "assistant");
    assert_eq!(hits[0].title.as_deref(), Some("花园告警阈值"));
    let page = env.index.read(&ReadRequest::new(CURSOR_MAIN)).unwrap();
    assert_eq!(page.total, Some(10));
    assert_eq!(
        page.records.last().unwrap().text,
        "zebrafish 传感器也一样处理。"
    );
}

const KIMI_MAIN: &str = "session_3f2a9c1e-5b7d-4e8f-9a0b-1c2d3e4f5a01";
const KIMI_FORK: &str = "session_3f2a9c1e-5b7d-4e8f-9a0b-1c2d3e4f5a02";

#[test]
fn kimi_sessions_follow_their_logs_and_state() {
    let env = env();
    let sessions = sessions_of(&env.index, "kimi");
    assert_eq!(sessions.len(), 3, "{sessions:#?}");
    let main = sessions.iter().find(|s| s.session_id == KIMI_MAIN).unwrap();
    assert_eq!(main.title.as_deref(), Some("迁移前先给订单表加索引"));
    assert_eq!(main.project, "shop-api");
    assert_eq!(main.cwd.as_deref(), Some("/Users/alice/work/shop-api"));
    assert_eq!(main.kind.as_deref(), Some("main"));
    assert_eq!(main.message_count, Some(5));
    let resume = format!("cd /Users/alice/work/shop-api && kimi --resume {KIMI_MAIN}");
    assert_eq!(main.resume_cmd.as_deref(), Some(resume.as_str()));
    let child = sessions
        .iter()
        .find(|s| s.session_id == format!("{KIMI_MAIN}/agent-0"))
        .unwrap();
    assert_eq!(child.kind.as_deref(), Some("subagent"));
    assert_eq!(child.title.as_deref(), Some("确认 0042 有对应的 down 脚本"));
    assert_eq!(child.resume_cmd.as_deref(), Some(resume.as_str()));
    let fork = sessions.iter().find(|s| s.session_id == KIMI_FORK).unwrap();
    assert_eq!(fork.kind.as_deref(), Some("fork"));
    assert_eq!(fork.message_count, Some(2), "the copied history is skipped");

    // A rename in state.json alone: both logs of the session are looked at, no line parsed.
    let dir = env
        .home
        .join(".kimi-code/sessions/wd_shop-api_5c1e0a2b7d94")
        .join(KIMI_MAIN);
    let state = std::fs::read_to_string(dir.join("state.json"))
        .unwrap()
        .replace("\"迁移前先给订单表加索引\"", "\"订单索引上线\"")
        .replace("\"titleKind\": \"generated\"", "\"titleKind\": \"custom\"");
    std::fs::write(dir.join("state.json"), state).unwrap();
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(
        (report.files_parsed, report.records_added),
        (2, 0),
        "{report:?}"
    );
    let renamed = sessions_of(&env.index, "kimi")
        .into_iter()
        .find(|s| s.session_id == KIMI_MAIN)
        .unwrap();
    assert_eq!(renamed.title.as_deref(), Some("订单索引上线"));

    // A new prompt: only it is parsed.
    append(
        &dir.join("agents/main/wire.jsonl"),
        r#"{"type":"context.append_message","agentId":"main","message":{"role":"user","content":[{"type":"text","text":"zebrafish 表也要加索引吗"}],"toolCalls":[],"origin":{"kind":"user"}},"time":1772356000000}"#,
    );
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(
        (report.files_parsed, report.records_added),
        (1, 1),
        "{report:?}"
    );
    let hits = search(&env.index, "zebrafish");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].source, "kimi");
    assert_eq!(hits[0].role, "user");
    assert_eq!(hits[0].title.as_deref(), Some("订单索引上线"));
}

const GOOSE_MAIN: &str = "20260305_1";

#[test]
fn goose_sessions_follow_the_database() {
    let env = env();
    let sessions = sessions_of(&env.index, "goose");
    // Goose's hidden internal session is not indexed.
    assert_eq!(sessions.len(), 4, "{sessions:#?}");
    let main = sessions
        .iter()
        .find(|s| s.session_id == GOOSE_MAIN)
        .unwrap();
    assert_eq!(main.title.as_deref(), Some("灌溉控制器固件升级后阀门不关"));
    assert_eq!(main.kind.as_deref(), Some("main"));
    assert_eq!(main.cwd.as_deref(), Some("/Users/alice/work/garden"));
    assert_eq!(main.project, "garden");
    assert_eq!(main.message_count, Some(5));
    assert_eq!(
        main.resume_cmd.as_deref(),
        Some("cd /Users/alice/work/garden && goose session -r --session-id 20260305_1")
    );
    let kind_of = |id: &str| {
        let s = sessions.iter().find(|s| s.session_id == id).unwrap();
        (s.kind.as_deref(), s.resume_cmd.as_deref())
    };
    assert_eq!(
        kind_of("20260305_2"),
        (Some("subagent"), main.resume_cmd.as_deref())
    );
    assert_eq!(kind_of("20260306_1").0, Some("exec"));
    // By default only conversations: no subagent, no scheduled run.
    let listed: Vec<_> = env
        .index
        .sessions(&SessionsRequest {
            filters: Filters {
                source: Some("goose".into()),
                ..Filters::default()
            },
            ..SessionsRequest::default()
        })
        .unwrap()
        .into_iter()
        .map(|s| s.session_id)
        .collect();
    assert_eq!(listed, ["20260308_1", GOOSE_MAIN]);

    // A message committed while Goose still has the database open (it sits in the WAL) is
    // found after the next refresh; only its session is read again.
    let db = env.home.join(".local/share/goose/sessions/sessions.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "INSERT INTO messages (message_id, session_id, role, content_json, created_timestamp,
                               metadata_json)
         VALUES ('msg_a10', ?1, 'user', '[{\"type\":\"text\",\"text\":\"zebrafish 也要浇水吗\"}]',
                 1772697900, '{\"userVisible\":true,\"agentVisible\":true}')",
        [GOOSE_MAIN],
    )
    .unwrap();
    assert!(
        env.home
            .join(".local/share/goose/sessions/sessions.db-wal")
            .exists()
    );
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.files_parsed, 1, "{report:?}");
    assert_eq!(report.records_added as usize, {
        let page = env.index.read(&ReadRequest::new(GOOSE_MAIN)).unwrap();
        page.total.unwrap() as usize
    });
    let hits = search(&env.index, "zebrafish");
    assert_eq!(hits.len(), 1, "{hits:#?}");
    assert_eq!(hits[0].source, "goose");
    assert_eq!(hits[0].role, "user");
    drop(conn);
}

const CRUSH_MAIN: &str = "9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01";

#[test]
fn crush_sessions_follow_their_project_database() {
    let env = env();
    let sessions = sessions_of(&env.index, "crush");
    // The title-generation session of older versions is not indexed.
    assert_eq!(sessions.len(), 2, "{sessions:#?}");
    let garden = env.home.join("work/garden").to_string_lossy().into_owned();
    let main = sessions
        .iter()
        .find(|s| s.session_id == CRUSH_MAIN)
        .unwrap();
    assert_eq!(main.title.as_deref(), Some("修复传感器数据导出的时间列"));
    assert_eq!(main.kind.as_deref(), Some("main"));
    assert_eq!(main.cwd.as_deref(), Some(garden.as_str()));
    assert_eq!(main.project, "garden");
    assert_eq!(main.message_count, Some(6));
    let resume = format!(
        "cd {} && crush -s {CRUSH_MAIN}",
        sessift::index::source::sh_quote(&garden)
    );
    assert_eq!(main.resume_cmd.as_deref(), Some(resume.as_str()));
    let child = sessions
        .iter()
        .find(|s| s.session_id != CRUSH_MAIN)
        .unwrap();
    assert_eq!(child.kind.as_deref(), Some("subagent"));
    assert_eq!(
        child.title.as_deref(),
        Some("找出所有调用 export.py 的地方")
    );
    assert_eq!(child.resume_cmd.as_deref(), Some(resume.as_str()));

    // A new message is found after the next refresh; only its session is read again.
    let db = env.home.join("work/garden/.crush/crush.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "INSERT INTO messages (id, session_id, role, parts, created_at, updated_at)
         VALUES ('c0ffee00-0000-4000-8000-000000000012', ?1, 'user',
                 '[{\"type\":\"text\",\"data\":{\"text\":\"zebrafish 的数据也导出吗\"}}]',
                 1773043500, 1773043500)",
        [CRUSH_MAIN],
    )
    .unwrap();
    drop(conn);
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.files_parsed, 1, "{report:?}");
    assert_eq!(report.records_added as usize, {
        let page = env.index.read(&ReadRequest::new(CRUSH_MAIN)).unwrap();
        page.total.unwrap() as usize
    });
    let hits = search(&env.index, "zebrafish");
    assert_eq!(hits.len(), 1, "{hits:#?}");
    assert_eq!(hits[0].source, "crush");
    assert_eq!(hits[0].project, "garden");
}

const KILO_MAIN: &str = "ses_7c3a1e0f9ffeKiLoMaInSeSs01";
const KILO_CHILD: &str = "ses_7c3a1e0f9ffeKiLoChIlDsS02";

#[test]
fn kilo_sessions_are_read_like_opencode() {
    let env = env();
    let sessions = sessions_of(&env.index, "kilo");
    assert_eq!(sessions.len(), 2, "{sessions:#?}");
    let main = sessions.iter().find(|s| s.session_id == KILO_MAIN).unwrap();
    assert_eq!(main.title.as_deref(), Some("菜谱导入去重"));
    assert_eq!(main.project, "recipes");
    assert_eq!(main.kind.as_deref(), Some("main"));
    assert_eq!(main.message_count, Some(4));
    assert_eq!(
        main.resume_cmd.as_deref(),
        Some(format!("cd /Users/alice/work/recipes && kilo --session {KILO_MAIN}").as_str())
    );
    let child = sessions
        .iter()
        .find(|s| s.session_id == KILO_CHILD)
        .unwrap();
    assert_eq!(child.kind.as_deref(), Some("subagent"));
    // Kilo's placeholder title gives way to the task.
    assert_eq!(
        child.title.as_deref(),
        Some("列出 recipes.db 里标题重复的菜谱")
    );

    // A new message: its session is read again, whole.
    let conn = rusqlite::Connection::open(env.home.join(".local/share/kilo/kilo.db")).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO message (id, session_id, time_created, time_updated, data) VALUES
           ('msg_8d01000000ffKiLoFfAbCdEf', '{KILO_MAIN}', 1772960900000, 1772960900000,
            '{{\"role\":\"user\",\"time\":{{\"created\":1772960900000}}}}');
         INSERT INTO part (id, message_id, session_id, time_created, time_updated, data) VALUES
           ('prt_8d01000000ffKiLoPtFfXyZa', 'msg_8d01000000ffKiLoFfAbCdEf', '{KILO_MAIN}',
            1772960900000, 1772960900000, '{{\"type\":\"text\",\"text\":\"zebrafish 的菜谱也去重吗\"}}');
         UPDATE session SET time_updated = 1772960900000 WHERE id = '{KILO_MAIN}';"
    ))
    .unwrap();
    drop(conn);
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(
        (report.files_parsed, report.records_added),
        (1, 9),
        "{report:?}"
    );
    let hits = search(&env.index, "zebrafish");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].source, "kilo");
    assert_eq!(hits[0].title.as_deref(), Some("菜谱导入去重"));
    let kilo =
        |hits: Vec<sessift::model::SearchHit>| hits.iter().filter(|h| h.source == "kilo").count();
    assert_eq!(
        kilo(search(&env.index, "回滚")),
        1,
        "the old records are replaced"
    );
}

const CLINE_MAIN: &str = "1772442000000_q7xk2";
const CLINE_MOVED: &str = "1768032000000";
const CLINE_TASK: &str = "1771601400000";

#[test]
fn cline_sessions_from_the_store_and_task_folders() {
    let env = env();
    let sessions = sessions_of(&env.index, "cline");
    // A session, its subagent, a task folder, and a task folder moved into the store, which
    // is listed once.
    assert_eq!(sessions.len(), 4, "{sessions:#?}");
    let main = sessions
        .iter()
        .find(|s| s.session_id == CLINE_MAIN)
        .unwrap();
    assert_eq!(main.title.as_deref(), Some("支付库迁移前的检查"));
    assert_eq!(main.kind.as_deref(), Some("main"));
    assert_eq!(main.cwd.as_deref(), Some("/Users/alice/work/payments"));
    assert_eq!(main.project, "payments");
    assert_eq!(main.message_count, Some(5));
    assert_eq!(main.started_ms, Some(1_772_442_000_000));
    assert_eq!(
        main.resume_cmd.as_deref(),
        Some(format!("cd /Users/alice/work/payments && cline --id {CLINE_MAIN}").as_str())
    );
    let child = sessions
        .iter()
        .find(|s| s.session_id == format!("{CLINE_MAIN}__agent-3fk2"))
        .unwrap();
    assert_eq!(child.kind.as_deref(), Some("subagent"));
    assert_eq!(
        child.title.as_deref(),
        Some("检查 0007 的回退脚本能否在预发执行")
    );
    assert_eq!(child.cwd, main.cwd, "from the root session's manifest");
    assert_eq!(
        child.resume_cmd, main.resume_cmd,
        "resumes the root session"
    );
    let task = sessions
        .iter()
        .find(|s| s.session_id == CLINE_TASK)
        .unwrap();
    assert_eq!(task.title.as_deref(), Some("给发票导出加上 CSV 格式"));
    assert_eq!(task.kind.as_deref(), Some("main"));
    assert_eq!(task.cwd.as_deref(), Some("/Users/alice/work/invoices"));
    assert_eq!(task.resume_cmd, None, "task folders cannot be resumed");
    let moved = sessions
        .iter()
        .find(|s| s.session_id == CLINE_MOVED)
        .unwrap();
    assert!(moved.source_path.ends_with(".messages.json"), "{moved:?}");
    assert_eq!(moved.title.as_deref(), Some("整理日志格式"));
    assert_eq!(moved.message_count, Some(4));

    // What the user typed, without wrappers, and feedback sent inside a tool result.
    let hits = search(&env.index, "表头用中文");
    assert!(
        hits.iter()
            .any(|h| h.session_id == CLINE_TASK && h.role == "user"),
        "{hits:#?}"
    );
    let mut req = ReadRequest::new(CLINE_MAIN);
    req.limit = 50;
    let page = env.index.read(&req).unwrap();
    assert_eq!(
        page.records[0].text,
        "明天要迁移支付库，先帮我看看迁移脚本有没有回退步骤"
    );
    let pasted = page.records.iter().find(|r| !r.images.is_empty()).unwrap();
    assert_eq!(pasted.role, "user");
    assert_eq!(pasted.images[0].media_type, "image/png");

    // Cline rewrites the messages file whole; a shorter one with a new message is picked up.
    let path = env.home.join(format!(
        ".cline/data/sessions/{CLINE_MAIN}/{CLINE_MAIN}.messages.json"
    ));
    let mut file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let messages = file["messages"].as_array_mut().unwrap();
    messages.truncate(2);
    messages.push(serde_json::json!({"id": "msg_c9", "role": "user", "ts": 1772442300000i64,
        "content": [{"type": "text", "text": "<user_input mode=\"act\">zebrafish 那张表也要迁移</user_input>"}]}));
    std::fs::write(&path, serde_json::to_string_pretty(&file).unwrap()).unwrap();
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.files_parsed, 1, "{report:?}");
    assert_eq!(search(&env.index, "zebrafish").len(), 1);
    assert!(
        search(&env.index, "连接池耗尽").is_empty(),
        "the removed messages are gone"
    );
    let main = sessions_of(&env.index, "cline")
        .into_iter()
        .find(|s| s.session_id == CLINE_MAIN)
        .unwrap();
    assert_eq!(main.message_count, Some(3));

    // A rename touches only the manifest. The subagent, whose directory comes from it, is
    // read again too.
    let manifest = path.with_file_name(format!("{CLINE_MAIN}.json"));
    let renamed = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace("支付库迁移前的检查", "支付库迁移演练");
    std::fs::write(&manifest, renamed).unwrap();
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.files_parsed, 2, "{report:?}");
    let main = sessions_of(&env.index, "cline")
        .into_iter()
        .find(|s| s.session_id == CLINE_MAIN)
        .unwrap();
    assert_eq!(main.title.as_deref(), Some("支付库迁移演练"));
}

const ROO_MAIN: &str = "3f2a9c1e-7b4d-4e8a-9c0f-1a2b3c4d5e01";
const ROO_CHILD: &str = "7c1d2e3f-0a1b-4c2d-8e3f-1a2b3c4d5e02";

#[test]
fn roo_tasks_take_titles_and_directories_from_their_history_items() {
    let env = env();
    let sessions = sessions_of(&env.index, "roo");
    assert_eq!(sessions.len(), 2, "{sessions:#?}");
    let main = sessions.iter().find(|s| s.session_id == ROO_MAIN).unwrap();
    assert_eq!(
        main.title.as_deref(),
        Some("订单服务要升级到 Node 22，帮我评估风险")
    );
    assert_eq!(main.kind.as_deref(), Some("main"));
    assert_eq!(main.cwd.as_deref(), Some("/Users/alice/work/orders"));
    assert_eq!(main.project, "orders");
    assert_eq!(main.message_count, Some(3));
    assert_eq!(main.last_ms, 1_772_546_700_000);
    assert_eq!(main.resume_cmd, None, "Roo Code runs only in the editor");
    let child = sessions.iter().find(|s| s.session_id == ROO_CHILD).unwrap();
    assert_eq!(child.kind.as_deref(), Some("subagent"));
    assert_eq!(child.title.as_deref(), Some("把 CI 的 Node 版本改成 22"));
    // Subtasks are left out of the default list.
    let all = env.index.sessions(&SessionsRequest::default()).unwrap();
    assert!(all.iter().any(|s| s.session_id == ROO_MAIN));
    assert!(!all.iter().any(|s| s.session_id == ROO_CHILD));

    // Approval feedback inside a tool result is the user's.
    let hits = search(&env.index, "先别合并");
    assert_eq!(hits.len(), 1, "{hits:#?}");
    assert_eq!(hits[0].role, "user");

    // Roo rewrites the whole file (to a new inode); a shorter one is picked up.
    let dir = env.home.join(format!(
        "Library/Application Support/Code/User/globalStorage/rooveterinaryinc.roo-cline/tasks/{ROO_MAIN}"
    ));
    let path = dir.join("api_conversation_history.json");
    let mut messages: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let list = messages.as_array_mut().unwrap();
    list.truncate(3);
    list.push(
        serde_json::json!({"role": "user", "ts": 1772546800000i64, "content": [
        {"type": "text", "text": "<user_message>\nzebrafish 服务也一起升级\n</user_message>"}]}),
    );
    let tmp = dir.join("api_conversation_history.json.tmp");
    std::fs::write(&tmp, serde_json::to_string(&messages).unwrap()).unwrap();
    std::fs::rename(&tmp, &path).unwrap();
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.files_parsed, 1, "{report:?}");
    assert_eq!(search(&env.index, "zebrafish").len(), 1);
    assert!(search(&env.index, "先别合并").is_empty());

    // The history item alone: a new title is picked up.
    let item = std::fs::read_to_string(dir.join("history_item.json"))
        .unwrap()
        .replace("订单服务要升级到 Node 22，帮我评估风险", "Node 22 升级评估");
    std::fs::write(dir.join("history_item.json"), item).unwrap();
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.files_parsed, 1, "{report:?}");
    let main = sessions_of(&env.index, "roo")
        .into_iter()
        .find(|s| s.session_id == ROO_MAIN)
        .unwrap();
    assert_eq!(main.title.as_deref(), Some("Node 22 升级评估"));
    assert_eq!(main.message_count, Some(3));
}

const DSH_MAIN: &str = "session-6d2f9a10-3b4c-4e5f-8a9b-0c1d2e3f4a01";
const DSH_SIDE: &str = "session-6d2f9a10-3b4c-4e5f-8a9b-0c1d2e3f4a02";

#[test]
fn dsh_sessions_from_zstd_frames_and_plain_logs() {
    let env = env();
    let sessions = sessions_of(&env.index, "dsh");
    assert_eq!(sessions.len(), 5, "{sessions:#?}");
    let main = sessions.iter().find(|s| s.session_id == DSH_MAIN).unwrap();
    assert_eq!(main.title.as_deref(), Some("orders 索引迁移上线检查"));
    assert_eq!(main.project, "shop-api");
    assert_eq!(main.kind.as_deref(), Some("main"));
    assert_eq!(
        main.message_count,
        Some(7),
        "3 user and 4 assistant messages"
    );
    assert_eq!(
        main.resume_cmd, None,
        "nothing reopens a session from a shell"
    );
    let side = sessions.iter().find(|s| s.session_id == DSH_SIDE).unwrap();
    assert_eq!(side.kind.as_deref(), Some("fork"));
    assert_eq!(side.message_count, Some(2), "the copied history is skipped");
    assert!(
        sessions
            .iter()
            .any(|s| s.kind.as_deref() == Some("subagent"))
    );
    let dsh_hits = |query: &str| {
        search(&env.index, query)
            .into_iter()
            .filter(|h| h.source == "dsh")
            .count()
    };
    assert_eq!(dsh_hits("回滚还来得及"), 1, "no copy from the side chat");
    assert_eq!(
        dsh_hits("旧版本的日志"),
        0,
        "older generations are not read"
    );
    assert_eq!(dsh_hits("正在删除的会话"), 0, "nor sessions being deleted");

    // A session another one relayed its task to (a ticket) is an agent's, under that one.
    let ticket = sessions
        .iter()
        .find(|s| s.session_id == "ticket-k7m2p9q4x")
        .unwrap();
    assert_eq!(ticket.kind.as_deref(), Some("subagent"));
    assert_eq!(ticket.title.as_deref(), Some("慢查询日志核对"));
    assert_eq!(ticket.message_count, Some(4), "both relayed messages count");
    assert_eq!(dsh_hits("超过 200ms 的列出来"), 1, "its task is kept");
    assert_eq!(dsh_hits("批量对账"), 1);
    assert_eq!(dsh_hits("Bot message from"), 0, "who sent it is left out");
    let page = env
        .index
        .read(&ReadRequest::new("ticket-k7m2p9q4x"))
        .unwrap();
    assert_eq!(page.records[0].role, "user");
    assert!(page.records[0].text.starts_with("核对 orders 表"));
    // A scheduled prompt reads as the person's.
    let scheduled = sessions
        .iter()
        .find(|s| s.session_id.ends_with("4a05"))
        .unwrap();
    assert_eq!(scheduled.kind.as_deref(), Some("main"));
    assert_eq!(scheduled.message_count, Some(2));
    assert_eq!(
        scheduled.title.as_deref(),
        Some("汇总昨天 orders 服务的报错，按接口分组")
    );

    // One more frame: the log is read again (a compressed log is never continued).
    let log = env
        .home
        .join(".dsh/sessions/--Users-alice-work-shop-api--")
        .join(DSH_MAIN)
        .join("session.v4.jsonl.zstd");
    let row = r#"{"type":"user/message","seq":99,"time":1772442200000,"data":{"id":"m99","role":"user","content":[{"type":"text","text":"zebrafish 表也要加索引吗"}],"source":{"kind":"user"}},"surfaceOp":"append"}"#;
    let mut bytes = std::fs::read(&log).unwrap();
    bytes.extend(zstd::encode_all(format!("{row}\n").as_bytes(), 3).unwrap());
    std::fs::write(&log, bytes).unwrap();
    let report = env.index.refresh(&Options::default()).unwrap().unwrap();
    assert_eq!(report.files_parsed, 1, "{report:?}");
    let hits = search(&env.index, "zebrafish");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].source, "dsh");
    assert_eq!(hits[0].title.as_deref(), Some("orders 索引迁移上线检查"));
    assert_eq!(
        dsh_hits("回滚还来得及"),
        1,
        "no duplicates after reading again"
    );
}

#[test]
fn source_counts_match_the_session_lists() {
    use sessift::model::SourcesRequest;
    let env = env();
    let counts = |filters: Filters| -> Vec<(String, u32)> {
        env.index
            .sources(&SourcesRequest { filters })
            .unwrap()
            .into_iter()
            .map(|c| (c.source, c.sessions))
            .collect()
    };
    let listed = |source: &str, kind: Option<&str>| {
        env.index
            .sessions(&SessionsRequest {
                limit: 200,
                filters: Filters {
                    source: Some(source.into()),
                    kind: kind.map(Into::into),
                    ..Filters::default()
                },
                ..SessionsRequest::default()
            })
            .unwrap()
            .len() as u32
    };
    // Conversations by default, as the session list; a source filter is ignored.
    let conversations = counts(Filters {
        source: Some("claude".into()),
        ..Filters::default()
    });
    assert!(conversations.len() > 10, "{conversations:?}");
    for (source, n) in &conversations {
        assert_eq!(*n, listed(source, None), "{source}");
    }
    let dsh = |c: &[(String, u32)]| c.iter().find(|(s, _)| s == "dsh").map(|(_, n)| *n);
    assert_eq!(
        dsh(&conversations),
        Some(3),
        "the main session, the side chat and the scheduled one"
    );
    let all = counts(Filters {
        kind: Some("all".into()),
        ..Filters::default()
    });
    assert_eq!(dsh(&all), Some(5), "and the subagent and the ticket");
    for (source, n) in &all {
        assert_eq!(*n, listed(source, Some("all")), "{source}");
    }
    // A time range leaves out the sources with nothing in it.
    let none = counts(Filters {
        since_ms: Some(i64::MAX / 2),
        ..Filters::default()
    });
    assert!(none.is_empty(), "{none:?}");
}
