-- What the lists show, so that a list reads only its own rows and not every message. Triggers keep it up to date.
-- `INSERT OR REPLACE` into these tables would not fire them for the replaced row, so writes must use
-- `ON CONFLICT DO UPDATE`.

-- The boxes each message is in. A folder's box is its role, or its uid without one. A label's box is its name if Gmail
-- made it (`\Inbox`), and else its uid. `\Archive` is Gmail's archive: in All Mail without inbox, sent, or draft.
CREATE VIEW boxed (conversation_id, account_id, box, message_id, received, unread) AS
SELECT message.conversation_id, message.account_id, coalesce(folder.role, folder.uid), message.id, message.received,
  place.seen = 0
FROM message JOIN place ON place.message_id = message.id JOIN folder ON folder.id = place.folder_id
UNION ALL
SELECT message.conversation_id, message.account_id, iif(label.name LIKE '\%', label.name, label.uid), message.id,
  message.received, EXISTS (SELECT 1 FROM place WHERE place.message_id = message.id AND seen = 0)
FROM message JOIN message_label ON message_label.message_id = message.id JOIN label ON label.id = message_label.label_id
-- Gmail shows nothing from Spam and Trash under a label.
WHERE EXISTS (SELECT 1 FROM place JOIN folder ON folder.id = place.folder_id
  WHERE place.message_id = message.id AND coalesce(folder.role, '') NOT IN ('spam', 'trash'))
UNION ALL
SELECT message.conversation_id, message.account_id, '\Archive', message.id, message.received, place.seen = 0
FROM message JOIN place ON place.message_id = message.id
  JOIN folder ON folder.id = place.folder_id AND folder.role = 'all'
WHERE NOT EXISTS (SELECT 1 FROM message_label JOIN label ON label.id = message_label.label_id
  WHERE message_label.message_id = message.id AND label.name IN ('\Inbox', '\Sent', '\Draft'));

-- What a message has in common with its copies in other accounts. A message without all three, or with a second one
-- like it in its own account, has no clear copy and no row here.
CREATE VIEW copy_key (message_id, copy) AS
SELECT id, json_array(sent, sender_address, message_id) FROM message AS one
WHERE message_id != '' AND sender_address != '' AND sent IS NOT NULL AND NOT EXISTS (SELECT 1 FROM message
  WHERE account_id = one.account_id AND message_id = one.message_id AND sender_address = one.sender_address
    AND sent = one.sent AND id != one.id);

-- One row for each conversation in each box, with its newest message there. In the combined views, rows of two accounts
-- with the same `copy` are one row.
CREATE TABLE listing (
  account_id INTEGER NOT NULL,
  box TEXT NOT NULL,
  conversation_id INTEGER NOT NULL,
  newest INTEGER NOT NULL,
  message_id INTEGER NOT NULL,
  unread INTEGER NOT NULL,
  copy TEXT,
  PRIMARY KEY (conversation_id, box)
) STRICT, WITHOUT ROWID;
CREATE INDEX listing_newest ON listing (account_id, box, newest DESC, conversation_id DESC, message_id, unread, copy);
CREATE INDEX listing_unread ON listing (account_id, box, copy) WHERE unread;
CREATE INDEX listing_copy ON listing (account_id, box, copy, unread) WHERE copy IS NOT NULL;

-- Inserting a conversation here lists it again. Triggers cannot call each other in another way.
CREATE VIEW relist (conversation_id) AS SELECT 0 WHERE 0;
CREATE TRIGGER relist INSTEAD OF INSERT ON relist BEGIN
  DELETE FROM listing WHERE conversation_id = new.conversation_id;
  -- With one `max`, SQLite takes `message_id` from the row that has it.
  INSERT INTO listing (account_id, box, conversation_id, newest, message_id, unread, copy)
  SELECT account_id, box, conversation_id, newest, message_id, unread,
    (SELECT copy FROM copy_key WHERE copy_key.message_id = found.message_id)
  FROM (SELECT account_id, box, conversation_id, max(received) AS newest, message_id, sum(unread) > 0 AS unread
    FROM boxed WHERE conversation_id = new.conversation_id GROUP BY box) AS found;
END;

CREATE TRIGGER place_listed AFTER INSERT ON place BEGIN
  INSERT INTO relist SELECT conversation_id FROM message WHERE id = new.message_id;
END;
CREATE TRIGGER place_unlisted AFTER DELETE ON place BEGIN
  INSERT INTO relist SELECT conversation_id FROM message WHERE id = old.message_id;
END;
CREATE TRIGGER place_relisted AFTER UPDATE OF seen, folder_id, message_id ON place
WHEN old.seen != new.seen OR old.folder_id != new.folder_id OR old.message_id != new.message_id BEGIN
  INSERT INTO relist SELECT conversation_id FROM message WHERE id IN (old.message_id, new.message_id);
END;
CREATE TRIGGER label_listed AFTER INSERT ON message_label BEGIN
  INSERT INTO relist SELECT conversation_id FROM message WHERE id = new.message_id;
END;
CREATE TRIGGER label_unlisted AFTER DELETE ON message_label BEGIN
  INSERT INTO relist SELECT conversation_id FROM message WHERE id = old.message_id;
END;
-- A second message like another in one account takes away its clear copies, and gives them back when it goes.
CREATE TRIGGER message_doubled AFTER INSERT ON message BEGIN
  INSERT INTO relist SELECT conversation_id FROM message WHERE account_id = new.account_id
    AND message_id = new.message_id AND sender_address = new.sender_address AND sent = new.sent AND id != new.id;
END;
-- A deleted message takes its places along, but they can no longer say which conversation it was in.
CREATE TRIGGER message_unlisted AFTER DELETE ON message BEGIN
  INSERT INTO relist VALUES (old.conversation_id);
  INSERT INTO relist SELECT conversation_id FROM message WHERE account_id = old.account_id
    AND message_id = old.message_id AND sender_address = old.sender_address AND sent = old.sent;
END;
CREATE TRIGGER message_relisted AFTER UPDATE OF conversation_id, received ON message BEGIN
  INSERT INTO relist VALUES (old.conversation_id);
  INSERT INTO relist VALUES (new.conversation_id);
END;
CREATE TRIGGER role_relisted AFTER UPDATE OF role ON folder WHEN old.role IS NOT new.role BEGIN
  INSERT INTO relist
  SELECT DISTINCT conversation_id FROM place JOIN message ON message.id = place.message_id WHERE folder_id = new.id;
END;

INSERT INTO relist SELECT id FROM conversation;
