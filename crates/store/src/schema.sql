-- Gmail's ids are unsigned 64-bit numbers, stored as the signed number with the same bits.
-- Rows that belong together name their account too, so the database refuses to mix two accounts. Removing one never touches another's mail.
-- Times are seconds since 1970 in UTC. A `uid` never changes, also after a resync, so other computers and later features can rely on it.

CREATE TABLE setting (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL,
  changed INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT, WITHOUT ROWID;
-- Each database has a folder of its own, so a cleanup never deletes the attachments of one that was set aside.
INSERT INTO setting (key, value) VALUES ('attachment folder', lower(hex(randomblob(16))));

CREATE TABLE account (
  id INTEGER PRIMARY KEY,
  uid TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))),
  position INTEGER NOT NULL,
  name TEXT NOT NULL,
  address TEXT NOT NULL,
  -- 'local' is "On this computer", which has no server.
  kind TEXT NOT NULL CHECK (kind IN ('gmail', 'imap', 'local')),
  -- Servers and sign-in method as JSON. Passwords and tokens are never here.
  servers TEXT NOT NULL CHECK (json_valid(servers)),
  changed INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;

CREATE TABLE folder (
  id INTEGER PRIMARY KEY,
  uid TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))),
  account_id INTEGER NOT NULL REFERENCES account ON DELETE CASCADE,
  path TEXT NOT NULL,
  role TEXT CHECK (role IN ('inbox', 'all', 'drafts', 'sent', 'archive', 'spam', 'trash')),
  -- Where the last sync stopped. Null before the first one.
  uid_validity INTEGER,
  mod_seq INTEGER,
  changed INTEGER NOT NULL DEFAULT (unixepoch()),
  UNIQUE (account_id, path),
  UNIQUE (id, account_id)
) STRICT;

-- With AUTOINCREMENT, a number is never used again, so nothing that remembers a deleted row finds another one.
CREATE TABLE conversation (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  uid TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))),
  account_id INTEGER NOT NULL REFERENCES account ON DELETE CASCADE,
  -- Gmail's own conversation id.
  gmail_id INTEGER,
  changed INTEGER NOT NULL DEFAULT (unixepoch()),
  UNIQUE (account_id, gmail_id),
  UNIQUE (id, account_id)
) STRICT;

CREATE TABLE message (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  uid TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))),
  account_id INTEGER NOT NULL REFERENCES account ON DELETE CASCADE,
  conversation_id INTEGER NOT NULL,
  gmail_id INTEGER,
  -- The Message-ID header, without the angle brackets.
  message_id TEXT,
  received INTEGER NOT NULL,
  sent INTEGER,
  sender_name TEXT NOT NULL,
  sender_address TEXT NOT NULL,
  subject TEXT NOT NULL,
  preview TEXT NOT NULL,
  size INTEGER NOT NULL,
  headers BLOB NOT NULL,
  changed INTEGER NOT NULL DEFAULT (unixepoch()),
  UNIQUE (account_id, gmail_id),
  UNIQUE (id, account_id),
  -- No cascade: a conversation that still has messages cannot be deleted.
  FOREIGN KEY (conversation_id, account_id) REFERENCES conversation (id, account_id)
) STRICT;
-- With the account, because deleting a conversation looks for both.
CREATE INDEX message_in_conversation ON message (conversation_id, account_id, received);
CREATE INDEX message_by_message_id ON message (account_id, message_id);

-- The In-Reply-To and References headers, to find the conversation of a message that arrives later.
CREATE TABLE reference (
  account_id INTEGER NOT NULL,
  message_id INTEGER NOT NULL,
  refers_to TEXT NOT NULL,
  PRIMARY KEY (message_id, refers_to),
  FOREIGN KEY (message_id, account_id) REFERENCES message (id, account_id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX reference_by_target ON reference (refers_to, account_id);

-- The folders a message is in, which can be several.
CREATE TABLE place (
  id INTEGER PRIMARY KEY,
  account_id INTEGER NOT NULL,
  folder_id INTEGER NOT NULL,
  -- Null while the server has not given it a number: a move or draft that waits to be sent, or mail kept only on this computer.
  server_uid INTEGER,
  message_id INTEGER NOT NULL,
  received INTEGER NOT NULL,
  seen INTEGER NOT NULL CHECK (seen IN (0, 1)),
  flagged INTEGER NOT NULL CHECK (flagged IN (0, 1)),
  answered INTEGER NOT NULL CHECK (answered IN (0, 1)),
  UNIQUE (folder_id, server_uid),
  FOREIGN KEY (folder_id, account_id) REFERENCES folder (id, account_id) ON DELETE CASCADE,
  FOREIGN KEY (message_id, account_id) REFERENCES message (id, account_id) ON DELETE CASCADE
) STRICT;
CREATE INDEX place_newest ON place (folder_id, received DESC);
CREATE INDEX place_of_message ON place (message_id);

CREATE TABLE label (
  id INTEGER PRIMARY KEY,
  uid TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))),
  account_id INTEGER NOT NULL REFERENCES account ON DELETE CASCADE,
  name TEXT NOT NULL,
  changed INTEGER NOT NULL DEFAULT (unixepoch()),
  UNIQUE (account_id, name),
  UNIQUE (id, account_id)
) STRICT;

CREATE TABLE message_label (
  account_id INTEGER NOT NULL,
  label_id INTEGER NOT NULL,
  message_id INTEGER NOT NULL,
  received INTEGER NOT NULL,
  PRIMARY KEY (label_id, message_id),
  FOREIGN KEY (label_id, account_id) REFERENCES label (id, account_id) ON DELETE CASCADE,
  FOREIGN KEY (message_id, account_id) REFERENCES message (id, account_id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX message_label_newest ON message_label (label_id, received DESC);
CREATE INDEX message_label_of_message ON message_label (message_id);

-- The parts of a message, in order, with what is needed to put the original bytes together again.
CREATE TABLE part (
  id INTEGER PRIMARY KEY,
  message_id INTEGER NOT NULL REFERENCES message ON DELETE CASCADE,
  position INTEGER NOT NULL,
  -- The part this one is inside.
  parent INTEGER,
  headers BLOB NOT NULL,
  -- Null for an attachment, which is an encrypted file of its own.
  body BLOB,
  -- The bytes that follow the part, such as the line that ends it.
  after BLOB NOT NULL,
  UNIQUE (message_id, position)
) STRICT;

CREATE TABLE attachment (
  part_id INTEGER PRIMARY KEY REFERENCES part ON DELETE CASCADE,
  name TEXT NOT NULL,
  type TEXT NOT NULL,
  content_id TEXT,
  size INTEGER NOT NULL,
  -- The name of the encrypted file, and the key that only it uses. Null when it is no longer kept on this computer.
  file TEXT UNIQUE,
  key BLOB,
  CHECK ((file IS NULL) = (key IS NULL))
) STRICT;

-- Why each message was sorted or moved.
CREATE TABLE history (
  id INTEGER PRIMARY KEY,
  message_id INTEGER NOT NULL REFERENCES message ON DELETE CASCADE,
  at INTEGER NOT NULL DEFAULT (unixepoch()),
  what TEXT NOT NULL,
  why TEXT NOT NULL
) STRICT;
CREATE INDEX history_of_message ON history (message_id, at);
