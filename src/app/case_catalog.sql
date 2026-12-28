-- Latest saved suite only. Match an execution to its suite, version and case;
-- never return the request, evidence body or the rest of the delivery metadata.
WITH latest AS (
    SELECT item_key, max(version) AS version FROM revisions WHERE kind='qa' GROUP BY item_key
), page AS MATERIALIZED (
    SELECT r.item_key, r.version, r.name, r.created_ms,
           json_extract(r.data_json,'$.environment') AS environment,
           c.key AS ordinal, c.value AS item
    FROM latest l JOIN revisions r ON r.kind='qa' AND r.item_key=l.item_key AND r.version=l.version
    CROSS JOIN json_each(r.data_json,'$.cases') c
    WHERE (?1 IS NULL OR json_extract(c.value,'$.request_id')=?1)
      AND (?3 IS NULL OR json_extract(c.value,'$.kind')=?3)
    ORDER BY r.item_key, c.key LIMIT 101 OFFSET ?2
)
SELECT p.item_key,p.version,p.name,p.created_ms,p.environment,
       json_extract(p.item,'$.id'),json_extract(p.item,'$.kind'),json_extract(p.item,'$.name'),
       json_extract(p.item,'$.module'),json_extract(p.item,'$.priority'),json_extract(p.item,'$.tags'),
       d.id,d.created_ms,d.environment,e.status
FROM page p
LEFT JOIN deliveries d ON d.id=(
    SELECT ev.delivery_id FROM evidence ev JOIN deliveries run ON run.id=ev.delivery_id
    WHERE ev.case_id=json_extract(p.item,'$.id') AND run.plan=p.item_key
      AND json_extract(run.meta,'$.version')=p.version AND run.state<>'expired'
    ORDER BY ev.delivery_id DESC LIMIT 1
)
LEFT JOIN evidence e ON e.delivery_id=d.id AND e.case_id=json_extract(p.item,'$.id')
ORDER BY p.item_key,p.ordinal
