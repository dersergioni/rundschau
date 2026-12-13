-- The index of the search has each word as it stands beside its stems, so
-- that the beginning of a word finds it. The server fills the empty index
-- when it starts.
DELETE FROM headline_index;
