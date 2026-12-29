-- The state a message's own controls keep. The legacy held `{ formState }` per task and message in
-- `localStorage` (`rea-harness.openui.<taskId>.<messageId>`), keyed by the message so a form came
-- back with the values the person had left in it. Here it belongs to the row: it is deleted with
-- the message, it reaches every view through the snapshot, and there is no second store that can
-- disagree with the transcript.
--
-- `{}` is "no state yet", so every row written before this migration keeps its behaviour and no
-- row is rewritten. The shell validates the shape (a JSON object) and the size (4 KiB) on write.
ALTER TABLE messages ADD COLUMN context_json TEXT NOT NULL DEFAULT '{}';
