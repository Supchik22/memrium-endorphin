//! What the player plays goes into the listening journal of Memrium Music (`MUSIC.md`) as its own writer, next to the
//! recorder, so the history covers the player with no MPRIS in between. Only audio is recorded, never a film.

use music_core::{Journal, Play, Snapshot, Tracker};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const PLAYER_ID: &str = "memrium_music";

pub struct Recorder {
    journal: Option<Journal>,
    tracker: Tracker,
    began: Instant,
}

fn offset_min(unix: i64) -> i32 {
    let t = unix as libc::time_t;
    // SAFETY: a valid time and a struct to fill
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return 0;
    }
    (tm.tm_gmtoff / 60) as i32
}

fn random() -> [u8; 8] {
    let mut b = [0u8; 8];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = std::io::Read::read_exact(&mut f, &mut b);
    }
    b
}

impl Recorder {
    pub fn new() -> Recorder {
        let dir = crate::library::data_dir();
        let journal = Journal::open_as(&dir, "device-player", random()).map_err(|e| eprintln!("journal: {e}")).ok();
        Recorder { journal, tracker: Tracker::default(), began: Instant::now() }
    }

    /// What is playing now (`None`: nothing, or something that is not music).
    pub fn update(&mut self, snapshot: Option<Snapshot>) {
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let play = self.tracker.update(PLAYER_ID, snapshot, self.began.elapsed().as_millis() as u64, unix, offset_min(unix));
        self.write(play);
    }

    fn write(&mut self, play: Option<Play>) {
        if let (Some(p), Some(j)) = (play, &mut self.journal) {
            if let Err(e) = j.add(p) {
                eprintln!("journal: {e}");
            }
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // what is still playing when the window closes is a play too
        self.update(None);
    }
}
