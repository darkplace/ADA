-- The text a user message shows and the text the model reads can differ: the legacy
-- `sendMessage(taskId, message, display)` rendered `display` and handed `message` to the model.
-- `messages.body` stays what the conversation renders; this column keeps the model's own text
-- when the two differ. Empty means "the model reads body", so every row written before this
-- migration keeps its behaviour without a rewrite.
ALTER TABLE messages ADD COLUMN model_text TEXT NOT NULL DEFAULT '';
