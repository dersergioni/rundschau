-- Whether the common timeline shows the sources of the folder when no tag
-- narrows it. A folder that the reader reads on its own, such as the news,
-- stays out of it.
ALTER TABLE folder ADD COLUMN in_common INTEGER NOT NULL DEFAULT 1;
