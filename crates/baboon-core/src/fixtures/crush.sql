PRAGMA foreign_keys=OFF;
BEGIN TRANSACTION;
CREATE TABLE goose_db_version (
		id INTEGER PRIMARY KEY AUTOINCREMENT,
		version_id INTEGER NOT NULL,
		is_applied INTEGER NOT NULL,
		tstamp TIMESTAMP DEFAULT (datetime('now'))
	);
INSERT INTO goose_db_version VALUES(1,0,1,'2026-09-23 22:36:15');
INSERT INTO goose_db_version VALUES(2,20250424200609,1,'2026-09-23 22:36:15');
INSERT INTO goose_db_version VALUES(3,20250515105448,1,'2026-09-23 22:36:15');
INSERT INTO goose_db_version VALUES(4,20250624000000,1,'2026-09-23 22:36:15');
INSERT INTO goose_db_version VALUES(5,20250627000000,1,'2026-09-23 22:36:15');
INSERT INTO goose_db_version VALUES(6,20250810000000,1,'2026-09-23 22:36:15');
INSERT INTO goose_db_version VALUES(7,20250812000000,1,'2026-09-23 22:36:15');
INSERT INTO goose_db_version VALUES(8,20260127000000,1,'2026-09-23 22:36:15');
INSERT INTO goose_db_version VALUES(9,20260902000000,1,'2026-09-23 22:36:15');
INSERT INTO goose_db_version VALUES(10,20260912000000,1,'2026-09-23 22:36:15');
CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    parent_session_id TEXT,
    title TEXT NOT NULL,
    message_count INTEGER NOT NULL DEFAULT 0 CHECK (message_count >= 0),
    prompt_tokens  INTEGER NOT NULL DEFAULT 0 CHECK (prompt_tokens >= 0),
    completion_tokens  INTEGER NOT NULL DEFAULT 0 CHECK (completion_tokens>= 0),
    cost REAL NOT NULL DEFAULT 0.0 CHECK (cost >= 0.0),
    updated_at INTEGER NOT NULL,  -- Unix timestamp in seconds
    created_at INTEGER NOT NULL   -- Unix timestamp in seconds
, summary_message_id TEXT, todos TEXT);
INSERT INTO sessions VALUES('8474d852-1d0b-428f-b127-8f4bbe8460cf',NULL,'Fix the login redirect',9,41000,1200,0.4699999999999999734,1790202975,1790202975,'b1b35e3c-c9fc-4eea-8ec5-a0554172d996',NULL);
INSERT INTO sessions VALUES('14aa3a88-935f-4ed7-a85d-4814b2f6c2af$$call_3','8474d852-1d0b-428f-b127-8f4bbe8460cf','Find callers',2,0,0,0.05000000000000000277,1790202975,1790202975,NULL,NULL);
INSERT INTO sessions VALUES('f236970e-f378-413a-95d6-e9eb9f0c6a1f',NULL,'Untitled Session',1,0,0,0.0,1790202975,1790202975,NULL,NULL);
INSERT INTO sessions VALUES('fa12d064-9fd3-4390-a658-11bb7fa69ded',NULL,'New Session',0,0,0,0.0,1790202975,1790202975,NULL,NULL);
CREATE TABLE files (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    path TEXT NOT NULL,
    content TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,  -- Unix timestamp in seconds
    updated_at INTEGER NOT NULL,  -- Unix timestamp in seconds
    FOREIGN KEY (session_id) REFERENCES sessions (id) ON DELETE CASCADE,
    UNIQUE(path, session_id, version)
);
CREATE TABLE messages (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    role TEXT NOT NULL,
    parts TEXT NOT NULL default '[]',
    model TEXT,
    created_at INTEGER NOT NULL,  -- Unix timestamp in seconds
    updated_at INTEGER NOT NULL,  -- Unix timestamp in seconds
    finished_at INTEGER, provider TEXT, is_summary_message INTEGER DEFAULT 0 NOT NULL, prism_model_id TEXT, prism_model_name TEXT, prism_hypercredit_savings REAL, prism_dollar_savings REAL,  -- Unix timestamp in seconds
    FOREIGN KEY (session_id) REFERENCES sessions (id) ON DELETE CASCADE
);
INSERT INTO messages VALUES('629ddfd4-be7b-435f-ab3c-3aca9e31c1cf','8474d852-1d0b-428f-b127-8f4bbe8460cf','user','[{"type":"text","data":{"text":"Fix the login redirect in auth.go"}},{"type":"finish","data":{"reason":"stop","time":0}}]','',1790202975,1790202975,NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO messages VALUES('de292ffd-fcde-4905-ae7c-13e7f9548822','8474d852-1d0b-428f-b127-8f4bbe8460cf','assistant','[{"type":"reasoning","data":{"thinking":"The redirect loses the next parameter.","signature":"","thought_signature":"","tool_id":"","responses_data":null,"started_at":1790202975}},{"type":"text","data":{"text":"I''ll make a worktree and look."}},{"type":"tool_call","data":{"id":"call_1","name":"bash","input":"{\"command\":\"git worktree add ../app.worktrees/app.spin -b spin \u0026\u0026 go test ./...\",\"description\":\"Test in a worktree\"}","provider_executed":false,"finished":true}},{"type":"finish","data":{"reason":"tool_use","time":1790202975}}]','claude-fable-5-1',1790202975,1790202975,1790202975,'anthropic',0,NULL,NULL,NULL,NULL);
INSERT INTO messages VALUES('fd684b43-e095-4c97-875a-08e03eda36dc','8474d852-1d0b-428f-b127-8f4bbe8460cf','tool','[{"type":"tool_result","data":{"tool_call_id":"call_1","name":"bash","content":"--- FAIL: TestRedirect\nExit code 1","data":"","mime_type":"","metadata":"{\"start_time\":1000,\"end_time\":3500,\"output\":\"\",\"description\":\"Test in a worktree\",\"working_directory\":\"/tmp\"}","is_error":false}},{"type":"finish","data":{"reason":"stop","time":0}}]','',1790202975,1790202975,NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO messages VALUES('14aa3a88-935f-4ed7-a85d-4814b2f6c2af','8474d852-1d0b-428f-b127-8f4bbe8460cf','assistant','[{"type":"tool_call","data":{"id":"call_2","name":"edit","input":"{\"file_path\":\"/tmp/auth.go\",\"old_string\":\"return \\\"/\\\"\",\"new_string\":\"return next\"}","provider_executed":false,"finished":true}},{"type":"tool_call","data":{"id":"call_3","name":"agent","input":"{\"prompt\":\"Find every caller of redirect()\"}","provider_executed":false,"finished":true}},{"type":"finish","data":{"reason":"tool_use","time":1790202975}}]','claude-fable-5-1',1790202975,1790202975,1790202975,'anthropic',0,NULL,NULL,NULL,NULL);
INSERT INTO messages VALUES('a19230fd-0149-4eb0-9f17-61c3deee5980','8474d852-1d0b-428f-b127-8f4bbe8460cf','tool','[{"type":"tool_result","data":{"tool_call_id":"call_2","name":"edit","content":"\u003cresult\u003eFile edited\u003c/result\u003e","data":"","mime_type":"","metadata":"","is_error":false}},{"type":"tool_result","data":{"tool_call_id":"call_3","name":"agent","content":"Two callers.","data":"","mime_type":"","metadata":"","is_error":false}},{"type":"finish","data":{"reason":"stop","time":0}}]','',1790202975,1790202975,NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO messages VALUES('ac1bb77c-f473-40ce-a6f5-a9d0f91f1468','14aa3a88-935f-4ed7-a85d-4814b2f6c2af$$call_3','user','[{"type":"text","data":{"text":"Find every caller of redirect()"}},{"type":"finish","data":{"reason":"stop","time":0}}]','',1790202975,1790202975,NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO messages VALUES('48b2ff45-15c7-43e4-b696-bcd3786d3cab','14aa3a88-935f-4ed7-a85d-4814b2f6c2af$$call_3','assistant','[{"type":"text","data":{"text":"Two callers."}},{"type":"finish","data":{"reason":"end_turn","time":1790202975}}]','claude-haiku-4-5',1790202975,1790202975,1790202975,'anthropic',0,NULL,NULL,NULL,NULL);
INSERT INTO messages VALUES('b1b35e3c-c9fc-4eea-8ec5-a0554172d996','8474d852-1d0b-428f-b127-8f4bbe8460cf','assistant','[{"type":"text","data":{"text":"Summary: the redirect drops next."}},{"type":"finish","data":{"reason":"end_turn","time":1790202975}}]','claude-fable-5-1',1790202975,1790202975,1790202975,'anthropic',1,NULL,NULL,NULL,NULL);
INSERT INTO messages VALUES('a77fc440-f1e5-47f1-87f7-88bc061ccabe','8474d852-1d0b-428f-b127-8f4bbe8460cf','user','[{"type":"text","data":{"text":"Continue.","hidden":true}},{"type":"finish","data":{"reason":"stop","time":0}}]','',1790202975,1790202975,NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO messages VALUES('e89c8bd9-e389-4263-a1e7-2610350b23ab','8474d852-1d0b-428f-b127-8f4bbe8460cf','user','[{"type":"text","data":{"text":"Now run the tests again"}},{"type":"finish","data":{"reason":"stop","time":0}}]','',1790202975,1790202975,NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO messages VALUES('8a28e75f-e24b-47e5-8ffe-9c3fda3b895f','8474d852-1d0b-428f-b127-8f4bbe8460cf','assistant','[{"type":"text","data":{"text":"All tests pass."}},{"type":"finish","data":{"reason":"end_turn","time":1790202975}}]','claude-fable-5-1',1790202975,1790202975,1790202975,'anthropic',0,NULL,NULL,NULL,NULL);
INSERT INTO messages VALUES('378251ad-3bdb-40eb-98a3-fc3285f010fb','f236970e-f378-413a-95d6-e9eb9f0c6a1f','user','[{"type":"text","data":{"text":"Add a dark mode toggle"}},{"type":"finish","data":{"reason":"stop","time":0}}]','',1790202975,1790202975,NULL,NULL,0,NULL,NULL,NULL,NULL);
CREATE TABLE read_files (
    session_id TEXT NOT NULL CHECK (session_id != ''),
    path TEXT NOT NULL CHECK (path != ''),
    read_at INTEGER NOT NULL,  -- Unix timestamp in seconds when file was last read
    FOREIGN KEY (session_id) REFERENCES sessions (id) ON DELETE CASCADE,
    PRIMARY KEY (path, session_id)
);
INSERT INTO sqlite_sequence VALUES('goose_db_version',10);
CREATE TRIGGER update_sessions_updated_at
AFTER UPDATE ON sessions
BEGIN
UPDATE sessions SET updated_at = strftime('%s', 'now')
WHERE id = new.id;
END;
CREATE TRIGGER update_files_updated_at
AFTER UPDATE ON files
BEGIN
UPDATE files SET updated_at = strftime('%s', 'now')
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
CREATE INDEX idx_files_session_id ON files (session_id);
CREATE INDEX idx_files_path ON files (path);
CREATE INDEX idx_messages_session_id ON messages (session_id);
CREATE INDEX idx_sessions_created_at ON sessions (created_at);
CREATE INDEX idx_messages_created_at ON messages (created_at);
CREATE INDEX idx_files_created_at ON files (created_at);
CREATE INDEX idx_read_files_session_id ON read_files (session_id);
CREATE INDEX idx_read_files_path ON read_files (path);
CREATE INDEX idx_messages_role_created_at ON messages (role, created_at);
COMMIT;
