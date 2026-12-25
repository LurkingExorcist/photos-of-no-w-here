use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use layout::{Look, Photo};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

pub struct Store {
    db: Connection,
    dir: PathBuf,
}

pub struct Placed {
    pub id: i64,
    pub photo: Photo,
    /// Index of the island cell, `None` until the photo gets on the map.
    pub cell: Option<usize>,
}

#[derive(Serialize)]
pub struct MapPhoto {
    pub id: i64,
    pub x: i32,
    pub y: i32,
    pub taken_at: i64,
    pub title: String,
}

#[derive(Serialize)]
pub struct Map {
    pub version: i64,
    pub photos: Vec<MapPhoto>,
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        for name in ["photos", "thumbs", "tiles", "incoming"] {
            fs::create_dir_all(dir.join(name))?;
        }
        let db = Connection::open(dir.join("photos.db"))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.busy_timeout(std::time::Duration::from_secs(10))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS photos (
                id INTEGER PRIMARY KEY,
                key TEXT NOT NULL UNIQUE,
                hash BLOB NOT NULL UNIQUE,
                taken_at INTEGER NOT NULL,
                title TEXT NOT NULL,
                look BLOB NOT NULL,
                cell INTEGER,
                x INTEGER,
                y INTEGER
            ) STRICT;
            CREATE TABLE IF NOT EXISTS map (version INTEGER NOT NULL) STRICT;",
        )?;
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

    pub fn placed(&self) -> Result<Vec<Placed>> {
        let mut query = self.db.prepare(
            "SELECT id, taken_at, look, cell FROM photos ORDER BY cell IS NULL, cell, taken_at, id",
        )?;
        let rows = query.query_map([], |row| {
            let bytes: Vec<u8> = row.get(2)?;
            let mut look: Look = [0.0; _];
            for (v, b) in look.iter_mut().zip(bytes.chunks_exact(4)) {
                *v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
            let cell = row.get::<_, Option<i64>>(3)?.map(|cell| cell as usize);
            Ok(Placed { id: row.get(0)?, photo: Photo { look, taken_at: row.get(1)? }, cell })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn version(&self) -> Result<i64> {
        Ok(self.db.query_row("SELECT version FROM map", [], |r| r.get(0)).optional()?.unwrap_or(0))
    }

    /// Publishes a new map: photo ids in the order of cells.
    pub fn publish(&mut self, version: i64, cells: &[layout::Cell], ids: &[i64]) -> Result<()> {
        let tx = self.db.transaction()?;
        {
            let mut update = tx.prepare("UPDATE photos SET cell = ?, x = ?, y = ? WHERE id = ?")?;
            for (i, (cell, id)) in cells.iter().zip(ids).enumerate() {
                update.execute(params![i as i64, cell.x, cell.y, id])?;
            }
        }
        tx.execute("DELETE FROM map", [])?;
        tx.execute("INSERT INTO map VALUES (?)", [version])?;
        tx.commit()?;
        Ok(())
    }

    pub fn map(&mut self) -> Result<Map> {
        let tx = self.db.transaction()?;
        let version = tx.query_row("SELECT version FROM map", [], |r| r.get(0)).optional()?.unwrap_or(0);
        let photos = tx
            .prepare("SELECT id, x, y, taken_at, title FROM photos WHERE cell IS NOT NULL ORDER BY cell")?
            .query_map([], |r| {
                Ok(MapPhoto {
                    id: r.get(0)?,
                    x: r.get(1)?,
                    y: r.get(2)?,
                    taken_at: r.get(3)?,
                    title: r.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(Map { version, photos })
    }
}
