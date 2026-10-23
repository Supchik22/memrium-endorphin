//! The cassette look of the player, for music: a tape case with a label (the title in ink), a window with two reels that
//! turn and hand the tape from one to the other as the song goes, and a row of deck keys under it. Everything is drawn
//! from rectangles and circles in "cassette units": a case is 100 units wide and 63 tall.

use super::*;
use chebrium::canvas::Canvas;
use chebrium::draw::Draw;
use chebrium::soft::{Gfx, SoftDraw};

/// Case colour and the colour of the stripe on its label; a track gets one by its title, so a playlist is a shelf.
pub(super) const CASES: [([f32; 3], [f32; 3]); 6] = [
    ([0.17, 0.17, 0.19], [0.93, 0.45, 0.13]),
    ([0.90, 0.86, 0.76], [0.80, 0.22, 0.18]),
    ([0.74, 0.18, 0.16], [0.16, 0.14, 0.14]),
    ([0.13, 0.52, 0.53], [0.95, 0.55, 0.15]),
    ([0.19, 0.34, 0.68], [0.96, 0.78, 0.20]),
    ([0.92, 0.55, 0.16], [0.30, 0.17, 0.10]),
];
pub(super) const PAPER: [f32; 3] = [0.95, 0.92, 0.82];
const INK: [f32; 3] = [0.14, 0.12, 0.12];
/// Height of the case over its width.
const ASPECT: f32 = 0.63;
/// Tape rolls, in units: the bare hub, the least tape left on a reel and the most.
const HUB: f32 = 4.4;
const ROLL_MIN: f32 = 5.2;
const ROLL_MAX: f32 = 9.0;
const REEL_Y: f32 = 33.0;
const REEL_X: [f32; 2] = [35.0, 65.0];
/// Radians a second of a reel with a half-full roll: about two thirds of a turn, as a real one. At the fastest (the
/// thinnest roll, 4x speed) a frame at `FRAME_MS` turns it less than half a tooth, so the teeth never seem to run back.
const REEL_SPEED: f32 = 4.5;
pub const FRAME_MS: u64 = 50;
/// The reels do not turn faster than this however fast the song plays (at the fastest a frame is under half a tooth).
const MAX_TURN_SPEED: f32 = 1.5;

/// The name of a track as it goes on the label: a file name loses its audio extension (a tagged title is left alone).
pub(super) fn label_title(title: &str) -> &str {
    const AUDIO: [&str; 12] = ["mp3", "flac", "wav", "ogg", "opus", "m4a", "aac", "wma", "ape", "mka", "aiff", "wv"];
    match title.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && AUDIO.contains(&ext.to_ascii_lowercase().as_str()) => stem,
        _ => title,
    }
}

/// Which case a title is put in.
pub(super) fn case_for(title: &str) -> usize {
    title.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32)) as usize % CASES.len()
}

/// Radii (left, right) of the two rolls when the song is `f` of the way through: the tape is the same amount all the
/// time, it only moves from the left reel to the right one (so the area, not the radius, changes evenly).
pub fn roll_radii(f: f32) -> (f32, f32) {
    let f = f.clamp(0.0, 1.0);
    let (lo, hi) = (ROLL_MIN * ROLL_MIN, ROLL_MAX * ROLL_MAX);
    ((lo + (1.0 - f) * (hi - lo)).sqrt(), (lo + f * (hi - lo)).sqrt())
}

fn circle(ui: &mut Ui<'_>, cx: f32, cy: f32, r: f32, c: [f32; 3], a: f32) {
    ui.fill([cx - r, cy - r, 2.0 * r, 2.0 * r], r, c, a);
}

pub(super) fn shade(c: [f32; 3], k: f32) -> [f32; 3] {
    [(c[0] * k).min(1.0), (c[1] * k).min(1.0), (c[2] * k).min(1.0)]
}

/// One reel: the roll of tape, and the hub with its six teeth and a mark that shows which way it turns.
fn reel(ui: &mut Ui<'_>, u: f32, (cx, cy): (f32, f32), roll: f32, angle: f32, mark: [f32; 3]) {
    circle(ui, cx, cy, roll * u + 0.4 * u, [0.07, 0.05, 0.04], 1.0);
    circle(ui, cx, cy, roll * u, [0.30, 0.20, 0.15], 1.0);
    circle(ui, cx, cy, (roll - 0.9) * u, [0.25, 0.16, 0.12], 1.0);
    circle(ui, cx, cy, HUB * u, [0.90, 0.90, 0.87], 1.0);
    circle(ui, cx, cy, HUB * 0.72 * u, [0.09, 0.09, 0.10], 1.0);
    for k in 0..6 {
        let a = angle + k as f32 * std::f32::consts::TAU / 6.0;
        circle(ui, cx + a.cos() * HUB * 0.66 * u, cy - a.sin() * HUB * 0.66 * u, 0.55 * u, [0.90, 0.90, 0.87], 1.0);
    }
    circle(ui, cx + angle.cos() * HUB * 0.86 * u, cy - angle.sin() * HUB * 0.86 * u, 0.45 * u, mark, 1.0);
}

/// Where the static parts go (window logical pixels): everything the baked picture is made from.
struct Layout {
    vw: f32,
    h: f32,
    bx: f32,
    by: f32,
    case_w: f32,
    u: f32,
    body: [f32; 3],
    stripe: [f32; 3],
}

impl Layout {
    /// The window with the reels.
    fn window(&self) -> [f32; 4] {
        [self.bx + 21.0 * self.u, self.by + 23.5 * self.u, 58.0 * self.u, 19.0 * self.u]
    }
}

/// Everything of the cassette that stands still: the table, the shadow, the case with its screws, the label's paper,
/// stripe and ruled line, the dark window, the tape between the reels and the foot of the case.
fn static_layers(d: &mut dyn Draw, l: &Layout) {
    let Layout { vw, h, bx, by, case_w, u, body, stripe } = *l;
    d.grad([0.0, 0.0, vw, h], 0.0, [0.17, 0.12, 0.10], [0.06, 0.045, 0.045], 1.0);
    // the case, with a shadow on the table
    let case_h = case_w * ASPECT;
    for i in 0..3 {
        let g = i as f32 * 2.0 * u;
        d.fill([bx - g * 0.4, by + 1.5 * u - g * 0.1, case_w + g * 0.8, case_h + g], 3.5 * u + g * 0.4, [0.0; 3], 0.16);
    }
    d.grad([bx, by, case_w, case_h], 3.5 * u, shade(body, 1.12), shade(body, 0.80), 1.0);
    d.fill([bx + 1.0 * u, by + 0.5 * u, case_w - 2.0 * u, 0.5 * u], 0.3 * u, [1.0; 3], 0.20);
    for (sx, sy) in [(3.2, 3.2), (96.8, 3.2), (3.2, 59.8), (96.8, 59.8)] {
        let r = 1.4 * u;
        d.fill([bx + sx * u - r, by + sy * u - r, 2.0 * r, 2.0 * r], r, [0.72, 0.72, 0.70], 0.95);
        // a cross slot, so it does not read as a window button
        for (dx, dy) in [(1.5, 0.3), (0.3, 1.5)] {
            d.fill([bx + (sx - dx / 2.0) * u, by + (sy - dy / 2.0) * u, dx * u, dy * u], 0.1 * u, [0.25, 0.25, 0.25], 0.9);
        }
    }
    // the label: paper, a stripe on top, a ruled line for the title
    d.fill([bx + 5.0 * u, by + 4.5 * u, 90.0 * u, 41.5 * u], 1.6 * u, PAPER, 1.0);
    d.fill([bx + 5.0 * u, by + 4.5 * u, 90.0 * u, 6.2 * u], 1.6 * u, stripe, 1.0);
    d.fill([bx + 5.0 * u, by + 7.0 * u, 90.0 * u, 3.7 * u], 0.0, stripe, 1.0);
    d.fill([bx + 9.0 * u, by + 20.0 * u, 82.0 * u, 0.28 * u], 0.0, INK, 0.22);
    // the window, and the tape that runs under the reels
    d.fill(l.window(), 2.6 * u, [0.04, 0.04, 0.05], 0.94);
    d.fill([bx + REEL_X[0] * u, by + (REEL_Y + 8.7) * u, (REEL_X[1] - REEL_X[0]) * u, 0.5 * u], 0.0, [0.36, 0.23, 0.16], 1.0);
    // the foot of the case: two holes and two slots in a dark bay
    d.fill([bx + 22.0 * u, by + 47.5 * u, 56.0 * u, 12.6 * u], 3.2 * u, [0.0; 3], 0.38);
    for x in [30.0, 70.0] {
        let r = 2.4 * u;
        d.fill([bx + x * u - r, by + 54.0 * u - r, 2.0 * r, 2.0 * r], r, [0.05, 0.05, 0.06], 0.95);
    }
    for x in [44.0, 52.5] {
        d.fill([bx + x * u, by + 50.5 * u, 3.5 * u, 5.5 * u], 0.5 * u, [0.05, 0.05, 0.06], 0.95);
    }
}

/// A deck key: a round button of dark glass with a thin light rim, in the look of the rest of the desktop. The play key
/// (`tint`) is a bigger disc of its own colour with a glow; `on` lights a key of something that is switched on (repeat,
/// the list) in the accent colour. It swells a little under the pointer and sinks when pressed.
pub(super) fn deck_key(ui: &mut Ui<'_>, r: [f32; 4], icon: &str, on: bool, tint: Option<[f32; 3]>) -> bool {
    let (cx, cy) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    let hov = ui.hit(r);
    let key = ui.id() * 64;
    let wash = ui.ease(key, if hov { 1.0 } else { 0.0 }, 20.0);
    let press = ui.ease(key + 1, if hov && ui.held { 1.0 } else { 0.0 }, 32.0);
    let accent = ui.accent;
    let rad = (if tint.is_some() { 25.0 } else { 21.0 }) + 1.2 * wash - 1.8 * press;
    // a soft shadow under it
    circle(ui, cx, cy + 3.0, rad + 2.0, [0.0; 3], 0.14);
    circle(ui, cx, cy + 1.6, rad + 0.6, [0.0; 3], 0.30);
    match tint {
        Some(c) => {
            circle(ui, cx, cy, rad + 6.0, c, 0.10 + 0.08 * wash);
            circle(ui, cx, cy, rad + 3.0, c, 0.14 + 0.08 * wash);
            ui.grad([cx - rad, cy - rad, 2.0 * rad, 2.0 * rad], rad, shade(c, 1.22), shade(c, 0.78), 1.0);
            ui.fill([cx - rad * 0.66, cy - rad * 0.94, rad * 1.32, rad * 0.78], rad * 0.5, [1.0; 3], 0.20);
            ui.glyph(cx + if icon == "play" { 1.5 } else { 0.0 }, cy, 24.0, icon, [1.0; 3], 1.0);
        }
        None => {
            // the rim: light, a little lighter under the pointer, the accent when the key is on
            if on {
                circle(ui, cx, cy, rad + 1.6, accent, 0.85);
            } else {
                circle(ui, cx, cy, rad + 0.9, [1.0; 3], 0.10 + 0.12 * wash);
            }
            ui.grad([cx - rad, cy - rad, 2.0 * rad, 2.0 * rad], rad, [0.30 + 0.05 * wash, 0.30 + 0.05 * wash, 0.34 + 0.05 * wash], [0.15, 0.15, 0.18], 1.0);
            ui.fill([cx - rad * 0.62, cy - rad * 0.92, rad * 1.24, rad * 0.7], rad * 0.5, [1.0; 3], 0.07 + 0.05 * wash);
            ui.glyph(cx, cy, 19.0, icon, if on { accent } else { [1.0; 3] }, 0.80 + 0.20 * wash);
        }
    }
    ui.click && hov
}

impl Player {
    /// The static layers painted once into a picture of the window's size in device pixels.
    fn bake(&mut self, l: &Layout, scale: f32) -> Pic {
        let (pw, ph) = ((l.vw * scale).ceil() as usize, (l.h * scale).ceil() as usize);
        let mut data = vec![0u8; pw * ph * 4];
        let gfx = self.art_gfx.get_or_insert_with(Gfx::new);
        {
            let mut canvas = Canvas::new(&mut data, pw, ph);
            let mut sd = SoftDraw::new(&mut canvas, gfx).scaled(scale);
            static_layers(&mut sd, l);
        }
        // the table covers all of it, so every pixel is opaque
        Pic::from_bgra(pw as u32, ph as u32, data, true, false)
    }

    /// How the music is shown, when it is shown with a deck at all: music only (no picture, or only a cover), and when
    /// the look was not switched to the plain one.
    pub(super) fn deck_look(&self) -> Option<Look> {
        (self.look != Look::Plain && self.audio_only && self.playing_media() && self.error.is_none()).then_some(self.look)
    }

    /// The whole picture in cassette mode: the table, the case, the seek line and the deck keys.
    ///
    /// The static part (table, shadow, case, label, window, foot) is a dozen layers, and every frame of the turning reels
    /// would paint them again under the reels. So once the size has stayed the same for a frame they are painted into one
    /// picture, which then costs a copy.
    pub(super) fn draw_cassette(&mut self, ui: &mut Ui<'_>, vw: f32, h: f32, scale: f32) {
        // the room: the case, then (under it) the seek line and the keys
        let (keys_h, seek_gap, key_gap) = (46.0, 30.0, 22.0);
        let below = seek_gap + key_gap + keys_h + 8.0;
        let w = ((h - 56.0 - 22.0 - below) / ASPECT).min(vw - 48.0).min(780.0).max(180.0);
        let (case_w, case_h) = (w, w * ASPECT);
        let top = (56.0 + (h - 56.0 - 22.0 - case_h - below) / 2.0).max(50.0);
        let (bx, by) = ((vw - case_w) / 2.0, top);
        let u = case_w / 100.0;
        let case = case_for(label_title(&self.media_title));
        let (body, stripe) = CASES[case];
        let frac = if self.dur > 0.0 { (self.seeking.unwrap_or(self.pos / self.dur)) as f32 } else { 0.0 };
        let (rl, rr) = roll_radii(frac);

        // the reels turn while it plays; a thin roll turns faster than a fat one, as the tape runs at one speed
        let dt = self.reel_clock.elapsed().as_secs_f32().min(0.1);
        self.reel_clock = Instant::now();
        let moving = self.loaded && !self.paused && !self.buffering;
        if moving {
            let speed = (self.speed as f32).clamp(0.25, MAX_TURN_SPEED);
            for (a, r) in self.reels.iter_mut().zip([rl, rr]) {
                *a = (*a + dt * REEL_SPEED * speed * ((HUB + ROLL_MAX) / 2.0) / r) % std::f32::consts::TAU;
            }
        }
        self.cassette_live = moving;

        // the static layers: from the picture when it is made, else straight onto the window
        let layout = Layout { vw, h, bx, by, case_w, u, body, stripe };
        let key = [vw.to_bits(), h.to_bits(), scale.to_bits(), case as u32];
        let mut art = self.art.as_ref().filter(|(k, _)| *k == key).map(|(_, p)| p.clone());
        if art.is_none() && self.art_seen == key && moving {
            // steady, and it will be redrawn all the time: worth a picture (while a window is being dragged larger, or
            // while nothing moves, it is not)
            let pic = Arc::new(self.bake(&layout, scale));
            self.art = Some((key, pic.clone()));
            art = Some(pic);
        }
        self.art_seen = key;
        match art {
            Some(pic) => ui.picture([0.0, 0.0, vw, h], &pic, [0.0, 0.0, vw * scale, h * scale], 1.0),
            None => static_layers(&mut *ui.d, &layout),
        }

        // the lettering on the label
        let small = (2.9 * u).clamp(9.0, 17.0);
        ui.text(bx + 8.0 * u, by + 9.0 * u, "SIDE A", small, true, [1.0; 3], 0.95, Align::Left);
        if self.playlist.len() > 1 {
            ui.text_raw(bx + 92.0 * u, by + 9.0 * u, &format!("{} / {}", self.plpos + 1, self.playlist.len()), small, true, [1.0; 3], 0.95, Align::Right);
        }
        let size = (5.2 * u).clamp(13.0, 34.0);
        let title = fit(ui, label_title(&self.media_title), size, true, 82.0 * u);
        ui.text_raw(bx + 50.0 * u, by + 17.6 * u, &title, size, true, INK, 0.92, Align::Center);
        if u >= 3.0 {
            ui.text_raw(bx + 13.0 * u, by + 36.0 * u, &fmt_time(self.seeking.map_or(self.pos, |f| f * self.dur)), small, true, INK, 0.75, Align::Center);
            let total = if self.dur > 0.0 { fmt_time(self.dur) } else { tr("LIVE").into_owned() };
            ui.text_raw(bx + 87.0 * u, by + 36.0 * u, &total, small, true, INK, 0.75, Align::Center);
        }

        // the reels, in the window
        let win = layout.window();
        ui.push_clip(win);
        reel(ui, u, (bx + REEL_X[0] * u, by + REEL_Y * u), rl, self.reels[0], stripe);
        reel(ui, u, (bx + REEL_X[1] * u, by + REEL_Y * u), rr, self.reels[1], stripe);
        ui.pop_clip();
        ui.fill([win[0] + 1.0 * u, win[1] + 0.8 * u, win[2] - 2.0 * u, win[3] * 0.30], 2.0 * u, [1.0; 3], 0.045);

        // a press on the case plays or pauses
        if ui.click && ui.hit([bx, by, case_w, case_h]) {
            self.toggle_pause();
        }

        self.deck_controls(ui, vw, bx + 4.0, bx + case_w - 4.0, by + case_h + 26.0, case_w >= 520.0, stripe);
    }

    /// The seek line with the deck keys under it and the volume beside them: for every look that has a deck. `left..right`
    /// is the width of the seek line, `seek_y` its height; `wide` says there is room for the volume; `tint` colours the
    /// play key.
    pub(super) fn deck_controls(&mut self, ui: &mut Ui<'_>, vw: f32, left: f32, right: f32, seek_y: f32, wide: bool, tint: [f32; 3]) {
        self.seek_row(ui, left, right, seek_y, 1.0);
        let (keys_h, key_gap) = (46.0, 22.0);
        let keys_y = seek_y + key_gap + 6.0;
        let (kw, kgap) = (54.0, 9.0);
        let with_volume = vw >= 760.0 && wide;
        let n = 7.0;
        let group = n * kw + (n - 1.0) * kgap;
        let total = group + if with_volume { 30.0 + 40.0 + 96.0 } else { 0.0 };
        let mut x = ((vw - total) / 2.0).max(8.0);
        let mut next = |x: &mut f32| {
            let r = [*x, keys_y, kw, keys_h];
            *x += kw + kgap;
            r
        };
        if deck_key(ui, next(&mut x), "skip-back", false, None) {
            self.cmd(&["playlist-prev"]);
        }
        if deck_key(ui, next(&mut x), "rotate-ccw", false, None) {
            self.seek_by(-10.0);
        }
        if deck_key(ui, next(&mut x), if self.paused { "play" } else { "pause" }, !self.paused, Some(tint)) {
            self.toggle_pause();
        }
        if deck_key(ui, next(&mut x), "rotate-cw", false, None) {
            self.seek_by(10.0);
        }
        if deck_key(ui, next(&mut x), "skip-forward", false, None) {
            self.cmd(&["playlist-next"]);
        }
        let looping = self.looping;
        if deck_key(ui, next(&mut x), "repeat", looping, None) {
            if let Some(m) = &self.mpv {
                m.set_str("loop-file", if looping { "no" } else { "inf" });
            }
            self.looping = !looping;
        }
        let listed = self.show_list;
        if deck_key(ui, next(&mut x), "list", listed, None) {
            self.show_list = !listed;
            self.list_target = 0.0;
        }
        if with_volume {
            self.volume_row(ui, x + 14.0, keys_y + keys_h / 2.0);
        }
    }

    /// The volume: its icon (a press mutes), a track and the number. Used where the glass bar is not shown.
    fn volume_row(&mut self, ui: &mut Ui<'_>, x: f32, cy: f32) {
        let vicon = if self.muted || self.volume < 1.0 { "volume-x" } else if self.volume < 50.0 { "volume-1" } else { "volume-2" };
        if icon_button(ui, x + 14.0, cy, vicon, 19.0, 1.0, false) {
            if let Some(m) = &self.mpv {
                m.set_bool("mute", !self.muted);
            }
            self.muted = !self.muted;
        }
        let vbar = [x + 40.0, cy - 2.5, 96.0, 5.0];
        let vhot = [vbar[0] - 6.0, cy - 14.0, vbar[2] + 12.0, 28.0];
        let vgrown = ui.ease(K_VOL + 20, if ui.hit(vhot) || self.vol_drag { 1.0 } else { 0.0 }, 18.0);
        let shown = if self.muted { 0.0 } else { (self.volume / 130.0) as f32 };
        let (at, down) = track(ui, vbar, vhot, shown, vgrown, 1.0, [1.0; 3]);
        if down {
            self.vol_drag = true;
        }
        if self.vol_drag {
            if ui.held {
                let v = (at as f64 * 130.0 / 5.0).round() * 5.0;
                if (v - self.volume).abs() > 0.1 {
                    if let Some(m) = &self.mpv {
                        m.set_f64("volume", v);
                        m.set_bool("mute", false);
                    }
                    self.volume = v;
                    self.muted = false;
                }
            } else {
                self.vol_drag = false;
            }
        }
        if vgrown > 0.05 {
            ui.fill([vbar[0] + vbar[2] * shown - 6.0, cy - 6.0, 12.0, 12.0], 6.0, [1.0; 3], vgrown);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tape_starts_on_the_left_reel_and_ends_on_the_right() {
        let (l0, r0) = roll_radii(0.0);
        let (l1, r1) = roll_radii(1.0);
        assert!((l0 - ROLL_MAX).abs() < 1e-4 && (r0 - ROLL_MIN).abs() < 1e-4);
        assert!((r1 - ROLL_MAX).abs() < 1e-4 && (l1 - ROLL_MIN).abs() < 1e-4);
        // halfway the two rolls are the same, and a roll never grows out of its window
        let (lm, rm) = roll_radii(0.5);
        assert!((lm - rm).abs() < 1e-4);
        assert!(roll_radii(-3.0).0 <= ROLL_MAX && roll_radii(9.0).1 <= ROLL_MAX);
    }

    #[test]
    fn the_reels_fit_the_window_and_do_not_touch() {
        assert!(ROLL_MAX + 0.4 <= 9.5, "the window is 19 units tall");
        assert!(REEL_X[1] - REEL_X[0] > 2.0 * ROLL_MAX);
    }

    #[test]
    fn the_fastest_reel_turns_less_than_half_a_tooth_a_frame() {
        let (_, thin) = roll_radii(1.0);
        let step = REEL_SPEED * MAX_TURN_SPEED * ((HUB + ROLL_MAX) / 2.0) / thin * FRAME_MS as f32 / 1000.0;
        assert!(step < std::f32::consts::TAU / 12.0, "{step} rad a frame");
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
    fn a_title_keeps_its_case() {
        assert_eq!(case_for("Song One"), case_for("Song One"));
        assert!(case_for("") < CASES.len() && case_for("Ünïcode ✓") < CASES.len());
    }
}
