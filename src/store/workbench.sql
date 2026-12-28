-- Recheck under the writer lock to preserve existing environments.
INSERT INTO environments(name, variables_json)
SELECT '本地环境', '{"base_url":"http://127.0.0.1:8080"}'
WHERE NOT EXISTS (SELECT 1 FROM environments);
