-- One-time workbench preference, including for existing empty workspaces.
-- The caller holds BEGIN IMMEDIATE. Never overwrite a user environment or
-- re-create the default after the user deliberately deletes it.
INSERT INTO environments(name, variables_json)
SELECT '本地环境', '{"base_url":"http://127.0.0.1:8080"}'
WHERE NOT EXISTS (SELECT 1 FROM environments)
  AND NOT EXISTS (SELECT 1 FROM settings WHERE name = 'workbench.initialized');
INSERT INTO settings(name, value_json) VALUES ('workbench.initialized', 'true')
ON CONFLICT(name) DO NOTHING;
