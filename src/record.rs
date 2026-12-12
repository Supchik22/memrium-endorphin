//! The record look of the player, for music: a black disc with grooves and two bands of light that turn with it (the
//! same disc as the record in the shell's widgets), a label that is the album's cover when there is one, and a platter
//! under it. The disc is drawn per pixel into one picture a frame, from tables made once for a size; everything that
//! stands still is a static layer under it. Its colours come from the desktop's accent (the table's glow, a label with
//! no cover), on the neutral dark of the design tokens; the controls under it are the plain look's glass bar.

use super::*;
use chebrium::canvas::Canvas;
use chebrium::draw::Draw;
use chebrium::soft::{Gfx, SoftDraw};
use std::f32::consts::{PI, TAU};

/// Label radius and spindle hole, as shares of the disc's radius.
const LAB: f32 = 0.36;
const HOLE: f32 = 0.045;
/// The platter is this much wider than the disc: that box is what is drawn each frame.
const BOX: f32 = 1.07;
/// How much brighter the bands of light make the grooves where they pass.
const SHEEN: f32 = 0.36;
/// Radians a second at 33 1/3 turns a minute.
const TURN: f32 = 3.49;
/// The turn does not go faster than this however fast the song plays.
const MAX_SPEED: f32 = 1.5;
/// Steps of the angle: the bands of light are looked up by it.
const STEPS: usize = 1024;
/// While the record turns the window is drawn this often.
pub const FRAME_MS: u64 = 50;
/// The paper ring round the spindle of a label with no cover.
const PAPER: [f32; 3] = [0.95, 0.95, 0.96];

/// The name of a track as it goes on the label: a file name loses its audio extension (a tagged title is left alone).
pub(super) fn label_title(title: &str) -> &str {
    const AUDIO: [&str; 12] = ["mp3", "flac", "wav", "ogg", "opus", "m4a", "aac", "wma", "ape", "mka", "aiff", "wv"];
    match title.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && AUDIO.contains(&ext.to_ascii_lowercase().as_str()) => stem,
        _ => title,
    }
}

fn mix(a: [f32; 3], b: [f32; 3], k: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k]
}

/// Where the disc is: its box in device pixels (so the picture is copied, not resampled) and the disc in it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Geom {
    /// the box: top-left corner and side, in device pixels
    pub x: usize,
    pub y: usize,
    pub side: usize,
    /// the disc's radius in device pixels
    pub r: f32,
    pub scale: f32,
    /// the bottom edge of the box in logical pixels
    pub bottom: f32,
}

impl Geom {
    pub fn centre(&self) -> [f32; 2] {
        [(self.x as f32 + self.side as f32 / 2.0) / self.scale, (self.y as f32 + self.side as f32 / 2.0) / self.scale]
    }

    /// The box in logical pixels.
    pub fn rect(&self) -> [f32; 4] {
        [self.x as f32 / self.scale, self.y as f32 / self.scale, self.side as f32 / self.scale, self.side as f32 / self.scale]
    }

    /// Side of the square the cover is drawn at to fill the label, in logical pixels.
    pub fn label_view(&self) -> f32 {
        2.0 * LAB * self.r / self.scale
    }
}

/// What room the disc gets: the window less the top edge and what goes under it (the title, then the glass bar with
/// the seek line).
pub fn geometry(vw: f32, h: f32, scale: f32) -> Geom {
    let (top, below) = (56.0, 168.0);
    let avail = (h - top - below - 8.0).max(120.0);
    let side = avail.min(vw * 0.86).min(720.0);
    let side_px = (((side * scale).round() as usize) & !1).max(64);
    let x = (((vw * scale - side_px as f32) / 2.0).round().max(0.0)) as usize;
    let y = (((top + (avail - side_px as f32 / scale) / 2.0).max(50.0)) * scale).round() as usize;
    Geom { x, y, side: side_px, r: side_px as f32 / 2.0 / BOX, scale, bottom: y as f32 / scale + side_px as f32 / scale }
}

/// What does not move: the table, the disc's shadow and the platter. `off` is taken from every position, so the same
/// layers can be painted onto the whole window or onto the box alone.
///
/// The table is the neutral dark of the design tokens (the dark glass tint, 30 34 44) washed with the accent towards the
/// top, with a soft glow of the accent round the platter; the platter is a cool grey.
fn static_layers(d: &mut dyn Draw, vw: f32, h: f32, g: &Geom, off: [f32; 2], accent: [f32; 3]) {
    let top = mix([0.118, 0.133, 0.173], accent, 0.22);
    d.grad([-off[0], -off[1], vw, h], 0.0, top, [0.035, 0.04, 0.05], 1.0);
    let [cx, cy] = g.centre();
    let (cx, cy) = (cx - off[0], cy - off[1]);
    let (r, rb) = (g.r / g.scale, g.side as f32 / 2.0 / g.scale);
    let circle = |d: &mut dyn Draw, x: f32, y: f32, r: f32, c: [f32; 3], a: f32| d.fill([x - r, y - r, 2.0 * r, 2.0 * r], r, c, a);
    // the accent's glow, fading out in rings
    for i in 0..8 {
        let k = i as f32 / 7.0;
        circle(d, cx, cy, rb * (1.04 + 0.30 * k), accent, 0.045 * (1.0 - k));
    }
    for i in 0..3 {
        circle(d, cx, cy + 0.03 * r + i as f32 * 0.012 * r, rb * (1.0 + 0.012 * i as f32), [0.0; 3], 0.14);
    }
    // the platter: a metal rim, then a dark mat the disc lies on
    circle(d, cx, cy, rb, [0.31, 0.32, 0.35], 1.0);
    circle(d, cx, cy, rb * 0.985, [0.085, 0.09, 0.10], 1.0);
}

/// One pixel of the disc that never changes: how bright the groove is, how strongly the light bands show here, how much of
/// the pixel the disc covers and the angle of it round the centre.
#[derive(Clone, Copy, Default)]
struct Px {
    base: u8,
    env: u8,
    cov: u8,
    ang: u16,
}

/// The tables for one size, and what is under the disc (the platter, as pixels).
pub struct Disc {
    pub geom: Geom,
    /// the accent the platter's glow was painted in
    pub accent: [f32; 3],
    px: Vec<Px>,
    under: Vec<u8>,
    /// how much the light adds (0..255) at an angle from a band's middle, `SHEEN` and all
    lut: Vec<u8>,
}

impl Disc {
    pub fn new(gfx: &mut Gfx, vw: f32, h: f32, g: Geom, accent: [f32; 3]) -> Disc {
        let n = g.side;
        // what is under the disc, painted the way the window's static layers are
        let mut under = vec![0u8; n * n * 4];
        {
            let mut canvas = Canvas::new(&mut under, n, n);
            let mut sd = SoftDraw::new(&mut canvas, gfx).scaled(g.scale);
            static_layers(&mut sd, vw, h, &g, [g.x as f32 / g.scale, g.y as f32 / g.scale], accent);
        }
        let c = n as f32 / 2.0;
        let mut px = vec![Px::default(); n * n];
        for y in 0..n {
            for x in 0..n {
                let (dx, dy) = (x as f32 + 0.5 - c, y as f32 + 0.5 - c);
                let r = dx.hypot(dy);
                let cov = (g.r - r + 0.5).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let rr = r / g.r;
                let rpx = r / g.scale;
                // fine rings that catch the light a little differently, a smooth ring by the label and a lighter rim
                let mut v = 0.10 + 0.07 * (rpx * 2.1).sin() + 0.04 * (rpx * 5.7 + 1.3).sin() + 0.03 * (rpx * 0.9).sin();
                if rr < LAB * 1.55 {
                    v = 0.07;
                }
                v += 0.05 * ((rr - 0.96) / 0.04).clamp(0.0, 1.0);
                let (ux, uy) = (dx / g.r, dy / g.r);
                v += 0.05 * (1.0 - ((ux + 0.38).hypot(uy + 0.38)) / 0.9).clamp(0.0, 1.0);
                let env = ((rr - LAB * 1.2) / 0.1).clamp(0.0, 1.0) * (1.0 - ((rr - 0.93) / 0.07).clamp(0.0, 1.0));
                let ang = (((dy.atan2(dx) + PI) / TAU * STEPS as f32) as i32 & (STEPS as i32 - 1)) as u16;
                px[y * n + x] = Px { base: (v.clamp(0.0, 1.0) * 255.0) as u8, env: (env * 255.0) as u8, cov: (cov * 255.0) as u8, ang };
            }
        }
        // two bands of light, opposite each other: brightest at an angle, none between
        let lut = (0..STEPS).map(|i| (SHEEN * 255.0 * (2.0 * (i as f32 * TAU / STEPS as f32 - PI - 0.6)).cos().max(0.0).powi(5)).round() as u8).collect();
        Disc { geom: g, accent, px, under, lut }
    }

    /// The box as opaque BGRA at angle `spin`: the cover (or, without one, a coloured label with ticks) turns, and the
    /// bands of light turn with the record.
    pub fn render(&self, spin: f32, cover: Option<(&[u8], usize, usize)>, tint: [f32; 3]) -> Vec<u8> {
        let (n, g) = (self.geom.side, &self.geom);
        let mut out = self.under.clone();
        let rot = ((spin / TAU).rem_euclid(1.0) * STEPS as f32) as i32;
        for (i, p) in self.px.iter().enumerate() {
            if p.cov == 0 {
                continue;
            }
            let add = (self.lut[(p.ang as i32 - rot) as usize & (STEPS - 1)] as u32 * p.env as u32 + 127) / 255;
            let v = (p.base as u32 + add).min(255);
            let a = p.cov as u32;
            // BGR of a black that leans a little cool, as the rest of the desktop's darks
            for (c, k) in [256u32, 250, 244].into_iter().enumerate() {
                let u = out[i * 4 + c] as u32;
                out[i * 4 + c] = ((u * (255 - a) + (v * k >> 8).min(255) * a + 127) / 255) as u8;
            }
        }

        // the label
        let c = n as f32 / 2.0;
        let (rl, hole) = (LAB * g.r, HOLE * g.r);
        let (lo, hi) = ((c - rl - 2.0).floor().max(0.0) as usize, ((c + rl + 2.0).ceil() as usize).min(n));
        let (sn, cs) = spin.sin_cos();
        for y in lo..hi {
            for x in lo..hi {
                let (dx, dy) = (x as f32 + 0.5 - c, y as f32 + 0.5 - c);
                let r = dx.hypot(dy);
                let cov = (rl - r + 0.5).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let rr = r / rl;
                // RGB, 0..1
                let mut col = if r < hole {
                    [0.09, 0.08, 0.075]
                } else if let Some((px, sw, sh)) = cover {
                    // the cover turned the opposite way, then looked up with a blend of its four nearest pixels
                    let (u, v) = ((dx * cs + dy * sn) / (2.0 * rl) + 0.5, (-dx * sn + dy * cs) / (2.0 * rl) + 0.5);
                    let (fx, fy) = ((u * sw as f32 - 0.5).clamp(0.0, sw as f32 - 1.0), (v * sh as f32 - 0.5).clamp(0.0, sh as f32 - 1.0));
                    let (x0, y0) = (fx as usize, fy as usize);
                    let (x1, y1) = ((x0 + 1).min(sw - 1), (y0 + 1).min(sh - 1));
                    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
                    let at = |xx: usize, yy: usize, ch: usize| px[(yy * sw + xx) * 4 + ch] as f32 / 255.0;
                    let mut rgb = [0.0f32; 3];
                    for (k, ch) in [2usize, 1, 0].into_iter().enumerate() {
                        let top = at(x0, y0, ch) * (1.0 - tx) + at(x1, y0, ch) * tx;
                        let bot = at(x0, y1, ch) * (1.0 - tx) + at(x1, y1, ch) * tx;
                        rgb[k] = top * (1.0 - ty) + bot * ty;
                    }
                    rgb
                } else {
                    // no cover: a plain label with a band of light and ticks that turn
                    let th = dy.atan2(dx) - spin;
                    let wedge = (2.0 * (th - 0.3)).cos().max(0.0).powi(4) * 0.22;
                    let mut col = [0.0f32; 3];
                    for k in 0..3 {
                        col[k] = tint[k] * (0.88 - 0.25 * rr) + wedge;
                    }
                    if (0.80..0.90).contains(&rr) && th.rem_euclid(TAU / 12.0) < 0.07 {
                        col = [col[0] * 0.35, col[1] * 0.35, col[2] * 0.35];
                    }
                    if (0.20..0.30).contains(&rr) {
                        col = [col[0] * 0.15 + PAPER[0] * 0.85, col[1] * 0.15 + PAPER[1] * 0.85, col[2] * 0.15 + PAPER[2] * 0.85];
                    }
                    col
                };
                if r >= hole {
                    // a ring round the spindle hole, and a soft edge to the label
                    let ring = if r < hole * 2.0 { 0.55 } else { 1.0 } * (1.0 - 0.22 * ((rr - 0.9) / 0.1).clamp(0.0, 1.0));
                    for ch in col.iter_mut() {
                        *ch *= ring;
                    }
                }
                let i = (y * n + x) * 4;
                for (ch, k) in [2usize, 1, 0].into_iter().enumerate() {
                    let u = out[i + k] as f32;
                    out[i + k] = (u + (col[ch].clamp(0.0, 1.0) * 255.0 - u) * cov) as u8;
                }
            }
        }
        out
    }
}

impl Player {
    /// The window of the record look: the disc turning on its platter and the title under it (the glass bar with the
    /// controls is drawn over it as for any other music).
    pub(super) fn draw_record(&mut self, ui: &mut Ui<'_>, vw: f32, h: f32, scale: f32) {
        let g = geometry(vw, h, scale);
        // (not flowing: the record's layers are painted anew for every colour)
        let accent = self.lib.cover_colour(ui.accent, &self.cur_path);
        let tint = accent;

        // the turn: 33 1/3 turns a minute while it plays
        let dt = self.spin_clock.elapsed().as_secs_f32().min(0.1);
        self.spin_clock = Instant::now();
        let moving = self.loaded && !self.paused && !self.buffering;
        if moving {
            self.spin = (self.spin + dt * TURN * (self.speed as f32).clamp(0.25, MAX_SPEED)) % TAU;
        }
        self.spinning = moving;

        // the tables for this size (and accent)
        if self.disc.as_ref().map_or(true, |d| d.geom != g || d.accent != accent || d.under.len() != g.side * g.side * 4) {
            let gfx = self.art_gfx.get_or_insert_with(Gfx::new);
            self.disc = Some(Disc::new(gfx, vw, h, g, accent));
            self.disc_pic = None;
        }

        // the static layers: from a picture once the size is steady and the record turns
        let key = [vw.to_bits(), h.to_bits(), scale.to_bits(), accent[0].to_bits() ^ accent[1].to_bits().rotate_left(11) ^ accent[2].to_bits().rotate_left(22)];
        let mut art = self.art.as_ref().filter(|(k, _)| *k == key).map(|(_, p)| p.clone());
        if art.is_none() && self.art_seen == key && moving {
            let (pw, ph) = ((vw * scale).ceil() as usize, (h * scale).ceil() as usize);
            let mut data = vec![0u8; pw * ph * 4];
            {
                let gfx = self.art_gfx.get_or_insert_with(Gfx::new);
                let mut canvas = Canvas::new(&mut data, pw, ph);
                let mut sd = SoftDraw::new(&mut canvas, gfx).scaled(scale);
                static_layers(&mut sd, vw, h, &g, [0.0, 0.0], accent);
            }
            let pic = Arc::new(Pic::from_bgra(pw as u32, ph as u32, data, true, false));
            self.art = Some((key, pic.clone()));
            art = Some(pic);
        }
        self.art_seen = key;
        match art {
            Some(pic) => ui.picture([0.0, 0.0, vw, h], &pic, [0.0, 0.0, vw * scale, h * scale], 1.0),
            None => static_layers(&mut *ui.d, vw, h, &g, [0.0, 0.0], accent),
        }

        // the disc, drawn again only when it has turned or its label changed
        // mpv's own picture of the album when the file has one, else the cover the library found (a cover.jpg beside it)
        let cover = self.frame.as_ref().filter(|_| self.has_video).cloned().or_else(|| self.lib.cover_of(&self.cur_path));
        let step = (self.spin / TAU * STEPS as f32) as u64;
        let dkey = [step, cover.as_ref().map_or(0, |p| p.id), tint[0].to_bits() as u64 ^ (tint[1].to_bits() as u64) << 20 ^ (tint[2].to_bits() as u64) << 40, g.side as u64];
        let pic = match self.disc_pic.as_ref().filter(|(k, _)| *k == dkey) {
            Some((_, p)) => p.clone(),
            None => {
                let disc = self.disc.as_ref().unwrap();
                let px = disc.render(self.spin, cover.as_ref().map(|p| p.pixels()), tint);
                let p = Arc::new(Pic::from_bgra(g.side as u32, g.side as u32, px, true, false));
                self.disc_pic = Some((dkey, p.clone()));
                p
            }
        };
        ui.picture(g.rect(), &pic, [0.0, 0.0, g.side as f32, g.side as f32], 1.0);

        // a press on the record plays or pauses
        let [cx, cy] = g.centre();
        if ui.click && (ui.mouse[0] - cx).hypot(ui.mouse[1] - cy) < g.r / scale {
            self.toggle_pause();
        }

        // the title under it
        let title = fit(ui, label_title(&self.media_title), 20.0, true, (vw - 60.0).min(720.0));
        ui.text_raw(vw / 2.0, g.bottom + 30.0, &title, 20.0, true, [1.0; 3], 0.95, Align::Center);
        if self.playlist.len() > 1 {
            ui.text_raw(vw / 2.0, g.bottom + 50.0, &format!("{} / {}", self.plpos + 1, self.playlist.len()), 12.5, false, [1.0; 3], 0.55, Align::Center);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_disc_box_sits_on_whole_pixels_inside_the_window() {
        for (vw, h, s) in [(1100.0, 660.0, 1.0), (1100.0, 660.0, 1.25), (560.0, 360.0, 1.5), (1900.0, 1000.0, 2.0)] {
            let g = geometry(vw, h, s);
            assert_eq!(g.side % 2, 0, "an even box keeps the centre on a pixel edge");
            assert!(g.x as f32 + g.side as f32 <= vw * s + 1.0 && g.y as f32 / s + g.side as f32 / s <= h, "{vw}x{h}@{s}: {g:?}");
            assert!(g.r * 2.0 < g.side as f32, "the platter shows round the disc");
        }
    }

    #[test]
    fn the_label_view_is_a_share_of_the_disc() {
        let g = geometry(1100.0, 660.0, 1.25);
        assert!((g.label_view() * g.scale / 2.0 / g.r - LAB).abs() < 1e-4);
    }

    #[test]
    fn a_label_drops_the_audio_extension_only() {
        assert_eq!(label_title("Midnight Tape.wav"), "Midnight Tape");
        assert_eq!(label_title("Song v1.2"), "Song v1.2");
        assert_eq!(label_title("Mr. Brightside"), "Mr. Brightside");
        assert_eq!(label_title("a.FLAC"), "a");
        assert_eq!(label_title(".mp3"), ".mp3");
    }

    #[test]
    fn the_table_takes_the_accent_and_not_brown() {
        let g = geometry(400.0, 400.0, 1.0);
        let (blue, red) = (Disc::new(&mut Gfx::new(), 400.0, 400.0, g, [0.2, 0.5, 1.0]), Disc::new(&mut Gfx::new(), 400.0, 400.0, g, [1.0, 0.3, 0.2]));
        // a corner of the box: the table with the glow on it
        let px = |d: &Disc| { let p = &d.under[0..4]; (p[2] as i32, p[1] as i32, p[0] as i32) };
        let ((br, _, bb), (rr, _, rb)) = (px(&blue), px(&red));
        assert!(bb > br, "a blue accent makes the table blue: {:?}", px(&blue));
        assert!(rr > rb, "a red accent makes it red: {:?}", px(&red));
    }

    #[test]
    fn the_bands_of_light_come_in_a_pair() {
        let d = Disc::new(&mut Gfx::new(), 400.0, 400.0, geometry(400.0, 400.0, 1.0), [0.3, 0.6, 0.9]);
        let (a, b) = (d.lut[100] as i32, d.lut[100 + STEPS / 2] as i32);
        assert!((a - b).abs() <= 1, "{a} vs {b}");
        assert!(d.lut.iter().cloned().max().unwrap() as f32 > 0.95 * SHEEN * 255.0);
    }

    #[test]
    fn turning_the_record_moves_the_light_and_the_label() {
        let d = Disc::new(&mut Gfx::new(), 400.0, 400.0, geometry(400.0, 400.0, 1.0), [0.3, 0.6, 0.9]);
        let (a, b) = (d.render(0.0, None, [0.9, 0.4, 0.2]), d.render(0.6, None, [0.9, 0.4, 0.2]));
        assert_eq!(a.len(), d.geom.side * d.geom.side * 4);
        assert_ne!(a, b);
        // the same angle gives the same picture
        assert_eq!(a, d.render(0.0, None, [0.9, 0.4, 0.2]));
        // everything is opaque
        assert!(a.chunks_exact(4).all(|p| p[3] == 255));
    }
}
