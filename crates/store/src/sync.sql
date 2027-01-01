-- What sync needs, and what keeps one damaged message apart from the rest.
ALTER TABLE account ADD COLUMN last_sync INTEGER;
-- A short code of Heron's own for what is wrong now, never text from a server.
ALTER TABLE account ADD COLUMN problem TEXT;

-- A damaged page cannot be read, so its row cannot be changed or deleted either. The headers and parts of a message are
-- therefore never changed, and one that is stored again gets the next copy number. `message.headers` is empty from now
-- on.
CREATE TABLE head (
  message_id INTEGER NOT NULL,
  copy INTEGER NOT NULL,
  headers BLOB NOT NULL,
  UNIQUE (message_id, copy)
) STRICT;
INSERT INTO head SELECT id, 0, headers FROM message;
UPDATE message SET headers = x'';

-- It has more parts than Heron reads, so some of it does not show.
ALTER TABLE message ADD COLUMN cut_off INTEGER NOT NULL DEFAULT 0 CHECK (cut_off IN (0, 1));

-- Without a reference to `message`, because deleting a message would then read its damaged parts. The trigger below
-- deletes the rest.
CREATE TABLE new_part (
  id INTEGER PRIMARY KEY,
  message_id INTEGER NOT NULL,
  copy INTEGER NOT NULL DEFAULT 0,
  position INTEGER NOT NULL,
  -- The part this one is inside.
  parent INTEGER,
  headers BLOB NOT NULL,
  -- Null for an attachment, which is an encrypted file of its own.
  body BLOB,
  -- The bytes that follow the part, such as the line that ends it.
  after BLOB NOT NULL,
  UNIQUE (message_id, copy, position)
) STRICT;
INSERT INTO new_part (id, message_id, position, parent, headers, body, after)
  SELECT id, message_id, position, parent, headers, body, after FROM part;
DROP TABLE part;
ALTER TABLE new_part RENAME TO part;

-- Messages whose newest copy cannot be read, until the server sends them again.
CREATE TABLE damaged (message_id INTEGER PRIMARY KEY REFERENCES message ON DELETE CASCADE) STRICT;

-- shortcut: a copy that was damaged once stays in the file, also when its message or account goes. Rewrite the database
-- when that takes too much room.
CREATE TRIGGER message_content BEFORE DELETE ON message
WHEN NOT EXISTS (SELECT 1 FROM damaged WHERE message_id = old.id)
BEGIN
  DELETE FROM part WHERE message_id = old.id
    AND copy = (SELECT coalesce(max(copy), 0) FROM head WHERE message_id = old.id);
  DELETE FROM head WHERE message_id = old.id AND copy = (SELECT max(copy) FROM head WHERE message_id = old.id);
END;

-- Messages that were in a folder before the server numbered it again, until they are found under their new numbers or
-- removed. Until then they show as before, with the flags that they had.
CREATE TABLE renumbered (
  account_id INTEGER NOT NULL,
  folder_id INTEGER NOT NULL,
  message_id INTEGER NOT NULL,
  seen INTEGER NOT NULL CHECK (seen IN (0, 1)),
  flagged INTEGER NOT NULL CHECK (flagged IN (0, 1)),
  PRIMARY KEY (folder_id, message_id),
  FOREIGN KEY (folder_id, account_id) REFERENCES folder (id, account_id) ON DELETE CASCADE,
  FOREIGN KEY (message_id, account_id) REFERENCES message (id, account_id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX renumbered_of_message ON renumbered (message_id);

-- Messages that the server did not send when asked, to try again later.
CREATE TABLE refused (
  account_id INTEGER NOT NULL,
  folder_id INTEGER NOT NULL,
  server_uid INTEGER NOT NULL,
  tries INTEGER NOT NULL,
  last INTEGER NOT NULL,
  PRIMARY KEY (folder_id, server_uid),
  FOREIGN KEY (folder_id, account_id) REFERENCES folder (id, account_id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
