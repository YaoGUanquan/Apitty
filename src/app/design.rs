//! Local design resources are independent of the ephemeral HTTP port. Only the
//! authenticated workbench can read or change them; no generic settings API.
use super::*;
use rusqlite::params;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asset {
    id: String,
    version: u64,
    kind: String,
    name: String,
    content: String,
}

fn key(id: &str) -> Result<String> {
    ensure!(
        id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit()),
        "资源编号无效"
    );
    Ok(format!("design.{id}"))
}

fn validate(kind: &str, content: &str) -> Result<()> {
    ensure!(
        !content.trim().is_empty() && content.len() <= 65536,
        "请输入内容，最多 64 KiB"
    );
    let mut request = Request {
        url: "{{base_url}}/".into(),
        ..Default::default()
    };
    match kind {
        "markdown" => return Ok(()),
        "template" => request.description = content.into(),
        "auth" => {
            let var = content
                .strip_prefix("Bearer ")
                .or_else(|| content.strip_prefix("Basic "))
                .unwrap_or(content);
            ensure!(
                var.starts_with("{{") && var.ends_with("}}") && var.len() <= 104,
                "请使用临时变量，例如 Bearer {{{{token}}}}"
            );
            request
                .headers
                .insert("Authorization".into(), content.into());
        }
        "response" => request.response_example = content.into(),
        "model" => {
            let data: Value =
                serde_json::from_str(content).context("请使用有效的 JSON 对象或数组")?;
            ensure!(
                data.is_object() || data.is_array(),
                "模型需要 JSON 对象或数组"
            );
            request.body_type = "json".into();
            request.body = Some(content.into());
        }
        _ => bail!("未知资源类型"),
    }
    privacy::normalize(&mut request)
}

pub(super) fn handle(store: &Store, action: &str, args: Value) -> Result<Value> {
    let db = store.db()?;
    match action {
        "design_list" => {
            let mut stmt = db.prepare(
                "SELECT json_extract(value_json,'$.id'), json_extract(value_json,'$.kind'),
                        json_extract(value_json,'$.name')
                 FROM settings WHERE name GLOB 'design.*' ORDER BY 3 COLLATE NOCASE,1",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(json!({
                    "id": row.get::<_,String>(0)?,
                    "kind": row.get::<_,String>(1)?,
                    "name": row.get::<_,String>(2)?
                }))
            })?;
            Ok(json!({"items":rows.collect::<rusqlite::Result<Vec<_>>>()?}))
        }
        "design_get" => {
            let id = key(args["id"].as_str().unwrap_or_default())?;
            let data: String = db
                .query_row(
                    "SELECT value_json FROM settings WHERE name=?1",
                    [id],
                    |row| row.get(0),
                )
                .context("资源不存在，请刷新")?;
            Ok(serde_json::from_str(&data)?)
        }
        "design_delete" => {
            let id = key(args["id"].as_str().unwrap_or_default())?;
            let version = args["version"].as_u64().context("缺少资源版本")?;
            let changed = db.execute(
                "DELETE FROM settings WHERE name=?1 AND json_extract(value_json,'$.version')=?2",
                params![id, version],
            )?;
            ensure!(changed == 1, "资源已变更，请刷新后再删除");
            Ok(json!({"deleted":true}))
        }
        "design_save" => {
            let item: Asset = parse(args)?;
            let id = key(&item.id)?;
            let name = item.name.trim();
            ensure!(
                !name.is_empty()
                    && name.chars().count() <= 100
                    && !name.chars().any(char::is_control),
                "名称需为 1–100 个字符"
            );
            validate(&item.kind, &item.content)?;
            let version = item.version.checked_add(1).context("版本无效")?;
            let saved = json!({"id":item.id,"name":name,"kind":item.kind,"content":item.content,"version":version});
            let raw = saved.to_string();
            let changed = if item.version == 0 {
                db.execute(
                    "INSERT INTO settings(name,value_json) VALUES(?1,?2) ON CONFLICT(name) DO NOTHING",
                    params![id, raw],
                )?
            } else {
                db.execute(
                    "UPDATE settings SET value_json=?2 WHERE name=?1
                     AND json_extract(value_json,'$.version')=?3 AND json_extract(value_json,'$.kind')=?4",
                    params![id, raw, item.version, item.kind],
                )?
            };
            ensure!(changed == 1, "资源已变更，请重新打开后再保存");
            Ok(saved)
        }
        _ => bail!("未知资源操作"),
    }
}

pub(super) fn catalog(store: &Store, args: Value) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Filter {
        request_id: Option<i64>,
        kind: Option<String>,
        #[serde(default)]
        offset: u32,
    }
    let filter: Filter = parse(args)?;
    let db = store.db()?;
    let mut stmt = db.prepare(include_str!("case_catalog.sql"))?;
    let rows = stmt.query_map(
        params![filter.request_id, filter.offset, filter.kind],
        |r| {
            let text = |i| r.get::<_, Option<String>>(i);
            let tags: Vec<String> = text(10)?
                .map(|s| serde_json::from_str(&s))
                .transpose()
                .map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        10,
                        rusqlite::types::Type::Text,
                        Box::new(e),
                    )
                })?
                .unwrap_or_default();
            Ok(json!({
                "plan": text(0)?, "version": r.get::<_,i64>(1)?, "suite": text(2)?,
                "created": r.get::<_,i64>(3)?, "environment": text(4)?,
                "id": text(5)?, "kind": text(6)?, "name": text(7)?,
                "module": text(8)?, "priority": text(9)?, "tags": tags,
                "report": r.get::<_,Option<i64>>(11)?, "time": r.get::<_,Option<i64>>(12)?,
                "target": text(13)?, "status": text(14)?
            }))
        },
    )?;
    let mut items = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let more = items.len() > 100;
    items.truncate(100);
    Ok(json!({"items":items,"more":more}))
}
