//! Workbench ordering is separate from the ID cursors used by MCP and imports.
use super::{BUSY_TIMEOUT, Store};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const STALE: &str = "请求或文件夹已变更，请同步后重试";

#[derive(Default, Deserialize, Serialize)]
pub struct Layout {
    revision: u64,
    folders: Vec<String>,
    order: HashMap<String, Vec<i64>>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Create {
        name: String,
    },
    Delete {
        name: String,
        ids: Vec<i64>,
    },
    Folder {
        name: String,
        target: String,
        after: bool,
    },
    Move {
        id: i64,
        from: String,
        target: String,
        anchor: Option<i64>,
        after: bool,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    revision: u64,
    change: Change,
}

fn members(db: &Connection, name: &str) -> Result<Vec<i64>> {
    let mut stmt = db.prepare("SELECT id FROM requests WHERE collection=?1 ORDER BY id DESC")?;
    Ok(stmt
        .query_map([name], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn insert_at<T: PartialEq>(
    items: &mut Vec<T>,
    item: T,
    anchor: Option<T>,
    after: bool,
) -> Result<()> {
    items.retain(|v| v != &item);
    let index = match anchor {
        Some(value) => items.iter().position(|v| v == &value).context(STALE)? + usize::from(after),
        None => items.len(),
    };
    items.insert(index, item);
    Ok(())
}

impl Layout {
    // Freeze implicit folder positions before a move can change max(id).
    fn include_groups(&mut self, db: &Connection) -> Result<()> {
        let mut stmt = db
            .prepare("SELECT collection FROM requests GROUP BY collection ORDER BY max(id) DESC")?;
        let known: HashSet<_> = self.folders.iter().cloned().collect();
        for group in stmt.query_map([], |r| r.get::<_, String>(0))? {
            let group = group?;
            if !known.contains(&group) {
                self.folders.push(group);
            }
        }
        Ok(())
    }

    fn apply(&mut self, db: &Connection, change: Change) -> Result<()> {
        match change {
            Change::Create { name } => {
                ensure!(
                    !name.is_empty() && name.trim() == name && name.chars().count() <= 100,
                    "文件夹名称长度为 1–100 字符"
                );
                ensure!(
                    !self.folders.contains(&name) && members(db, &name)?.is_empty(),
                    "此文件夹已存在"
                );
                self.folders.insert(0, name);
            }
            Change::Delete { name, mut ids } => {
                // Require exactly the membership shown to the user at confirmation.
                ids.sort_unstable_by(|a, b| b.cmp(a));
                ensure!(
                    (!ids.is_empty() || self.folders.contains(&name)) && ids == members(db, &name)?,
                    STALE
                );
                let count = db.execute("DELETE FROM requests WHERE collection=?1", [&name])?;
                ensure!(count == ids.len(), STALE);
                self.folders.retain(|n| n != &name);
                self.order.remove(&name);
            }
            Change::Folder {
                name,
                target,
                after,
            } => {
                self.include_groups(db)?;
                ensure!(self.folders.contains(&name), STALE);
                insert_at(&mut self.folders, name, Some(target), after)?;
            }
            Change::Move {
                id,
                from,
                target,
                anchor,
                after,
            } => {
                let mut ids = members(db, &target)?;
                ensure!(!ids.is_empty() || self.folders.contains(&target), STALE);
                if from != target {
                    if !self.folders.contains(&from) || !self.folders.contains(&target) {
                        self.include_groups(db)?;
                    }
                    // Only change the folder, preserving concurrently edited request fields.
                    let count = db.execute(
                        "UPDATE requests SET collection=?1, request_json=json_set(request_json,'$.collection',?1)
                         WHERE id=?2 AND collection=?3", params![target,id,from])?;
                    ensure!(count == 1, STALE);
                    if let Some(old) = self.order.get_mut(&from) {
                        old.retain(|v| *v != id);
                    }
                } else {
                    ensure!(ids.contains(&id), STALE);
                }
                if let Some(order) = self.order.get(&target) {
                    let rank: HashMap<_, _> =
                        order.iter().enumerate().map(|(i, id)| (*id, i)).collect();
                    ids.sort_by_key(|id| rank.get(id).copied().unwrap_or(usize::MAX));
                }
                insert_at(&mut ids, id, anchor, after)?;
                self.order.insert(target, ids);
            }
        }
        Ok(())
    }
}

impl Store {
    pub fn organize(&self, edit: Edit) -> Result<()> {
        let mut db = self.db()?;
        let tx = self.begin_write(&mut db, BUSY_TIMEOUT)?;
        let raw = tx
            .query_row(
                "SELECT value_json FROM settings WHERE name='library.layout'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        let mut layout: Layout = raw
            .map(|s| serde_json::from_str(&s))
            .transpose()?
            .unwrap_or_default();
        ensure!(edit.revision == layout.revision, STALE);
        layout.apply(&tx, edit.change)?;
        layout.revision += 1;
        tx.execute(
            "INSERT INTO settings(name,value_json) VALUES('library.layout',?1)
                    ON CONFLICT(name) DO UPDATE SET value_json=excluded.value_json",
            [serde_json::to_string(&layout)?],
        )?;
        tx.commit()?;
        Ok(())
    }
}
