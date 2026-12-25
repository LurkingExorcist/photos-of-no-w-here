use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use layout::{Look, Photo};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;

pub struct Store {
    db: Connection,
    dir: PathBuf,
}

pub struct Stored {
    pub id: i64,
    pub photo: Photo,
}

#[derive(Serialize)]
pub struct MapPhoto {
    pub id: i64,
    pub taken_at: i64,
    pub title: String,
}

/// Several arrangements of the same photos on the same island.
#[derive(Default, Serialize)]
pub struct Map {
    pub version: i64,
    pub cells: Vec<(i32, i32)>,
    pub photos: Vec<MapPhoto>,
    /// For every layout, indexes of photos in the order of cells.
    pub layouts: Vec<Vec<usize>>,
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        for name in ["photos", "thumbs", "tiles", "incoming"] {
            fs::create_dir_all(dir.join(name))?;
        }
        let mut db = Connection::open(dir.join("photos.db"))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.busy_timeout(std::time::Duration::from_secs(10))?;
        migrate(&mut db)?;
        Ok(Self { db, dir: dir.to_owned() })
    }

    pub fn photo_path(&self, id: i64) -> PathBuf {
        self.dir.join(format!("photos/{id}.jpg"))
    }

    pub fn thumb_path(&self, id: i64) -> PathBuf {
        self.dir.join(format!("thumbs/{id}.jpg"))
    }

    pub fn tiles_dir(&self, version: i64) -> PathBuf {
        self.dir.join(format!("tiles/{version}"))
    }

    pub fn next_id(&self) -> Result<i64> {
        Ok(self.db.query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM photos", [], |r| r.get(0))?)
    }

    pub fn has_key(&self, key: &str) -> Result<bool> {
        Ok(self.db.prepare_cached("SELECT 1 FROM photos WHERE key = ?")?.exists([key])?)
    }

    /// Returns false when the same picture is already stored under another name.
    pub fn insert(
        &self,
        id: i64,
        key: &str,
        hash: &[u8],
        taken_at: i64,
        title: &str,
        look: &Look,
    ) -> Result<bool> {
        let look: Vec<u8> = look.iter().flat_map(|v| v.to_le_bytes()).collect();
        let added = self
            .db
            .prepare_cached("INSERT OR IGNORE INTO photos (id, key, hash, taken_at, title, look) VALUES (?, ?, ?, ?, ?, ?)")?
            .execute(params![id, key, hash, taken_at, title, look])?;
        Ok(added == 1)
    }

    pub fn photos(&self) -> Result<Vec<Stored>> {
        let mut query = self.db.prepare("SELECT id, taken_at, look FROM photos ORDER BY taken_at, id")?;
        let rows = query.query_map([], |row| {
            let bytes: Vec<u8> = row.get(2)?;
            let mut look: Look = [0.0; _];
            for (v, b) in look.iter_mut().zip(bytes.chunks_exact(4)) {
                *v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
            Ok(Stored { id: row.get(0)?, photo: Photo { look, taken_at: row.get(1)? } })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Photo ids in the order of cells.
    pub fn layout(&self, layout: usize) -> Result<Vec<i64>> {
        layout_ids(&self.db, layout)
    }

    pub fn version(&self) -> Result<i64> {
        version(&self.db)
    }

    /// Publishes a new map: for every layout, photo ids in the order of cells.
    pub fn publish(&mut self, version: i64, layouts: &[Vec<i64>]) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute_batch("DELETE FROM places; DELETE FROM map;")?;
        {
            let mut insert = tx.prepare("INSERT INTO places (layout, cell, photo) VALUES (?, ?, ?)")?;
            for (layout, ids) in layouts.iter().enumerate() {
                for (cell, id) in ids.iter().enumerate() {
                    insert.execute(params![layout as i64, cell as i64, id])?;
                }
            }
        }
        tx.execute("INSERT INTO map VALUES (?)", [version])?;
        tx.commit()?;
        Ok(())
    }

    pub fn map(&mut self, layouts: usize, cells: impl Fn(usize) -> Vec<(i32, i32)>) -> Result<Map> {
        let tx = self.db.transaction()?;
        let ids = (0..layouts).map(|layout| layout_ids(&tx, layout)).collect::<Result<Vec<_>>>()?;
        if ids.iter().any(|layout| layout.is_empty() || layout.len() != ids[0].len()) {
            // Nothing is published yet, or an old database is still being redrawn.
            return Ok(Map::default());
        }
        let photos: Vec<MapPhoto> = tx
            .prepare(
                "SELECT id, taken_at, title FROM places JOIN photos ON photo = id WHERE layout = 0 ORDER BY cell",
            )?
            .query_map([], |r| Ok(MapPhoto { id: r.get(0)?, taken_at: r.get(1)?, title: r.get(2)? }))?
            .collect::<Result<_, _>>()?;
        let index: HashMap<i64, usize> = photos.iter().enumerate().map(|(i, photo)| (photo.id, i)).collect();
        let layouts = ids.iter().map(|layout| layout.iter().map(|id| index[id]).collect()).collect();
        Ok(Map { version: version(&tx)?, cells: cells(photos.len()), photos, layouts })
    }
}

fn version(db: &Connection) -> Result<i64> {
    Ok(db.query_row("SELECT version FROM map", [], |r| r.get(0)).optional()?.unwrap_or(0))
}

fn layout_ids(db: &Connection, layout: usize) -> Result<Vec<i64>> {
    let mut query = db.prepare_cached("SELECT photo FROM places WHERE layout = ? ORDER BY cell")?;
    let ids = query.query_map([layout as i64], |r| r.get(0))?.collect::<Result<_, _>>()?;
    Ok(ids)
}

fn migrate(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let schema: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if schema < 1 {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS photos (
                id INTEGER PRIMARY KEY,
                key TEXT NOT NULL UNIQUE,
                hash BLOB NOT NULL UNIQUE,
                taken_at INTEGER NOT NULL,
                title TEXT NOT NULL,
                look BLOB NOT NULL
            ) STRICT;
            CREATE TABLE IF NOT EXISTS map (version INTEGER NOT NULL) STRICT;
            CREATE TABLE places (
                layout INTEGER NOT NULL,
                cell INTEGER NOT NULL,
                photo INTEGER NOT NULL REFERENCES photos (id),
                PRIMARY KEY (layout, cell)
            ) STRICT, WITHOUT ROWID;",
        )?;
        // The first release kept its only layout, the same as the middle one now, next to the photos.
        let had_cells =
            tx.prepare("SELECT 1 FROM pragma_table_info('photos') WHERE name = 'cell'")?.exists([])?;
        if had_cells {
            tx.execute(
                "INSERT INTO places SELECT ?, cell, id FROM photos WHERE cell IS NOT NULL",
                [crate::import::DEFAULT_LAYOUT as i64],
            )?;
            tx.execute_batch(
                "ALTER TABLE photos DROP COLUMN cell;
                ALTER TABLE photos DROP COLUMN x;
                ALTER TABLE photos DROP COLUMN y;",
            )?;
        }
        tx.pragma_update(None, "user_version", 1)?;
    }
    tx.commit()?;
    Ok(())
}
