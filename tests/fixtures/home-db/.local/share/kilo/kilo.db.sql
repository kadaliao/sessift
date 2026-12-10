-- SYNTHETIC Kilo Code database (made-up ids, paths and text). Kilo is a fork of OpenCode and
-- keeps the same session, message and part tables; other tables are left out.
CREATE TABLE `session` (
  `id` text PRIMARY KEY,
  `project_id` text NOT NULL,
  `workspace_id` text,
  `parent_id` text,
  `slug` text NOT NULL,
  `directory` text NOT NULL,
  `path` text,
  `title` text NOT NULL,
  `version` text NOT NULL,
  `share_url` text,
  `summary_additions` integer,
  `summary_deletions` integer,
  `summary_files` integer,
  `summary_diffs` text,
  `metadata` text,
  `cost` real DEFAULT 0 NOT NULL,
  `tokens_input` integer DEFAULT 0 NOT NULL,
  `tokens_output` integer DEFAULT 0 NOT NULL,
  `tokens_reasoning` integer DEFAULT 0 NOT NULL,
  `tokens_cache_read` integer DEFAULT 0 NOT NULL,
  `tokens_cache_write` integer DEFAULT 0 NOT NULL,
  `revert` text,
  `permission` text,
  `agent` text,
  `model` text,
  `time_created` integer NOT NULL,
  `time_updated` integer NOT NULL,
  `time_compacting` integer,
  `time_archived` integer
);
CREATE TABLE `message` (
  `id` text PRIMARY KEY,
  `session_id` text NOT NULL,
  `time_created` integer NOT NULL,
  `time_updated` integer NOT NULL,
  `data` text NOT NULL
);
CREATE TABLE `part` (
  `id` text PRIMARY KEY,
  `message_id` text NOT NULL,
  `session_id` text NOT NULL,
  `time_created` integer NOT NULL,
  `time_updated` integer NOT NULL,
  `data` text NOT NULL
);
CREATE INDEX `message_session_time_created_id_idx` ON `message` (`session_id`, `time_created`, `id`);
CREATE INDEX `part_message_id_id_idx` ON `part` (`message_id`, `id`);
CREATE INDEX `part_session_idx` ON `part` (`session_id`);

INSERT INTO session (id, project_id, parent_id, slug, directory, title, version, agent, time_created, time_updated) VALUES
  ('ses_7c3a1e0f9ffeKiLoMaInSeSs01', 'b7e1c0d2a3f4', NULL, 'quiet-garden', '/Users/alice/work/recipes', '菜谱导入去重', '7.8.44', 'code', 1772960000000, 1772960400000),
  ('ses_7c3a1e0f9ffeKiLoChIlDsS02', 'b7e1c0d2a3f4', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 'brave-river', '/Users/alice/work/recipes', 'Child session - 2026-03-08T09:05:00.000Z', '7.8.44', 'explore', 1772960700000, 1772960760000);

INSERT INTO message (id, session_id, time_created, time_updated, data) VALUES
  ('msg_8d0100000001KiLo01AbCdEf', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 1772960001000, 1772960001000, '{"role":"user","time":{"created":1772960001000},"agent":"code","model":{"providerID":"example","modelID":"example-model-1"}}'),
  ('msg_8d0100000002KiLo02AbCdEf', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 1772960002000, 1772960030000, '{"parentID":"msg_8d0100000001KiLo01AbCdEf","role":"assistant","mode":"code","agent":"code","path":{"cwd":"/Users/alice/work/recipes","root":"/Users/alice/work/recipes"},"cost":0.001,"tokens":{"total":900,"input":800,"output":80,"reasoning":20,"cache":{"read":0,"write":0}},"modelID":"example-model-1","providerID":"example","time":{"created":1772960002000,"completed":1772960030000},"finish":"tool-calls"}'),
  ('msg_8d0100000003KiLo03AbCdEf', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 1772960300000, 1772960300000, '{"role":"user","time":{"created":1772960300000},"agent":"code","model":{"providerID":"example","modelID":"example-model-1"}}'),
  ('msg_8d0100000004KiLo04AbCdEf', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 1772960301000, 1772960400000, '{"parentID":"msg_8d0100000003KiLo03AbCdEf","role":"assistant","mode":"code","agent":"code","path":{"cwd":"/Users/alice/work/recipes","root":"/Users/alice/work/recipes"},"cost":0.001,"tokens":{"total":700,"input":600,"output":90,"reasoning":10,"cache":{"read":0,"write":0}},"modelID":"example-model-1","providerID":"example","time":{"created":1772960301000,"completed":1772960400000},"finish":"stop"}'),
  ('msg_8d0100000005KiLo05AbCdEf', 'ses_7c3a1e0f9ffeKiLoChIlDsS02', 1772960701000, 1772960701000, '{"role":"user","time":{"created":1772960701000},"agent":"explore","model":{"providerID":"example","modelID":"example-model-1"}}'),
  ('msg_8d0100000006KiLo06AbCdEf', 'ses_7c3a1e0f9ffeKiLoChIlDsS02', 1772960702000, 1772960760000, '{"parentID":"msg_8d0100000005KiLo05AbCdEf","role":"assistant","mode":"explore","agent":"explore","path":{"cwd":"/Users/alice/work/recipes","root":"/Users/alice/work/recipes"},"cost":0.0005,"tokens":{"total":300,"input":250,"output":50,"reasoning":0,"cache":{"read":0,"write":0}},"modelID":"example-model-1","providerID":"example","time":{"created":1772960702000,"completed":1772960760000},"finish":"stop"}');

INSERT INTO part (id, message_id, session_id, time_created, time_updated, data) VALUES
  ('prt_8d0100000001KiLoPt01XyZa', 'msg_8d0100000001KiLo01AbCdEf', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 1772960001000, 1772960001000, '{"type":"text","text":"给菜谱导入加上按标题去重"}'),
  ('prt_8d0100000002KiLoPt02XyZa', 'msg_8d0100000002KiLo02AbCdEf', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 1772960002000, 1772960002000, '{"type":"step-start","snapshot":"4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f"}'),
  ('prt_8d0100000003KiLoPt03XyZa', 'msg_8d0100000002KiLo02AbCdEf', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 1772960003000, 1772960003000, '{"type":"reasoning","text":"Look at the import script first."}'),
  ('prt_8d0100000004KiLoPt04XyZa', 'msg_8d0100000002KiLo02AbCdEf', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 1772960004000, 1772960004000, '{"type":"text","text":"先看导入脚本里怎么取标题。"}'),
  ('prt_8d0100000005KiLoPt05XyZa', 'msg_8d0100000002KiLo02AbCdEf', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 1772960005000, 1772960006000, '{"type":"tool","callID":"call_kl0000000000000000000001","tool":"bash","state":{"status":"completed","input":{"command":"grep -n title import_recipes.py","description":"Find where titles are read"},"output":"12:    title = row[\"title\"].strip()\n","title":"Find where titles are read","metadata":{"exit":0},"time":{"start":1772960005000,"end":1772960006000}}}'),
  ('prt_8d0100000006KiLoPt06XyZa', 'msg_8d0100000002KiLo02AbCdEf', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 1772960030000, 1772960030000, '{"type":"step-finish","reason":"tool-calls"}'),
  ('prt_8d0100000007KiLoPt07XyZa', 'msg_8d0100000003KiLo03AbCdEf', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 1772960300000, 1772960300000, '{"type":"text","text":"去重以后旧的重复数据要清理吗？"}'),
  ('prt_8d0100000008KiLoPt08XyZa', 'msg_8d0100000004KiLo04AbCdEf', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 1772960301000, 1772960301000, '{"type":"step-start","snapshot":"4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f"}'),
  ('prt_8d0100000009KiLoPt09XyZa', 'msg_8d0100000004KiLo04AbCdEf', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 1772960302000, 1772960302000, '{"type":"text","text":"在那之前回滚还来得及"}'),
  ('prt_8d010000000aKiLoPt10XyZa', 'msg_8d0100000004KiLo04AbCdEf', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 1772960303000, 1772960390000, '{"type":"tool","callID":"call_kl0000000000000000000002","tool":"task","state":{"status":"completed","input":{"description":"列出重复的菜谱标题","prompt":"列出 recipes.db 里标题重复的菜谱","subagent_type":"explore"},"output":"找到 3 组重复标题。","title":"列出重复的菜谱标题","metadata":{"sessionId":"ses_7c3a1e0f9ffeKiLoChIlDsS02"},"time":{"start":1772960303000,"end":1772960390000}}}'),
  ('prt_8d010000000bKiLoPt11XyZa', 'msg_8d0100000004KiLo04AbCdEf', 'ses_7c3a1e0f9ffeKiLoMaInSeSs01', 1772960400000, 1772960400000, '{"type":"step-finish","reason":"stop"}'),
  ('prt_8d010000000cKiLoPt12XyZa', 'msg_8d0100000005KiLo05AbCdEf', 'ses_7c3a1e0f9ffeKiLoChIlDsS02', 1772960701000, 1772960701000, '{"type":"text","text":"列出 recipes.db 里标题重复的菜谱"}'),
  ('prt_8d010000000dKiLoPt13XyZa', 'msg_8d0100000006KiLo06AbCdEf', 'ses_7c3a1e0f9ffeKiLoChIlDsS02', 1772960760000, 1772960760000, '{"type":"text","text":"找到 3 组重复标题：红烧肉、番茄炒蛋、葱油面。"}');
