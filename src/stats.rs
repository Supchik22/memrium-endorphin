//! The statistics page of the library: what the listening journal (every device's, see `MUSIC.md`) says about a month,
//! a year or all time. The year is also the year in review: a line that sums it up over the same figures.
//!
//! Opens from the sidebar (or `S` in the library) at any time; the journal is read again when the page is opened and
//! every few seconds while it is shown, so what is playing now counts as soon as it is written down.

use crate::covers::{self, Covers};
use chebrium::draw::Align;
use chebrium::ui::Ui;
use chebrium::widgets::{self, fit, round_button, Round};
use music_core::library::Track;
use music_core::stats::{self, Report, Span};
use music_core::Play;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const RELOAD: Duration = Duration::from_secs(8);
const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

pub struct StatsPage {
    span: Span,
    plays: Vec<Play>,
    read_at: Option<Instant>,
    report: Option<(Span, usize, Report)>,
    /// (title, artist) lowercased -> a library track, for its cover
    by_name: HashMap<(String, String), usize>,
    by_name_of: usize,
    scroll: f32,
    /// when the page or its span was last shown: its figures count up and its bars grow from then
    shown: (Instant, Span),
}

/// "3 h 12 min", "42 min", "under a minute".
pub fn duration(ms: u64) -> String {
    let min = ms / 60_000;
    match min {
        0 if ms > 0 => "under a minute".into(),
        0 => "0 min".into(),
        m if m < 60 => format!("{m} min"),
        m => format!("{} h {} min", m / 60, m % 60),
    }
}

/// 1234567 as "1 234 567".
fn grouped(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    out
}

/// `n` part of the way there.
fn counted(n: u64, part: f32) -> u64 {
    (n as f64 * part as f64).round() as u64
}

fn today() -> (i32, u32, u32) {
    let unix = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    stats::date_at(unix, crate::journal::offset_min(unix))
}

impl StatsPage {
    pub fn new() -> StatsPage {
        let (y, _, _) = today();
        StatsPage { span: Span::Year(y), plays: Vec::new(), read_at: None, report: None, by_name: HashMap::new(), by_name_of: usize::MAX, scroll: 0.0, shown: (Instant::now(), Span::All) }
    }

    /// The page is being shown again: read the journal now.
    pub fn opened(&mut self) {
        self.read_at = None;
        self.shown = (Instant::now(), self.span);
    }

    fn title(&self) -> String {
        match self.span {
            Span::Month(y, m) => format!("{} {y}", MONTHS[m as usize - 1]),
            Span::Year(y) => y.to_string(),
            Span::All => "All time".into(),
        }
    }

    fn refresh(&mut self, dir: &Path) {
        if self.read_at.is_none_or(|t| t.elapsed() >= RELOAD) {
            self.plays = music_core::read_all(dir);
            self.read_at = Some(Instant::now());
            self.report = None;
        }
        let n = self.plays.len();
        if self.report.as_ref().is_none_or(|(s, k, _)| *s != self.span || *k != n) {
            self.report = Some((self.span, n, stats::report(&self.plays, self.span)));
        }
    }

    fn index(&mut self, tracks: &[Track]) {
        if self.by_name_of != tracks.len() {
            self.by_name = tracks.iter().enumerate().map(|(i, t)| ((t.title.to_lowercase(), t.artist.to_lowercase()), i)).collect();
            self.by_name_of = tracks.len();
        }
    }

    /// The segmented choice of span, at the right of the toolbar.
    pub fn toolbar(&mut self, ui: &mut Ui<'_>, r: [f32; 4]) -> bool {
        let mut sel = match self.span {
            Span::Month(..) => 0,
            Span::Year(_) => 1,
            Span::All => 2,
        };
        let was = sel;
        ui.segmented(r, &["Month", "Year", "All time"], &mut sel);
        if sel != was {
            let (y, m, _) = today();
            // keep the year being looked at when going between month and year
            let year = match self.span {
                Span::Month(y, _) | Span::Year(y) => y,
                Span::All => y,
            };
            self.span = match sel {
                0 if year == y => Span::Month(y, m),
                0 => Span::Month(year, 12),
                1 => Span::Year(year),
                _ => Span::All,
            };
            self.scroll = 0.0;
        }
        ui.hit(r)
    }

    pub fn draw(&mut self, ui: &mut Ui<'_>, area: [f32; 4], dir: &Path, tracks: &[Track], covers: &mut Covers) {
        self.refresh(dir);
        self.index(tracks);
        let Some((_, _, rep)) = self.report.take() else { return };
        if self.shown.1 != self.span {
            self.shown = (Instant::now(), self.span);
        }
        // 0 → 1 over the first second: figures count up, bars grow (left ones first), meters fill
        let grow = (self.shown.0.elapsed().as_secs_f32() / 0.9).min(1.0);
        let grow = 1.0 - (1.0 - grow).powi(3);
        if grow < 1.0 {
            ui.keep_moving();
        }
        let ink = ui.ink;
        let accent = ui.accent;
        let [x0, y0, w, h] = area;
        let pad = 24.0;
        let inner = w - 2.0 * pad - widgets::BAR_ZONE;
        let is_year = matches!(self.span, Span::Year(_));
        // artists by the time spent with them (a long piece played a few times is still a lot of listening)
        let mut artists: Vec<&(String, stats::Total)> = rep.artists.iter().collect();
        artists.sort_by(|a, b| b.1.played_ms.cmp(&a.1.played_ms).then_with(|| a.0.cmp(&b.0)));
        let lists_h = 52.0 + 10.0 * 44.0;
        // (and room under it for the player bar, which lies over the page)
        let content = 70.0 + if is_year { 64.0 } else { 0.0 } + 96.0 + 210.0 + lists_h + 96.0;
        let sc = widgets::scroll_area(ui, area, content, &mut self.scroll);
        let mut y = 0.0;
        let x = x0 + pad;

        // the span, and the arrows to the one before and after
        let ty = sc.y(y) + 34.0;
        let title = self.title();
        ui.text_raw(x, ty + 8.0, &title, 24.0, true, ink, 1.0, Align::Left);
        if self.span != Span::All {
            let tw = ui.measure_raw(&title, 24.0, true);
            if round_button(ui, x + tw + 30.0, ty, "chevron-left", Round::ink(30.0).glyph(15.0)) {
                self.span = self.span.step(-1);
            }
            let (ny, nm, _) = today();
            let future = match self.span.step(1) {
                Span::Month(y, m) => (y, m) > (ny, nm),
                Span::Year(y) => y > ny,
                Span::All => true,
            };
            if !future && round_button(ui, x + tw + 66.0, ty, "chevron-right", Round::ink(30.0).glyph(15.0)) {
                self.span = self.span.step(1);
            }
        }
        y += 70.0;

        // the year in review: one line over the same figures
        if let (true, Span::Year(year)) = (rep.all.played_ms > 0, self.span) {
            let r = [x, sc.y(y), inner, 52.0];
            ui.fill(r, 16.0, accent, 0.16);
            ui.glyph(r[0] + 26.0, r[1] + 26.0, 18.0, "sparkles", accent, 1.0);
            let mut line = format!("Your {year} in music: {}", duration(rep.all.played_ms));
            if let Some((a, _)) = artists.first() {
                line.push_str(&format!(", most of all {a}"));
            }
            if let Some((i, _)) = rep.bars.iter().enumerate().max_by_key(|(_, v)| **v) {
                line.push_str(&format!(", busiest in {}", MONTHS[i]));
            }
            let fl = fit(ui, &line, 14.0, true, r[2] - 64.0);
            ui.text_raw(r[0] + 48.0, r[1] + 31.0, &fl, 14.0, true, ink, 0.95, Align::Left);
            y += 64.0;
        } else if is_year {
            y += 64.0;
        }

        // four figures
        let gap = 12.0;
        let tw = (inner - 3.0 * gap) / 4.0;
        let figures = [
            (grouped(counted(rep.all.played_ms / 60_000, grow)), "minutes"),
            (grouped(counted(rep.all.listens as u64, grow)), "listens"),
            (grouped(counted(rep.days as u64, grow)), if rep.days == 1 { "day with music" } else { "days with music" }),
            (grouped(counted(rep.artists.len() as u64, grow)), if rep.artists.len() == 1 { "artist" } else { "artists" }),
        ];
        for (i, (value, label)) in figures.iter().enumerate() {
            let r = [x + i as f32 * (tw + gap), sc.y(y), tw, 80.0];
            ui.fill(r, 16.0, ink, 0.06);
            ui.text_raw(r[0] + 16.0, r[1] + 40.0, value, 26.0, true, ink, 1.0, Align::Left);
            ui.text_raw(r[0] + 16.0, r[1] + 64.0, label, 12.0, false, ink, 0.55, Align::Left);
        }
        y += 96.0;

        // time played per day / month / year
        let chart = [x, sc.y(y), inner, 190.0];
        ui.fill(chart, 16.0, ink, 0.04);
        let n = rep.bars.len().max(1);
        let most = rep.bars.iter().copied().max().unwrap_or(0).max(1);
        let slot = (chart[2] - 32.0) / n as f32;
        let bw = (slot * 0.62).clamp(3.0, 34.0);
        let base = chart[1] + chart[3] - 34.0;
        let top = chart[1] + 30.0;
        let mut tip: Option<(f32, String)> = None;
        for (i, v) in rep.bars.iter().enumerate() {
            let cx = chart[0] + 16.0 + slot * (i as f32 + 0.5);
            let own = (grow * 1.6 - 0.6 * i as f32 / n as f32).clamp(0.0, 1.0);
            let bh = (base - top) * (*v as f32 / most as f32) * own;
            let col = [cx - slot / 2.0, top, slot, base - top + 24.0];
            let hov = sc.hit(ui, col);
            if *v > 0 {
                ui.fill([cx - bw / 2.0, base - bh.max(3.0), bw, bh.max(3.0)], (bw / 2.0).min(6.0), accent, if hov { 1.0 } else { 0.78 });
            } else {
                ui.fill([cx - bw / 2.0, base - 2.0, bw, 2.0], 1.0, ink, 0.12);
            }
            let label = match self.span {
                Span::Month(..) if i == 0 || (i + 1) % 5 == 0 => Some((i + 1).to_string()),
                Span::Month(..) => None,
                Span::Year(_) => Some(MONTHS[i][..3].to_string()),
                Span::All => Some((rep.first_year + i as i32).to_string()),
            };
            if let Some(l) = label {
                ui.text_raw(cx, base + 20.0, &l, 11.0, false, ink, if hov { 0.9 } else { 0.45 }, Align::Center);
            }
            if hov {
                let when = match self.span {
                    Span::Month(_, m) => format!("{} {}", i + 1, MONTHS[m as usize - 1]),
                    Span::Year(_) => MONTHS[i].to_string(),
                    Span::All => (rep.first_year + i as i32).to_string(),
                };
                tip = Some((cx, format!("{when}: {}", duration(*v))));
            }
        }
        match tip {
            Some((cx, t)) => {
                let tw = ui.measure_raw(&t, 12.0, true) + 20.0;
                let tx = cx.clamp(chart[0] + tw / 2.0 + 6.0, chart[0] + chart[2] - tw / 2.0 - 6.0);
                ui.fill([tx - tw / 2.0, chart[1] + 4.0, tw, 22.0], 11.0, ink, 0.12);
                ui.text_raw(tx, chart[1] + 19.5, &t, 12.0, true, ink, 0.95, Align::Center);
            }
            None => {
                let per = match self.span {
                    Span::Month(..) => "Per day",
                    Span::Year(_) => "Per month",
                    Span::All => "Per year",
                };
                ui.text_raw(chart[0] + 16.0, chart[1] + 20.0, per, 11.5, true, ink, 0.5, Align::Left);
            }
        }
        y += 210.0;

        // the songs and the artists listened to most
        if rep.all.played_ms == 0 {
            let msg = format!("Nothing was played in {} yet", if self.span == Span::All { "the journal".to_string() } else { self.title() });
            ui.text_raw(x + inner / 2.0, sc.y(y) + 40.0, &msg, 14.0, false, ink, 0.45, Align::Center);
        } else {
            let lw = (inner - 24.0) * 0.6;
            let rx = x + lw + 24.0;
            let rw = inner - lw - 24.0;
            ui.text_raw(x, sc.y(y) + 20.0, "Top songs", 15.0, true, ink, 1.0, Align::Left);
            ui.text_raw(rx, sc.y(y) + 20.0, "Top artists", 15.0, true, ink, 1.0, Align::Left);
            let ly = y + 36.0;
            for (k, ((title, artist), t)) in rep.tracks.iter().take(10).enumerate() {
                let ry = sc.y(ly + k as f32 * 44.0);
                ui.text_raw(x + 10.0, ry + 26.0, &(k + 1).to_string(), 12.0, true, ink, 0.4, Align::Center);
                let pic = self.by_name.get(&(title.to_lowercase(), artist.to_lowercase())).map(|&i| &tracks[i]).and_then(|t| covers.get(&covers::key(&t.artist, &t.album, &t.path), &t.path));
                let tile = [x + 24.0, ry + 4.0, 34.0, 34.0];
                match &pic {
                    Some(p) => ui.picture(tile, p, [0.0, 0.0, covers::SIDE as f32, covers::SIDE as f32], 1.0),
                    None => {
                        ui.fill(tile, 7.0, accent, 0.2);
                        ui.glyph(tile[0] + 17.0, tile[1] + 17.0, 15.0, "music", accent, 0.9);
                    }
                }
                let right = format!("{} {} · {}", t.listens, if t.listens == 1 { "play" } else { "plays" }, duration(t.played_ms));
                let rwid = ui.measure_raw(&right, 12.0, false);
                let ft = fit(ui, title, 13.5, true, lw - 90.0 - rwid);
                ui.text_raw(x + 68.0, ry + 20.0, &ft, 13.5, true, ink, 1.0, Align::Left);
                let fa = fit(ui, if artist.is_empty() { "Unknown artist" } else { artist }, 12.0, false, lw - 90.0 - rwid);
                ui.text_raw(x + 68.0, ry + 37.0, &fa, 12.0, false, ink, 0.55, Align::Left);
                ui.text_raw(x + lw, ry + 28.0, &right, 12.0, false, ink, 0.55, Align::Right);
            }
            let best = artists.first().map_or(1, |a| a.1.played_ms).max(1);
            for (k, (name, t)) in artists.iter().take(10).enumerate() {
                let ry = sc.y(ly + k as f32 * 44.0);
                let fname = fit(ui, name, 13.5, true, rw - 70.0);
                ui.text_raw(rx, ry + 20.0, &fname, 13.5, true, ink, 1.0, Align::Left);
                ui.text_raw(rx + rw, ry + 20.0, &duration(t.played_ms), 12.0, false, ink, 0.55, Align::Right);
                let track = [rx, ry + 28.0, rw, 6.0];
                ui.fill(track, 3.0, ink, 0.08);
                let fill = ((grow * 1.5 - 0.05 * k as f32).clamp(0.0, 1.0) * rw * t.played_ms as f32 / best as f32).max(6.0);
                ui.fill([track[0], track[1], fill, 6.0], 3.0, accent, 0.85);
            }
        }
        sc.end(ui);
        let _ = h;
        self.report = Some((self.span, self.plays.len(), rep));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_and_numbers_read_well() {
        assert_eq!(duration(0), "0 min");
        assert_eq!(duration(20_000), "under a minute");
        assert_eq!(duration(42 * 60_000 + 5), "42 min");
        assert_eq!(duration(192 * 60_000), "3 h 12 min");
        assert_eq!(grouped(1_234_567), "1\u{202f}234\u{202f}567");
        assert_eq!(grouped(999), "999");
    }
}
