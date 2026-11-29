//! Zooming into a photo at full resolution, with nothing kept on disk.
//!
//! When a device starts zooming into a picture, the original is decoded
//! once and cut into a pyramid of 256 px JPEG tiles held in memory (about a
//! third of the original file). The zoom answers as soon as the levels a
//! screen shows first are cut; the rest are cut right after, in the
//! background, and then the pixels are dropped. The browser (OpenSeadragon)
//! fetches only the tiles it shows.
//!
//! One picture per device: zooming into another one, or leaving it, frees
//! the previous pyramid at once. At most [`MAX_HELD`] pyramids exist at a
//! time and one is built at a time, so many viewers cannot exhaust memory.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use image::RgbImage;
use serde::Serialize;

use crate::thumbs::ThumbStore;

/// Side of a tile, in pixels.
pub const TILE: u32 = 256;
/// Pyramids held at once (all devices together).
pub const MAX_HELD: usize = 8;
/// A pyramid nobody fetched a tile of for this long belongs to a page that
/// is gone (closed tab, lost connection) and is dropped.
const ABANDONED: Duration = Duration::from_secs(10 * 60);
const QUALITY: u8 = 88;

/// What the browser needs to lay the tiles out.
#[derive(Debug, Clone, Serialize)]
pub struct ZoomInfo {
    pub width: u32,
    pub height: u32,
    pub tile_size: u32,
    pub max_level: u32,
}

/// Levels up to this size (longer side) are cut before the zoom answers:
/// what a screen, a HiDPI one too, shows first. The rest is cut right after,
/// in the background; a tile asked for before then is cut on the spot.
const FIRST_VIEW: u32 = 4096;

/// Tiles of one picture: `levels[l]` holds level `l` (0 = 1×1 px, the last
/// = full size), row by row. Same levels as OpenSeadragon's: level `l` is
/// the picture scaled by 2^(l - max_level), rounded up.
pub struct Pyramid {
    pub info: ZoomInfo,
    levels: Vec<Level>,
    /// The pixels of every level, kept only until all tiles are cut (or the
    /// picture is left), then dropped.
    pixels: Mutex<Option<Arc<Vec<RgbImage>>>>,
    cancelled: AtomicBool,
}

struct Level {
    cols: u32,
    rows: u32,
    tiles: Vec<OnceLock<Bytes>>,
}

impl Pyramid {
    /// A tile if it is cut already; never waits.
    pub fn ready_tile(&self, level: u32, x: u32, y: u32) -> Option<Bytes> {
        self.slot(level, x, y)?
            .get()
            .filter(|b| !b.is_empty())
            .cloned()
    }

    /// A tile, cut now if the background has not got to it yet. Blocking
    /// (a few ms); `None` outside the picture or once it was left.
    pub fn tile(&self, level: u32, x: u32, y: u32) -> Option<Bytes> {
        let slot = self.slot(level, x, y)?;
        if let Some(b) = slot.get() {
            return Some(b.clone()).filter(|b| !b.is_empty());
        }
        let pixels = self.pixels()?;
        let b = slot.get_or_init(|| encode_tile(&pixels[level as usize], x * TILE, y * TILE));
        Some(b.clone()).filter(|b| !b.is_empty())
    }

    fn slot(&self, level: u32, x: u32, y: u32) -> Option<&OnceLock<Bytes>> {
        let l = self.levels.get(level as usize)?;
        if x >= l.cols || y >= l.rows {
            return None;
        }
        l.tiles.get((y * l.cols + x) as usize)
    }

    fn pixels(&self) -> Option<Arc<Vec<RgbImage>>> {
        self.pixels
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Bytes held in tiles.
    pub fn size(&self) -> usize {
        self.levels
            .iter()
            .flat_map(|l| &l.tiles)
            .filter_map(|t| t.get())
            .map(|t| t.len())
            .sum()
    }

    /// Whether every tile is cut and the pixels are gone.
    pub fn complete(&self) -> bool {
        self.pixels().is_none()
            && self
                .levels
                .iter()
                .flat_map(|l| &l.tiles)
                .all(|t| t.get().is_some())
    }

    /// Decodes `file`, makes the levels and cuts what is shown first.
    /// `None` if it cannot be decoded.
    pub fn build(thumbs: &ThumbStore, file: &Path) -> Option<Pyramid> {
        // `into_rgb8`, not `to_rgb8`: no second copy of a 180 MB picture.
        let img = thumbs.decode_any(file)?.into_rgb8();
        Some(Self::from_image(img))
    }

    /// Makes all levels and cuts those up to [`FIRST_VIEW`]; [`finish`]
    /// cuts the rest.
    ///
    /// [`finish`]: Pyramid::finish
    pub fn from_image(img: RgbImage) -> Pyramid {
        let (width, height) = img.dimensions();
        let max_level = max_level(width, height);
        let mut pixels = Vec::with_capacity(max_level as usize + 1);
        pixels.push(img);
        for _ in 0..max_level {
            // Each level from the one above, by averaging 2×2 pixels.
            let next = halve(pixels.last().expect("one level at least"));
            pixels.push(next);
        }
        pixels.reverse();
        let levels = pixels
            .iter()
            .map(|p| {
                let (cols, rows) = (p.width().div_ceil(TILE), p.height().div_ceil(TILE));
                Level {
                    cols,
                    rows,
                    tiles: (0..cols * rows).map(|_| OnceLock::new()).collect(),
                }
            })
            .collect();
        let p = Pyramid {
            info: ZoomInfo {
                width,
                height,
                tile_size: TILE,
                max_level,
            },
            levels,
            pixels: Mutex::new(Some(Arc::new(pixels))),
            cancelled: AtomicBool::new(false),
        };
        p.cut(|img| img.width().max(img.height()) <= FIRST_VIEW);
        p
    }

    /// Cuts every tile not cut yet, then drops the pixels. Blocking; stops
    /// early once the picture is left.
    pub fn finish(&self) {
        self.cut(|_| true);
        *self.pixels.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// The picture was left: stop cutting and let the pixels go.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        *self.pixels.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// Cuts the tiles of the levels `which` picks, smallest level first, on
    /// a few threads.
    fn cut(&self, which: impl Fn(&RgbImage) -> bool) {
        let Some(pixels) = self.pixels() else { return };
        let todo: Vec<(usize, u32)> = self
            .levels
            .iter()
            .enumerate()
            .filter(|(l, _)| which(&pixels[*l]))
            .flat_map(|(l, lv)| (0..lv.cols * lv.rows).map(move |i| (l, i)))
            .filter(|&(l, i)| self.levels[l].tiles[i as usize].get().is_none())
            .collect();
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..threads().min(todo.len()) {
                s.spawn(|| {
                    loop {
                        let k = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&(l, i)) = todo.get(k) else { break };
                        if self.cancelled.load(Ordering::Relaxed) {
                            break;
                        }
                        let lv = &self.levels[l];
                        lv.tiles[i as usize].get_or_init(|| {
                            encode_tile(&pixels[l], (i % lv.cols) * TILE, (i / lv.cols) * TILE)
                        });
                    }
                });
            }
        });
    }
}

/// Threads for one picture: a few, so a zoom does not take the whole Ring.
fn threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 4)
}

/// The level at which the picture is shown at full size.
pub fn max_level(w: u32, h: u32) -> u32 {
    let m = w.max(h).max(1);
    32 - (m - 1).leading_zeros()
}

/// Size of the picture at `level`.
pub fn level_size(w: u32, h: u32, max_level: u32, level: u32) -> (u32, u32) {
    let s = 1u64 << (max_level - level);
    (
        (w as u64).div_ceil(s).max(1) as u32,
        (h as u64).div_ceil(s).max(1) as u32,
    )
}

/// The picture at half size (rounded up, like the levels): each pixel the
/// average of the up to 2×2 pixels it covers. Rows split over a few threads.
fn halve(img: &RgbImage) -> RgbImage {
    let (w, h) = img.dimensions();
    let (nw, nh) = (w.div_ceil(2).max(1), h.div_ceil(2).max(1));
    let src = img.as_raw();
    let stride = w as usize * 3;
    let row_len = nw as usize * 3;
    let mut out = vec![0u8; row_len * nh as usize];
    let per = (nh as usize).div_ceil(threads()).max(1);
    std::thread::scope(|s| {
        for (part, rows) in out.chunks_mut(per * row_len).enumerate() {
            s.spawn(move || {
                for (k, row) in rows.chunks_mut(row_len).enumerate() {
                    let y = part * per + k;
                    let y0 = (2 * y).min(h as usize - 1);
                    let y1 = (2 * y + 1).min(h as usize - 1);
                    for x in 0..nw as usize {
                        let x0 = (2 * x).min(w as usize - 1);
                        let x1 = (2 * x + 1).min(w as usize - 1);
                        for c in 0..3 {
                            let s = src[y0 * stride + x0 * 3 + c] as u16
                                + src[y0 * stride + x1 * 3 + c] as u16
                                + src[y1 * stride + x0 * 3 + c] as u16
                                + src[y1 * stride + x1 * 3 + c] as u16;
                            row[x * 3 + c] = ((s + 2) / 4) as u8;
                        }
                    }
                }
            });
        }
    });
    RgbImage::from_raw(nw, nh, out).expect("sized buffer")
}

/// The tile whose top left corner is at (`x`, `y`), as JPEG (empty if it
/// could not be encoded).
fn encode_tile(img: &RgbImage, x: u32, y: u32) -> Bytes {
    let (w, h) = img.dimensions();
    let (tw, th) = (TILE.min(w - x), TILE.min(h - y));
    let src = img.as_raw();
    let mut px = Vec::with_capacity(tw as usize * th as usize * 3);
    for row in y..y + th {
        let start = (row as usize * w as usize + x as usize) * 3;
        px.extend_from_slice(&src[start..start + tw as usize * 3]);
    }
    let mut out = Vec::new();
    match jpeg_encoder::Encoder::new(&mut out, QUALITY).encode(
        &px,
        tw as u16,
        th as u16,
        jpeg_encoder::ColorType::Rgb,
    ) {
        Ok(()) => Bytes::from(out),
        Err(e) => {
            tracing::debug!(error = %e, "zoom tile not encoded");
            Bytes::new()
        }
    }
}

/// The pyramids being zoomed into, one per device.
#[derive(Clone)]
pub struct Zoom {
    held: Arc<Mutex<HashMap<i64, Held>>>,
    /// One picture made at a time, from decoding until its last tile is
    /// cut (it holds the pixels: ~230 MB for 60 Mpx).
    building: Arc<tokio::sync::Semaphore>,
}

struct Held {
    /// File version: `{id}-{size}-{mtime_ns}`.
    key: String,
    pyramid: Arc<Pyramid>,
    used: Instant,
}

impl Drop for Held {
    fn drop(&mut self) {
        // Left (another picture, closed, abandoned): stop cutting it.
        self.pyramid.cancel();
    }
}

#[derive(Debug)]
pub enum ZoomError {
    /// Too many pictures are being zoomed into right now.
    Busy,
    /// Not a picture, or it could not be decoded.
    Undecodable,
}

impl Default for Zoom {
    fn default() -> Self {
        Self::new()
    }
}

impl Zoom {
    pub fn new() -> Self {
        Zoom {
            held: Arc::default(),
            building: Arc::new(tokio::sync::Semaphore::new(1)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<i64, Held>> {
        self.held.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The device's pyramid of `key`: the one it holds, or a new one in
    /// place of whatever it held. Answers once what is shown first is cut;
    /// the rest is cut in the background.
    pub async fn open(
        &self,
        device: i64,
        key: String,
        make: impl FnOnce() -> Option<Pyramid> + Send + 'static,
    ) -> Result<ZoomInfo, ZoomError> {
        {
            let mut held = self.lock();
            if let Some(h) = held.get_mut(&device).filter(|h| h.key == key) {
                h.used = Instant::now();
                return Ok(h.pyramid.info.clone());
            }
            // Leaving a picture for another frees it before anything else.
            held.remove(&device);
            held.retain(|_, h| h.used.elapsed() < ABANDONED);
            if held.len() >= MAX_HELD {
                return Err(ZoomError::Busy);
            }
        }
        let permit = self
            .building
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ZoomError::Busy)?;
        let pyramid = tokio::task::spawn_blocking(make)
            .await
            .ok()
            .flatten()
            .ok_or(ZoomError::Undecodable)?;
        let pyramid = Arc::new(pyramid);
        let info = pyramid.info.clone();
        {
            let mut held = self.lock();
            if held.len() >= MAX_HELD && !held.contains_key(&device) {
                return Err(ZoomError::Busy);
            }
            held.insert(
                device,
                Held {
                    key: key.clone(),
                    pyramid: pyramid.clone(),
                    used: Instant::now(),
                },
            );
        }
        tokio::task::spawn_blocking(move || {
            let t = Instant::now();
            pyramid.finish();
            tracing::debug!(device, %key, bytes = pyramid.size(), ms = t.elapsed().as_millis() as u64, "zoom tiles cut");
            drop(permit);
        });
        Ok(info)
    }

    /// The pyramid the device holds, if it is `key`.
    pub fn pyramid(&self, device: i64, key: &str) -> Option<Arc<Pyramid>> {
        let mut held = self.lock();
        let h = held.get_mut(&device).filter(|h| h.key == key)?;
        h.used = Instant::now();
        Some(h.pyramid.clone())
    }

    /// The device left the picture: free it now.
    pub fn close(&self, device: i64) {
        self.lock().remove(&device);
    }

    /// Pyramids held (for tests).
    pub fn held(&self) -> usize {
        self.lock().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_match_openseadragon() {
        // 9504×6336: 2^14 = 16384 ≥ 9504.
        assert_eq!(max_level(9504, 6336), 14);
        assert_eq!(max_level(256, 1), 8);
        assert_eq!(max_level(257, 1), 9);
        assert_eq!(max_level(1, 1), 0);
        assert_eq!(level_size(9504, 6336, 14, 14), (9504, 6336));
        assert_eq!(level_size(9504, 6336, 14, 13), (4752, 3168));
        assert_eq!(level_size(9504, 6336, 14, 0), (1, 1));
        assert_eq!(level_size(1000, 3, 10, 8), (250, 1));
    }

    #[test]
    fn pyramid_tiles_cover_every_level() {
        let img = RgbImage::from_fn(600, 300, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 7])
        });
        let p = Pyramid::from_image(img);
        p.finish();
        assert!(p.complete());
        assert_eq!(
            (p.info.width, p.info.height, p.info.max_level),
            (600, 300, 10)
        );
        // Full size: 3×2 tiles; the right column is 88 px wide.
        let t = p.tile(10, 2, 1).unwrap();
        let im = image::load_from_memory(&t).unwrap();
        assert_eq!((im.width(), im.height()), (88, 44));
        assert!(p.tile(10, 3, 0).is_none());
        assert!(p.tile(10, 0, 2).is_none());
        // Each level is half the one above, rounded up (as OpenSeadragon
        // lays them out).
        for l in 0..=10 {
            let (w, h) = level_size(600, 300, 10, l);
            let cols = w.div_ceil(TILE);
            let last = image::load_from_memory(&p.tile(l, cols - 1, h.div_ceil(TILE) - 1).unwrap())
                .unwrap();
            assert_eq!(last.width(), w - (cols - 1) * TILE, "level {l}");
        }
        // Level 9: 300×150, 2×1 tiles; level 0: one 1×1 tile.
        assert!(p.tile(9, 1, 0).is_some() && p.tile(9, 0, 1).is_none());
        let one = image::load_from_memory(&p.tile(0, 0, 0).unwrap()).unwrap();
        assert_eq!((one.width(), one.height()), (1, 1));
        assert!(p.tile(11, 0, 0).is_none());
    }

    #[test]
    fn first_view_now_the_rest_later_or_on_demand() {
        // 5000×300: levels 0..=13; level 13 (5000 px) is above FIRST_VIEW.
        let img = RgbImage::from_fn(5000, 300, |x, y| {
            image::Rgb([(x % 251) as u8, (y % 241) as u8, 9])
        });
        let p = Pyramid::from_image(img);
        assert_eq!(p.info.max_level, 13);
        assert!(
            p.ready_tile(12, 0, 0).is_some(),
            "2500 px level cut before answering"
        );
        assert!(p.ready_tile(13, 5, 0).is_none(), "full size not yet");
        // Asked for before the background got there: cut on the spot.
        let t = p.tile(13, 19, 1).unwrap();
        let im = image::load_from_memory(&t).unwrap();
        assert_eq!((im.width(), im.height()), (5000 - 19 * 256, 300 - 256));
        assert!(p.ready_tile(13, 19, 1).is_some());
        assert!(!p.complete());
        p.finish();
        assert!(p.complete(), "all cut, pixels dropped");
        assert!(p.tile(13, 5, 0).is_some());
        // Left before it was done: nothing more is cut.
        let q = Pyramid::from_image(RgbImage::new(5000, 300));
        q.cancel();
        q.finish();
        assert!(q.ready_tile(13, 5, 0).is_none() && q.tile(13, 5, 0).is_none());
    }

    #[test]
    fn halving_averages_2x2_on_threads() {
        let img = RgbImage::from_fn(1001, 777, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
        });
        let h = halve(&img);
        assert_eq!(h.dimensions(), (501, 389));
        for &(x, y) in &[(0u32, 0u32), (250, 100), (500, 388), (17, 388)] {
            for c in 0..3 {
                let px = |a: u32, b: u32| img.get_pixel(a.min(1000), b.min(776))[c] as u16;
                let want = ((px(2 * x, 2 * y)
                    + px(2 * x + 1, 2 * y)
                    + px(2 * x, 2 * y + 1)
                    + px(2 * x + 1, 2 * y + 1)
                    + 2)
                    / 4) as u8;
                assert_eq!(h.get_pixel(x, y)[c], want, "({x},{y}) channel {c}");
            }
        }
    }

    #[tokio::test]
    async fn one_picture_per_device_and_a_cap_for_all() {
        let z = Zoom::new();
        let small = || Some(Pyramid::from_image(RgbImage::new(10, 10)));
        z.open(1, "a".into(), small).await.unwrap();
        let a = z.pyramid(1, "a").unwrap();
        assert!(a.tile(4, 0, 0).is_some());
        // Another picture replaces it, and the old one stops being cut.
        z.open(1, "b".into(), small).await.unwrap();
        assert_eq!(z.held(), 1);
        assert!(z.pyramid(1, "a").is_none());
        assert!(a.cancelled.load(Ordering::Relaxed) && a.pixels().is_none());
        assert!(
            z.pyramid(2, "b").is_none(),
            "only the device that opened it"
        );
        z.close(1);
        assert_eq!(z.held(), 0);
        for d in 0..MAX_HELD as i64 {
            z.open(d, "x".into(), small).await.unwrap();
        }
        assert!(matches!(
            z.open(99, "x".into(), small).await,
            Err(ZoomError::Busy)
        ));
        // A device that holds one can still move to another picture.
        z.open(0, "y".into(), small).await.unwrap();
        assert!(matches!(
            z.open(1, "z".into(), || None).await,
            Err(ZoomError::Undecodable)
        ));
        assert_eq!(z.held(), MAX_HELD - 1);
    }
}

#[cfg(test)]
mod bench {
    /// `BIG_JPEG=… cargo test --release -p bringd zoom_bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn zoom_bench() {
        let path = std::env::var("BIG_JPEG").expect("BIG_JPEG");
        let t = std::time::Instant::now();
        let img = image::open(&path).unwrap().into_rgb8();
        let decoded = t.elapsed();
        let p = super::Pyramid::from_image(img);
        let first = t.elapsed();
        p.finish();
        println!(
            "{}x{}: decode {:?}, answer after {:?}, all tiles after {:?}, held {:.1} MB, file {:.1} MB",
            p.info.width,
            p.info.height,
            decoded,
            first,
            t.elapsed(),
            p.size() as f64 / 1e6,
            std::fs::metadata(&path).unwrap().len() as f64 / 1e6
        );
    }
}
