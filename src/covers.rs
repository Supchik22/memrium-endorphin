//! Album covers for the library: found by `music_core::library::cover` (the tags, else a cover.jpg in the folder),
//! decoded and made small on a thread of their own, kept in memory and as small PNGs in ~/.cache/memrium/endorphin-covers
//! so the next start does not read the tags again. Only what is on screen is asked for.

use chebrium::app::Waker;
use chebrium::picture::Pic;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

/// Side of a cover as kept, in pixels (drawn at up to about half that, so it stays sharp at twice the scale).
pub const SIDE: u32 = 160;

enum Slot {
    Asked,
    /// the picture and the colour it gives the play button
    Done(Option<(Arc<Pic>, Option<[f32; 3]>)>),
}

pub struct Covers {
    slots: HashMap<String, Slot>,
    ask: Option<Sender<(String, PathBuf)>>,
    done: Option<Receiver<(String, Option<Vec<u8>>)>>,
}

/// One cover per album; a track with no album tag is its own.
pub fn key(artist: &str, album: &str, path: &Path) -> String {
    if album.trim().is_empty() {
        format!("file\u{1}{}", path.display())
    } else {
        format!("{}\u{1}{}", artist.trim().to_lowercase(), album.trim().to_lowercase())
    }
}

fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache"));
    base.join("memrium/endorphin-covers")
}

fn cache_file(key: &str) -> PathBuf {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    cache_dir().join(format!("{h:016x}.png"))
}

/// A square cut from the middle of the picture, `SIDE` across, with its corners rounded off (straight RGBA).
fn square(img: image::DynamicImage) -> Vec<u8> {
    let (w, h) = (img.width(), img.height());
    let s = w.min(h).max(1);
    let cut = img.crop_imm((w - s) / 2, (h - s) / 2, s, s);
    let mut px = cut.resize_exact(SIDE, SIDE, image::imageops::FilterType::Triangle).to_rgba8().into_raw();
    let n = SIDE as f32;
    let r = n * 0.14;
    for y in 0..SIDE {
        for x in 0..SIDE {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let dx = (r - fx).max(fx - (n - r)).max(0.0);
            let dy = (r - fy).max(fy - (n - r)).max(0.0);
            let cover = (r - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
            let a = &mut px[((y * SIDE + x) * 4 + 3) as usize];
            *a = (*a as f32 * cover) as u8;
        }
    }
    px
}

fn load(key: &str, path: &Path) -> Option<Vec<u8>> {
    let cached = cache_file(key);
    if let Ok(img) = image::open(&cached) {
        if img.width() == SIDE && img.height() == SIDE {
            return Some(img.to_rgba8().into_raw());
        }
    }
    let bytes = music_core::library::cover(path)?;
    let px = square(image::load_from_memory(&bytes).ok()?);
    let _ = std::fs::create_dir_all(cache_dir());
    let _ = image::save_buffer(&cached, &px, SIDE, SIDE, image::ColorType::Rgba8);
    Some(px)
}

/// The cached cover for `key` as straight RGBA `side` across, for the picture under a dragged song.
pub fn drag_picture(key: &str, side: u32) -> Option<Vec<u8>> {
    let img = image::open(cache_file(key)).ok()?;
    Some(img.resize_exact(side, side, image::imageops::FilterType::Triangle).to_rgba8().into_raw())
}

impl Covers {
    pub fn new() -> Covers {
        Covers { slots: HashMap::new(), ask: None, done: None }
    }

    pub fn start(&mut self, waker: Waker) {
        let (ask, asked) = channel::<(String, PathBuf)>();
        let (tell, done) = channel();
        std::thread::spawn(move || {
            for (key, path) in asked {
                let px = load(&key, &path);
                eprintln!("covers: loaded {:?} ({})", key.replace('\u{1}', " / "), if px.is_some() { "found" } else { "none" });
                if tell.send((key, px)).is_err() {
                    break;
                }
                waker.wake();
            }
        });
        self.ask = Some(ask);
        self.done = Some(done);
    }

    /// The cover for `key` if it is ready; asks for it (from the file at `path`) the first time.
    pub fn get(&mut self, key: &str, path: &Path) -> Option<Arc<Pic>> {
        match self.slots.get(key) {
            Some(Slot::Done(got)) => got.as_ref().map(|(pic, _)| pic.clone()),
            Some(Slot::Asked) => None,
            None => {
                if let Some(ask) = &self.ask {
                    eprintln!("covers: asked for {:?}", key.replace('\u{1}', " / "));
                    if ask.send((key.to_string(), path.to_path_buf())).is_ok() {
                        self.slots.insert(key.to_string(), Slot::Asked);
                    }
                }
                None
            }
        }
    }

    /// The colour of the cover for `key`, once [`Covers::get`] has it.
    pub fn tone(&self, key: &str) -> Option<[f32; 3]> {
        match self.slots.get(key) {
            Some(Slot::Done(Some((_, tone)))) => *tone,
            _ => None,
        }
    }

    /// Takes in what the thread finished. True when something new is ready to be drawn.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        if let Some(done) = &self.done {
            for (key, px) in done.try_iter() {
                let pic = px.map(|px| {
                    let tone = music_core::tone::tone(&px).map(|c| c.map(|x| x as f32 / 255.0));
                    (Arc::new(Pic::from_rgba(SIDE, SIDE, &px)), tone)
                });
                any |= pic.is_some();
                eprintln!("covers: taken in {:?}, redraw={}", key.replace('\u{1}', " / "), pic.is_some());
                self.slots.insert(key, Slot::Done(pic));
            }
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_key_per_album_whatever_the_case() {
        let p = Path::new("/m/a.opus");
        assert_eq!(key("Artist", "Album", p), key(" artist", "ALBUM ", Path::new("/m/b.opus")));
        assert_ne!(key("A", "", p), key("A", "", Path::new("/m/b.opus")));
    }

    #[test]
    fn the_square_has_round_corners_and_a_solid_middle() {
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(300, 200, image::Rgba([200, 10, 10, 255])));
        let px = square(img);
        assert_eq!(px.len(), (SIDE * SIDE * 4) as usize);
        assert_eq!(px[3], 0, "the corner is cut away");
        let mid = ((SIDE / 2 * SIDE + SIDE / 2) * 4) as usize;
        assert_eq!(&px[mid..mid + 4], &[200, 10, 10, 255]);
    }
}
