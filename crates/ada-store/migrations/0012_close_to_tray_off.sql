-- `closeToTray` starts off in this port: closing the window ends the app until the panel's tray
-- menu is verified on the desktop. A stored document that still carries the legacy default (`true`,
-- written by the legacy app or by a save of the merged document) would keep hiding the window and
-- leave the app with no way out, so it is turned off once, here. The switch in Settings turns the
-- legacy behaviour back on whenever the person wants it.

UPDATE settings
SET value = json_set(value, '$.closeToTray', json('false'))
WHERE key = 'app.settings'
  AND json_valid(value)
  AND json_type(value, '$.closeToTray') = 'true';
