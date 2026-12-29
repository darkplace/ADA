-- Legacy strict `ask` mode is folded into Preguntar (`safety`): new writes never store `ask`,
-- and pre-existing tasks/defaults saved as `ask` must read as `safety`.

UPDATE tasks SET permission_mode = 'safety' WHERE permission_mode = 'ask';

UPDATE settings
SET value = json_set(value, '$.permissionDefaultMode', 'safety')
WHERE key = 'app.settings'
  AND json_valid(value)
  AND json_type(value, '$.permissionDefaultMode') = 'text'
  AND json_extract(value, '$.permissionDefaultMode') = 'ask';

UPDATE settings
SET value = json_set(value, '$.permissionMode', 'safety')
WHERE key = 'app.settings'
  AND json_valid(value)
  AND json_type(value, '$.permissionMode') = 'text'
  AND json_extract(value, '$.permissionMode') = 'ask';
