-- SYNTHETIC Crush project database (tables sessions and messages with their triggers, as
-- charmbracelet/crush's migrations leave them; the other tables are left out). Invented
-- content only.
PRAGMA journal_mode = WAL;

CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    parent_session_id TEXT,
    title TEXT NOT NULL,
    message_count INTEGER NOT NULL DEFAULT 0 CHECK (message_count >= 0),
    prompt_tokens  INTEGER NOT NULL DEFAULT 0 CHECK (prompt_tokens >= 0),
    completion_tokens  INTEGER NOT NULL DEFAULT 0 CHECK (completion_tokens>= 0),
    cost REAL NOT NULL DEFAULT 0.0 CHECK (cost >= 0.0),
    updated_at INTEGER NOT NULL,  -- Unix timestamp in seconds
    created_at INTEGER NOT NULL,  -- Unix timestamp in seconds
    -- Added by later migrations (ALTER TABLE ... ADD COLUMN).
    summary_message_id TEXT,
    todos TEXT,
    channel TEXT,
    summary_cut_message_id TEXT,
    prev_summary_message_id TEXT,
    prev_summary_cut_message_id TEXT
);

CREATE TABLE messages (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    role TEXT NOT NULL,
    parts TEXT NOT NULL default '[]',
    model TEXT,
    created_at INTEGER NOT NULL,  -- Unix timestamp in seconds
    updated_at INTEGER NOT NULL,  -- Unix timestamp in seconds
    finished_at INTEGER,  -- Unix timestamp in seconds
    -- Added by later migrations (ALTER TABLE ... ADD COLUMN).
    provider TEXT,
    is_summary_message INTEGER DEFAULT 0 NOT NULL,
    prism_model_id TEXT,
    prism_model_name TEXT,
    prism_hypercredit_savings REAL,
    prism_dollar_savings REAL,
    model_name TEXT,
    prism_model_effort_id TEXT,
    prism_model_effort_name TEXT,
    FOREIGN KEY (session_id) REFERENCES sessions (id) ON DELETE CASCADE
);

CREATE INDEX idx_messages_session_id ON messages (session_id);
CREATE INDEX idx_sessions_created_at ON sessions (created_at);
CREATE INDEX idx_messages_created_at ON messages (created_at);
CREATE INDEX idx_messages_role_created_at ON messages (role, created_at);

BEGIN;

-- The main session: tool calls, an attachment, a hidden continuation, a `!` command and a
-- compaction summary.
INSERT INTO sessions (id, parent_session_id, title, message_count, prompt_tokens, completion_tokens, cost, updated_at, created_at, summary_message_id)
VALUES ('9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01', NULL, '修复传感器数据导出的时间列', 11, 5200, 900, 0.042,
        1773043421, 1773043200, 'c0ffee00-0000-4000-8000-000000000009');

INSERT INTO messages (id, session_id, role, parts, model, created_at, updated_at, finished_at, provider, is_summary_message) VALUES
('c0ffee00-0000-4000-8000-000000000001', '9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01', 'user',
 '[{"type":"text","data":{"text":"传感器导出的 CSV 时间列全是空的，帮我看看 export.py"}}]',
 NULL, 1773043200, 1773043200, NULL, NULL, 0),
('c0ffee00-0000-4000-8000-000000000002', '9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01', 'assistant',
 '[{"type":"reasoning","data":{"thinking":"先看看导出脚本最近怎么改的时间列","signature":"","thought_signature":"","tool_id":"","responses_data":null,"started_at":1773043205}},{"type":"text","data":{"text":"在那之前回滚还来得及"}},{"type":"tool_call","data":{"id":"toolu_c1","name":"bash","input":"{\"command\":\"git diff HEAD~1 -- export.py\",\"description\":\"看最近一次改动\"}","provider_executed":false,"finished":true,"started_at_ms":1773043210500}},{"type":"finish","data":{"reason":"tool_use","time":1773043211}}]',
 'claude-sonnet', 1773043210, 1773043211, 1773043211, 'anthropic', 0),
('c0ffee00-0000-4000-8000-000000000003', '9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01', 'tool',
 '[{"type":"tool_result","data":{"tool_call_id":"toolu_c1","name":"bash","content":"-    row[\"time\"] = ts.isoformat()\n+    row[\"time\"] = None","data":"","mime_type":"","metadata":"","is_error":false,"finished_at_ms":1773043212000}}]',
 NULL, 1773043212, 1773043212, NULL, NULL, 0),
('c0ffee00-0000-4000-8000-000000000004', '9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01', 'user',
 '[{"type":"text","data":{"text":"这是导出结果的截图"}},{"type":"binary","data":{"Path":"/Users/alice/Desktop/export.png","MIMEType":"image/png","Data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="}}]',
 NULL, 1773043300, 1773043300, NULL, NULL, 0),
('c0ffee00-0000-4000-8000-000000000005', '9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01', 'user',
 '[{"type":"text","data":{"text":"Continue with the task.","hidden":true}}]',
 NULL, 1773043301, 1773043301, NULL, NULL, 0),
('c0ffee00-0000-4000-8000-000000000006', '9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01', 'assistant',
 '[{"type":"text","data":{"text":"截图里时间列确实为空，我把那一行改回去。"}},{"type":"tool_call","data":{"id":"toolu_c2","name":"edit","input":"{\"file_path\":\"/Users/alice/work/garden/export.py\",\"old_string\":\"time = None\",\"new_string\":\"time = ts.isoformat()\"}","provider_executed":false,"finished":true,"started_at_ms":1773043310200}},{"type":"finish","data":{"reason":"tool_use","time":1773043311}}]',
 'claude-sonnet', 1773043310, 1773043311, 1773043311, 'anthropic', 0),
('c0ffee00-0000-4000-8000-000000000007', '9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01', 'tool',
 '[{"type":"tool_result","data":{"tool_call_id":"toolu_c2","name":"edit","content":"old_string not found in export.py","data":"","mime_type":"","metadata":"","is_error":true,"finished_at_ms":1773043312000}}]',
 NULL, 1773043312, 1773043312, NULL, NULL, 0),
('c0ffee00-0000-4000-8000-000000000008', '9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01', 'user',
 '[{"type":"shell_command","data":{"command":"python export.py --check","output":"ok: 120 rows","exit_code":0}}]',
 NULL, 1773043330, 1773043330, NULL, NULL, 0),
('c0ffee00-0000-4000-8000-000000000009', '9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01', 'assistant',
 '[{"type":"reasoning","data":{"thinking":"总结一下目前的进展","signature":""}},{"type":"text","data":{"text":"会话摘要：export.py 的时间列被上一次提交改成了 None，已用 git diff 确认，修改尚未成功。"}},{"type":"finish","data":{"reason":"end_turn","time":1773043401}}]',
 'claude-sonnet', 1773043400, 1773043401, 1773043401, 'anthropic', 1),
('c0ffee00-0000-4000-8000-000000000010', '9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01', 'user',
 '[{"type":"text","data":{"text":"顺便把导出的列顺序固定下来"}}]',
 NULL, 1773043410, 1773043410, NULL, NULL, 0),
('c0ffee00-0000-4000-8000-000000000011', '9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01', 'assistant',
 '[{"type":"text","data":{"text":"列顺序已经按表头固定。"}},{"type":"finish","data":{"reason":"end_turn","time":1773043421}}]',
 'claude-sonnet', 1773043420, 1773043421, 1773043421, 'anthropic', 0);

-- A child session of the agent tool: `<assistant message id>$$<tool call id>`.
INSERT INTO sessions (id, parent_session_id, title, message_count, prompt_tokens, completion_tokens, cost, updated_at, created_at)
VALUES ('c0ffee00-0000-4000-8000-000000000002$$toolu_c9', '9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01',
        'New Agent Session', 2, 800, 60, 0.002, 1773043261, 1773043250);

INSERT INTO messages (id, session_id, role, parts, model, created_at, updated_at, finished_at, provider, is_summary_message) VALUES
('c0ffee00-0000-4000-8000-000000000021', 'c0ffee00-0000-4000-8000-000000000002$$toolu_c9', 'user',
 '[{"type":"text","data":{"text":"找出所有调用 export.py 的地方"}}]',
 NULL, 1773043250, 1773043250, NULL, NULL, 0),
('c0ffee00-0000-4000-8000-000000000022', 'c0ffee00-0000-4000-8000-000000000002$$toolu_c9', 'assistant',
 '[{"type":"text","data":{"text":"只有 cron.sh 调用了它。"}},{"type":"finish","data":{"reason":"end_turn","time":1773043261}}]',
 'claude-haiku', 1773043260, 1773043261, 1773043261, 'anthropic', 0);

-- Title generation as older versions ran it: not a conversation.
INSERT INTO sessions (id, parent_session_id, title, message_count, prompt_tokens, completion_tokens, cost, updated_at, created_at)
VALUES ('title-9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01', '9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01',
        'Generate a title', 1, 40, 12, 0.0001, 1773043202, 1773043201);

INSERT INTO messages (id, session_id, role, parts, model, created_at, updated_at, finished_at, provider, is_summary_message) VALUES
('c0ffee00-0000-4000-8000-000000000031', 'title-9b2f6c1e-4d3a-4f5b-8c7d-0e1f2a3b4c01', 'user',
 '[{"type":"text","data":{"text":"Generate a concise title for: 传感器导出的 CSV 时间列全是空的"}}]',
 NULL, 1773043201, 1773043201, NULL, NULL, 0);

COMMIT;

-- The triggers, created after the rows so that they do not set `updated_at` to the time the
-- fixture is built.
CREATE TRIGGER update_sessions_updated_at
AFTER UPDATE ON sessions
BEGIN
UPDATE sessions SET updated_at = strftime('%s', 'now')
WHERE id = new.id;
END;

CREATE TRIGGER update_messages_updated_at
AFTER UPDATE ON messages
BEGIN
UPDATE messages SET updated_at = strftime('%s', 'now')
WHERE id = new.id;
END;

CREATE TRIGGER update_session_message_count_on_insert
AFTER INSERT ON messages
BEGIN
UPDATE sessions SET
    message_count = message_count + 1
WHERE id = new.session_id;
END;

CREATE TRIGGER update_session_message_count_on_delete
AFTER DELETE ON messages
BEGIN
UPDATE sessions SET
    message_count = message_count - 1
WHERE id = old.session_id;
END;
