-- Model reasoning attached to an assistant step, kept apart from the visible answer body.
ALTER TABLE messages ADD COLUMN reasoning TEXT DEFAULT '';
