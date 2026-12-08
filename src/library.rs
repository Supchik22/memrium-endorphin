//! The library view of Memrium Music inside the player: the tracks of the user's music folders by song, album or artist,
//! with a search, and a compact bar under the list. It plays nothing itself: a double click returns the paths for the
//! player's own mpv playlist, so Next, Previous, repeat and the record view are the player's.
//!
//! Folders: `~/Music`, or the lines of `~/.local/share/memrium/music/folders`; a folder dropped on the window is added.
//!
//! The last page of the sidebar, Statistics (`stats.rs`), shows what the listening journal says.

use chebrium::app::{self, Inbox, Outbox, Waker};
use chebrium::chrome;
use chebrium::draw::Align;
use chebrium::ui::Ui;
use chebrium::widgets::{self, fit, round_button, Round};
use crate::covers::{self, Covers};
use crate::stats::StatsPage;
use music_core::library::{self, Track};
use std::path::{Path, PathBuf};

const SIDE_W: f32 = 196.0;
const TOP_H: f32 = 56.0;
const ROW_H: f32 = 40.0;
const HEAD_H: f32 = 46.0;
/// An album's heading, with its cover
const ALBUM_H: f32 = 70.0;
const BAR_H: f32 = 84.0;

#[derive(Clone, Copy, PartialEq)]
enum View {
    Songs,
    Albums,
    Artists,
    Stats,
}

/// What a row of the list is: a heading of an album (with a track to take its cover from) or an artist, or a track (an
/// index into the library).
#[derive(Clone)]
enum Row {
    Head(String, String, Option<usize>),
    Track(usize),
}

impl Row {
    fn height(&self) -> f32 {
        match self {
            Row::Head(_, _, Some(_)) => ALBUM_H,
            Row::Head(..) => HEAD_H,
            Row::Track(_) => ROW_H,
        }
    }
}

enum Msg {
    Scanned(Vec<Track>),
}

/// What the player tells the view each frame.
pub struct Now<'a> {
    /// something is loaded (the bar shows it)
    pub playing: bool,
    pub paused: bool,
    pub title: &'a str,
    pub artist: &'a str,
    pub path: &'a str,
    pub pos_ms: u64,
    pub len_ms: u64,
    /// 0..1.3
    pub volume: f32,
    pub looping: bool,
}

/// What the view asks the player to do.
pub enum Act {
    /// play these files, starting with the one at `start`
    Play { paths: Vec<PathBuf>, start: usize },
    Toggle,
    Next,
    Prev,
    Shuffle,
    Repeat,
    SeekMs(u64),
    Volume(f32),
    /// leave the library for the record / video view
    Open,
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share"));
    base.join("memrium/music")
}

fn folders(dir: &Path) -> Vec<PathBuf> {
    let listed: Vec<PathBuf> = std::fs::read_to_string(dir.join("folders"))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .collect();
    if listed.is_empty() {
        vec![PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Music")]
    } else {
        listed
    }
}

fn clock(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

pub struct Library {
    dir: PathBuf,
    tracks: Vec<Track>,
    view: View,
    rows: Vec<Row>,
    search: String,
    scroll: f32,
    scanning: bool,
    inbox: Option<Inbox<Msg>>,
    outbox: Option<Outbox<Msg>>,
    seeking: Option<f32>,
    shuffle: bool,
    covers: Covers,
    stats: StatsPage,
}

impl Library {
    pub fn new() -> Library {
        let dir = data_dir();
        let tracks = library::load(&dir);
        let mut l = Library {
            dir,
            tracks,
            view: View::Songs,
            rows: Vec::new(),
            search: String::new(),
            scroll: 0.0,
            scanning: false,
            inbox: None,
            outbox: None,
            seeking: None,
            shuffle: false,
            covers: Covers::new(),
            stats: StatsPage::new(),
        };
        l.rebuild();
        l
    }

    pub fn start(&mut self, waker: Waker) {
        let (out, inbox) = app::channel::<Msg>();
        inbox.connect(waker.clone());
        self.covers.start(waker);
        self.outbox = Some(out);
        self.inbox = Some(inbox);
        self.rescan();
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    fn rescan(&mut self) {
        if self.scanning {
            return;
        }
        let Some(out) = self.outbox.clone() else { return };
        self.scanning = true;
        let (dir, roots, known) = (self.dir.clone(), folders(&self.dir), self.tracks.clone());
        std::thread::spawn(move || {
            let all = library::scan(&roots, &known, |_, _| {});
            let _ = library::save(&dir, &all);
            out.send(Msg::Scanned(all));
        });
    }

    /// Takes in a finished scan. True when the list changed.
    pub fn poll(&mut self) -> bool {
        let covers = self.covers.poll();
        let mut scanned = None;
        if let Some(i) = &self.inbox {
            for Msg::Scanned(all) in i.drain() {
                scanned = Some(all);
            }
        }
        let Some(all) = scanned else { return covers };
        self.tracks = all;
        self.scanning = false;
        self.rebuild();
        true
    }

    /// Folders dropped on the window join the library.
    pub fn add_folders(&mut self, dropped: &[PathBuf]) -> bool {
        let dirs: Vec<&PathBuf> = dropped.iter().filter(|p| p.is_dir()).collect();
        if dirs.is_empty() {
            return false;
        }
        let mut all = folders(&self.dir);
        for d in dirs {
            if !all.contains(d) {
                all.push(d.clone());
            }
        }
        let text: String = all.iter().map(|p| format!("{}\n", p.display())).collect();
        let _ = std::fs::create_dir_all(&self.dir);
        let _ = std::fs::write(self.dir.join("folders"), text);
        self.rescan();
        true
    }

    fn rebuild(&mut self) {
        let q = self.search.trim().to_lowercase();
        let hit = |t: &Track| q.is_empty() || [&t.title, &t.artist, &t.album].iter().any(|f| f.to_lowercase().contains(&q));
        self.rows.clear();
        match self.view {
            View::Songs => {
                let mut idx: Vec<usize> = (0..self.tracks.len()).filter(|i| hit(&self.tracks[*i])).collect();
                idx.sort_by_key(|i| self.tracks[*i].title.to_lowercase());
                self.rows.extend(idx.into_iter().map(Row::Track));
            }
            View::Albums => {
                for (artist, album, idx) in library::albums(&self.tracks) {
                    let idx: Vec<usize> = idx.into_iter().filter(|i| hit(&self.tracks[*i])).collect();
                    if !idx.is_empty() {
                        self.rows.push(Row::Head(album, artist, idx.first().copied()));
                        self.rows.extend(idx.into_iter().map(Row::Track));
                    }
                }
            }
            View::Stats => {}
            View::Artists => {
                let mut last = String::new();
                for (i, t) in self.tracks.iter().enumerate().filter(|(_, t)| hit(t)) {
                    if t.artist_or_unknown() != last {
                        last = t.artist_or_unknown().to_string();
                        self.rows.push(Row::Head(last.clone(), String::new(), None));
                    }
                    self.rows.push(Row::Track(i));
                }
            }
        }
        self.scroll = 0.0;
    }

    fn content_h(&self) -> f32 {
        self.rows.iter().map(Row::height).sum::<f32>() + 12.0
    }

    /// The tags of a file, when it is in the library (for the journal and the bar).
    pub fn find(&self, path: &str) -> Option<&Track> {
        self.tracks.iter().find(|t| t.path.to_string_lossy() == path)
    }

    pub fn toggle_shuffle(&mut self) -> bool {
        self.shuffle = !self.shuffle;
        self.shuffle
    }

    pub fn draw(&mut self, ui: &mut Ui<'_>, size: [f32; 2], now: &Now<'_>) -> Vec<Act> {
        let mut acts = Vec::new();
        let [w, h] = size;
        let ink = ui.ink;
        let dark = ui.dark;
        let paper: [f32; 3] = if dark { ink } else { [1.0; 3] };

        // the sidebar: a floating panel the window's buttons sit on
        let side = [8.0, 8.0, SIDE_W, h - 16.0];
        ui.fill(side, 18.0, paper, if dark { 0.06 } else { 0.42 });
        ui.text(28.0, 80.0, "Music", 11.0, true, ink, 0.45, Align::Left);
        for (i, (name, icon, v)) in [("Songs", "music", View::Songs), ("Albums", "disc-3", View::Albums), ("Artists", "mic-vocal", View::Artists), ("Statistics", "history", View::Stats)].into_iter().enumerate() {
            let r = [16.0, 90.0 + i as f32 * 38.0, SIDE_W - 16.0, 34.0];
            let hov = ui.hit(r);
            widgets::list_row(ui, r, 10.0, 70_000 + i as u64, hov, self.view == v);
            ui.glyph(r[0] + 18.0, r[1] + 17.0, 16.0, icon, ui.accent, 1.0);
            ui.text(r[0] + 38.0, r[1] + 22.0, name, 13.5, false, ink, 1.0, Align::Left);
            if hov && ui.click {
                self.show(v);
            }
        }
        let status = if self.scanning { "Looking for music...".to_string() } else { format!("{} tracks", self.tracks.len()) };
        ui.text(28.0, h - 28.0, &status, 11.5, false, ink, 0.5, Align::Left);

        // the sheet: toolbar, list, player bar
        let sx = SIDE_W + 16.0;
        let title = match self.view {
            View::Songs => "Songs",
            View::Albums => "Albums",
            View::Artists => "Artists",
            View::Stats => "Statistics",
        };
        ui.text(sx + 24.0, 36.0, title, 17.0, true, ink, 1.0, Align::Left);
        let list = [sx, TOP_H, w - sx, h - TOP_H - BAR_H - 12.0];
        let mut used = false;
        if self.view == View::Stats {
            used |= self.stats.toolbar(ui, [w - 300.0, 12.0, 276.0, 32.0]);
            self.stats.draw(ui, list, &self.dir, &self.tracks, &mut self.covers);
        } else {
            used |= self.draw_list(ui, list, now, &mut acts);
        }
        self.draw_bar(ui, size, now, &mut acts);
        let _ = used;
        acts
    }

    /// The statistics page, or back to the songs from it (`S`).
    pub fn show_stats(&mut self) {
        let v = if self.view == View::Stats { View::Songs } else { View::Stats };
        self.show(v);
    }

    fn show(&mut self, v: View) {
        if v == View::Stats && self.view != View::Stats {
            self.stats.opened();
        }
        self.view = v;
        self.rebuild();
    }

    /// The search field and the list of tracks. True when the pointer is on something of it.
    fn draw_list(&mut self, ui: &mut Ui<'_>, list: [f32; 4], now: &Now<'_>, acts: &mut Vec<Act>) -> bool {
        let ink = ui.ink;
        let w = list[0] + list[2];
        let field = [w - 232.0, 12.0, 208.0, 32.0];
        ui.fill(field, 16.0, ink, 0.065);
        ui.glyph(field[0] + 18.0, field[1] + 16.0, 14.0, "search", ink, 0.5);
        let inner = [field[0] + 34.0, field[1], field[2] - 44.0, field[3]];
        let mut typed = self.search.clone();
        ui.text_field_bare(inner, "search", &mut typed);
        if self.search.is_empty() && ui.edit_text("search").is_none() {
            ui.text(inner[0], field[1] + 21.0, "Search", 12.5, false, ink, 0.4, Align::Left);
        }
        let live = ui.edit_text("search").map(str::to_string).unwrap_or(typed);
        if live != self.search {
            self.search = live;
            self.rebuild();
        }
        let used = ui.hit(field);

        // the list
        if self.rows.is_empty() && !self.scanning {
            ui.text(list[0] + list[2] / 2.0, list[1] + 120.0, "Drop a folder with music here", 14.0, false, ink, 0.45, Align::Center);
        }
        let content = self.content_h();
        let area = widgets::scroll_area(ui, list, content, &mut self.scroll);
        let mut y = 0.0;
        let mut play = None;
        for i in 0..self.rows.len() {
            let rh = self.rows[i].height();
            let sy = area.y(y);
            y += rh;
            if sy + rh < list[1] || sy > list[1] + list[3] {
                continue;
            }
            let r = [list[0] + 12.0, sy, list[2] - 12.0 - widgets::BAR_ZONE - 12.0, rh];
            match &self.rows[i] {
                Row::Head(a, b, Some(first)) => {
                    // an album: its cover, its name and who made it
                    let t = &self.tracks[*first];
                    let tile = [r[0] + 8.0, sy + 12.0, 52.0, 52.0];
                    let pic = self.covers.get(&covers::key(&t.artist, &t.album, &t.path), &t.path);
                    cover_tile(ui, tile, pic.as_ref());
                    let f = fit(ui, a, 15.0, true, r[2] - 90.0);
                    ui.text_raw(tile[0] + 66.0, sy + 34.0, &f, 15.0, true, ink, 1.0, Align::Left);
                    if !b.is_empty() {
                        let fb = fit(ui, b, 12.5, false, r[2] - 90.0);
                        ui.text_raw(tile[0] + 66.0, sy + 53.0, &fb, 12.5, false, ink, 0.55, Align::Left);
                    }
                }
                Row::Head(a, b, None) => {
                    let f = fit(ui, a, 15.0, true, r[2] - 24.0);
                    ui.text_raw(r[0] + 12.0, sy + 32.0, &f, 15.0, true, ink, 1.0, Align::Left);
                    if !b.is_empty() {
                        let x = r[0] + 22.0 + ui.measure_raw(a, 15.0, true).min(r[2] - 24.0);
                        ui.text_raw(x, sy + 32.0, b, 12.0, false, ink, 0.5, Align::Left);
                    }
                }
                Row::Track(ti) => {
                    let t = &self.tracks[*ti];
                    // the songs list shows each one's cover where the albums show a track number
                    let pic = (self.view == View::Songs).then(|| self.covers.get(&covers::key(&t.artist, &t.album, &t.path), &t.path)).flatten();
                    let hov = area.hit(ui, r);
                    let is_now = now.playing && now.path == t.path.to_string_lossy();
                    widgets::list_row(ui, r, 10.0, 100_000 + i as u64, hov, false);
                    if is_now {
                        ui.fill(r, 10.0, ui.accent, 0.20);
                        let tile = [r[0] + 8.0, sy + 6.0, 28.0, 28.0];
                        if self.view == View::Songs {
                            cover_tile(ui, tile, pic.as_ref());
                            ui.fill(tile, 6.0, [0.0; 3], 0.55);
                            dancing_bars(ui, tile, [1.0; 3], !now.paused);
                        } else {
                            dancing_bars(ui, tile, ui.accent, !now.paused);
                        }
                    } else if self.view == View::Songs {
                        cover_tile(ui, [r[0] + 8.0, sy + 6.0, 28.0, 28.0], pic.as_ref());
                    } else if t.track_no > 0 && self.view != View::Songs {
                        ui.text_raw(r[0] + 22.0, sy + 25.0, &t.track_no.to_string(), 12.0, false, ink, 0.4, Align::Center);
                    }
                    let tw = (r[2] - 120.0) * 0.46;
                    let rest = r[2] - 120.0 - tw;
                    let ft = fit(ui, &t.title, 13.5, false, tw);
                    ui.text_raw(r[0] + 44.0, sy + 25.0, &ft, 13.5, is_now, ink, 1.0, Align::Left);
                    let fa = fit(ui, t.artist_or_unknown(), 12.5, false, rest * 0.5 - 8.0);
                    ui.text_raw(r[0] + 44.0 + tw + 8.0, sy + 25.0, &fa, 12.5, false, ink, 0.6, Align::Left);
                    let fb = fit(ui, t.album_or_unknown(), 12.5, false, rest * 0.5 - 8.0);
                    ui.text_raw(r[0] + 44.0 + tw + 8.0 + rest * 0.5, sy + 25.0, &fb, 12.5, false, ink, 0.4, Align::Left);
                    ui.text_raw(r[0] + r[2] - 12.0, sy + 25.0, &clock(t.length_ms), 12.5, false, ink, 0.5, Align::Right);
                    if hov && ui.double {
                        play = Some(i);
                    }
                }
            }
        }
        area.end(ui);
        if let Some(i) = play {
            // the list from the clicked track on, in the order shown
            let all: Vec<PathBuf> = self.rows.iter().filter_map(|r| if let Row::Track(t) = r { Some(self.tracks[*t].path.clone()) } else { None }).collect();
            let before = self.rows[..i].iter().filter(|r| matches!(r, Row::Track(_))).count();
            acts.push(Act::Play { paths: all, start: before });
        }
        used
    }

    /// The compact player under the page.
    fn draw_bar(&mut self, ui: &mut Ui<'_>, size: [f32; 2], now: &Now<'_>, acts: &mut Vec<Act>) {
        let [w, h] = size;
        let ink = ui.ink;
        let sx = SIDE_W + 16.0;
        let bar = [sx + 12.0, h - BAR_H - 8.0, w - sx - 24.0, BAR_H];
        ui.fill(bar, 22.0, ink, 0.07);
        let tile = [bar[0] + 14.0, bar[1] + 14.0, 56.0, 56.0];
        let playing_cover = if now.playing {
            let path = PathBuf::from(now.path);
            let (artist, album) = self.find(now.path).map(|t| (t.artist.clone(), t.album.clone())).unwrap_or_default();
            self.covers.get(&covers::key(&artist, &album, &path), &path)
        } else {
            None
        };
        cover_tile(ui, tile, playing_cover.as_ref());
        if now.playing && ui.hit(tile) {
            ui.want_cursor(chebrium::ui::Cursor::Pointer);
            if ui.click {
                acts.push(Act::Open);
            }
        }
        let left_w = 190.0;
        if now.playing {
            let ft = fit(ui, now.title, 13.5, true, left_w);
            ui.text_raw(tile[0] + 68.0, bar[1] + 36.0, &ft, 13.5, true, ink, 1.0, Align::Left);
            let fa = fit(ui, now.artist, 12.0, false, left_w);
            ui.text_raw(tile[0] + 68.0, bar[1] + 55.0, &fa, 12.0, false, ink, 0.55, Align::Left);
        } else {
            ui.text(tile[0] + 68.0, bar[1] + 46.0, "Nothing is playing", 13.0, false, ink, 0.45, Align::Left);
        }
        let cx = bar[0] + bar[2] / 2.0 + 20.0;
        let cy = bar[1] + 30.0;
        if round_button(ui, cx - 110.0, cy, "shuffle", Round::ink(32.0).glyph(15.0).on(self.shuffle)) {
            acts.push(Act::Shuffle);
        }
        if round_button(ui, cx - 58.0, cy, "skip-back", Round::ink(36.0).glyph(18.0)) {
            acts.push(Act::Prev);
        }
        if jelly_button(ui, cx, cy, 46.0, now.paused || !now.playing, 1.0) {
            acts.push(Act::Toggle);
        }
        if round_button(ui, cx + 58.0, cy, "skip-forward", Round::ink(36.0).glyph(18.0)) {
            acts.push(Act::Next);
        }
        if round_button(ui, cx + 110.0, cy, "repeat-1", Round::ink(32.0).glyph(15.0).on(now.looping)) {
            acts.push(Act::Repeat);
        }
        let len = now.len_ms.max(now.pos_ms);
        let line = [cx - 170.0, bar[1] + 62.0, 340.0, 4.0];
        let mut frac = self.seeking.unwrap_or(if len > 0 { now.pos_ms as f32 / len as f32 } else { 0.0 });
        ui.text(line[0] - 10.0, line[1] + 5.0, &clock((frac * len as f32) as u64), 11.0, false, ink, 0.55, Align::Right);
        ui.text(line[0] + line[2] + 10.0, line[1] + 5.0, &clock(len), 11.0, false, ink, 0.55, Align::Left);
        let seek = widgets::wave_bar(ui, line, &mut frac, 1.0, None, ink, now.playing && !now.paused);
        if seek.dragging {
            self.seeking = Some(frac);
        } else if let Some(f) = self.seeking.take() {
            if len > 0 && now.playing {
                acts.push(Act::SeekMs((f * len as f32) as u64));
            }
        }
        let vx = bar[0] + bar[2] - 150.0;
        let mut vol = (now.volume / 1.3).clamp(0.0, 1.0);
        ui.glyph(vx - 14.0, bar[1] + 42.0, 15.0, if vol < 0.01 { "volume-x" } else { "volume-2" }, ink, 0.6);
        let before = vol;
        ui.slider_bare([vx, bar[1] + 40.0, 110.0, 4.0], &mut vol, 0.0, 1.0);
        if (vol - before).abs() > 1e-4 {
            acts.push(Act::Volume(vol * 1.3));
        }
    }

    /// The cover of what is playing (the record's label when mpv has no picture of its own).
    pub fn cover_of(&mut self, path: &str) -> Option<std::sync::Arc<chebrium::picture::Pic>> {
        if path.is_empty() {
            return None;
        }
        let p = PathBuf::from(path);
        let (artist, album) = self.find(path).map(|t| (t.artist.clone(), t.album.clone())).unwrap_or_default();
        self.covers.get(&covers::key(&artist, &album, &p), &p)
    }

    /// The window's own buttons over the sidebar (the caller adds the title row logic).
    pub fn chrome(ui: &mut Ui<'_>, host: &mut chebrium::app::Host, size: [f32; 2]) {
        chrome::integrated(ui, host, size, 44.0, false);
    }
}

/// A cover in a square (its corners are rounded in the picture itself), or the accent tile with a note without one.
/// The plate of Endorphin's icon, round and with nothing on it (`examples/jelly_disc.rs` renders it with the icon
/// renderer): the play button's jelly. The disc fills this share of the picture; the rest is its shadow.
const DISC_SHARE: f32 = 0.92;

fn disc() -> std::sync::Arc<chebrium::picture::Pic> {
    static DISC: std::sync::OnceLock<std::sync::Arc<chebrium::picture::Pic>> = std::sync::OnceLock::new();
    DISC.get_or_init(|| {
        let img = image::load_from_memory(include_bytes!("play_disc.png")).map(|i| i.to_rgba8()).unwrap_or_else(|_| image::RgbaImage::new(1, 1));
        std::sync::Arc::new(chebrium::picture::Pic::from_rgba(img.width(), img.height(), img.as_raw()))
    })
    .clone()
}

/// The play / pause button: a coloured jelly disc `d` across, centred on (`cx`, `cy`), that swells a little under the
/// pointer and gives when pressed. `paused` shows the play triangle; it fades with `alpha` (and below 0.3 takes no
/// presses). True when it was pressed.
pub fn jelly_button(ui: &mut Ui<'_>, cx: f32, cy: f32, d: f32, paused: bool, alpha: f32) -> bool {
    let r = [cx - d / 2.0, cy - d / 2.0, d, d];
    let hov = alpha > 0.3 && ui.hit(r);
    let pressed = hov && ui.held;
    let key = 0x7e11_0000 ^ ((cx as u64) << 12) ^ cy as u64;
    let k = ui.ease(key, if pressed { 0.90 } else if hov { 1.07 } else { 1.0 }, 16.0);
    let side = d * k / DISC_SHARE;
    let pic = disc();
    let (w, h) = (pic.w as f32, pic.h as f32);
    ui.picture([cx - side / 2.0, cy - side / 2.0 + d * 0.02, side, side], &pic, [0.0, 0.0, w, h], alpha);
    let g = d * 0.46 * k;
    ui.glyph(cx + if paused { g * 0.07 } else { 0.0 }, cy, g, if paused { "play" } else { "pause" }, [1.0; 3], alpha);
    if hov {
        ui.want_cursor(chebrium::ui::Cursor::Pointer);
    }
    hov && ui.click
}

/// Three bars dancing in `r` while the song plays; still and low when it pauses (they settle, then stop).
pub fn dancing_bars(ui: &mut Ui<'_>, r: [f32; 4], colour: [f32; 3], playing: bool) {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let t = START.get_or_init(std::time::Instant::now).elapsed().as_secs_f32();
    let rise = ui.ease(0x0e9b_a125, if playing { 1.0 } else { 0.0 }, 6.0);
    if playing || rise > 0.01 {
        ui.keep_moving();
    }
    let (bw, gap) = (r[2] * 0.14, r[2] * 0.09);
    let x0 = r[0] + (r[2] - 3.0 * bw - 2.0 * gap) / 2.0;
    let (base, top) = (r[1] + r[3] * 0.76, r[1] + r[3] * 0.26);
    for (i, speed) in [7.1f32, 9.3, 5.7].into_iter().enumerate() {
        let k = i as f32;
        let wave = (0.5 + 0.5 * (t * speed + k * 1.9).sin() * (t * speed * 0.37 + k).sin()).abs();
        let level = 0.18 + rise * 0.82 * wave;
        let y = base - (base - top) * level;
        ui.fill([x0 + k * (bw + gap), y, bw, base - y], bw / 2.0, colour, 1.0);
    }
}

fn cover_tile(ui: &mut Ui<'_>, r: [f32; 4], pic: Option<&std::sync::Arc<chebrium::picture::Pic>>) {
    match pic {
        Some(p) => ui.picture(r, p, [0.0, 0.0, covers::SIDE as f32, covers::SIDE as f32], 1.0),
        None => {
            ui.fill(r, r[2] * 0.2, ui.accent, 0.22);
            ui.glyph(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0, r[2] * 0.43, "music", ui.accent, 0.9);
        }
    }
}
