use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result};
use image::RgbImage;
use layout::{Cell, Options};
use rayon::prelude::*;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::store::Store;
use crate::{archive, pictures};

const ISLAND: u64 = 3;
/// How much time matters in each layout that visitors can choose, from colour only to time first.
pub const LAYOUTS: [f32; 5] = [0.0, 0.2, 0.4, 0.7, 1.0];
pub const DEFAULT_LAYOUT: usize = 2;
/// Pixels per photo and photos per tile side on each zoom level; a tile is always 1024 pixels wide.
const LEVELS: [(u32, i32); 3] = [(32, 32), (128, 8), (512, 2)];

#[derive(Clone, Default, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
    #[default]
    Idle,
    Reading {
        done: usize,
        total: usize,
    },
    Drawing {
        done: usize,
        total: usize,
    },
    Done {
        added: usize,
        skipped: usize,
        total: usize,
    },
    Failed {
        message: String,
    },
}

pub fn incoming(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut paths: Vec<PathBuf> =
        fs::read_dir(dir.join("incoming"))?.map(|entry| entry.map(|e| e.path())).collect::<Result<_, _>>()?;
    paths.retain(|path| path.extension().is_some_and(|e| e == "zip"));
    paths.sort();
    Ok(paths)
}

/// Deletes uploaded archives, also unfinished ones.
pub fn clear(dir: &Path) -> Result<()> {
    for entry in fs::read_dir(dir.join("incoming"))? {
        fs::remove_file(entry?.path())?;
    }
    Ok(())
}

pub fn cells(photos: usize) -> Vec<Cell> {
    layout::island(photos, ISLAND)
}

/// Whether some photos are missing from the map, for example after an update of the server.
pub fn is_outdated(dir: &Path) -> Result<bool> {
    let store = Store::open(dir)?;
    let photos = store.photos()?.len();
    for layout in 0..LAYOUTS.len() {
        if store.layout(layout)?.len() != photos {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn refresh(dir: &Path, status: &Mutex<Status>) -> Status {
    let set = |value| *status.lock().unwrap() = value;
    match Store::open(dir).and_then(|mut store| redraw(&mut store, &set)) {
        Ok(_) => Status::Idle,
        Err(error) => {
            tracing::error!("cannot redraw the map: {error:#}");
            Status::Failed { message: error.to_string() }
        }
    }
}

/// Imports the uploaded archives and redraws the map. The archives are deleted either way.
pub fn run(dir: &Path, status: &Mutex<Status>) -> Status {
    let set = |value| *status.lock().unwrap() = value;
    let result = import(dir, &set);
    if let Err(error) = clear(dir) {
        tracing::warn!("cannot delete archives: {error}");
    }
    result.unwrap_or_else(|error| {
        tracing::error!("import failed: {error:#}");
        Status::Failed { message: error.to_string() }
    })
}

fn import(dir: &Path, set: &(dyn Fn(Status) + Sync)) -> Result<Status> {
    let mut store = Store::open(dir)?;
    let paths = incoming(dir)?;
    let mut items = archive::list(&paths)?;
    let known: Vec<bool> = items.iter().map(|item| store.has_key(&item.key)).collect::<Result<_>>()?;
    let mut known = known.into_iter();
    items.retain(|_| !known.next().unwrap());

    let first = store.next_id()?;
    let (total, done) = (items.len(), AtomicUsize::new(0));
    set(Status::Reading { done: 0, total });
    let (photos_dir, thumbs_dir) = (dir.join("photos"), dir.join("thumbs"));
    let results: Vec<_> = items
        .par_iter()
        .enumerate()
        .map_init(HashMap::new, |zips, (i, item)| {
            let name = format!("{}.jpg", first + i as i64);
            let result = (|| {
                let zip = match zips.entry(item.entry.zip) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(archive::open(&paths[item.entry.zip])?)
                    }
                };
                let bytes = archive::read(zip, item.entry.index)?;
                let look = pictures::import(&bytes, &photos_dir.join(&name), &thumbs_dir.join(&name))?;
                anyhow::Ok((Sha256::digest(&bytes), look))
            })();
            set(Status::Reading { done: done.fetch_add(1, Ordering::Relaxed) + 1, total });
            result
        })
        .collect();

    let (mut added, mut skipped) = (0, 0);
    for (i, (item, result)) in items.iter().zip(results).enumerate() {
        let id = first + i as i64;
        let stored = match result {
            Ok((hash, look)) => store.insert(id, &item.key, &hash, item.taken_at, &item.title, &look)?,
            Err(error) => {
                tracing::warn!("{}: {error:#}", item.key);
                skipped += 1;
                false
            }
        };
        if stored {
            added += 1;
        } else {
            let _ = fs::remove_file(store.photo_path(id));
            let _ = fs::remove_file(store.thumb_path(id));
        }
    }

    let total = redraw(&mut store, set)?;
    Ok(Status::Done { added, skipped, total })
}

fn redraw(store: &mut Store, set: &(dyn Fn(Status) + Sync)) -> Result<usize> {
    let stored = store.photos()?;
    let index: HashMap<i64, usize> = stored.iter().enumerate().map(|(i, s)| (s.id, i)).collect();
    let photos: Vec<_> = stored.iter().map(|s| s.photo.clone()).collect();
    let old: Vec<Vec<usize>> = (0..LAYOUTS.len())
        .map(|layout| Ok(store.layout(layout)?.iter().map(|id| index[id]).collect()))
        .collect::<Result<_>>()?;
    if old.iter().all(|order| order.len() == photos.len()) {
        return Ok(photos.len());
    }

    let cells = cells(photos.len());
    let current = store.version()?;
    let version = current + 1;
    let tiles = store.tiles_dir(version);
    let _ = fs::remove_dir_all(&tiles);
    let mut layouts = Vec::new();
    for (i, (order, time_weight)) in old.into_iter().zip(LAYOUTS).enumerate() {
        set(Status::Drawing { done: i, total: LAYOUTS.len() });
        let options = Options { time_weight, ..Options::default() };
        let order = if order.len() == photos.len() {
            order
        } else if photos.len() - order.len() > order.len() {
            // Mostly new photos deserve a new map: extending keeps the old ones where they are.
            layout::arrange(&photos, &cells, options, |_, _| {})
        } else {
            layout::extend(&photos, &cells, &order, options)
        };
        let ids: Vec<i64> = order.iter().map(|&photo| stored[photo].id).collect();
        draw_tiles(store, &tiles.join(i.to_string()), &cells, &ids)?;
        layouts.push(ids);
    }
    store.publish(version, &layouts)?;
    // The previous version stays for people who have the map open.
    let _ = fs::remove_dir_all(store.tiles_dir(current - 1));
    Ok(photos.len())
}

fn draw_tiles(store: &Store, dir: &Path, cells: &[Cell], ids: &[i64]) -> Result<()> {
    let thumbs: HashMap<i64, PathBuf> = ids.iter().map(|&id| (id, store.thumb_path(id))).collect();
    let mut pictures: HashMap<i64, RgbImage> = HashMap::new();
    for (level, &(size, side)) in LEVELS.iter().enumerate().rev() {
        let out = dir.join(level.to_string());
        fs::create_dir_all(&out)?;
        let mut groups: HashMap<(i32, i32), Vec<(Cell, i64)>> = HashMap::new();
        for (cell, &id) in cells.iter().zip(ids) {
            groups.entry((cell.x.div_euclid(side), cell.y.div_euclid(side))).or_default().push((*cell, id));
        }
        // Each level is drawn from the previous one, only the largest reads files.
        let smaller = LEVELS[level.saturating_sub(1)].0;
        let drawn: Vec<Vec<(i64, RgbImage)>> = groups
            .par_iter()
            .map(|((x, y), group)| {
                let loaded: Vec<(Cell, i64, RgbImage)> = group
                    .iter()
                    .map(|&(cell, id)| {
                        let picture = match pictures.get(&id) {
                            Some(picture) => picture.clone(),
                            None => image::open(&thumbs[&id])
                                .with_context(|| format!("thumbnail {id}"))?
                                .into_rgb8(),
                        };
                        Ok((cell, id, picture))
                    })
                    .collect::<Result<_>>()?;
                let tile = pictures::tile(
                    side as u32,
                    size,
                    loaded
                        .iter()
                        .map(|(c, _, p)| (c.x.rem_euclid(side) as u32, c.y.rem_euclid(side) as u32, p)),
                )?;
                pictures::save(&tile, &out.join(format!("{x}_{y}.jpg")), 82)?;
                Ok(loaded.into_iter().map(|(_, id, p)| (id, pictures::shrink(&p, smaller))).collect())
            })
            .collect::<Result<_>>()?;
        pictures = drawn.into_iter().flatten().collect();
    }
    Ok(())
}
