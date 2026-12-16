//! Локальная музыка: обход папок и теги. Блокирующий код: звать из spawn_blocking.
//!
//! Кэш — один JSON: путь → (mtime, размер, трек). Файл, у которого они не изменились,
//! не перечитывается, так что большая папка при повторном запуске не читается заново.
//! Вшитые обложки пережимаются в covers/ рядом с кэшем — только при чтении тегов, то есть у изменившихся файлов.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use image::ImageFormat;
use image::imageops::FilterType;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::picture::PictureType;
use lofty::tag::Accessor;
use serde::{Deserialize, Serialize};

pub mod matching;
pub use matching::LocalRef;

/// Только то, что умеет декодировать плеер (mp3, flac, ogg/vorbis)
const EXTENSIONS: [&str; 4] = ["mp3", "flac", "ogg", "oga"];
/// Сторона квадрата обложки в кэше: строка списка рисует её в 48 px, запас под HiDPI
const COVER_PX: u32 = 168;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LocalTrack {
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub track_number: u32,
    pub duration_ms: u32,
    /// путь к пережатой вшитой обложке в кэше; "" — в тегах картинки нет.
    /// Без serde(default): кэш старой версии не читается, и обход один раз перечитывает теги — ради обложек.
    pub cover: String,
}

#[derive(Serialize, Deserialize)]
struct CacheEntry {
    mtime: u64,
    size: u64,
    track: LocalTrack,
}

type Cache = HashMap<String, CacheEntry>;

/// Читает теги одного файла (обложку — в папку covers, если она задана); `None` — файл не открылся,
/// в список он не попадает.
type ReadTags = fn(&Path, Option<&Path>) -> Option<LocalTrack>;

/// Обходит `roots` и возвращает треки по исполнителю, альбому, номеру и названию.
/// `cache_file` — куда писать кэш обхода (без него каждый вызов читает все теги); обложки — в covers/ рядом с ним.
pub fn scan(roots: &[PathBuf], cache_file: Option<&Path>) -> Vec<LocalTrack> {
    scan_with(roots, cache_file, read_tags)
}

fn scan_with(roots: &[PathBuf], cache_file: Option<&Path>, read: ReadTags) -> Vec<LocalTrack> {
    let mut cache: Cache = cache_file
        .and_then(|file| fs::read(file).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let covers = cache_file.and_then(Path::parent).map(|dir| dir.join("covers"));
    let mut files = Vec::new();
    // один файл через пересекающиеся корни (папка и её подпапка, симлинк на папку) — одна строка:
    // сверка по каноническому пути, а в список идёт путь первого корня (не \\?\-путь canonicalize на Windows)
    let mut seen = HashSet::new();
    for root in roots {
        let Ok(real_root) = fs::canonicalize(root) else { continue };
        let mut found = Vec::new();
        walk(root, &mut found);
        for file in found {
            let real = real_root.join(file.strip_prefix(root).unwrap_or(&file));
            if seen.insert(real) {
                files.push(file);
            }
        }
    }

    let mut fresh = Cache::new();
    for file in files {
        let Ok(meta) = fs::metadata(&file) else { continue };
        let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        let key = file.to_string_lossy().into_owned();
        let entry = match cache.remove(&key) {
            // обложку из кэша могли удалить вместе с covers/ — тогда теги читаются заново
            Some(old)
                if old.mtime == mtime
                    && old.size == meta.len()
                    && (old.track.cover.is_empty() || Path::new(&old.track.cover).exists()) =>
            {
                old
            }
            _ => match read(&file, covers.as_deref()) {
                Some(track) => CacheEntry { mtime, size: meta.len(), track },
                None => continue,
            },
        };
        fresh.insert(key, entry);
    }

    if let Some(file) = cache_file {
        match serde_json::to_vec(&fresh) {
            Ok(bytes) => {
                if let Err(err) = fs::write(file, bytes) {
                    tracing::warn!("local scan cache not saved to {}: {err}", file.display());
                }
            }
            Err(err) => tracing::warn!("local scan cache not serialized: {err}"),
        }
    }

    let mut tracks: Vec<LocalTrack> = fresh.into_values().map(|entry| entry.track).collect();
    tracks.sort_by_cached_key(|t| (t.artist.to_lowercase(), t.album.to_lowercase(), t.track_number, t.title.to_lowercase()));
    tracks
}

/// Симлинки не обходим: цикл в папке не должен зависнуть обход
fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        if kind.is_dir() {
            walk(&path, out);
        } else if kind.is_file() && is_supported(&path) {
            out.push(path);
        }
    }
}

fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| EXTENSIONS.iter().any(|known| known.eq_ignore_ascii_case(ext)))
}

fn read_tags(path: &Path, covers: Option<&Path>) -> Option<LocalTrack> {
    // файлы пользователя — чужие данные: паника lofty на битом файле не должна ронять весь скан
    let file = std::panic::catch_unwind(|| lofty::read_from_path(path))
        .inspect_err(|_| tracing::warn!("tag reader panicked on {}", path.display()))
        .ok()?
        .inspect_err(|err| tracing::debug!("local file skipped {}: {err}", path.display()))
        .ok()?;
    let tag = file.primary_tag().or_else(|| file.first_tag());
    let text = |value: Option<std::borrow::Cow<'_, str>>| value.map(|v| v.trim().to_owned()).unwrap_or_default();
    let mut title = text(tag.and_then(|t| t.title()));
    if title.is_empty() {
        title = path.file_stem()?.to_string_lossy().into_owned();
    }
    let pictures = || file.tags().iter().flat_map(|t| t.pictures());
    let picture = pictures().find(|p| p.pic_type() == PictureType::CoverFront).or_else(|| pictures().next());
    let cover = match (picture, covers) {
        // декодер картинок тоже получает чужие байты: его паника не должна ронять скан
        (Some(picture), Some(dir)) => std::panic::catch_unwind(|| save_cover(picture.data(), dir))
            .inspect_err(|_| tracing::warn!("cover decoder panicked on {}", path.display()))
            .ok()
            .flatten()
            .map(|file| file.to_string_lossy().into_owned())
            .unwrap_or_default(),
        _ => String::new(),
    };
    Some(LocalTrack {
        path: path.to_string_lossy().into_owned(),
        title,
        artist: text(tag.and_then(|t| t.artist())),
        album: text(tag.and_then(|t| t.album())),
        track_number: tag.and_then(|t| t.track()).unwrap_or(0),
        duration_ms: u32::try_from(file.properties().duration().as_millis()).unwrap_or(u32::MAX),
        cover,
    })
}

/// Пережимает картинку в квадрат COVER_PX (вшитые бывают по 2–5 МБ) и пишет в `dir` под хэшем исходных байт.
/// У треков одного альбома картинка обычно одна и та же — она декодируется один раз.
fn save_cover(data: &[u8], dir: &Path) -> Option<PathBuf> {
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    let file = dir.join(format!("{:016x}.jpg", hasher.finish()));
    if file.exists() {
        return Some(file);
    }
    let image = image::load_from_memory(data)
        .inspect_err(|err| tracing::debug!("embedded cover not decoded: {err}"))
        .ok()?;
    let thumb = image.resize_to_fill(COVER_PX, COVER_PX, FilterType::Triangle).into_rgb8();
    // через временный файл: оборванная запись не должна остаться битой обложкой под готовым именем
    let tmp = file.with_extension("tmp");
    let saved = fs::create_dir_all(dir).is_ok() && thumb.save_with_format(&tmp, ImageFormat::Jpeg).is_ok();
    if !saved || fs::rename(&tmp, &file).is_err() {
        let _ = fs::remove_file(&tmp);
        tracing::warn!("cover not saved to {}", file.display());
    }
    // параллельный обход мог записать ту же картинку первым
    file.exists().then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    // por thread: os testes rodam em paralelo e um contador global misturaria as leituras
    thread_local!(static READS: Cell<usize> = const { Cell::new(0) });

    fn fake(path: &Path, _covers: Option<&Path>) -> Option<LocalTrack> {
        READS.with(|reads| reads.set(reads.get() + 1));
        let name = path.file_stem()?.to_string_lossy().into_owned();
        // "artista-album-num" no nome do arquivo, só para montar a ordenação no teste
        let mut parts = name.split('-');
        Some(LocalTrack {
            path: path.to_string_lossy().into_owned(),
            title: name.clone(),
            artist: parts.next()?.into(),
            album: parts.next()?.into(),
            track_number: parts.next()?.parse().ok()?,
            duration_ms: 1000,
            cover: String::new(),
        })
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mf-local-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn only_supported_extensions_in_subfolders_sorted_by_artist_album_number() {
        let dir = temp_dir("sorted");
        fs::create_dir_all(dir.join("sub")).unwrap();
        for name in ["b-x-2.mp3", "b-x-1.FLAC", "a-z-1.ogg", "sub/a-y-9.mp3", "a-z-2.txt", "a-z-3.m4a"] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        let titles: Vec<String> = scan_with(std::slice::from_ref(&dir), None, fake).into_iter().map(|t| t.title).collect();
        assert_eq!(titles, ["a-y-9", "a-z-1", "b-x-1", "b-x-2"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unchanged_files_come_from_the_cache_and_changed_ones_are_read_again() {
        let dir = temp_dir("cache");
        let cache = dir.join("scan.json");
        let first = dir.join("a-x-1.mp3");
        fs::write(&first, b"x").unwrap();
        fs::write(dir.join("a-x-2.mp3"), b"x").unwrap();

        assert_eq!(scan_with(std::slice::from_ref(&dir), Some(&cache), fake).len(), 2);
        assert_eq!(READS.with(Cell::get), 2);

        assert_eq!(scan_with(std::slice::from_ref(&dir), Some(&cache), fake).len(), 2);
        assert_eq!(READS.with(Cell::get), 2, "second scan reads no tags");

        fs::write(&first, b"changed size").unwrap();
        assert_eq!(scan_with(std::slice::from_ref(&dir), Some(&cache), fake).len(), 2);
        assert_eq!(READS.with(Cell::get), 3, "only the changed file is read again");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_the_reader_rejects_is_left_out() {
        let dir = temp_dir("bad");
        fs::write(dir.join("broken.mp3"), b"x").unwrap();
        assert!(scan_with(std::slice::from_ref(&dir), None, |_, _| None).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_under_overlapping_roots_is_listed_once() {
        let dir = temp_dir("roots");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a-x-1.mp3"), b"x").unwrap();
        fs::write(dir.join("sub/a-x-2.mp3"), b"x").unwrap();
        // папка, её подпапка, та же подпапка другим путём и папка, которой нет
        let roots = [dir.join("sub"), dir.clone(), dir.join("sub/../sub"), dir.join("gone")];
        let tracks = scan_with(&roots, None, fake);
        let titles: Vec<&str> = tracks.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, ["a-x-1", "a-x-2"]);
        // путь — от первого корня, где файл нашёлся
        assert_eq!(tracks[1].path, dir.join("sub").join("a-x-2.mp3").to_string_lossy());
        let _ = fs::remove_dir_all(&dir);
    }

    /// mp3 из пустых кадров MPEG-1 Layer III 128 кбит/с 44,1 кГц (417 байт) — lofty его откроет
    fn silent_mp3(path: &Path) {
        let mut frame = vec![0u8; 417];
        frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        fs::write(path, frame.repeat(20)).unwrap();
    }

    fn with_cover(path: &Path, width: u32, height: u32) {
        use lofty::config::WriteOptions;
        use lofty::picture::{MimeType, Picture};
        use lofty::tag::{Tag, TagExt, TagType};
        let mut png = Vec::new();
        image::RgbImage::from_pixel(width, height, image::Rgb([200, 30, 30]))
            .write_to(&mut std::io::Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let mut tag = Tag::new(TagType::Id3v2);
        tag.set_title("With cover".into());
        tag.push_picture(Picture::unchecked(png).pic_type(PictureType::CoverFront).mime_type(MimeType::Png).build());
        tag.save_to_path(path, WriteOptions::default()).unwrap();
    }

    #[test]
    fn embedded_cover_is_shrunk_into_the_covers_folder_once_per_picture() {
        let dir = temp_dir("covers");
        let covers = dir.join("covers");
        let (plain, first, second) = (dir.join("plain.mp3"), dir.join("one.mp3"), dir.join("two.mp3"));
        for file in [&plain, &first, &second] {
            silent_mp3(file);
        }
        with_cover(&first, 600, 400);
        with_cover(&second, 600, 400);

        assert_eq!(read_tags(&plain, Some(&covers)).unwrap().cover, "", "no picture in the tags: no cover");
        let one = read_tags(&first, Some(&covers)).unwrap();
        assert_eq!(one.title, "With cover");
        assert!(one.cover.ends_with(".jpg"), "{}", one.cover);
        let thumb = image::open(&one.cover).unwrap();
        assert_eq!((thumb.width(), thumb.height()), (COVER_PX, COVER_PX));
        assert_eq!(read_tags(&second, Some(&covers)).unwrap().cover, one.cover, "same picture, same file");
        assert_eq!(fs::read_dir(&covers).unwrap().count(), 1);
        assert_eq!(read_tags(&first, None).unwrap().cover, "", "no cache folder: nothing is written");

        // обход кладёт обложки в covers/ рядом с кэшем
        let cache_dir = dir.join("cache");
        fs::create_dir_all(&cache_dir).unwrap();
        let tracks = scan(std::slice::from_ref(&dir), Some(&cache_dir.join("scan.json")));
        assert_eq!(tracks.iter().filter(|t| t.cover.starts_with(&*cache_dir.join("covers").to_string_lossy())).count(), 2);
        let _ = fs::remove_dir_all(&dir);
    }
}
