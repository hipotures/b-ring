//! Zooming into a photo at full resolution, with nothing kept on disk.
//!
//! When a device starts zooming into a picture, the original is decoded
//! once and cut into a pyramid of 256 px JPEG tiles held in memory (about
//! the size of the original file); the pixels are dropped right after. The
//! browser (OpenSeadragon) then fetches only the tiles it shows.
//!
//! One picture per device: zooming into another one, or leaving it, frees
//! the previous pyramid at once. At most [`MAX_HELD`] pyramids exist at a
//! time and one is built at a time, so many viewers cannot exhaust memory.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use image::codecs::jpeg::JpegEncoder;
use image::{GenericImageView, RgbImage};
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

/// Tiles of one picture: `levels[l]` holds level `l` (0 = 1×1 px, the last
/// = full size), row by row. Same levels as OpenSeadragon's: level `l` is
/// the picture scaled by 2^(l - max_level), rounded up.
pub struct Pyramid {
    pub info: ZoomInfo,
    levels: Vec<Level>,
}

struct Level {
    cols: u32,
    tiles: Vec<Bytes>,
}

impl Pyramid {
    pub fn tile(&self, level: u32, x: u32, y: u32) -> Option<Bytes> {
        let l = self.levels.get(level as usize)?;
        if x >= l.cols {
            return None;
        }
        l.tiles.get((y * l.cols + x) as usize).cloned()
    }

    /// Bytes held.
    pub fn size(&self) -> usize {
        self.levels.iter().flat_map(|l| &l.tiles).map(|t| t.len()).sum()
    }

    /// Decodes `file` and cuts it up. `None` if it cannot be decoded.
    pub fn build(thumbs: &ThumbStore, file: &Path) -> Option<Pyramid> {
        // `into_rgb8`, not `to_rgb8`: no second copy of a 180 MB picture.
        let img = thumbs.decode_any(file)?.into_rgb8();
        Some(Self::from_image(img))
    }

    pub fn from_image(img: RgbImage) -> Pyramid {
        let (width, height) = img.dimensions();
        let max_level = max_level(width, height);
        let mut levels: Vec<Level> = Vec::with_capacity(max_level as usize + 1);
        let mut cur = img;
        for level in (0..=max_level).rev() {
            levels.push(cut(&cur));
            if level > 0 {
                // Each level from the one above, by averaging 2×2 pixels;
                // the bigger one is dropped right after.
                cur = halve(&cur);
            }
        }
        levels.reverse();
        Pyramid {
            info: ZoomInfo {
                width,
                height,
                tile_size: TILE,
                max_level,
            },
            levels,
        }
    }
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
/// average of the up to 2×2 pixels it covers.
fn halve(img: &RgbImage) -> RgbImage {
    let (w, h) = img.dimensions();
    let (nw, nh) = (w.div_ceil(2).max(1), h.div_ceil(2).max(1));
    let src = img.as_raw();
    let stride = w as usize * 3;
    let mut out = vec![0u8; nw as usize * nh as usize * 3];
    for (y, row) in out.chunks_mut(nw as usize * 3).enumerate() {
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
    RgbImage::from_raw(nw, nh, out).expect("sized buffer")
}

/// Cuts one level into tiles, encoding them on a few threads.
fn cut(img: &RgbImage) -> Level {
    let (w, h) = img.dimensions();
    let cols = w.div_ceil(TILE);
    let rows = h.div_ceil(TILE);
    let n = (cols * rows) as usize;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 4)
        .min(n);
    let mut tiles = vec![Bytes::new(); n];
    let per = n.div_ceil(threads);
    std::thread::scope(|s| {
        for (part, chunk) in tiles.chunks_mut(per).enumerate() {
            s.spawn(move || {
                for (k, slot) in chunk.iter_mut().enumerate() {
                    let i = (part * per + k) as u32;
                    let (x, y) = ((i % cols) * TILE, (i / cols) * TILE);
                    let view = img.view(x, y, TILE.min(w - x), TILE.min(h - y)).to_image();
                    let mut out = Cursor::new(Vec::new());
                    if JpegEncoder::new_with_quality(&mut out, QUALITY)
                        .encode_image(&view)
                        .is_ok()
                    {
                        *slot = Bytes::from(out.into_inner());
                    }
                }
            });
        }
    });
    Level { cols, tiles }
}

/// The pyramids being zoomed into, one per device.
#[derive(Clone)]
pub struct Zoom {
    held: Arc<Mutex<HashMap<i64, Held>>>,
    /// One build at a time (a build holds the decoded picture: ~180 MB for
    /// 60 Mpx).
    building: Arc<tokio::sync::Semaphore>,
}

struct Held {
    /// File version: `{id}-{size}-{mtime_ns}`.
    key: String,
    pyramid: Arc<Pyramid>,
    used: Instant,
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
    /// place of whatever it held.
    pub async fn open(
        &self,
        device: i64,
        key: String,
        make: impl FnOnce() -> Option<Pyramid> + Send + 'static,
    ) -> Result<ZoomInfo, ZoomError> {
        {
            let mut held = self.lock();
            if let Some(h) = held.get_mut(&device) {
                if h.key == key {
                    h.used = Instant::now();
                    return Ok(h.pyramid.info.clone());
                }
            }
            // Leaving a picture for another frees it before anything else.
            held.remove(&device);
            held.retain(|_, h| h.used.elapsed() < ABANDONED);
            if held.len() >= MAX_HELD {
                return Err(ZoomError::Busy);
            }
        }
        let _permit = self.building.acquire().await.map_err(|_| ZoomError::Busy)?;
        let pyramid = tokio::task::spawn_blocking(make)
            .await
            .ok()
            .flatten()
            .ok_or(ZoomError::Undecodable)?;
        let info = pyramid.info.clone();
        let mut held = self.lock();
        if held.len() >= MAX_HELD && !held.contains_key(&device) {
            return Err(ZoomError::Busy);
        }
        tracing::debug!(device, %key, bytes = pyramid.size(), "zoom pyramid built");
        held.insert(
            device,
            Held {
                key,
                pyramid: Arc::new(pyramid),
                used: Instant::now(),
            },
        );
        Ok(info)
    }

    /// A tile of the picture the device holds, if it is `key`.
    pub fn tile(&self, device: i64, key: &str, level: u32, x: u32, y: u32) -> Option<Bytes> {
        let mut held = self.lock();
        let h = held.get_mut(&device).filter(|h| h.key == key)?;
        h.used = Instant::now();
        h.pyramid.tile(level, x, y)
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
        let img = RgbImage::from_fn(600, 300, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 7]));
        let p = Pyramid::from_image(img);
        assert_eq!((p.info.width, p.info.height, p.info.max_level), (600, 300, 10));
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
            let last = image::load_from_memory(&p.tile(l, cols - 1, h.div_ceil(TILE) - 1).unwrap()).unwrap();
            assert_eq!(last.width(), w - (cols - 1) * TILE, "level {l}");
        }
        // Level 9: 300×150, 2×1 tiles; level 0: one 1×1 tile.
        assert!(p.tile(9, 1, 0).is_some() && p.tile(9, 0, 1).is_none());
        let one = image::load_from_memory(&p.tile(0, 0, 0).unwrap()).unwrap();
        assert_eq!((one.width(), one.height()), (1, 1));
        assert!(p.tile(11, 0, 0).is_none());
    }

    #[tokio::test]
    async fn one_picture_per_device_and_a_cap_for_all() {
        let z = Zoom::new();
        let small = || Some(Pyramid::from_image(RgbImage::new(10, 10)));
        z.open(1, "a".into(), small).await.unwrap();
        assert!(z.tile(1, "a", 4, 0, 0).is_some());
        // Another picture replaces it.
        z.open(1, "b".into(), small).await.unwrap();
        assert_eq!(z.held(), 1);
        assert!(z.tile(1, "a", 4, 0, 0).is_none());
        assert!(z.tile(2, "b", 4, 0, 0).is_none(), "only the device that opened it");
        z.close(1);
        assert_eq!(z.held(), 0);
        for d in 0..MAX_HELD as i64 {
            z.open(d, "x".into(), small).await.unwrap();
        }
        assert!(matches!(z.open(99, "x".into(), small).await, Err(ZoomError::Busy)));
        // A device that holds one can still move to another picture.
        z.open(0, "y".into(), small).await.unwrap();
        assert!(matches!(z.open(1, "z".into(), || None).await, Err(ZoomError::Undecodable)));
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
        println!(
            "{}x{}: decode {:?}, tiles {:?}, held {:.1} MB, file {:.1} MB",
            p.info.width,
            p.info.height,
            decoded,
            t.elapsed() - decoded,
            p.size() as f64 / 1e6,
            std::fs::metadata(&path).unwrap().len() as f64 / 1e6
        );
    }
}
