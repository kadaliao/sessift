//! Roo Code, a fork of Cline. Each task is a folder in the extension's globalStorage,
//! `tasks/<id>/`: the conversation `api_conversation_history.json` (an array of Anthropic
//! messages; very old tasks have `claude_messages.json` instead) and `history_item.json`
//! with the title, directory and parent task. Parsing is shared with Cline's task folders.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::Value;

use super::cline::{self, Doc, HISTORY_FILE, TaskFlavor};
use super::{FileParse, Item, Meta, str_at, time_ms};

pub const SOURCE: &str = "roo";
/// Bump to re-parse every Roo Code file.
pub const VERSION: u32 = 1;

/// The conversation's name before `api_conversation_history.json`.
const OLD_HISTORY_FILE: &str = "claude_messages.json";

/// The extension's globalStorage in each VS Code-family editor.
pub fn default_roots(home: &Path) -> Vec<PathBuf> {
    cline::editor_storage(home, "rooveterinaryinc.roo-cline")
}

/// `<root>/tasks/<id>/api_conversation_history.json`, else `claude_messages.json`.
pub fn discover(root: &Path, out: &mut Vec<PathBuf>) {
    cline::discover_task_files(root, &[HISTORY_FILE, OLD_HISTORY_FILE], out);
}

/// The task's `history_item.json`, which Roo rewrites as the task goes on (its title,
/// directory and status), often without touching the conversation.
pub fn history_item_path(path: &Path) -> PathBuf {
    path.with_file_name("history_item.json")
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
    let item = cline::read_json(&history_item_path(path)).unwrap_or(Value::Null);
    let text = |key: &str| str_at(&item, &[key]).filter(|v| !v.trim().is_empty());
    let mut meta = Meta::default();
    if let Some(task) = text("task") {
        meta.set_title(task);
    }
    meta.cwd = text("workspace").map(str::to_string);
    // Subtasks (`new_task`) name the task that started them.
    meta.parent = text("parentTaskId").map(str::to_string);
    meta.kind = Some(
        if meta.parent.is_some() {
            "subagent"
        } else {
            "main"
        }
        .into(),
    );
    if let Some(mode) = text("mode") {
        meta.extra.insert("mode".into(), mode.into());
    }
    let mut doc = cline::task_doc(path, TaskFlavor::Roo, meta)?;
    // The last activity.
    if let Some(ts) = time_ms(item.get("ts")) {
        doc.meta.saw_time(ts);
    }
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::source::Role;
    use crate::index::source::cline::tests::{PNG, check_read_back, write};

    const TASK: &str = "0b6f3c2e-5d1a-4c8e-9f00-7a1b2c3d4e5f";

    fn task(dir: &Path) -> PathBuf {
        let folder = dir.join("tasks").join(TASK);
        write(
            &folder.join("history_item.json"),
            &serde_json::json!({"id": TASK, "number": 1, "ts": 1781000009000i64,
                "task": "给订单列表加分页", "tokensIn": 10, "tokensOut": 20, "totalCost": 0.01,
                "workspace": "/Users/alice/work/orders", "mode": "code", "status": "completed"}),
        );
        let path = folder.join(HISTORY_FILE);
        write(
            &path,
            &serde_json::json!([
                {"role": "user", "ts": 1781000001000i64, "content": [
                    {"type": "text", "text": "<user_message>\n给订单列表加分页\n</user_message>"},
                    {"type": "text", "text": "<environment_details>\n# Current Workspace Directory (/Users/alice/work/orders) Files\nsrc/\n</environment_details>"}
                ]},
                {"type": "reasoning", "summary": [], "encrypted_content": "xyz", "ts": 1781000001500i64},
                {"role": "assistant", "ts": 1781000002000i64, "content": [
                    {"type": "reasoning", "text": "想一想"},
                    {"type": "text", "text": "先看列表组件。"},
                    {"type": "tool_use", "id": "call_1", "name": "execute_command", "input": {"command": "rg -n Pagination src"}}
                ]},
                {"role": "user", "ts": 1781000003000i64, "content": [
                    {"type": "tool_result", "tool_use_id": "call_1", "content": [
                        {"type": "text", "text": "{\"status\":\"approved\",\"feedback\":\"只改 src/list\"}\n\nsrc/list/Table.tsx:3"},
                        {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": PNG}}
                    ]},
                    {"type": "text", "text": "<environment_details>\n# VSCode Visible Files\n</environment_details>"}
                ], "condenseParent": "c-1"},
                {"role": "user", "ts": 1781000004000i64, "isSummary": true, "condenseId": "c-1", "content": [
                    {"type": "text", "text": "## Conversation Summary\n用户要分页，只改 src/list。"},
                    {"type": "text", "text": "<system-reminder>\nactive workflows\n</system-reminder>"}
                ]},
                {"role": "assistant", "ts": 1781000005000i64, "isTruncationMarker": true, "content": "[Sliding window truncation: 2 messages hidden]"},
                {"role": "assistant", "ts": 1781000006000i64, "content": [
                    {"type": "tool_use", "id": "call_2", "name": "attempt_completion", "input": {"result": "分页做好了。"}}
                ]},
                {"role": "user", "ts": 1781000007000i64, "content": [
                    {"type": "tool_result", "tool_use_id": "call_2", "content": "<user_message>\n每页改成 50 条\n</user_message>"}
                ]}
            ]),
        );
        path
    }

    #[test]
    fn tasks_with_history_items() {
        let dir = tempfile::tempdir().unwrap();
        let path = task(dir.path());
        let parsed = parse(&path).unwrap();
        check_read_back(&parsed, |spans| read_items(&path, spans).unwrap());
        let s = &parsed.sessions[0];
        assert_eq!(s.meta.session_id.as_deref(), Some(TASK));
        assert_eq!(s.meta.title.as_deref(), Some("给订单列表加分页"));
        assert_eq!(s.meta.cwd.as_deref(), Some("/Users/alice/work/orders"));
        assert_eq!(s.meta.kind.as_deref(), Some("main"));
        assert_eq!(s.meta.extra["mode"], "code");
        assert_eq!(s.meta.started_ms, Some(1_781_000_001_000));
        assert_eq!(s.meta.last_ms, Some(1_781_000_009_000));
        let texts: Vec<_> = s
            .records
            .iter()
            .map(|r| (r.role, r.text.as_str()))
            .collect();
        assert_eq!(
            texts,
            [
                (Role::User, "给订单列表加分页"),
                (Role::Assistant, "先看列表组件。"),
                (Role::ToolUse, "rg -n Pagination src"),
                (Role::ToolResult, "src/list/Table.tsx:3\n[image]"),
                (Role::User, "只改 src/list"),
                (Role::Summary, "用户要分页，只改 src/list。"),
                (Role::ToolUse, "分页做好了。"),
                (Role::User, "每页改成 50 条"),
            ]
        );
        assert_eq!(s.records[3].tool.as_deref(), Some("execute_command"));
        // The image in the result goes with the feedback typed alongside it.
        let rec = &s.records[4];
        let (media_type, _) = read_image(&path, (rec.pos, rec.len, rec.part), 0)
            .unwrap()
            .unwrap();
        assert_eq!(media_type, "image/png");
    }

    #[test]
    fn subtasks_old_names_and_rewrites() {
        let dir = tempfile::tempdir().unwrap();
        let path = task(dir.path());
        let before = parse(&path).unwrap();
        let spans: Vec<_> = before.sessions[0]
            .records
            .iter()
            .map(|r| (r.pos, r.len, r.part))
            .collect();
        // Rewritten shorter (a checkpoint restore cuts the conversation).
        let mut messages = cline::read_json(&path).unwrap();
        messages.as_array_mut().unwrap().truncate(3);
        write(&path, &messages);
        let after = parse(&path).unwrap();
        check_read_back(&after, |spans| read_items(&path, spans).unwrap());
        assert_eq!(after.sessions[0].records.len(), 3);
        let items = read_items(&path, &spans).unwrap();
        assert_eq!(items[2].as_ref().unwrap().text, "rg -n Pagination src");
        assert!(items[3..].iter().all(Option::is_none));

        // A subtask with only the old file name and no directory in its history item.
        let child = dir
            .path()
            .join("tasks/5e6f7a8b-0000-4000-8000-000000000001");
        write(
            &child.join("history_item.json"),
            &serde_json::json!({"id": "5e6f7a8b-0000-4000-8000-000000000001", "task": "写分页的单元测试",
                "parentTaskId": TASK, "rootTaskId": TASK, "ts": 1781000008000i64}),
        );
        write(
            &child.join(OLD_HISTORY_FILE),
            &serde_json::json!([
                {"role": "user", "content": [{"type": "text", "text": "<task>\n写分页的单元测试\n</task>\n\n<environment_details>\n# Current Workspace Directory (/Users/alice/work/orders) Files\n</environment_details>"}]}
            ]),
        );
        let mut found = Vec::new();
        discover(dir.path(), &mut found);
        found.sort();
        assert_eq!(found.len(), 2);
        assert!(found.iter().any(|p| p.ends_with(OLD_HISTORY_FILE)));
        let parsed = parse(&child.join(OLD_HISTORY_FILE)).unwrap();
        let meta = &parsed.sessions[0].meta;
        assert_eq!(meta.kind.as_deref(), Some("subagent"));
        assert_eq!(meta.parent.as_deref(), Some(TASK));
        assert_eq!(meta.cwd.as_deref(), Some("/Users/alice/work/orders"));
        assert_eq!(parsed.sessions[0].records[0].text, "写分页的单元测试");
    }
}
