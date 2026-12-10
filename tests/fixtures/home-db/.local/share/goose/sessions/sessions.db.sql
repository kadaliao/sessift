-- SYNTHETIC Goose sessions database (schema version 18, tables sessions and messages as
-- block/goose creates them; the other tables are left out). Invented content only.
PRAGMA journal_mode = WAL;

CREATE TABLE schema_version (
    version INTEGER PRIMARY KEY,
    applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);
INSERT INTO schema_version (version, applied_at) VALUES (18, '2026-03-01 09:00:00');

CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    user_set_name BOOLEAN DEFAULT FALSE,
    session_type TEXT NOT NULL DEFAULT 'user',
    working_dir TEXT NOT NULL,
    created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    extension_data TEXT DEFAULT '{}',
    total_tokens INTEGER,
    input_tokens INTEGER,
    output_tokens INTEGER,
    cache_read_tokens INTEGER,
    cache_write_tokens INTEGER,
    accumulated_total_tokens INTEGER,
    accumulated_input_tokens INTEGER,
    accumulated_output_tokens INTEGER,
    accumulated_cache_read_tokens INTEGER,
    accumulated_cache_write_tokens INTEGER,
    accumulated_cost REAL,
    schedule_id TEXT,
    recipe_json TEXT,
    user_recipe_values_json TEXT,
    provider_name TEXT,
    model_config_json TEXT,
    goose_mode TEXT NOT NULL DEFAULT 'auto',
    archived_at TIMESTAMP,
    project_id TEXT,
    parent_session_id TEXT,
    system_prompt_override TEXT,
    system_prompt_extras_json TEXT,
    container_id TEXT
);

CREATE TABLE messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    message_id TEXT,
    session_id TEXT NOT NULL REFERENCES sessions(id),
    role TEXT NOT NULL,
    content_json TEXT NOT NULL,
    created_timestamp INTEGER NOT NULL,
    timestamp TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    tokens INTEGER,
    metadata_json TEXT
);

CREATE INDEX idx_messages_session ON messages(session_id);
CREATE INDEX idx_messages_timestamp ON messages(timestamp);
CREATE INDEX idx_messages_message_id ON messages(message_id);
CREATE INDEX idx_messages_session_created ON messages(session_id, created_timestamp, id);
CREATE INDEX idx_sessions_updated ON sessions(updated_at DESC);
CREATE INDEX idx_sessions_type ON sessions(session_type);
CREATE INDEX idx_sessions_parent ON sessions(parent_session_id);

BEGIN;

-- A session in the CLI: a generated name, tool calls, a compaction, an image.
INSERT INTO sessions (id, name, user_set_name, session_type, working_dir, created_at, updated_at, provider_name)
VALUES ('20260305_1', '灌溉控制器固件升级后阀门不关', 0, 'user', '/Users/alice/work/garden',
        '2026-03-05 08:00:00', '2026-03-05 08:30:10', 'anthropic');

INSERT INTO messages (id, message_id, session_id, role, content_json, created_timestamp, metadata_json) VALUES
(1, 'msg_a01', '20260305_1', 'user',
 '[{"type":"text","text":"灌溉控制器昨晚升级了固件，今天早上阀门一直不关，怎么办？"}]',
 1772697600, '{"userVisible":true,"agentVisible":true}'),
(2, 'msg_a02', '20260305_1', 'user',
 '[{"type":"text","text":"turn context: working directory /Users/alice/work/garden"}]',
 1772697601, '{"userVisible":false,"agentVisible":true}'),
(3, 'msg_a03', '20260305_1', 'assistant',
 '[{"type":"thinking","thinking":"先想一想阀门的关闭时序","signature":"c2lnbmF0dXJl"},{"type":"text","text":"在那之前回滚还来得及"},{"type":"toolRequest","id":"call_a1","toolCall":{"status":"success","value":{"name":"developer__shell","arguments":{"command":"git log --oneline -3 firmware/"}}}}]',
 1772697610, '{"userVisible":true,"agentVisible":true}'),
(4, 'msg_a04', '20260305_1', 'user',
 '[{"type":"toolResponse","id":"call_a1","toolResult":{"status":"success","value":{"content":[{"type":"text","text":"a1b2c3d 调整阀门时序\n9f8e7d6 读取湿度传感器\n5a4b3c2 初始版本","annotations":{"priority":0.0}},{"type":"text","text":"assistant only: exit code 0","annotations":{"audience":["assistant"]}}],"isError":false}}}]',
 1772697615, '{"userVisible":true,"agentVisible":true}'),
(5, 'msg_a05', '20260305_1', 'assistant',
 '[{"type":"text","text":"先把阀门时序那次提交撤掉，我来改 valve.c。"},{"type":"toolRequest","id":"call_a2","toolCall":{"status":"success","value":{"name":"developer__edit","arguments":{"path":"/Users/alice/work/garden/firmware/valve.c","before":"close_delay = 0;","after":"close_delay = 300;"}}}}]',
 1772697620, '{"userVisible":true,"agentVisible":true}'),
(6, 'msg_a06', '20260305_1', 'user',
 '[{"type":"toolResponse","id":"call_a2","toolResult":{"status":"error","error":"-32602: before text not found in valve.c","error_data":{"code":-32602,"message":"before text not found in valve.c"}}}]',
 1772697625, '{"userVisible":true,"agentVisible":true}'),
(7, 'msg_a07', '20260305_1', 'user',
 '[{"type":"text","text":"对话摘要：用户的灌溉控制器升级固件后阀门不关，已查看提交记录，修改 valve.c 失败。"}]',
 1772697700, '{"userVisible":false,"agentVisible":true,"compactionSummary":true}'),
(8, 'msg_a08', '20260305_1', 'user',
 '[{"type":"text","text":"这张照片是现在控制面板的样子"},{"type":"image","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==","mimeType":"image/png"}]',
 1772697800, '{"userVisible":true,"agentVisible":true}'),
(9, 'msg_a09', '20260305_1', 'assistant',
 '[{"type":"text","text":"面板上还是旧的版本号，说明升级没有完成。"}]',
 1772697810, NULL);

-- A subagent the session above delegated to (summon).
INSERT INTO sessions (id, name, user_set_name, session_type, working_dir, created_at, updated_at, parent_session_id)
VALUES ('20260305_2', 'Delegated task', 0, 'sub_agent', '/Users/alice/work/garden',
        '2026-03-05 08:05:00', '2026-03-05 08:05:20', '20260305_1');

INSERT INTO messages (id, message_id, session_id, role, content_json, created_timestamp, metadata_json) VALUES
(10, 'msg_b01', '20260305_2', 'user',
 '[{"type":"text","text":"列出 firmware 目录里最近改过的文件"}]',
 1772697900, '{"userVisible":true,"agentVisible":true}'),
(11, 'msg_b02', '20260305_2', 'assistant',
 '[{"type":"text","text":"最近改过的是 valve.c 和 schedule.c。"}]',
 1772697920, '{"userVisible":true,"agentVisible":true}');

-- A run of a schedule: no name generated.
INSERT INTO sessions (id, name, user_set_name, session_type, working_dir, created_at, updated_at, schedule_id)
VALUES ('20260306_1', '', 0, 'scheduled', '/Users/alice/work/garden',
        '2026-03-06 02:00:00', '2026-03-06 02:00:30', 'nightly-watering');

INSERT INTO messages (id, message_id, session_id, role, content_json, created_timestamp, metadata_json) VALUES
(12, 'msg_c01', '20260306_1', 'user',
 '[{"type":"text","text":"检查今晚的浇水计划是否和天气预报冲突"}]',
 1772762400, '{"userVisible":true,"agentVisible":true}'),
(13, 'msg_c02', '20260306_1', 'assistant',
 '[{"type":"text","text":"明天有雨，建议跳过今晚的浇水。"}]',
 1772762430, '{"userVisible":true,"agentVisible":true}');

-- Goose's own internal session: never listed.
INSERT INTO sessions (id, name, user_set_name, session_type, working_dir, created_at, updated_at)
VALUES ('20260307_4', 'MCP Probe', 0, 'hidden', '/Users/alice',
        '2026-03-07 09:00:00', '2026-03-07 09:00:01');

INSERT INTO messages (id, message_id, session_id, role, content_json, created_timestamp, metadata_json) VALUES
(14, 'msg_d01', '20260307_4', 'user',
 '[{"type":"text","text":"probe the extension list"}]',
 1772874000, NULL);

-- Named by the user (even with what would otherwise be a placeholder), then archived.
INSERT INTO sessions (id, name, user_set_name, session_type, working_dir, created_at, updated_at, archived_at)
VALUES ('20260308_1', 'New Chat', 1, 'user', '/Users/alice/notes',
        '2026-03-08 10:00:00', '2026-03-08 10:01:00', '2026-03-09 15:00:00');

INSERT INTO messages (id, message_id, session_id, role, content_json, created_timestamp, metadata_json) VALUES
(15, 'msg_e01', '20260308_1', 'user',
 '[{"type":"text","text":"整理一下这周的读书笔记"}]',
 1772964000, '{"userVisible":true,"agentVisible":true}'),
(16, 'msg_e02', '20260308_1', 'assistant',
 '[{"type":"text","text":"好的，已按书名分好了。"}]',
 1772964060, '{"userVisible":true,"agentVisible":true}');

COMMIT;
