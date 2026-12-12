//! Memrium Endorphin (formerly Memrium Player): a media player built on Chebrium, with libmpv doing the decoding. Everything mpv plays works here
//! (any format, network streams, subtitles, several audio tracks); the controls, the playlist and the look are ours.
//!
//! mpv's software renderer is single-threaded, so the player measures how long a frame takes and renders at a lower
//! resolution (scaled up smoothly) when the machine cannot keep up, then recovers when it can.
//!
//! The library of Memrium Music (`library.rs`, opened with no file given, `B` switches) plays through the same mpv, and
//! what is played as music goes into the listening journal (`journal.rs`).
//!
//! Music (no picture, or only a cover) is shown as a record turning on its platter (`record.rs`), with the same glass
//! bar under it as a video has; `V` switches between it and the plain look.

mod covers;
mod journal;
mod library;
mod settings;
mod mpv;
mod record;
mod stats;

use settings::Theme;
use chebrium::app::{self, App, Config, Decorations, DialogSpec, DragIcon, DragOut, Host, Inbox, Waker};
use chebrium::form::Form;
use chebrium::appmenu::{Item, Menu};
use chebrium::chrome;
use chebrium::i18n::{tr, trf};
use chebrium::theme::{Appearance, Decor};
use chebrium::draw::Align;
use chebrium::input::{Key, KeyMods};
use chebrium::picture::Pic;
use chebrium::style::Style;
use chebrium::ui::{inside, Ui};
use chebrium::widgets::{self, fit, round_button, seek_bar, wave_bar, Round};
use mpv::{Event, Mpv};
use music_core::Snapshot;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const K_UI: u64 = 80_000;
const K_LIST: u64 = 80_001;
const K_TOAST: u64 = 80_002;
const K_VOL: u64 = 80_005;
const IDLE: Duration = Duration::from_millis(2600);
const LIST_W: f32 = 330.0;
const SPEEDS: [f64; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0];

fn fmt_time(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "--:--".into();
    }
    let t = secs as u64;
    if t >= 3600 {
        format!("{}:{:02}:{:02}", t / 3600, (t / 60) % 60, t % 60)
    } else {
        format!("{}:{:02}", t / 60, t % 60)
    }
}

fn basename(s: &str) -> String {
    let s = s.trim_end_matches('/');
    let name = s.rsplit('/').next().unwrap_or(s);
    // a stream address has nothing nicer to show than itself
    if s.contains("://") && !s.starts_with("file://") {
        return s.to_string();
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) if ext.len() <= 5 && !stem.is_empty() => stem.to_string(),
        _ => name.to_string(),
    }
}

/// How music is shown.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Look {
    Record,
    /// as a video is: the cover (or the title) and the glass bar
    Plain,
}

/// The window shows the library of the user's music, or what is playing.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Player,
    Library,
}

const SET_THEME: u32 = 60; // and the two after it
const SET_GLASS: u32 = 63;
const SET_COVERS: u32 = 64;
const SET_RESCAN: u32 = 65;
const SET_ADD_FOLDER: u32 = 66;
const SET_WINDOW: u32 = 67;
const SET_COVER_BUTTON: u32 = 68;
const DIALOG_SETTINGS: u32 = 1;
const DIALOG_REMOVE: u32 = 2;
const SET_FOLDER: u32 = 100; // and one for each folder after it

struct Player {
    mode: Mode,
    lib: library::Library,
    /// the settings window is open
    settings_open: bool,
    /// the music folder whose removal is being asked about
    ask_remove: Option<usize>,
    /// a music folder being picked in the file dialog
    picking: Option<Inbox<Vec<std::path::PathBuf>>>,
    rec: journal::Recorder,
    /// the file mpv has loaded, and its artist (for the library's bar and the journal)
    cur_path: String,
    cur_artist: String,
    mpv: Option<Mpv>,
    error: Option<String>,
    waker: Option<Waker>,
    args: Vec<String>,
    // what mpv last told us
    pos: f64,
    dur: f64,
    paused: bool,
    volume: f64,
    muted: bool,
    speed: f64,
    looping: bool,
    media_title: String,
    plpos: i64,
    playlist: Vec<String>,
    has_video: bool,
    /// no picture to show: nothing is playing a video, or all there is to see is a cover
    audio_only: bool,
    buffering: bool,
    loaded: bool,
    fps: f32,
    // the video
    frame: Option<Arc<Pic>>,
    buf: Vec<u8>,
    view: (usize, usize),
    render_scale: f32,
    render_ms: f32,
    last_adapt: Instant,
    // the controls
    last_move: Instant,
    last_mouse: [f32; 2],
    sleeper: Arc<AtomicBool>,
    ticker: Arc<AtomicBool>,
    seeking: Option<f64>,
    last_seek: Instant,
    vol_drag: bool,
    show_list: bool,
    list_target: f32,
    show_info: bool,
    look: Look,
    spin_clock: Instant,
    /// the record is turning: the window has to be redrawn many times a second
    spinning: bool,
    /// the static part of the record look as a picture, and what it was made for (size, scale, accent); the key of the
    /// last frame, to see when the size has settled
    art: Option<([u32; 4], Arc<Pic>)>,
    art_seen: [u32; 4],
    art_gfx: Option<chebrium::soft::Gfx>,
    /// the record look: the tables of the disc for this size, its picture at the angle it was drawn at, the angle, and
    /// whether mpv was asked to fill the label with the cover
    disc: Option<record::Disc>,
    disc_pic: Option<([u64; 4], Arc<Pic>)>,
    spin: f32,
    panscan_on: bool,
    toast: Option<(String, Instant)>,
    fullscreen: bool,
    title: String,
}

impl Player {
    fn new(args: Vec<String>) -> Player {
        Player {
            mode: if args.is_empty() { Mode::Library } else { Mode::Player },
            lib: library::Library::new(),
            rec: journal::Recorder::new(),
            cur_path: String::new(),
            cur_artist: String::new(),
            mpv: None,
            error: None,
            waker: None,
            args,
            pos: 0.0,
            dur: 0.0,
            paused: false,
            volume: 100.0,
            muted: false,
            speed: 1.0,
            looping: false,
            media_title: String::new(),
            plpos: -1,
            playlist: Vec::new(),
            has_video: false,
            audio_only: false,
            buffering: false,
            loaded: false,
            fps: 30.0,
            frame: None,
            buf: Vec::new(),
            view: (0, 0),
            render_scale: 1.0,
            render_ms: 0.0,
            last_adapt: Instant::now(),
            last_move: Instant::now(),
            last_mouse: [-1.0; 2],
            sleeper: Arc::new(AtomicBool::new(false)),
            ticker: Arc::new(AtomicBool::new(false)),
            seeking: None,
            last_seek: Instant::now(),
            vol_drag: false,
            show_list: false,
            list_target: 0.0,
            show_info: false,
            // `MEMRIUM_PLAYER_LOOK=plain` starts in the plain look (otherwise the settings say)
            look: match std::env::var("MEMRIUM_PLAYER_LOOK").as_deref() {
                Ok("plain") => Look::Plain,
                _ if !settings::Settings::load(&library::data_dir()).record => Look::Plain,
                _ => Look::Record,
            },
            settings_open: false,
            ask_remove: None,
            picking: None,
            spin_clock: Instant::now(),
            spinning: false,
            art: None,
            art_seen: [0; 4],
            art_gfx: None,
            disc: None,
            disc_pic: None,
            spin: 0.0,
            panscan_on: false,
            toast: None,
            fullscreen: false,
            title: String::new(),
        }
    }

    fn cmd(&self, args: &[&str]) {
        if let Some(m) = &self.mpv {
            if let Err(e) = m.command(args) {
                eprintln!("mpv {args:?}: {e}");
            }
        }
    }

    fn say(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
        self.wake_in(2300);
    }

    /// Wake the program after `ms`, once at a time (a toast that has to fade, controls that have to hide).
    fn wake_in(&self, ms: u64) {
        if let Some(w) = self.waker.clone() {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(ms));
                w.wake();
            });
        }
    }

    fn touch(&mut self) {
        self.last_move = Instant::now();
        if !self.sleeper.swap(true, Ordering::SeqCst) {
            let (flag, waker) = (self.sleeper.clone(), self.waker.clone());
            std::thread::spawn(move || {
                std::thread::sleep(IDLE + Duration::from_millis(80));
                flag.store(false, Ordering::SeqCst);
                if let Some(w) = waker {
                    w.wake();
                }
            });
        }
    }

    /// While playing, the clock has to move even when no new picture arrives (music): ask for a tick four times a second,
    /// or twenty while the record turns.
    fn keep_ticking(&self) {
        if !self.paused && self.loaded && !self.ticker.swap(true, Ordering::SeqCst) {
            let (flag, waker) = (self.ticker.clone(), self.waker.clone());
            let ms = if self.spinning { record::FRAME_MS } else { 250 };
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(ms));
                flag.store(false, Ordering::SeqCst);
                if let Some(w) = waker {
                    w.wake();
                }
            });
        }
    }

    /// Read what mpv says: events first, then the properties the controls show.
    fn sync(&mut self) {
        let Some(m) = &self.mpv else { return };
        let mut reload_list = false;
        let mut toast = None;
        for e in m.events() {
            match e {
                Event::Loaded => {
                    self.loaded = true;
                    reload_list = true;
                }
                Event::Started => reload_list = true,
                Event::Ended { error: true } => toast = Some(tr("Cannot play this file").into_owned()),
                Event::Shutdown => self.error = Some(tr("mpv stopped").into_owned()),
                _ => {}
            }
        }
        self.pos = m.get_f64("time-pos").unwrap_or(0.0);
        self.dur = m.get_f64("duration").unwrap_or(0.0);
        self.paused = m.get_bool("pause").unwrap_or(false);
        self.volume = m.get_f64("volume").unwrap_or(100.0);
        self.muted = m.get_bool("mute").unwrap_or(false);
        self.speed = m.get_f64("speed").unwrap_or(1.0);
        self.looping = m.get_string("loop-file").is_some_and(|s| s == "inf" || s == "yes");
        self.buffering = m.get_bool("paused-for-cache").unwrap_or(false);
        self.has_video = m.get_i64("video-params/w").is_some_and(|w| w > 0);
        self.audio_only = !self.has_video || m.get_bool("current-tracks/video/albumart").unwrap_or(false);
        self.fps = m.get_f64("container-fps").filter(|f| *f > 1.0).unwrap_or(30.0) as f32;
        self.media_title = m.get_string("media-title").unwrap_or_default();
        let count = m.get_i64("playlist-count").unwrap_or(0);
        self.plpos = m.get_i64("playlist-pos").unwrap_or(-1);
        if reload_list || count as usize != self.playlist.len() {
            self.playlist = (0..count.min(500))
                .map(|i| {
                    let title = m.get_string(&format!("playlist/{i}/title")).filter(|t| !t.is_empty());
                    title.unwrap_or_else(|| basename(&m.get_string(&format!("playlist/{i}/filename")).unwrap_or_default()))
                })
                .collect();
        }
        let path_now = m.get_string("path").unwrap_or_default();
        if path_now != self.cur_path {
            // the last picture belongs to the song before: it is not kept up (a file with no picture of its own sends no
            // new frame to replace it), and the next draw asks mpv for what it has now
            self.frame = None;
            self.view = (0, 0);
        }
        self.cur_path = path_now;
        let tag = |k: &str| m.get_string(&format!("metadata/by-key/{k}")).unwrap_or_default();
        self.cur_artist = tag("artist");
        // only music is written down, never a film; the end of the last track (mpv holds at its end) closes the play
        let eof = m.get_bool("eof-reached").unwrap_or(false);
        let snap = (self.loaded && self.audio_only && !eof).then(|| Snapshot {
            playing: !self.paused,
            title: Some(tag("title")).filter(|t| !t.is_empty()).unwrap_or_else(|| self.media_title.clone()),
            artist: self.cur_artist.clone(),
            album: tag("album"),
            length_ms: (self.dur * 1000.0) as u64,
            position_ms: Some((self.pos * 1000.0) as u64),
        });
        self.rec.update(snap);
        if let Some(t) = toast {
            self.say(t);
        }
    }

    /// Render the video into a picture, when there is a new frame or the picture has to change size.
    fn render(&mut self, view: [f32; 2], scale: f32) {
        let Some(m) = &self.mpv else { return };
        let new = m.has_new_frame();
        let (rw, rh) = (((view[0] * scale * self.render_scale).round() as usize).max(2), ((view[1] * scale * self.render_scale).round() as usize).max(2));
        if !(new || (rw, rh) != self.view) || !self.loaded {
            return;
        }
        if self.buf.len() != rw * rh * 4 {
            self.buf = vec![0; rw * rh * 4];
        }
        let t = Instant::now();
        match m.render(rw, rh, &mut self.buf) {
            Ok(()) => {
                let ms = t.elapsed().as_secs_f32() * 1000.0;
                self.render_ms = if self.render_ms == 0.0 { ms } else { self.render_ms * 0.9 + ms * 0.1 };
                self.view = (rw, rh);
                self.frame = Some(Arc::new(Pic::from_bgra(rw as u32, rh as u32, std::mem::take(&mut self.buf), true, false)));
            }
            Err(e) => eprintln!("render: {e}"),
        }
        // keep up with the video: fewer pixels when a frame takes too long, more again when there is time to spare
        let budget = 1000.0 / self.fps.max(10.0);
        if self.last_adapt.elapsed() > Duration::from_millis(1500) && !self.paused {
            if self.render_ms > budget * 0.8 && self.render_scale > 0.35 {
                self.render_scale = (self.render_scale - 0.15).max(0.35);
                self.last_adapt = Instant::now();
                self.render_ms = 0.0;
            } else if self.render_ms < budget * 0.35 && self.render_scale < 1.0 {
                self.render_scale = (self.render_scale + 0.15).min(1.0);
                self.last_adapt = Instant::now();
                self.render_ms = 0.0;
            }
        }
    }

    /// The seek line with the two times at its ends, between `left` and `right`, its middle at height `seek_y`.
    fn seek_row(&mut self, ui: &mut Ui<'_>, left: f32, right: f32, seek_y: f32, ui_a: f32) {
        let bar = [left + 68.0, seek_y - 3.0, right - left - 136.0, 6.0];
        let shown_pos = self.seeking.map(|f| f * self.dur).unwrap_or(self.pos);
        let mut frac = if self.dur > 0.0 { (shown_pos / self.dur) as f32 } else { 0.0 };
        // what was played is a wave, running while it plays
        let playing = !self.paused && self.dur > 0.0;
        let colour = self.lib.flowing_colour(ui, &self.cur_path);
        let seek = widgets::wave_bar_over_picture(ui, bar, &mut frac, ui_a, Some(colour), [1.0; 3], playing);
        if self.dur > 0.0 {
            if seek.dragging {
                self.seeking = Some(frac as f64);
                // follow the pointer while it is dragged, but not on every frame
                if self.last_seek.elapsed() > Duration::from_millis(90) {
                    self.last_seek = Instant::now();
                    self.cmd(&["seek", &format!("{:.3}", frac as f64 * self.dur), "absolute+keyframes"]);
                }
            } else if let Some(f) = self.seeking.take() {
                // let go: the exact place
                self.cmd(&["seek", &format!("{:.3}", f * self.dur), "absolute+exact"]);
            }
            if seek.hover || seek.dragging {
                let tip = fmt_time(seek.at as f64 * self.dur);
                let tx = ui.mouse[0].clamp(bar[0] + 4.0, bar[0] + bar[2] - 4.0);
                ui.glass([tx - 28.0, seek_y - 40.0, 56.0, 24.0], 8.0, ui_a);
                ui.text_raw(tx, seek_y - 23.0, &tip, 12.0, true, [1.0; 3], ui_a, Align::Center);
            }
        } else {
            self.seeking = None;
        }
        ui.text_raw(left, seek_y + 4.5, &fmt_time(shown_pos), 12.5, false, [1.0; 3], 0.9 * ui_a, Align::Left);
        let total = if self.dur > 0.0 { fmt_time(self.dur) } else { tr("LIVE").into_owned() };
        ui.text_raw(right, seek_y + 4.5, &total, 12.5, false, [1.0; 3], 0.9 * ui_a, Align::Right);
    }

    /// The volume as a bar (0..130 %, in steps of 5): `vol_drag` says it is held, so the controls stay up meanwhile.
    fn volume_bar(&mut self, ui: &mut Ui<'_>, bar: [f32; 4], alpha: f32) {
        let mut v = if self.muted { 0.0 } else { (self.volume / 130.0) as f32 };
        let seek = seek_bar(ui, bar, &mut v, alpha, Some([1.0; 3]));
        self.vol_drag = seek.dragging;
        if seek.dragging {
            let v = (v as f64 * 130.0 / 5.0).round() * 5.0;
            if (v - self.volume).abs() > 0.1 || self.muted {
                if let Some(m) = &self.mpv {
                    m.set_f64("volume", v);
                    m.set_bool("mute", false);
                }
                self.volume = v;
                self.muted = false;
            }
        }
    }

    /// The library view: its list and bar; what it asks for is done here, with the player's own mpv.
    fn settings_items(&self) -> Vec<Item> {
        let s = &self.lib.settings;
        let theme = |id, name: &str, t| Item::new(id, name).checked(s.theme == t);
        let folders = self.lib.music_folders();
        let mut places = vec![Item::new(SET_ADD_FOLDER, "Add Folder…").icon("folder-plus"), Item::sep()];
        // a click on a folder takes it out of the library (not the last one)
        places.extend(folders.iter().enumerate().map(|(i, p)| Item::new(SET_FOLDER + i as u32, &p.display().to_string()).checked(true).enabled(folders.len() > 1)));
        vec![
            Item::parent("Theme", vec![theme(SET_THEME, "Follow System", Theme::System), theme(SET_THEME + 1, "Light", Theme::Light), theme(SET_THEME + 2, "Dark", Theme::Dark)]),
            Item::new(SET_GLASS, "Glass Player Bar").checked(s.glass_bar),
            Item::new(SET_COVERS, "Covers in the Song List").checked(s.covers),
            Item::new(SET_COVER_BUTTON, "Player Takes the Cover's Colours").checked(s.cover_button),
            Item::parent("Playing Screen", vec![Item::new(46, "Record").checked(self.look == Look::Record), Item::new(47, "Plain view").checked(self.look == Look::Plain)]),
            Item::sep(),
            Item::parent("Music Folders", places),
            Item::new(SET_RESCAN, "Rescan Library").icon("refresh-cw"),
        ]
    }

    /// A choice of the settings menu. False when `id` is not one.
    fn set(&mut self, id: u32) -> bool {
        let s = &mut self.lib.settings;
        match id {
            SET_THEME => s.theme = Theme::System,
            i if i == SET_THEME + 1 => s.theme = Theme::Light,
            i if i == SET_THEME + 2 => s.theme = Theme::Dark,
            SET_GLASS => s.glass_bar = !s.glass_bar,
            SET_COVERS => s.covers = !s.covers,
            SET_COVER_BUTTON => s.cover_button = !s.cover_button,
            46 | 47 => {
                self.look = if id == 46 { Look::Record } else { Look::Plain };
                s.record = id == 46;
            }
            SET_RESCAN => {
                self.lib.rescan();
                return true;
            }
            SET_WINDOW => {
                self.settings_open = true;
                return true;
            }
            SET_ADD_FOLDER => {
                self.pick_folder();
                return true;
            }
            i if i >= SET_FOLDER => {
                self.ask_remove = Some((i - SET_FOLDER) as usize);
                return true;
            }
            _ => return false,
        }
        self.lib.save_settings();
        true
    }

    /// The settings window.
    fn draw_settings(&mut self, ui: &mut Ui<'_>, size: [f32; 2], host: &mut Host) {
        let [w, h] = size;
        let ink = ui.ink;
        let mut used = false;
        ui.text(24.0, 34.0, "Settings", 17.0, true, ink, 1.0, Align::Left);
        if round_button(ui, w - 24.0, 28.0, "x", Round::ink(28.0).glyph(14.0)) {
            host.quit = true;
        }
        used |= ui.hit([w - 40.0, 12.0, 32.0, 32.0]);
        let mut f = Form::new(24.0, 82.0, w - 48.0, 44.0);
        let mut theme = self.lib.settings.theme;
        if f.pick(ui, "Theme", &mut theme, &[(Theme::System, "System"), (Theme::Light, "Light"), (Theme::Dark, "Dark")]) {
            self.set(SET_THEME + theme as u32);
        }
        let mut glass = self.lib.settings.glass_bar;
        f.toggle(ui, "Glass player bar", &mut glass);
        if glass != self.lib.settings.glass_bar {
            self.set(SET_GLASS);
        }
        let mut covers = self.lib.settings.covers;
        f.toggle(ui, "Covers in lists", &mut covers);
        if covers != self.lib.settings.covers {
            self.set(SET_COVERS);
        }
        let mut tinted = self.lib.settings.cover_button;
        f.toggle(ui, "Colours from the cover", &mut tinted);
        if tinted != self.lib.settings.cover_button {
            self.set(SET_COVER_BUTTON);
        }
        let mut record = self.look == Look::Record;
        if f.pick(ui, "Playing screen", &mut record, &[(true, "Record"), (false, "Plain")]) {
            self.set(if record { 46 } else { 47 });
        }
        used |= ui.hit([24.0, 60.0, w - 48.0, f.y - 60.0]);
        ui.text(24.0, f.y + 8.0, "Music folders", 12.0, true, ink, 0.5, Align::Left);
        let folders = self.lib.music_folders();
        let mut y = f.y + 22.0;
        for (i, p) in folders.iter().enumerate().take(4) {
            let r = [24.0, y, w - 48.0, 30.0];
            ui.fill(r, 9.0, ink, 0.05);
            ui.glyph(r[0] + 17.0, y + 15.0, 15.0, "folder", ui.accent, 1.0);
            let name = fit(ui, &p.display().to_string(), 12.5, false, r[2] - 70.0);
            ui.text_raw(r[0] + 34.0, y + 19.5, &name, 12.5, false, ink, 0.9, Align::Left);
            if folders.len() > 1 && round_button(ui, r[0] + r[2] - 17.0, y + 15.0, "x", Round::ink(22.0).glyph(11.0)) {
                self.ask_remove = Some(i);
            }
            used |= ui.hit(r);
            y += 34.0;
        }
        if folders.len() > 4 {
            ui.text_raw(24.0, y + 12.0, &format!("+ {}", folders.len() - 4), 12.0, false, ink, 0.5, Align::Left);
        }
        let add = [24.0, h - 52.0, 140.0, 32.0];
        if ui.button(add, "Add Folder…", true) {
            self.set(SET_ADD_FOLDER);
        }
        let again = [w - 24.0 - 120.0, h - 52.0, 120.0, 32.0];
        if ui.button(again, "Rescan", false) {
            self.set(SET_RESCAN);
        }
        used |= ui.hit(add) || ui.hit(again);
        // the empty part moves the window
        if ui.click && !used {
            host.drag = true;
        }
    }

    /// Ask for a folder in the desktop's file dialog (on a thread: the window keeps drawing).
    fn pick_folder(&mut self) {
        let (out, inbox) = app::channel::<Vec<std::path::PathBuf>>();
        if let Some(w) = &self.waker {
            inbox.connect(w.clone());
        }
        self.picking = Some(inbox);
        std::thread::spawn(move || {
            let files = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("memrium_files"))).filter(|p| p.exists()).unwrap_or_else(|| "memrium_files".into());
            let got = std::process::Command::new(files).args(["--choose", "dir", "--title", "Add Music Folder"]).stdin(std::process::Stdio::null()).output();
            let paths: Vec<std::path::PathBuf> = got
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .and_then(|t| t.lines().rev().find(|l| l.starts_with('{')).and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok()))
                .and_then(|j| j["paths"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(std::path::PathBuf::from)).collect()))
                .unwrap_or_default();
            out.send(paths);
        });
    }

    fn draw_library(&mut self, ui: &mut Ui<'_>, size: [f32; 2], host: &mut Host) {
        if let Some(picked) = self.picking.as_ref().and_then(|i| i.drain().into_iter().next()) {
            self.picking = None;
            self.lib.add_folders(&picked);
        }
        let found = self.lib.find(&self.cur_path).map(|t| (t.title.clone(), t.artist.clone()));
        let (title, artist) = match found {
            Some(f) if self.playing_media() => f,
            _ => (self.media_title.clone(), self.cur_artist.clone()),
        };
        let playing = self.playing_media();
        let now = library::Now {
            playing,
            paused: self.paused,
            title: &title,
            artist: &artist,
            path: &self.cur_path,
            pos_ms: (self.pos * 1000.0) as u64,
            len_ms: (self.dur * 1000.0) as u64,
            volume: if self.muted { 0.0 } else { self.volume as f32 / 100.0 },
            looping: self.looping,
        };
        let acts = self.lib.draw(ui, size, &now, chebrium::chrome::button_room(host)[1], chebrium::chrome::edge_button_inset(host));
        for act in acts {
            host.redraw = true;
            match act {
                library::Act::Play { paths, start } => self.play_paths(&paths, start),
                library::Act::Toggle => self.toggle_pause(),
                library::Act::Next => self.cmd(&["playlist-next"]),
                library::Act::Prev => self.cmd(&["playlist-prev"]),
                library::Act::Shuffle => {
                    let on = self.lib.toggle_shuffle();
                    self.cmd(&[if on { "playlist-shuffle" } else { "playlist-unshuffle" }]);
                }
                library::Act::Repeat => self.key(Key::Char('r'), KeyMods::default(), host),
                library::Act::SeekMs(ms) => self.cmd(&["seek", &format!("{:.2}", ms as f64 / 1000.0), "absolute"]),
                library::Act::Volume(v) => {
                    self.volume = (v as f64 * 100.0).clamp(0.0, 130.0);
                    if let Some(m) = &self.mpv {
                        m.set_f64("volume", self.volume);
                        m.set_bool("mute", false);
                    }
                    self.muted = false;
                }
                library::Act::Open => self.mode = Mode::Player,
                library::Act::Settings => self.settings_open = true,
                library::Act::Drag(path, cover) => host.start_drag = Some(drag_out(&path, &cover, host.scale)),
            }
        }
        library::Library::chrome(ui, host, size);
        let t = if playing && !title.is_empty() { format!("{title} - Endorphin") } else { tr("Music").into_owned() };
        if t != self.title {
            host.title = Some(t.clone());
            self.title = t;
        }
    }

    /// Makes `paths` mpv's playlist with the one at `start` playing, the others kept in order around it.
    fn play_paths(&mut self, paths: &[std::path::PathBuf], start: usize) {
        let Some(first) = paths.get(start) else { return };
        let name = |p: &std::path::Path| p.to_string_lossy().to_string();
        self.cmd(&["loadfile", &name(first), "replace"]);
        for p in &paths[start + 1..] {
            self.cmd(&["loadfile", &name(p), "append"]);
        }
        for (i, p) in paths[..start].iter().enumerate() {
            self.cmd(&["loadfile", &name(p), "insert-at", &i.to_string()]);
        }
        if let Some(m) = &self.mpv {
            m.set_bool("pause", false);
        }
        self.paused = false;
    }

    fn toggle_pause(&mut self) {
        if let Some(m) = &self.mpv {
            m.set_bool("pause", !self.paused);
        }
        self.paused = !self.paused;
    }

    fn seek_by(&mut self, secs: f64) {
        self.cmd(&["seek", &format!("{secs}"), "relative"]);
        self.say(format!("{}{}s", if secs > 0.0 { "+" } else { "−" }, secs.abs()));
    }

    fn set_volume(&mut self, v: f64) {
        let v = v.clamp(0.0, 130.0);
        if let Some(m) = &self.mpv {
            m.set_f64("volume", v);
            m.set_bool("mute", false);
        }
        self.volume = v;
        self.muted = false;
        self.say(trf("Volume {}%", &[format!("{:.0}", v)]));
    }

    fn set_speed(&mut self, v: f64) {
        let v = v.clamp(0.25, 4.0);
        if let Some(m) = &self.mpv {
            m.set_f64("speed", v);
        }
        self.speed = v;
        self.say(trf("Speed {}×", &[format!("{:.2}", v)]));
    }

    fn step_speed(&mut self) {
        let next = SPEEDS.iter().copied().find(|s| *s > self.speed + 0.01).unwrap_or(SPEEDS[0]);
        self.set_speed(next);
    }

    /// Describe the selected track of a kind ("audio", "sub"): the language and the title, or the codec.
    fn selected_track(&self, kind: &str) -> Option<String> {
        let m = self.mpv.as_ref()?;
        for i in 0..m.get_i64("track-list/count").unwrap_or(0) {
            let t = |k: &str| m.get_string(&format!("track-list/{i}/{k}")).unwrap_or_default();
            if t("type") == kind && m.get_bool(&format!("track-list/{i}/selected")).unwrap_or(false) {
                let parts: Vec<String> = [t("lang"), t("title"), t("codec")].into_iter().filter(|s| !s.is_empty()).collect();
                return Some(if parts.is_empty() { format!("Track {}", t("id")) } else { parts.join(" · ") });
            }
        }
        None
    }

    fn cycle_track(&mut self, kind: &str, label: &str) {
        self.cmd(&["cycle", kind]);
        let now = self.selected_track(kind);
        // mpv needs a moment to switch; ask again for the name
        std::thread::sleep(Duration::from_millis(30));
        let now = self.selected_track(kind).or(now);
        self.say(trf(&format!("{label}: {{}}"), &[now.unwrap_or_else(|| tr("off").into_owned())]));
    }

    fn toggle_fullscreen(&mut self, host: &mut Host) {
        self.fullscreen = !self.fullscreen;
        host.fullscreen = Some(self.fullscreen);
    }

    fn playing_media(&self) -> bool {
        self.loaded && !self.playlist.is_empty()
    }

    /// How the music is shown, when it is shown with a record at all: music only (no picture, or only a cover), and when
    /// the look was not switched to the plain one.
    fn deck_look(&self) -> Option<Look> {
        (self.look != Look::Plain && self.audio_only && self.playing_media() && self.error.is_none()).then_some(self.look)
    }
}

/// A round white button over the picture; `size` is the glyph's, `on` puts it on the accent.
fn icon_button(ui: &mut Ui<'_>, cx: f32, cy: f32, icon: &str, size: f32, alpha: f32, on: bool) -> bool {
    round_button(ui, cx, cy, icon, Round::light(38.0).glyph(size).alpha(alpha).on(on))
}

impl App for Player {
    fn start(&mut self, waker: Waker) {
        self.waker = Some(waker.clone());
        self.lib.start(waker.clone());
        match Mpv::new(move || waker.wake()) {
            Ok(m) => {
                for (i, a) in self.args.iter().enumerate() {
                    let path = std::path::Path::new(a);
                    // a bare file name given on the command line means that file
                    let target = if path.exists() { path.canonicalize().map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| a.clone()) } else { a.clone() };
                    let _ = m.command(&["loadfile", &target, if i == 0 { "replace" } else { "append" }]);
                }
                self.mpv = Some(m);
            }
            Err(e) => self.error = Some(e),
        }
    }

    // the library follows the desktop's theme like any program; a picture or a record sits on black whatever the theme
    fn style(&self, look: &Appearance) -> Style {
        match (self.mode == Mode::Library, self.lib.settings.theme) {
            (true, Theme::System) => look.style(),
            (true, Theme::Light) => Style::new(false, look.accent),
            _ => Style::new(true, look.accent),
        }
    }

    fn background(&self, look: &Appearance) -> ([f32; 3], f32) {
        match (self.mode == Mode::Library, self.lib.settings.theme) {
            (true, Theme::System | Theme::Light) if !look.dark => look.background(),
            // a light library on a dark desktop has a light ground of its own
            (true, Theme::Light) => ([0.96, 0.96, 0.97], 1.0),
            _ => ([0.0, 0.0, 0.0], 1.0),
        }
    }

    fn dropped(&mut self, files: Vec<std::path::PathBuf>, _text: String, host: &mut Host) {
        host.redraw = true;
        // a folder joins the library; files are played
        if self.lib.add_folders(&files) {
            return;
        }
        let paths: Vec<std::path::PathBuf> = files.into_iter().filter(|p| p.is_file()).collect();
        if !paths.is_empty() {
            self.play_paths(&paths, 0);
            self.mode = Mode::Player;
        }
    }

    fn dialogs(&mut self) -> Vec<DialogSpec> {
        let mut all = Vec::new();
        if self.settings_open {
            all.push(DialogSpec::new(DIALOG_SETTINGS, tr("Settings"), (440, 504)));
        }
        if self.ask_remove.is_some() {
            all.push(DialogSpec::new(DIALOG_REMOVE, tr("Remove Folder"), (420, 180)));
        }
        all
    }

    fn draw_dialog(&mut self, id: u32, ui: &mut Ui<'_>, size: [f32; 2], host: &mut Host) {
        if id == DIALOG_SETTINGS {
            self.draw_settings(ui, size, host);
            return;
        }
        let Some(i) = self.ask_remove else { return };
        let name = self.lib.music_folders().get(i).map(|p| p.display().to_string()).unwrap_or_default();
        let words = format!("{name}\n{}", tr("Its songs leave the library. The files stay where they are."));
        match app::alert(ui, size, host, "folder", &tr("Remove this folder?"), &words, &[&tr("Cancel"), &tr("Remove")]) {
            Some(b) => {
                if b == 1 {
                    self.lib.remove_folder(i);
                }
                self.ask_remove = None;
            }
            None => {}
        }
    }

    fn dialog_closed(&mut self, id: u32) {
        if id == DIALOG_SETTINGS {
            self.settings_open = false;
        } else {
            self.ask_remove = None;
        }
    }

    fn menus(&self) -> Vec<Menu> {
        vec![
            Menu::new("File", vec![Item::new(1, "Close").key("Q")]),
            Menu::new(
                "Playback",
                vec![
                    Item::new(10, "Play / Pause").key("Space"),
                    Item::new(11, "Back 5 s").key("←"),
                    Item::new(12, "Forward 5 s").key("→"),
                    Item::new(13, "To the Start").key("Home"),
                    Item::sep(),
                    Item::new(14, "Next").key("N"),
                    Item::new(15, "Previous").key("P"),
                    Item::sep(),
                    Item::new(16, "Repeat").key("R").checked(self.looping),
                    Item::new(17, "Faster").key("]"),
                    Item::new(18, "Slower").key("["),
                    Item::new(19, "Normal Speed").key("⌫"),
                ],
            ),
            Menu::new("Audio", vec![Item::new(30, "Mute").key("M").checked(self.muted), Item::new(31, "Volume Up").key("↑"), Item::new(32, "Volume Down").key("↓"), Item::new(33, "Next Audio Track").key("A")]),
            Menu::new("View", vec![Item::new(48, "Library").key("B").checked(self.mode == Mode::Library), Item::new(40, "Full Screen").key("F").checked(self.fullscreen), Item::new(41, "Playlist").key("L").checked(self.show_list), Item::new(42, "Show Info").key("I").checked(self.show_info), Item::new(43, "Subtitles").key("S"), Item::sep(), Item::new(44, "Save a Picture").key("C"), Item::sep(), Item::new(46, "Record").checked(self.look == Look::Record), Item::new(47, "Plain view").key("V").checked(self.look == Look::Plain)]),
            Menu::new("Settings", [vec![Item::new(SET_WINDOW, "Settings…"), Item::sep()], self.settings_items()].concat()),
        ]
    }

    fn menu_action(&mut self, id: u32, host: &mut Host) {
        if self.set(id) {
            host.redraw = true;
            return;
        }
        let key = match id {
            1 => Key::Char('q'),
            10 => Key::Char(' '),
            11 => Key::Left,
            12 => Key::Right,
            13 => Key::Home,
            14 => Key::Char('n'),
            15 => Key::Char('p'),
            16 => Key::Char('r'),
            17 => Key::Char(']'),
            18 => Key::Char('['),
            19 => Key::Backspace,
            30 => Key::Char('m'),
            31 => Key::Up,
            32 => Key::Down,
            33 => Key::Char('a'),
            40 => Key::Char('f'),
            41 => Key::Char('l'),
            42 => Key::Char('i'),
            43 => Key::Char('s'),
            44 => Key::Char('c'),
            48 => Key::Char('b'),
            _ => return,
        };
        self.key(key, KeyMods::default(), host);
    }

    fn key(&mut self, key: Key, mods: KeyMods, host: &mut Host) {
        host.redraw = true;
        self.touch();
        match key {
            Key::Char(' ') | Key::Char('k') => self.toggle_pause(),
            Key::Left => self.seek_by(if mods.ctrl { -60.0 } else if mods.shift { -1.0 } else { -5.0 }),
            Key::Right => self.seek_by(if mods.ctrl { 60.0 } else if mods.shift { 1.0 } else { 5.0 }),
            Key::Up => self.set_volume(self.volume + 5.0),
            Key::Down => self.set_volume(self.volume - 5.0),
            Key::Char('m') => {
                if let Some(m) = &self.mpv {
                    m.set_bool("mute", !self.muted);
                }
                self.muted = !self.muted;
                self.say(if self.muted { tr("Muted") } else { tr("Sound on") }.into_owned());
            }
            Key::Char('f') => self.toggle_fullscreen(host),
            Key::Esc => {
                if self.fullscreen {
                    self.toggle_fullscreen(host);
                } else {
                    host.quit = true;
                }
            }
            Key::Char('q') => host.quit = true,
            Key::Char('n') | Key::Char('>') | Key::PageDown => self.cmd(&["playlist-next"]),
            Key::Char('p') | Key::Char('<') | Key::PageUp => self.cmd(&["playlist-prev"]),
            // in the library S opens the statistics (subtitles mean nothing there)
            Key::Char('s') if self.mode == Mode::Library => self.lib.show_stats(),
            Key::Char('s') => self.cycle_track("sub", "Subtitles"),
            Key::Char('a') => self.cycle_track("audio", "Audio"),
            Key::Char('l') => {
                self.show_list = !self.show_list;
                self.list_target = 0.0;
            }
            Key::Char('i') => self.show_info = !self.show_info,
            Key::Char('b') => self.mode = if self.mode == Mode::Library { Mode::Player } else { Mode::Library },
            Key::Char('v') => {
                self.look = match self.look {
                    Look::Record => Look::Plain,
                    Look::Plain => Look::Record,
                };
                self.say(match self.look {
                    Look::Record => tr("Record"),
                    Look::Plain => tr("Plain view"),
                }.into_owned());
            }
            Key::Char('.') => self.cmd(&["frame-step"]),
            Key::Char(',') => self.cmd(&["frame-back-step"]),
            Key::Char(']') => self.set_speed(self.speed * 1.1),
            Key::Char('[') => self.set_speed(self.speed / 1.1),
            Key::Backspace => self.set_speed(1.0),
            Key::Char('r') => {
                if let Some(m) = &self.mpv {
                    m.set_str("loop-file", if self.looping { "no" } else { "inf" });
                }
                self.looping = !self.looping;
                self.say(if self.looping { tr("Repeat on") } else { tr("Repeat off") }.into_owned());
            }
            Key::Char('c') => {
                self.cmd(&["screenshot"]);
                self.say(tr("Screenshot saved to Pictures").into_owned());
            }
            Key::Home => self.cmd(&["seek", "0", "absolute"]),
            _ => {}
        }
    }

    fn draw(&mut self, ui: &mut Ui<'_>, size: [f32; 2], host: &mut Host) {
        let [w, h] = size;
        let scale = host.scale.max(1.0);
        let resizing = chrome::resize_borders(ui, host, size);
        self.sync();
        if self.lib.poll() {
            host.redraw = true;
        }
        if self.mode == Mode::Library {
            self.draw_library(ui, size, host);
            self.keep_ticking();
            return;
        }
        if (ui.mouse[0] - self.last_mouse[0]).abs() + (ui.mouse[1] - self.last_mouse[1]).abs() > 0.5 || ui.click {
            self.last_mouse = ui.mouse;
            self.touch();
        }
        // the playlist slides in from the right and takes its share of the window
        let list_open = ui.ease(K_LIST, if self.show_list { 1.0 } else { 0.0 }, 14.0);
        let vw = w - LIST_W * list_open;
        let vr = [0.0, 0.0, vw, h];
        let look = self.deck_look();
        // the record's label is the cover: mpv draws it filling a square the size of the label
        let on_label = look == Some(Look::Record);
        if on_label != self.panscan_on {
            if let Some(m) = &self.mpv {
                m.set_f64("panscan", if on_label { 1.0 } else { 0.0 });
            }
            self.panscan_on = on_label;
        }
        if on_label {
            let side = record::geometry(vw, h, scale).label_view();
            self.render([side, side], scale);
        } else {
            self.render([vw, h], scale);
        }
        let deck = look.is_some();
        self.spinning = false;
        if look == Some(Look::Record) {
            self.draw_record(ui, vw, h, scale);
        }

        // ---- the picture
        if let Some(frame) = self.frame.as_ref().filter(|_| !deck) {
            ui.picture(vr, frame, [0.0, 0.0, frame.w as f32, frame.h as f32], 1.0);
        }
        let state_msg = if let Some(e) = &self.error {
            Some((e.clone(), true))
        } else if self.mpv.is_some() && !self.playing_media() && self.args.is_empty() {
            Some((tr("Nothing to play. Open a file or a link: memrium_endorphin <file | url> …").into_owned(), false))
        } else {
            None
        };
        if let Some((msg, bad)) = state_msg {
            ui.glyph(vw / 2.0, h / 2.0 - 40.0, 56.0, if bad { "info" } else { "play" }, [1.0; 3], 0.3);
            let msg = fit(ui, &msg, 14.0, false, vw - 60.0);
            ui.text_raw(vw / 2.0, h / 2.0 + 20.0, &msg, 14.0, false, [1.0; 3], 0.65, Align::Center);
        } else if !self.has_video && self.playing_media() && !deck {
            // music without a cover: the title in the middle
            ui.glyph(vw / 2.0, h / 2.0 - 36.0, 64.0, "audio-lines", ui.accent, 0.8);
            let t = fit(ui, &self.media_title, 18.0, true, vw - 80.0);
            ui.text_raw(vw / 2.0, h / 2.0 + 36.0, &t, 18.0, true, [1.0; 3], 0.9, Align::Center);
        }
        if self.buffering {
            ui.text(vw / 2.0, h / 2.0 + 6.0, "Buffering…", 15.0, true, [1.0; 3], 0.85, Align::Center);
        }

        // ---- the pointer on the picture: click pauses, double click toggles fullscreen, the wheel changes the volume
        let over_list = list_open > 0.05 && ui.mouse[0] > vw;
        let bar_zone = [0.0, h - 146.0, vw, 146.0];
        let controls_on = !self.playing_media() || self.paused || self.last_move.elapsed() < IDLE || self.seeking.is_some() || self.vol_drag;
        let ui_a = ui.ease(K_UI, if controls_on { 1.0 } else { 0.0 }, 9.0);
        let over_bar = ui_a > 0.3 && inside(ui.mouse, bar_zone);
        if ui.click && !over_list && !over_bar && !resizing && !deck && self.playing_media() && ui.mouse[1] > 50.0 {
            if ui.double {
                self.toggle_pause();
                self.toggle_fullscreen(host);
            } else {
                self.toggle_pause();
            }
        }
        // (over the playlist the wheel scrolls it: its scroll area takes it)
        if ui.scroll != 0.0 && self.mpv.is_some() && !over_list {
            self.set_volume(self.volume - ui.scroll as f64 / 40.0 * 5.0);
            ui.scroll = 0.0;
        }

        // ---- the controls
        // (the record look has the same bar; its title is under the record, so the top of the window stays clear)
        if ui_a > 0.01 && self.playing_media() {
            // a dark veil under the buttons and over the title, fading in steps
            // thin steps of whole pixels that get darker towards the edge, so they read as a smooth gradient
            for i in 0..25 {
                let t = i as f32 / 24.0;
                ui.fill([0.0, (h - 168.0).round() + 6.0 * i as f32, vw, 6.0], 0.0, [0.0; 3], if deck { 0.5 } else { 0.74 } * t * t * ui_a);
            }
        }
        if ui_a > 0.01 && self.playing_media() && !deck {
            for i in 0..10 {
                let t = 1.0 - i as f32 / 10.0;
                ui.fill([0.0, 7.0 * i as f32, vw, 7.0], 0.0, [0.0; 3], 0.58 * t * t * ui_a);
            }
            let mac = host.appearance.decor == Decor::Mac;
            let title_x = if mac { 100.0 } else { 22.0 };
            let title = fit(ui, &self.media_title, 15.0, true, vw - title_x - 190.0);
            ui.text_raw(title_x, 30.0, &title, 15.0, true, [1.0; 3], 0.95 * ui_a, Align::Left);
            if self.playlist.len() > 1 {
                ui.text_raw(if mac { vw - 22.0 } else { vw - 170.0 }, 30.0, &format!("{} / {}", self.plpos + 1, self.playlist.len()), 13.0, false, [1.0; 3], 0.7 * ui_a, Align::Right);
            }
        }
        if ui_a > 0.01 && self.playing_media() {
            self.seek_row(ui, 24.0, vw - 24.0, h - 96.0, ui_a);

            // buttons, on a pill of glass that floats a little above the bottom edge, over the picture
            let cy = h - 52.0;
            ui.glass([14.0, cy - 28.0, vw - 28.0, 56.0], 28.0, ui_a);
            if icon_button(ui, 40.0, cy, "skip-back", 20.0, ui_a, false) {
                self.cmd(&["playlist-prev"]);
            }
            // the big play / pause button
            let colour = self.lib.flowing_colour(ui, &self.cur_path);
            if widgets::jelly_button(ui, 89.0, cy, 46.0, if self.paused { "play" } else { "pause" }, Some(colour), ui_a) {
                self.toggle_pause();
            }
            if icon_button(ui, 138.0, cy, "skip-forward", 20.0, ui_a, false) {
                self.cmd(&["playlist-next"]);
            }
            // volume
            let vicon = if self.muted || self.volume < 1.0 { "volume-x" } else if self.volume < 50.0 { "volume-1" } else { "volume-2" };
            if icon_button(ui, 184.0, cy, vicon, 19.0, ui_a, false) {
                if let Some(m) = &self.mpv {
                    m.set_bool("mute", !self.muted);
                }
                self.muted = !self.muted;
            }
            // a narrow window drops what it has no room for: the volume's bar and number first, then the right-hand
            // buttons from the inside out, so nothing lies on anything else
            let show_bar = vw >= 640.0;
            let show_pct = vw >= 780.0;
            let left_end = if show_pct { 350.0 } else if show_bar { 312.0 } else { 206.0 };
            let limit = left_end + 14.0;
            let edge = std::cell::Cell::new(vw);
            let fits = |cx: f32, half: f32| {
                let ok = cx - half >= limit;
                if ok {
                    edge.set(cx - half);
                }
                ok
            };
            let vbar = [212.0, cy - 2.5, 96.0, 5.0];
            if show_bar {
                self.volume_bar(ui, vbar, ui_a);
            }
            if show_pct {
                ui.text_raw(vbar[0] + vbar[2] + 26.0, cy + 4.5, &format!("{:.0}%", if self.muted { 0.0 } else { self.volume }), 12.0, false, [1.0; 3], 0.7 * ui_a, Align::Left);
            }
            // the title between the two groups, when there is room
            // the right-hand group, from the edge inwards
            let mut x = vw - 38.0;
            if fits(x, 21.0) && icon_button(ui, x, cy, "library", 19.0, ui_a, false) {
                self.mode = Mode::Library;
                host.redraw = true;
            }
            x -= 42.0;
            if fits(x, 21.0) && icon_button(ui, x, cy, if self.fullscreen { "minimize-2" } else { "maximize-2" }, 19.0, ui_a, false) {
                self.toggle_fullscreen(host);
            }
            x -= 42.0;
            if fits(x, 21.0) && icon_button(ui, x, cy, "list", 19.0, ui_a, self.show_list) {
                self.show_list = !self.show_list;
                self.list_target = 0.0;
            }
            x -= 42.0;
            if fits(x, 21.0) && icon_button(ui, x, cy, "info", 19.0, ui_a, self.show_info) {
                self.show_info = !self.show_info;
            }
            x -= 42.0;
            if fits(x, 21.0) && icon_button(ui, x, cy, "repeat", 19.0, ui_a, self.looping) {
                if let Some(m) = &self.mpv {
                    m.set_str("loop-file", if self.looping { "no" } else { "inf" });
                }
                self.looping = !self.looping;
            }
            x -= 42.0;
            if fits(x, 21.0) && icon_button(ui, x, cy, "captions", 20.0, ui_a, false) {
                self.cycle_track("sub", "Subtitles");
            }
            x -= 42.0;
            if fits(x, 21.0) && icon_button(ui, x, cy, "audio-lines", 19.0, ui_a, false) {
                self.cycle_track("audio", "Audio");
            }
            x -= 54.0;
            // the speed, a pill that steps through the usual rates
            let sr = [x - 24.0, cy - 14.0, 48.0, 28.0];
            if fits(x, 24.0) {
                let shov = ui.hit(sr) && ui_a > 0.3;
                let sw = ui.ease(K_VOL + 11, if shov { 1.0 } else { 0.0 }, 22.0);
                ui.fill(sr, 14.0, [1.0; 3], (0.10 + 0.12 * sw + if (self.speed - 1.0).abs() > 0.01 { 0.12 } else { 0.0 }) * ui_a);
                ui.text_raw(x, cy + 4.5, &format!("{}×", (self.speed * 100.0).round() / 100.0), 12.5, true, [1.0; 3], 0.95 * ui_a, Align::Center);
                if ui.click && shov {
                    self.step_speed();
                }
            }
            let title_x0 = 330.0;
            let title_x1 = edge.get() - 16.0;
            if title_x1 - title_x0 > 140.0 && !deck {
                let t = fit(ui, &self.media_title, 13.0, false, title_x1 - title_x0);
                ui.text_raw((title_x0 + title_x1) / 2.0, cy + 4.5, &t, 13.0, false, [1.0; 3], 0.6 * ui_a, Align::Center);
            }
        }

        // ---- a short message (volume, speed, track, seek) at the top
        if let Some((text, at)) = self.toast.clone() {
            let age = at.elapsed().as_secs_f32();
            let a = ui.ease(K_TOAST, if age < 1.7 { 1.0 } else { 0.0 }, 12.0);
            if a > 0.02 {
                let tw = ui.measure_raw(&text, 14.0, true) + 36.0;
                ui.glass([vw / 2.0 - tw / 2.0, 54.0, tw, 34.0], 17.0, a);
                ui.text_raw(vw / 2.0, 76.0, &text, 14.0, true, [1.0; 3], a, Align::Center);
            } else if age > 3.0 {
                self.toast = None;
            }
        }

        // ---- what is playing, technically
        if self.show_info {
            if let Some(m) = &self.mpv {
                let g = |k: &str| m.get_string(k).unwrap_or_else(|| "-".into());
                let (vc, ac) = (g("video-codec"), g("audio-codec-name"));
                let lines = [
                    ("File", g("file-format")),
                    ("Video", format!("{} · {}×{} · {:.2} fps", vc.split(' ').next().unwrap_or("-"), g("video-params/w"), g("video-params/h"), self.fps)),
                    ("Audio", format!("{} · {} ch · {} Hz", ac, g("audio-params/hr-channels"), g("audio-params/samplerate"))),
                    ("Decoder", g("hwdec-current")),
                    ("Dropped", trf("{} frames", &[g("frame-drop-count")])),
                    ("Display", format!("{}×{} px, {:.0}% quality, {:.1} ms a frame", self.view.0, self.view.1, self.render_scale * 100.0, self.render_ms)),
                ];
                widgets::facts_panel(ui, 18.0, 56.0, 380.0, &lines);
            }
        }

        // ---- the playlist panel
        if list_open > 0.01 {
            let px = vw;
            ui.fill([px, 0.0, LIST_W + 1.0, h], 0.0, [0.075, 0.082, 0.105], 1.0);
            ui.fill([px, 0.0, 1.0, h], 0.0, [1.0; 3], 0.08);
            ui.text(px + 20.0, 34.0, "Playlist", 15.0, true, [1.0; 3], 0.95, Align::Left);
            ui.text_raw(px + LIST_W - 150.0, 34.0, &format!("{}", self.playlist.len()), 13.0, false, [1.0; 3], 0.5, Align::Right);
            let row_h = 38.0;
            let n = self.playlist.len();
            let mut play = None;
            let area = widgets::scroll_area(ui, [px, 52.0, LIST_W, h - 52.0], n as f32 * row_h + 12.0, &mut self.list_target);
            for i in area.rows(row_h, n) {
                let r = [px + 10.0, area.y(6.0 + i as f32 * row_h), LIST_W - 20.0, row_h - 4.0];
                let cur = i as i64 == self.plpos;
                let hov = area.hit(ui, r);
                widgets::list_row(ui, r, 10.0, 90_000 + i as u64, hov, cur);
                ui.text_raw(r[0] + 14.0, r[1] + r[3] / 2.0 + 4.8, &format!("{}", i + 1), 11.5, false, [1.0; 3], 0.4, Align::Left);
                if cur {
                    ui.glyph(r[0] + 42.0, r[1] + r[3] / 2.0, 14.0, if self.paused { "pause" } else { "play" }, ui.accent, 1.0);
                }
                let name = fit(ui, &self.playlist[i], 13.0, cur, r[2] - 80.0);
                ui.text_raw(r[0] + 62.0, r[1] + r[3] / 2.0 + 4.8, &name, 13.0, cur, [1.0; 3], if cur { 1.0 } else { 0.85 }, Align::Left);
                if ui.click && hov {
                    play = Some(i);
                }
            }
            area.end(ui);
            if let Some(i) = play {
                self.cmd(&["set", "playlist-pos", &i.to_string()]);
            }
        }

        // the window's own buttons in the desktop's style, and the top edge that moves the window
        if ui_a > 0.01 {
            let on_button = chrome::controls(ui, host, 0.0, w, 22.0, ui_a);
            if ui.click && !on_button && !resizing && ui.mouse[1] < 44.0 && ui_a > 0.3 {
                if ui.double {
                    host.toggle_maximize = true;
                } else {
                    host.drag = true;
                }
            }
        }

        self.keep_ticking();
        let title = if self.media_title.is_empty() { "Endorphin".to_string() } else { format!("{} - Endorphin", self.media_title) };
        if title != self.title {
            host.title = Some(title.clone());
            self.title = title;
        }
    }
}

/// A song on its way to another program: its file, with its cover under the pointer.
fn drag_out(path: &std::path::Path, cover: &str, scale: f32) -> DragOut {
    let list = (file_uri(path) + "\r\n").into_bytes();
    let make: Arc<dyn Fn() -> Vec<u8> + Send + Sync> = Arc::new(move || list.clone());
    let s = scale.max(1.0).round();
    let side = (48.0 * s) as u32;
    // a song with no cover is a plain square of its own
    let rgba = covers::drag_picture(cover, side).unwrap_or_else(|| [120u8, 120, 130, 220].repeat((side * side) as usize));
    DragOut { offers: vec![("text/uri-list".into(), make)], icon: Some(DragIcon { rgba, w: side, h: side, scale: s as i32, hot: [24, 24] }) }
}

fn file_uri(path: &std::path::Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    app::run(Config::new("Memrium Endorphin", "memrium-endorphin").size(1100, 660).min_size(560, 360).decorations(Decorations::Client), Player::new(args));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_short_until_they_need_hours() {
        assert_eq!(fmt_time(0.0), "0:00");
        assert_eq!(fmt_time(65.4), "1:05");
        assert_eq!(fmt_time(3725.0), "1:02:05");
        assert_eq!(fmt_time(f64::NAN), "--:--");
    }

    #[test]
    fn playlist_names_drop_the_folder_and_the_extension() {
        assert_eq!(basename("/home/me/Music/Song One.mp3"), "Song One");
        assert_eq!(basename("clip.final.mkv"), "clip.final");
        assert_eq!(basename("https://example.com/live/stream.m3u8"), "https://example.com/live/stream.m3u8");
        assert_eq!(basename("/data/noext"), "noext");
    }
}
