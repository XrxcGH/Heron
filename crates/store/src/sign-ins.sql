-- What Windows calls the password or token of the account. NULL for an account without one.
ALTER TABLE account ADD COLUMN sign_in TEXT;
-- 1 from the moment the person removes the account. Its mail goes in steps, and Heron can stop in between.
ALTER TABLE account ADD COLUMN removing INTEGER NOT NULL DEFAULT 0 CHECK (removing IN (0, 1));
-- Sign-ins that Windows may have and no account uses: not used yet, or not any more. Heron deletes them when it opens the mail.
CREATE TABLE stray_sign_in (name TEXT PRIMARY KEY) STRICT, WITHOUT ROWID;
