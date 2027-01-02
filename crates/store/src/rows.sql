-- What the lists show, so that a list reads only its own rows and not every message. Triggers keep it up to date.
-- `INSERT OR REPLACE` into these tables would not fire them for the replaced row, so writes must use
-- `ON CONFLICT DO UPDATE`.

-- Which mail shows, also while an account has two sets of places: All Mail beside folders, or old numbers beside new
-- ones. A message is in a box while any place or label puts it there, and each conversation is there once. A place
-- from before the numbering counts until the same message is stored again, or is removed.

-- Where each message is, also in a folder that was numbered again.
CREATE VIEW held (message_id, folder_id, seen, flagged) AS
SELECT message_id, folder_id, seen, flagged FROM place
UNION ALL
SELECT message_id, folder_id, seen, flagged FROM renumbered;

-- The boxes each message is in. A folder's box is its role, or its uid without one. A label's box is its name if Gmail
-- made it (`\Inbox`), and else its uid. `\Archive` is Gmail's archive: in All Mail without inbox, sent, or draft.
CREATE VIEW boxed (conversation_id, account_id, box, message_id, received, sent, unread) AS
SELECT message.conversation_id, message.account_id, coalesce(folder.role, folder.uid), message.id, message.received,
  message.sent, held.seen = 0
FROM message JOIN held ON held.message_id = message.id JOIN folder ON folder.id = held.folder_id
UNION ALL
SELECT message.conversation_id, message.account_id, iif(label.name LIKE '\%', label.name, label.uid), message.id,
  message.received, message.sent, EXISTS (SELECT 1 FROM held WHERE held.message_id = message.id AND seen = 0)
FROM message JOIN message_label ON message_label.message_id = message.id JOIN label ON label.id = message_label.label_id
-- Gmail shows nothing from Spam and Trash under a label.
WHERE EXISTS (SELECT 1 FROM held JOIN folder ON folder.id = held.folder_id
  WHERE held.message_id = message.id AND coalesce(folder.role, '') NOT IN ('spam', 'trash'))
UNION ALL
SELECT message.conversation_id, message.account_id, '\Archive', message.id, message.received, message.sent,
  held.seen = 0
FROM message JOIN held ON held.message_id = message.id
  JOIN folder ON folder.id = held.folder_id AND folder.role = 'all'
WHERE NOT EXISTS (SELECT 1 FROM message_label JOIN label ON label.id = message_label.label_id
  WHERE message_label.message_id = message.id AND label.name IN ('\Inbox', '\Sent', '\Draft'))
UNION ALL
-- With All Mail, the lists read the boxes of the labels. A folder beside it gives no labels, so its places count there
-- too. An account that left Gmail still has All Mail until the sync at the new server ends.
SELECT message.conversation_id, message.account_id,
  CASE folder.role WHEN 'inbox' THEN '\Inbox' WHEN 'sent' THEN '\Sent' WHEN 'drafts' THEN '\Draft' ELSE '\Archive' END,
  message.id, message.received, message.sent, held.seen = 0
-- In this order, so that an account without All Mail costs next to nothing here.
FROM message CROSS JOIN folder AS every ON every.account_id = message.account_id AND every.role = 'all'
  CROSS JOIN held ON held.message_id = message.id
  CROSS JOIN folder ON folder.id = held.folder_id AND folder.role IN ('inbox', 'sent', 'drafts', 'archive');

-- What a message has in common with its copies in other accounts. A message without a Message-ID, sender, or date, or
-- with a second one like it in its own account, has no clear copy and no row here.
CREATE VIEW copy_key (message_id, copy) AS
SELECT id, json_array(sent, sender_address, message_id, subject, preview) FROM message AS one
WHERE message_id != '' AND sender_address != '' AND sent IS NOT NULL AND NOT EXISTS (SELECT 1 FROM message
  WHERE account_id = one.account_id AND message_id = one.message_id AND sender_address = one.sender_address
    AND sent = one.sent AND subject = one.subject AND id != one.id);

-- One row for each conversation in each box, with its newest message there. `copy` stands for all its messages in the
-- box: their keys one after another. In the combined views, rows of two accounts with the same `copy` are one row, so
-- that nothing is hidden by it.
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

-- Conversations that wait to be listed once, after many changes in one transaction. While row 0 is here, the trigger
-- `relist` only notes them. Nothing is left here when a transaction ends.
CREATE TABLE later (conversation_id INTEGER PRIMARY KEY) STRICT;

-- Inserting a conversation here lists it again. Triggers cannot call each other in another way.
CREATE VIEW relist (conversation_id) AS SELECT 0 WHERE 0;
CREATE TRIGGER relist_later INSTEAD OF INSERT ON relist WHEN EXISTS (SELECT 1 FROM later WHERE conversation_id = 0)
BEGIN
  INSERT INTO later SELECT new.conversation_id
    WHERE NOT EXISTS (SELECT 1 FROM later WHERE conversation_id = new.conversation_id);
END;
CREATE TRIGGER relist INSTEAD OF INSERT ON relist WHEN NOT EXISTS (SELECT 1 FROM later WHERE conversation_id = 0) BEGIN
  DELETE FROM listing WHERE conversation_id = new.conversation_id;
  INSERT INTO listing (account_id, box, conversation_id, newest, message_id, unread, copy)
  SELECT account_id, box, conversation_id, newest, message_id, unread,
    -- shortcut: a conversation with more than 20 messages in the box has no copy, and shows once for each account.
    -- Raise it when people see long conversations twice.
    CASE WHEN messages <= 20 THEN (
      SELECT iif(count(copy) = count(*), group_concat(copy, '' ORDER BY copy), NULL)
      FROM (SELECT (SELECT copy FROM copy_key WHERE copy_key.message_id = one.message_id) AS copy
        FROM (SELECT DISTINCT message_id FROM boxed
          WHERE conversation_id = new.conversation_id AND box = found.box) AS one))
    END
  FROM (SELECT account_id, box, conversation_id, max(received) AS newest, max(first) AS message_id,
      sum(unread) > 0 AS unread, count(DISTINCT message_id) AS messages
    FROM (SELECT *, first_value(message_id) OVER (PARTITION BY box
        ORDER BY received DESC, sent DESC, message_id DESC) AS first
      FROM boxed WHERE conversation_id = new.conversation_id)
    GROUP BY box) AS found;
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
CREATE TRIGGER renumbered_listed AFTER INSERT ON renumbered BEGIN
  INSERT INTO relist SELECT conversation_id FROM message WHERE id = new.message_id;
END;
CREATE TRIGGER renumbered_unlisted AFTER DELETE ON renumbered BEGIN
  INSERT INTO relist SELECT conversation_id FROM message WHERE id = old.message_id;
END;
CREATE TRIGGER label_listed AFTER INSERT ON message_label BEGIN
  INSERT INTO relist SELECT conversation_id FROM message WHERE id = new.message_id;
END;
CREATE TRIGGER label_unlisted AFTER DELETE ON message_label BEGIN
  INSERT INTO relist SELECT conversation_id FROM message WHERE id = old.message_id;
END;
-- A second message like another in one account takes away its clear copies, and the last one that goes gives them back.
-- Many can be alike, so each conversation is listed once, and only when that can change something.
CREATE TRIGGER message_doubled AFTER INSERT ON message BEGIN
  INSERT INTO relist SELECT DISTINCT conversation_id FROM message AS one WHERE account_id = new.account_id
    AND message_id = new.message_id AND sender_address = new.sender_address AND sent = new.sent
    AND subject = new.subject AND id != new.id
    AND EXISTS (SELECT 1 FROM listing WHERE listing.conversation_id = one.conversation_id AND copy IS NOT NULL);
END;
-- A deleted message takes its places along, but they can no longer say which conversation it was in.
CREATE TRIGGER message_unlisted AFTER DELETE ON message BEGIN
  INSERT INTO relist VALUES (old.conversation_id);
  INSERT INTO relist SELECT min(conversation_id) FROM message WHERE account_id = old.account_id
    AND message_id = old.message_id AND sender_address = old.sender_address AND sent = old.sent
    AND subject = old.subject
  HAVING count(*) = 1 AND min(conversation_id) != old.conversation_id;
END;
CREATE TRIGGER message_relisted AFTER UPDATE OF conversation_id, received ON message BEGIN
  INSERT INTO relist VALUES (old.conversation_id);
  INSERT INTO relist VALUES (new.conversation_id);
END;
CREATE TRIGGER role_relisted AFTER UPDATE OF role ON folder WHEN old.role IS NOT new.role BEGIN
  INSERT INTO relist
  SELECT DISTINCT conversation_id FROM held JOIN message ON message.id = held.message_id WHERE folder_id = new.id;
END;

-- The folders beside All Mail count in other boxes while it is there. See `boxed`.
CREATE TRIGGER all_listed AFTER INSERT ON folder WHEN new.role = 'all' BEGIN
  INSERT INTO relist SELECT DISTINCT conversation_id FROM folder JOIN held ON held.folder_id = folder.id
    JOIN message ON message.id = held.message_id WHERE folder.account_id = new.account_id;
END;
CREATE TRIGGER all_unlisted AFTER DELETE ON folder WHEN old.role = 'all' BEGIN
  INSERT INTO relist SELECT DISTINCT conversation_id FROM folder JOIN held ON held.folder_id = folder.id
    JOIN message ON message.id = held.message_id WHERE folder.account_id = old.account_id;
END;
CREATE TRIGGER all_relisted AFTER UPDATE OF role ON folder WHEN (old.role IS 'all') != (new.role IS 'all') BEGIN
  INSERT INTO relist SELECT DISTINCT conversation_id FROM folder JOIN held ON held.folder_id = folder.id
    JOIN message ON message.id = held.message_id WHERE folder.account_id = new.account_id;
END;

INSERT INTO relist SELECT id FROM conversation;
