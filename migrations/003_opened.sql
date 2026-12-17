-- The entries whose articles a reader has opened from their cards.
CREATE TABLE opened (
    reader_id INTEGER NOT NULL REFERENCES reader (id),
    entry_id  INTEGER NOT NULL REFERENCES entry (id),
    PRIMARY KEY (reader_id, entry_id)
) WITHOUT ROWID;
