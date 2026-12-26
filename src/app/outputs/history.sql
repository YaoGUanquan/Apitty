-- Most recent 200 successful publications in this workspace. Shift the
-- oldest metadata entry only; exported files have a separate lifetime.
INSERT INTO settings(name, value_json) VALUES (?1, json_array(json(?2)))
ON CONFLICT(name) DO UPDATE SET value_json =
    json_insert(
        CASE WHEN json_array_length(value_json) >= 200
             THEN json_remove(value_json, '$[0]') ELSE value_json END,
        '$[#]', json(?2)
    )
