//! Reads photos of posts from an Instagram export, which may be split into several ZIP files.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use zip::ZipArchive;

const MAX_FILE: u64 = 100 << 20;

type Zip = ZipArchive<BufReader<File>>;

/// Where a photo lies: which ZIP file and which entry in it.
#[derive(Clone, Copy)]
pub struct Entry {
    pub zip: usize,
    pub index: usize,
}

pub struct Item {
    /// Path inside the export starting from `media/posts/`.
    pub key: String,
    pub entry: Entry,
    pub taken_at: i64,
    pub title: String,
}

#[derive(Deserialize)]
struct Post {
    #[serde(default)]
    media: Vec<Media>,
    #[serde(default)]
    title: String,
    creation_timestamp: Option<i64>,
}

#[derive(Deserialize)]
struct Media {
    #[serde(default)]
    uri: String,
    #[serde(default)]
    title: String,
    creation_timestamp: Option<i64>,
}

pub fn open(path: &PathBuf) -> Result<Zip> {
    ZipArchive::new(BufReader::new(File::open(path)?))
        .context("Файл не похож на ZIP или загружен не полностью")
}

pub fn read(zip: &mut Zip, index: usize) -> Result<Vec<u8>> {
    let file = zip.by_index(index)?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE {
        bail!("Слишком большой файл в архиве");
    }
    Ok(bytes)
}

pub fn list(paths: &[PathBuf]) -> Result<Vec<Item>> {
    let mut images = HashMap::new();
    let mut posts = Vec::new();
    for (zip, path) in paths.iter().enumerate() {
        let mut archive = open(path)?;
        // Names that cannot be decoded are not from Instagram, its paths are plain ASCII.
        let names: Vec<String> =
            archive.file_names().filter_map(|name| Some(name.ok()?.into_owned())).collect();
        for name in names {
            let Some(index) = archive.index_for_name(&name) else { continue };
            if is_posts_file(&name) {
                let bytes = read(&mut archive, index)?;
                let parsed: Vec<Post> =
                    serde_json::from_slice(&bytes).with_context(|| format!("Не удалось разобрать {name}"))?;
                posts.extend(parsed);
            } else if let Some(key) = photo_key(&name) {
                images.insert(key.to_owned(), Entry { zip, index });
            }
        }
    }

    let mut items = Vec::new();
    for post in posts {
        for media in post.media {
            let Some((key, entry)) = photo_key(&media.uri).and_then(|key| images.remove_entry(key)) else {
                continue;
            };
            let title = if media.title.is_empty() { &post.title } else { &media.title };
            items.push(Item {
                key,
                entry,
                taken_at: media.creation_timestamp.or(post.creation_timestamp).unwrap_or(0),
                title: fix_text(title),
            });
        }
    }
    if items.is_empty() {
        bail!("В архиве нет фотографий постов. Нужен экспорт Instagram в формате JSON.");
    }
    items.sort_by(|a, b| (a.taken_at, &a.key).cmp(&(b.taken_at, &b.key)));
    Ok(items)
}

fn is_posts_file(name: &str) -> bool {
    let file = name.rsplit('/').next().unwrap_or(name);
    file.strip_prefix("posts_")
        .and_then(|rest| rest.strip_suffix(".json"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn photo_key(name: &str) -> Option<&str> {
    let key = &name[name.rfind("media/posts/")?..];
    let extension = key.rsplit('.').next()?.to_ascii_lowercase();
    matches!(extension.as_str(), "jpg" | "jpeg" | "png" | "webp" | "heic").then_some(key)
}

/// Instagram writes every UTF-8 byte as a separate `\u00XX` character.
fn fix_text(text: &str) -> String {
    text.chars()
        .map(|c| u8::try_from(c as u32).ok())
        .collect::<Option<Vec<u8>>>()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_else(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_instagram_text() {
        assert_eq!(fix_text("\u{00d0}\u{0097}\u{00d0}\u{00b0}"), "За");
        assert_eq!(fix_text("Закат"), "Закат");
        assert_eq!(fix_text("caf\u{e9}"), "café");
    }

    #[test]
    fn recognises_files() {
        assert!(is_posts_file("your_instagram_activity/media/posts_1.json"));
        assert!(!is_posts_file("ads/posts_viewed.json"));
        assert_eq!(photo_key("x/media/posts/202001/a.JPG"), Some("media/posts/202001/a.JPG"));
        assert_eq!(photo_key("media/posts/202001/a.mp4"), None);
        assert_eq!(photo_key("media/stories/202001/a.jpg"), None);
    }
}
