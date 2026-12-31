CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;

CREATE TABLE users(
  id TEXT PRIMARY KEY, email TEXT NOT NULL UNIQUE COLLATE NOCASE, name TEXT NOT NULL,
  password_hash TEXT NOT NULL, color TEXT NOT NULL, site_admin INTEGER NOT NULL DEFAULT 0,
  active INTEGER NOT NULL DEFAULT 1, created_at INTEGER NOT NULL);
CREATE TABLE sessions(
  token_hash TEXT PRIMARY KEY, user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
  expires_at INTEGER NOT NULL);
CREATE TABLE api_tokens(
  id TEXT PRIMARY KEY, user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE, name TEXT NOT NULL,
  token_hash TEXT NOT NULL UNIQUE, prefix TEXT NOT NULL, scope TEXT NOT NULL,
  created_at INTEGER NOT NULL, last_used_at INTEGER);

CREATE TABLE workspaces(
  id TEXT PRIMARY KEY, name TEXT NOT NULL, description TEXT NOT NULL DEFAULT '', created_at INTEGER NOT NULL);
CREATE TABLE workspace_members(
  workspace_id TEXT NOT NULL REFERENCES workspaces ON DELETE CASCADE,
  user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE, role TEXT NOT NULL,
  PRIMARY KEY(workspace_id, user_id)) WITHOUT ROWID;
CREATE INDEX workspace_members_user ON workspace_members(user_id);

CREATE TABLE boards(
  id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL REFERENCES workspaces ON DELETE CASCADE,
  name TEXT NOT NULL, description TEXT NOT NULL DEFAULT '', background TEXT NOT NULL,
  visibility TEXT NOT NULL, observers_can_comment INTEGER NOT NULL DEFAULT 0,
  closed INTEGER NOT NULL DEFAULT 0, is_template INTEGER NOT NULL DEFAULT 0,
  next_number INTEGER NOT NULL DEFAULT 1, created_at INTEGER NOT NULL);
CREATE INDEX boards_ws ON boards(workspace_id);
CREATE TABLE board_members(
  board_id TEXT NOT NULL REFERENCES boards ON DELETE CASCADE,
  user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE, role TEXT NOT NULL,
  PRIMARY KEY(board_id, user_id)) WITHOUT ROWID;
CREATE INDEX board_members_user ON board_members(user_id);
CREATE TABLE board_stars(
  board_id TEXT NOT NULL REFERENCES boards ON DELETE CASCADE,
  user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE, PRIMARY KEY(board_id, user_id)) WITHOUT ROWID;
CREATE TABLE board_views(
  board_id TEXT NOT NULL REFERENCES boards ON DELETE CASCADE,
  user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE, viewed_at INTEGER NOT NULL,
  PRIMARY KEY(board_id, user_id)) WITHOUT ROWID;

CREATE TABLE invites(
  id TEXT PRIMARY KEY, token_hash TEXT NOT NULL UNIQUE,
  workspace_id TEXT NOT NULL REFERENCES workspaces ON DELETE CASCADE, role TEXT NOT NULL,
  board_id TEXT REFERENCES boards ON DELETE CASCADE, board_role TEXT,
  created_by TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
  created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL, uses INTEGER NOT NULL DEFAULT 0);

CREATE TABLE lists(
  id TEXT PRIMARY KEY, board_id TEXT NOT NULL REFERENCES boards ON DELETE CASCADE, name TEXT NOT NULL,
  pos REAL NOT NULL, archived INTEGER NOT NULL DEFAULT 0, wip_limit INTEGER);
CREATE INDEX lists_board ON lists(board_id);

CREATE TABLE cards(
  id TEXT PRIMARY KEY, board_id TEXT NOT NULL REFERENCES boards ON DELETE CASCADE,
  list_id TEXT NOT NULL REFERENCES lists ON DELETE CASCADE, number INTEGER NOT NULL,
  title TEXT NOT NULL, description TEXT NOT NULL DEFAULT '', pos REAL NOT NULL,
  start TEXT, due TEXT, done INTEGER NOT NULL DEFAULT 0, cover TEXT, archived INTEGER NOT NULL DEFAULT 0,
  created_by TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, completed_at INTEGER,
  reminded TEXT NOT NULL DEFAULT '');
CREATE INDEX cards_board ON cards(board_id);
CREATE INDEX cards_list ON cards(list_id);
CREATE INDEX cards_due ON cards(due) WHERE due IS NOT NULL;

CREATE TABLE labels(
  id TEXT PRIMARY KEY, board_id TEXT NOT NULL REFERENCES boards ON DELETE CASCADE,
  name TEXT NOT NULL, color TEXT NOT NULL);
CREATE INDEX labels_board ON labels(board_id);
CREATE TABLE card_labels(
  card_id TEXT NOT NULL REFERENCES cards ON DELETE CASCADE,
  label_id TEXT NOT NULL REFERENCES labels ON DELETE CASCADE, PRIMARY KEY(card_id, label_id)) WITHOUT ROWID;
CREATE INDEX card_labels_label ON card_labels(label_id);
CREATE TABLE card_members(
  card_id TEXT NOT NULL REFERENCES cards ON DELETE CASCADE,
  user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE, PRIMARY KEY(card_id, user_id)) WITHOUT ROWID;
CREATE INDEX card_members_user ON card_members(user_id);
CREATE TABLE card_watchers(
  card_id TEXT NOT NULL REFERENCES cards ON DELETE CASCADE,
  user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE, PRIMARY KEY(card_id, user_id)) WITHOUT ROWID;
CREATE TABLE card_votes(
  card_id TEXT NOT NULL REFERENCES cards ON DELETE CASCADE,
  user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE, PRIMARY KEY(card_id, user_id)) WITHOUT ROWID;

CREATE TABLE fields(
  id TEXT PRIMARY KEY, board_id TEXT NOT NULL REFERENCES boards ON DELETE CASCADE,
  name TEXT NOT NULL, kind TEXT NOT NULL, options TEXT NOT NULL DEFAULT '[]', pos REAL NOT NULL);
CREATE INDEX fields_board ON fields(board_id);
CREATE TABLE card_fields(
  card_id TEXT NOT NULL REFERENCES cards ON DELETE CASCADE,
  field_id TEXT NOT NULL REFERENCES fields ON DELETE CASCADE, value TEXT NOT NULL,
  PRIMARY KEY(card_id, field_id)) WITHOUT ROWID;

CREATE TABLE checklists(
  id TEXT PRIMARY KEY, card_id TEXT NOT NULL REFERENCES cards ON DELETE CASCADE, name TEXT NOT NULL, pos REAL NOT NULL);
CREATE INDEX checklists_card ON checklists(card_id);
CREATE TABLE checklist_items(
  id TEXT PRIMARY KEY, checklist_id TEXT NOT NULL REFERENCES checklists ON DELETE CASCADE,
  text TEXT NOT NULL, done INTEGER NOT NULL DEFAULT 0, pos REAL NOT NULL,
  assignee TEXT REFERENCES users ON DELETE SET NULL, due TEXT);
CREATE INDEX checklist_items_list ON checklist_items(checklist_id);

CREATE TABLE comments(
  id TEXT PRIMARY KEY, card_id TEXT NOT NULL REFERENCES cards ON DELETE CASCADE,
  user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE, text TEXT NOT NULL,
  created_at INTEGER NOT NULL, edited_at INTEGER);
CREATE INDEX comments_card ON comments(card_id);
CREATE TABLE attachments(
  id TEXT PRIMARY KEY, card_id TEXT NOT NULL REFERENCES cards ON DELETE CASCADE,
  user_id TEXT REFERENCES users ON DELETE SET NULL, is_link INTEGER NOT NULL, name TEXT NOT NULL,
  url TEXT NOT NULL, mime TEXT NOT NULL DEFAULT '', size INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL);
CREATE INDEX attachments_card ON attachments(card_id);

CREATE TABLE activities(
  id INTEGER PRIMARY KEY, board_id TEXT NOT NULL REFERENCES boards ON DELETE CASCADE,
  card_id TEXT REFERENCES cards ON DELETE SET NULL, user_id TEXT REFERENCES users ON DELETE SET NULL,
  text TEXT NOT NULL, via TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE INDEX activities_board ON activities(board_id, id);
CREATE INDEX activities_card ON activities(card_id, id);

CREATE TABLE notifications(
  id INTEGER PRIMARY KEY, user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
  actor_id TEXT REFERENCES users ON DELETE SET NULL,
  board_id TEXT REFERENCES boards ON DELETE CASCADE, card_id TEXT REFERENCES cards ON DELETE CASCADE,
  text TEXT NOT NULL, read INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL);
CREATE INDEX notifications_user ON notifications(user_id, id);

CREATE TABLE rules(
  id TEXT PRIMARY KEY, board_id TEXT NOT NULL REFERENCES boards ON DELETE CASCADE, name TEXT NOT NULL,
  enabled INTEGER NOT NULL, trigger TEXT NOT NULL, actions TEXT NOT NULL, runs INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL);
CREATE INDEX rules_board ON rules(board_id);

-- messages: nguyên văn lịch sử API (chỉ nối thêm); items: những gì hiển thị cho người dùng.
CREATE TABLE ai_chats(
  id TEXT PRIMARY KEY, user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
  board_id TEXT REFERENCES boards ON DELETE SET NULL, title TEXT NOT NULL,
  messages TEXT NOT NULL, items TEXT NOT NULL, updated_at INTEGER NOT NULL);
CREATE INDEX ai_chats_user ON ai_chats(user_id, updated_at);
