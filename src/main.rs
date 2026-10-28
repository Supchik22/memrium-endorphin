//! Memrium Player: a media player built on Chebrium, with libmpv doing the decoding. Everything mpv plays works here
//! (any format, network streams, subtitles, several audio tracks); the controls, the playlist and the look are ours.
//!
//! mpv's software renderer is single-threaded, so the player measures how long a frame takes and renders at a lower
//! resolution (scaled up smoothly) when the machine cannot keep up, then recovers when it can.
//!
//! Music (no picture, or only a cover) is shown as a cassette with turning reels (`cassette.rs`) or as a record turning on
//! its platter (`record.rs`), each with a deck of keys under it; `V` goes through them and the plain look.

mod cassette;
mod mpv;
mod record;

use chebrium::app::{self, App, Config, Decorations, Host, Waker};
use chebrium::appmenu::{Item, Menu};
use chebrium::chrome;
use chebrium::i18n::{tr, trf};
use chebrium::theme::{Appearance, Decor};
use chebrium::draw::Align;
use chebrium::input::{Key, KeyMods};
use chebrium::picture::Pic;
use chebrium::style::Style;
use chebrium::ui::{inside, Ui};
use mpv::{Event, Mpv};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const K_UI: u64 = 80_000;
const K_LIST: u64 = 80_001;
const K_TOAST: u64 = 80_002;
const K_SEEK: u64 = 80_003;
const K_LIST_SCROLL: u64 = 80_004;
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
    Cassette,
    Record,
    /// as a video is: the cover (or the title) and the glass bar
    Plain,
}

struct Player {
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
    reels: [f32; 2],
    reel_clock: Instant,
    /// the reels are turning: the window has to be redrawn many times a second
    cassette_live: bool,
    /// the static part of the cassette as a picture, and what it was made for (size, scale, case); the key of the last
    /// frame, to see when the size has settled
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
            // `MEMRIUM_PLAYER_LOOK=record|plain` starts in another look (the choice is not kept between runs)
            look: match std::env::var("MEMRIUM_PLAYER_LOOK").as_deref() {
                Ok("record") => Look::Record,
                Ok("plain") => Look::Plain,
                _ => Look::Cassette,
            },
            reels: [0.0, 1.0],
            reel_clock: Instant::now(),
            cassette_live: false,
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
    /// or twenty when the reels of the cassette turn.
    fn keep_ticking(&self) {
        if !self.paused && self.loaded && !self.ticker.swap(true, Ordering::SeqCst) {
            let (flag, waker) = (self.ticker.clone(), self.waker.clone());
            let ms = if self.cassette_live { cassette::FRAME_MS } else { 250 };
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
        let hot = [bar[0] - 8.0, seek_y - 14.0, bar[2] + 16.0, 28.0];
        let hover = ui.hit(hot) && ui_a > 0.3;
        let grown = ui.ease(K_SEEK, if hover || self.seeking.is_some() { 1.0 } else { 0.0 }, 18.0);
        let shown_pos = self.seeking.map(|f| f * self.dur).unwrap_or(self.pos);
        let frac = if self.dur > 0.0 { (shown_pos / self.dur) as f32 } else { 0.0 };
        let (at, down) = track(ui, bar, hot, frac, grown, ui_a, ui.accent);
        if self.dur > 0.0 {
            if down {
                self.seeking = Some(at as f64);
            }
            if let Some(f) = self.seeking {
                if ui.held {
                    self.seeking = Some(at as f64);
                    // follow the pointer while it is dragged, but not on every frame
                    if self.last_seek.elapsed() > Duration::from_millis(90) {
                        self.last_seek = Instant::now();
                        self.cmd(&["seek", &format!("{:.3}", at as f64 * self.dur), "absolute+keyframes"]);
                    }
                } else {
                    self.cmd(&["seek", &format!("{:.3}", f * self.dur), "absolute+exact"]);
                    self.seeking = None;
                }
            }
            let kx = bar[0] + bar[2] * frac.clamp(0.0, 1.0);
            if grown > 0.05 {
                ui.fill([kx - 7.0, seek_y - 7.0, 14.0, 14.0], 7.0, [1.0; 3], grown * ui_a);
            }
            if hover || self.seeking.is_some() {
                let tip = fmt_time(at as f64 * self.dur);
                ui.glass([ui.mouse[0].clamp(bar[0] + 4.0, bar[0] + bar[2] - 4.0) - 28.0, seek_y - 40.0, 56.0, 24.0], 8.0, ui_a);
                ui.text_raw(ui.mouse[0].clamp(bar[0] + 4.0, bar[0] + bar[2] - 4.0), seek_y - 23.0, &tip, 12.0, true, [1.0; 3], ui_a, Align::Center);
            }
        }
        ui.text_raw(left, seek_y + 4.5, &fmt_time(shown_pos), 12.5, false, [1.0; 3], 0.9 * ui_a, Align::Left);
        let total = if self.dur > 0.0 { fmt_time(self.dur) } else { tr("LIVE").into_owned() };
        ui.text_raw(right, seek_y + 4.5, &total, 12.5, false, [1.0; 3], 0.9 * ui_a, Align::Right);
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
}

fn icon_button(ui: &mut Ui<'_>, cx: f32, cy: f32, icon: &str, size: f32, alpha: f32, on: bool) -> bool {
    let r = [cx - 19.0, cy - 19.0, 38.0, 38.0];
    let hov = alpha > 0.3 && ui.hit(r);
    let key = ui.id() * 64;
    let wash = ui.ease(key, if hov { 1.0 } else { 0.0 }, 22.0);
    ui.fill(r, 19.0, if on { ui.accent } else { [1.0; 3] }, (if on { 0.30 } else { 0.0 } + 0.14 * wash) * alpha);
    ui.glyph(cx, cy, size, icon, if on { [1.0; 3] } else { [1.0; 3] }, (0.78 + 0.22 * wash) * alpha);
    ui.click && hov && alpha > 0.3
}

/// A horizontal track you can press and drag; returns the position 0..1 while it is being used.
fn track(ui: &mut Ui<'_>, r: [f32; 4], hot: [f32; 4], value: f32, grown: f32, alpha: f32, fill: [f32; 3]) -> (f32, bool) {
    let h = r[3] + 4.0 * grown;
    let y = r[1] + r[3] / 2.0 - h / 2.0;
    ui.fill([r[0], y, r[2], h], h / 2.0, [1.0; 3], 0.24 * alpha);
    let fw = (r[2] * value.clamp(0.0, 1.0)).max(0.0);
    if fw > 0.5 {
        ui.fill([r[0], y, fw, h], h / 2.0, fill, 0.98 * alpha);
    }
    let down = ui.click && ui.hit(hot) && alpha > 0.3;
    (((ui.mouse[0] - r[0]) / r[2]).clamp(0.0, 1.0), down)
}

fn fit(ui: &mut Ui<'_>, text: &str, size: f32, bold: bool, max: f32) -> String {
    if ui.measure_raw(text, size, bold) <= max {
        return text.to_string();
    }
    let mut s = text.to_string();
    while !s.is_empty() && ui.measure_raw(&format!("{s}…"), size, bold) > max {
        s.pop();
    }
    format!("{s}…")
}

impl App for Player {
    fn start(&mut self, waker: Waker) {
        self.waker = Some(waker.clone());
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

    // a player sits on black whatever the theme; the accent and the window controls follow it
    fn style(&self, look: &Appearance) -> Style {
        Style::new(true, look.accent)
    }

    fn background(&self, _look: &Appearance) -> ([f32; 3], f32) {
        ([0.0, 0.0, 0.0], 1.0)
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
            Menu::new("View", vec![Item::new(40, "Full Screen").key("F").checked(self.fullscreen), Item::new(41, "Playlist").key("L").checked(self.show_list), Item::new(42, "Show Info").key("I").checked(self.show_info), Item::new(43, "Subtitles").key("S"), Item::sep(), Item::new(44, "Save a Picture").key("C"), Item::sep(), Item::new(45, "Cassette").checked(self.look == Look::Cassette), Item::new(46, "Record").checked(self.look == Look::Record), Item::new(47, "Plain view").key("V").checked(self.look == Look::Plain)]),
        ]
    }

    fn menu_action(&mut self, id: u32, host: &mut Host) {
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
            45 | 46 | 47 => {
                self.look = match id {
                    45 => Look::Cassette,
                    46 => Look::Record,
                    _ => Look::Plain,
                };
                host.redraw = true;
                return;
            }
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
            Key::Char('s') => self.cycle_track("sub", "Subtitles"),
            Key::Char('a') => self.cycle_track("audio", "Audio"),
            Key::Char('l') => {
                self.show_list = !self.show_list;
                self.list_target = 0.0;
            }
            Key::Char('i') => self.show_info = !self.show_info,
            Key::Char('v') => {
                self.look = match self.look {
                    Look::Cassette => Look::Record,
                    Look::Record => Look::Plain,
                    Look::Plain => Look::Cassette,
                };
                self.say(match self.look {
                    Look::Cassette => tr("Cassette"),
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
        self.cassette_live = false;
        match look {
            Some(Look::Cassette) => self.draw_cassette(ui, vw, h, scale),
            Some(Look::Record) => self.draw_record(ui, vw, h, scale),
            _ => {}
        }

        // ---- the picture
        if let Some(frame) = self.frame.as_ref().filter(|_| !deck) {
            ui.picture(vr, frame, [0.0, 0.0, frame.w as f32, frame.h as f32], 1.0);
        }
        let state_msg = if let Some(e) = &self.error {
            Some((e.clone(), true))
        } else if self.mpv.is_some() && !self.playing_media() && self.args.is_empty() {
            Some((tr("Nothing to play. Open a file or a link: memrium_player <file | url> …").into_owned(), false))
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
        if ui.scroll != 0.0 && self.mpv.is_some() {
            if over_list {
                self.list_target = (self.list_target + ui.scroll).max(0.0);
            } else {
                self.set_volume(self.volume - ui.scroll as f64 / 40.0 * 5.0);
            }
        }

        // ---- the controls
        if ui_a > 0.01 && self.playing_media() && !deck {
            // a dark veil under the buttons and over the title, fading in steps
            // thin steps of whole pixels that get darker towards the edge, so they read as a smooth gradient
            for i in 0..25 {
                let t = i as f32 / 24.0;
                ui.fill([0.0, (h - 168.0).round() + 6.0 * i as f32, vw, 6.0], 0.0, [0.0; 3], 0.74 * t * t * ui_a);
            }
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

            self.seek_row(ui, 24.0, vw - 24.0, h - 96.0, ui_a);

            // buttons, on a pill of glass that floats a little above the bottom edge, over the picture
            let cy = h - 52.0;
            ui.glass([14.0, cy - 28.0, vw - 28.0, 56.0], 28.0, ui_a);
            if icon_button(ui, 40.0, cy, "skip-back", 20.0, ui_a, false) {
                self.cmd(&["playlist-prev"]);
            }
            // the big play / pause button
            let pr = [66.0, cy - 23.0, 46.0, 46.0];
            let phov = ui.hit(pr) && ui_a > 0.3;
            let pw = ui.ease(K_VOL + 10, if phov { 1.0 } else { 0.0 }, 22.0);
            ui.fill(pr, 23.0, ui.accent, (0.85 + 0.15 * pw) * ui_a);
            ui.glyph(pr[0] + 23.0 + if self.paused { 1.5 } else { 0.0 }, cy, 22.0, if self.paused { "play" } else { "pause" }, [1.0; 3], ui_a);
            if ui.click && phov {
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
            let vbar = [212.0, cy - 2.5, 96.0, 5.0];
            let vhot = [vbar[0] - 6.0, cy - 14.0, vbar[2] + 12.0, 28.0];
            let vgrown = ui.ease(K_VOL, if ui.hit(vhot) || self.vol_drag { 1.0 } else { 0.0 }, 18.0);
            let shown_vol = if self.muted { 0.0 } else { (self.volume / 130.0) as f32 };
            let (vat, vdown) = track(ui, vbar, vhot, shown_vol, vgrown, ui_a, [1.0; 3]);
            if vdown {
                self.vol_drag = true;
            }
            if self.vol_drag {
                if ui.held {
                    let v = (vat as f64 * 130.0 / 5.0).round() * 5.0;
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
                let kx = vbar[0] + vbar[2] * shown_vol;
                ui.fill([kx - 6.0, cy - 6.0, 12.0, 12.0], 6.0, [1.0; 3], vgrown * ui_a);
            }
            ui.text_raw(vbar[0] + vbar[2] + 26.0, cy + 4.5, &format!("{:.0}%", if self.muted { 0.0 } else { self.volume }), 12.0, false, [1.0; 3], 0.7 * ui_a, Align::Left);
            // the title between the two groups, when there is room
            // the right-hand group, from the edge inwards
            let mut x = vw - 38.0;
            if icon_button(ui, x, cy, if self.fullscreen { "minimize-2" } else { "maximize-2" }, 19.0, ui_a, false) {
                self.toggle_fullscreen(host);
            }
            x -= 42.0;
            if icon_button(ui, x, cy, "list", 19.0, ui_a, self.show_list) {
                self.show_list = !self.show_list;
                self.list_target = 0.0;
            }
            x -= 42.0;
            if icon_button(ui, x, cy, "info", 19.0, ui_a, self.show_info) {
                self.show_info = !self.show_info;
            }
            x -= 42.0;
            if icon_button(ui, x, cy, "repeat", 19.0, ui_a, self.looping) {
                if let Some(m) = &self.mpv {
                    m.set_str("loop-file", if self.looping { "no" } else { "inf" });
                }
                self.looping = !self.looping;
            }
            x -= 42.0;
            if icon_button(ui, x, cy, "captions", 20.0, ui_a, false) {
                self.cycle_track("sub", "Subtitles");
            }
            x -= 42.0;
            if icon_button(ui, x, cy, "audio-lines", 19.0, ui_a, false) {
                self.cycle_track("audio", "Audio");
            }
            x -= 54.0;
            // the speed, a pill that steps through the usual rates
            let sr = [x - 24.0, cy - 14.0, 48.0, 28.0];
            let shov = ui.hit(sr) && ui_a > 0.3;
            let sw = ui.ease(K_VOL + 11, if shov { 1.0 } else { 0.0 }, 22.0);
            ui.fill(sr, 14.0, [1.0; 3], (0.10 + 0.12 * sw + if (self.speed - 1.0).abs() > 0.01 { 0.12 } else { 0.0 }) * ui_a);
            ui.text_raw(x, cy + 4.5, &format!("{}×", (self.speed * 100.0).round() / 100.0), 12.5, true, [1.0; 3], 0.95 * ui_a, Align::Center);
            if ui.click && shov {
                self.step_speed();
            }
            let title_x0 = 330.0;
            let title_x1 = x - 40.0;
            if title_x1 - title_x0 > 140.0 {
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
                let pw = 380.0;
                ui.glass([18.0, 56.0, pw, 20.0 + lines.len() as f32 * 24.0], 14.0, 1.15);
                for (i, (k, v)) in lines.iter().enumerate() {
                    let y = 82.0 + i as f32 * 24.0;
                    ui.text(34.0, y, k, 12.0, true, [1.0; 3], 0.5, Align::Left);
                    let v = fit(ui, v, 12.0, false, pw - 100.0);
                    ui.text_raw(106.0, y, &v, 12.0, false, [1.0; 3], 0.92, Align::Left);
                }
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
            let area = [px, 52.0, LIST_W, h - 52.0];
            let max = (self.playlist.len() as f32 * row_h - area[3] + 12.0).max(0.0);
            self.list_target = self.list_target.clamp(0.0, max);
            let sc = ui.ease(K_LIST_SCROLL, self.list_target, 16.0);
            let first = (sc / row_h).floor().max(0.0) as usize;
            let last = (((sc + area[3]) / row_h).ceil() as usize + 1).min(self.playlist.len());
            let mut play = None;
            for i in first..last {
                let r = [px + 10.0, area[1] + 6.0 + i as f32 * row_h - sc, LIST_W - 20.0, row_h - 4.0];
                if r[1] + r[3] < area[1] - 2.0 || r[1] > h {
                    continue;
                }
                let cur = i as i64 == self.plpos;
                let hov = ui.hit(r) && inside(ui.mouse, area);
                let wash = ui.ease(90_000 + i as u64, if hov { 1.0 } else { 0.0 }, 22.0);
                if cur {
                    ui.fill(r, 10.0, ui.accent, 0.28);
                } else if wash > 0.01 {
                    ui.fill(r, 10.0, [1.0; 3], 0.07 * wash);
                }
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
            // the header must hide rows that slid under it
            ui.fill([px, 0.0, LIST_W, 52.0], 0.0, [0.075, 0.082, 0.105], 1.0);
            ui.text(px + 20.0, 34.0, "Playlist", 15.0, true, [1.0; 3], 0.95, Align::Left);
            ui.text_raw(px + LIST_W - 150.0, 34.0, &format!("{}", self.playlist.len()), 13.0, false, [1.0; 3], 0.5, Align::Right);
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
        let title = if self.media_title.is_empty() { tr("Player").into_owned() } else { format!("{} - {}", self.media_title, tr("Player")) };
        if title != self.title {
            host.title = Some(title.clone());
            self.title = title;
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    app::run(Config::new("Memrium Player", "memrium-player").size(1100, 660).min_size(560, 360).decorations(Decorations::Client), Player::new(args));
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
