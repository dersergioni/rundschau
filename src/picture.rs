//! The pictures of the entries, made small and kept in a folder.
//!
//! A picture is downloaded when a page first asks for it. The folder is a
//! cache: a picture that is deleted from it is downloaded again, and the
//! server deletes the pictures that it has kept for a month. An entry
//! without a picture from its feed takes the one that the page of its
//! article names.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits, RgbImage};
use reqwest::Url;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::App;
use crate::http::{self, Http, web_link_on};
use crate::text::{SIGN_PIXELS, page_picture};

const DOWNLOAD_LIMIT: usize = 12 * 1024 * 1024;
/// A picture that takes more memory than this when it is opened stays closed.
const OPENED_LIMIT: u64 = 100 * 1024 * 1024;
/// The longer side of a kept picture, in pixels.
const LONGER_SIDE: u32 = 800;
const JPEG_QUALITY: u8 = 80;
/// A page names its picture in its head, and is read this far for it.
const PAGE_LIMIT: usize = 1024 * 1024;
/// Downloads wait for the network and opening a picture for a core, and
/// each has turns of its own.
const DOWNLOADS_AT_ONCE: usize = 8;
const OPENINGS_AT_ONCE: usize = 2;
/// A download that has not finished by then has failed. A picture waits
/// less than a feed, which has the `REQUEST_WITHIN` of the client.
const DOWNLOAD_WITHIN: Duration = Duration::from_secs(10);
/// A download that failed is not tried again sooner.
const TRY_AGAIN_AFTER: Duration = Duration::from_secs(10 * 60);
/// A picture stays in the folder this long.
const KEPT_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const CLEAR_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

pub struct Pictures {
    dir: PathBuf,
    downloads: Semaphore,
    openings: Arc<Semaphore>,
    /// The number of the next file that a picture is written to before it
    /// takes its name, so that two downloads of one picture write two files.
    parts: AtomicU64,
    /// When the download from an address last failed.
    failed: Mutex<HashMap<String, Instant>>,
}

/// Why there is no picture.
pub enum Missing {
    /// The address gives none.
    Gone,
    /// The download failed and may work later.
    Later,
}

impl Pictures {
    /// The pictures of the folder, which is made when the first one is kept.
    pub fn new(dir: impl Into<PathBuf>) -> Pictures {
        Pictures {
            dir: dir.into(),
            downloads: Semaphore::new(DOWNLOADS_AT_ONCE),
            openings: Arc::new(Semaphore::new(OPENINGS_AT_ONCE)),
            parts: AtomicU64::new(0),
            failed: Mutex::new(HashMap::new()),
        }
    }

    /// The picture at `address` as a JPEG, from the folder or from the address.
    pub async fn get(&self, http: &Http, address: &str) -> Result<Vec<u8>, Missing> {
        // The file has its name from the address, so another picture of
        // the same entry is another file.
        let name = crate::hex(&Sha256::digest(address));
        let file = self.dir.join(format!("{name}.jpg"));
        if let Ok(kept) = tokio::fs::read(&file).await {
            return Ok(kept);
        }
        let (original, _) = self
            .in_turn(address, http::whole(http, address, DOWNLOAD_LIMIT))
            .await?;
        // Opening a picture takes its time and memory, and has a turn and a
        // thread of its own. The turn lasts as long as the thread, also when
        // the reader stops waiting.
        let turn = self.openings.clone().acquire_owned().await;
        let turn = turn.map_err(|_| Missing::Later)?;
        let shrinking = tokio::task::spawn_blocking(move || {
            let _turn = turn;
            shrink(&original)
        });
        let Ok(Some(small)) = shrinking.await else {
            return Err(Missing::Gone);
        };

        // Written under another name first, so that a reader never gets half a file.
        let n = self.parts.fetch_add(1, Ordering::Relaxed);
        let part = self.dir.join(format!("{name}.{n}.part"));
        if let Err(e) = self.keep(&small, &part, &file).await {
            eprintln!("pictures: cannot keep {}: {e}", file.display());
        }
        Ok(small)
    }

    /// Writes the picture to `part` in the folder and then renames it to `file`.
    async fn keep(&self, picture: &[u8], part: &Path, file: &Path) -> io::Result<()> {
        tokio::fs::create_dir_all(&self.dir).await?;
        tokio::fs::write(part, picture).await?;
        tokio::fs::rename(part, file).await
    }

    /// The address of the picture that the page at `link` names for itself,
    /// if it names one.
    pub async fn on_page(&self, http: &Http, link: &str) -> Result<Option<String>, Missing> {
        let (page, from) = match self
            .in_turn(link, http::beginning(http, link, PAGE_LIMIT))
            .await
        {
            Ok(answer) => answer,
            Err(Missing::Gone) => return Ok(None),
            Err(Missing::Later) => return Err(Missing::Later),
        };
        let named = page_picture(&String::from_utf8_lossy(&page));
        // The page may write the address from its own on.
        Ok(named.and_then(|address| web_link_on(&from, &address)))
    }

    /// What a download from `address` gives, in its turn. One that failed
    /// is not tried again at once. `download` has not started: an async call
    /// runs only when it is awaited, and it is awaited here, once the turn
    /// is taken.
    async fn in_turn(
        &self,
        address: &str,
        download: impl Future<Output = Result<(Vec<u8>, Url), http::Failure>>,
    ) -> Result<(Vec<u8>, Url), Missing> {
        let failed_lately = |at: Instant| at.elapsed() < TRY_AGAIN_AFTER;
        let failed_at = self.failed.lock().unwrap().get(address).copied();
        if failed_at.is_some_and(failed_lately) {
            return Err(Missing::Later);
        }
        let _turn = self.downloads.acquire().await.map_err(|_| Missing::Later)?;
        match tokio::time::timeout(DOWNLOAD_WITHIN, download).await {
            Ok(Ok(given)) => Ok(given),
            Ok(Err(e)) if e.gone => Err(Missing::Gone),
            _ => {
                let mut failed = self.failed.lock().unwrap();
                failed.retain(|_, at| failed_lately(*at));
                failed.insert(address.to_string(), Instant::now());
                Err(Missing::Later)
            }
        }
    }
}

/// Runs until the server stops: clears the folder of the pictures that have
/// been in it for `KEPT_FOR`.
pub async fn run(app: Arc<App>) {
    loop {
        let dir = app.pictures.dir.clone();
        let before = SystemTime::now() - KEPT_FOR;
        let cleared = tokio::task::spawn_blocking(move || clear(&dir, before));
        if let Ok(Err(e)) = cleared.await {
            eprintln!("pictures: {e}");
        }
        tokio::time::sleep(CLEAR_EVERY).await;
    }
}

/// Deletes the pictures of the folder that were written before `before`.
/// Other files stay, in case the folder holds more than the pictures.
fn clear(dir: &Path, before: SystemTime) -> io::Result<()> {
    let files = match fs::read_dir(dir) {
        Ok(files) => files,
        // No picture has been kept yet.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for file in files {
        // A file that cannot be read now is left for the next clearing.
        let Ok(file) = file else {
            continue;
        };
        let written = file.metadata().and_then(|m| m.modified());
        let old = written.is_ok_and(|at| at < before);
        let picture = file.file_name().to_str().is_some_and(is_picture);
        if !old || !picture {
            continue;
        }
        if let Err(e) = fs::remove_file(file.path()) {
            eprintln!("pictures: cannot delete {}: {e}", file.path().display());
        }
    }
    Ok(())
}

/// Whether the file of this name is a picture that the server wrote, or
/// the numbered part of one.
fn is_picture(name: &str) -> bool {
    let Some((hash, extension)) = name.split_once('.') else {
        return false;
    };
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    let part = extension
        .strip_suffix(".part")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    hash.len() == 64 && hash.bytes().all(hex) && (extension == "jpg" || part)
}

/// The picture as a JPEG that fits into a square of `LONGER_SIDE`, or
/// nothing when the bytes are no picture or the picture is a sign.
fn shrink(original: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(original))
        .with_guessed_format()
        .ok()?;
    // The decoder keeps to the limit in what it allocates for itself.
    let mut limits = Limits::default();
    limits.max_alloc = Some(OPENED_LIMIT);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    // The picture itself is allocated by `from_decoder`, which does not ask
    // the limit.
    if decoder.total_bytes() > OPENED_LIMIT {
        return None;
    }
    // A camera writes a photo as it held the sensor and notes which side is up.
    let up = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;
    if picture.width().min(picture.height()) < SIGN_PIXELS {
        return None;
    }
    // A large picture is first made small roughly, which takes little time
    // and memory, and then finely.
    let longer = picture.width().max(picture.height());
    if longer > 2 * LONGER_SIDE {
        picture = picture.thumbnail(2 * LONGER_SIDE, 2 * LONGER_SIDE);
    }
    if longer > LONGER_SIDE {
        picture = picture.resize(LONGER_SIDE, LONGER_SIDE, FilterType::CatmullRom);
    }
    // Turning makes a second picture of the same size, and comes last.
    picture.apply_orientation(up);

    let flat = on_white(&picture);
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY)
        .encode_image(&flat)
        .ok()?;
    Some(jpeg)
}

/// The picture on white. A JPEG has no transparency, and what shows through
/// becomes white.
fn on_white(picture: &DynamicImage) -> RgbImage {
    let rgba = picture.to_rgba8();
    let mut flat = RgbImage::new(rgba.width(), rgba.height());
    for (to, from) in flat.pixels_mut().zip(rgba.pixels()) {
        let alpha = u32::from(from[3]);
        for c in 0..3 {
            to[c] = ((u32::from(from[c]) * alpha + 255 * (255 - alpha)) / 255) as u8;
        }
    }
    flat
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, ImageEncoder, ImageFormat, Rgba, RgbaImage};

    fn png(width: u32, height: u32, colour: [u8; 4]) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        RgbaImage::from_pixel(width, height, Rgba(colour))
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn the_folder_is_cleared_of_what_was_written_long_ago() {
        let dir =
            std::env::temp_dir().join(format!("rundschau-test-pictures-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let now = SystemTime::now();
        clear(&dir, now).unwrap();

        fs::create_dir_all(&dir).unwrap();
        let old = KEPT_FOR + Duration::from_secs(60);
        let hash = |digit: &str| digit.repeat(64);
        for (name, age) in [
            (format!("{}.jpg", hash("a")), old),
            (format!("{}.7.part", hash("b")), old),
            (format!("{}.jpg", hash("c")), KEPT_FOR / 2),
            ("notes.txt".into(), old),
        ] {
            let file = fs::File::create(dir.join(name)).unwrap();
            file.set_modified(now - age).unwrap();
        }
        // A folder of the same name cannot be deleted, and the rest are all the same.
        let folder = dir.join(format!("{}.jpg", hash("d")));
        fs::create_dir(&folder).unwrap();
        fs::File::open(&folder)
            .unwrap()
            .set_modified(now - old)
            .unwrap();
        clear(&dir, now - KEPT_FOR).unwrap();
        let mut left: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        let kept = [hash("c") + ".jpg", hash("d") + ".jpg", "notes.txt".into()];
        assert_eq!(left, kept);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_picture_is_kept_small_and_without_transparency() {
        let jpeg = shrink(&png(1600, 400, [0, 0, 0, 0])).unwrap();
        let kept = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        assert_eq!((kept.width(), kept.height()), (800, 200));
        assert!(kept.get_pixel(400, 100).0.iter().all(|&c| c > 250));

        let as_it_is = shrink(&png(300, 200, [200, 0, 0, 255])).unwrap();
        let kept = image::load_from_memory(&as_it_is).unwrap();
        assert_eq!((kept.width(), kept.height()), (300, 200));
    }

    #[test]
    fn a_photo_stands_as_its_camera_noted() {
        // EXIF with one field: the right side of the picture is its top.
        let note = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let mut jpeg = Vec::new();
        let mut encoder = JpegEncoder::new(&mut jpeg);
        encoder.set_exif_metadata(note.to_vec()).unwrap();
        encoder.encode_image(&RgbImage::new(400, 200)).unwrap();

        let kept = image::load_from_memory(&shrink(&jpeg).unwrap()).unwrap();
        assert_eq!((kept.width(), kept.height()), (200, 400));
    }

    #[test]
    fn a_picture_that_takes_too_much_memory_stays_closed() {
        let side = 11_000;
        assert!(u64::from(side * side) > OPENED_LIMIT);
        let mut bytes = Cursor::new(Vec::new());
        GrayImage::new(side, side)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        assert!(shrink(bytes.get_ref()).is_none());
    }

    #[test]
    fn a_sign_and_what_is_no_picture_give_nothing() {
        assert!(shrink(&png(400, 16, [0, 0, 0, 255])).is_none());
        assert!(shrink(b"<html>not found</html>").is_none());
        assert!(shrink(b"").is_none());
    }
}
