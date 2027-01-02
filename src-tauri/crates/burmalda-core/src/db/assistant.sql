CREATE UNIQUE INDEX IF NOT EXISTS single_assistant ON sessions(kind) WHERE kind='assistant';
CREATE TABLE IF NOT EXISTS assistant_notes(
  id TEXT PRIMARY KEY, kind TEXT NOT NULL CHECK(kind IN ('instruction','note')),
  text TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS assistant_settings(
  id INTEGER PRIMARY KEY CHECK(id=1), proactive_updates INTEGER NOT NULL DEFAULT 1 CHECK(proactive_updates IN (0,1)),
  updated_at INTEGER NOT NULL
);
INSERT OR IGNORE INTO assistant_settings(id,updated_at) VALUES(1,unixepoch());
CREATE TABLE IF NOT EXISTS assistant_tasks(
  id TEXT PRIMARY KEY, target_session TEXT REFERENCES sessions(id) ON DELETE SET NULL,
  target_title_snapshot TEXT NOT NULL, brief TEXT NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('queued','running','waiting_approval','waiting_question','done','error','cancelled','lost')),
  waiting_reason TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS active_delegation ON assistant_tasks(target_session)
  WHERE status IN ('queued','running','waiting_approval','waiting_question');
CREATE INDEX IF NOT EXISTS tasks_by_chat ON assistant_tasks(target_session,updated_at DESC);
CREATE TABLE IF NOT EXISTS assistant_activity(
  id TEXT PRIMARY KEY, task_id TEXT REFERENCES assistant_tasks(id), session_id TEXT,
  kind TEXT NOT NULL, text TEXT NOT NULL, created_at INTEGER NOT NULL, read_at INTEGER
);
CREATE INDEX IF NOT EXISTS activity_by_task ON assistant_activity(task_id,created_at);
CREATE INDEX IF NOT EXISTS activity_unread ON assistant_activity(read_at) WHERE read_at IS NULL;
CREATE TABLE IF NOT EXISTS assistant_inbox(
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, target_session TEXT, payload TEXT NOT NULL CHECK(json_valid(payload)),
  created_at INTEGER NOT NULL, claimed_at INTEGER, claim_id TEXT, processed_at INTEGER,
  attempts INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS pending_inbox ON assistant_inbox(created_at) WHERE processed_at IS NULL;
