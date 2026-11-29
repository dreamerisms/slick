//! Now playing and transport controls from Windows' media sessions
//! (the same source as the volume pop-up: Spotify, browsers, most players).
//! Produces the same JSON the Android shell does, so the now-playing bar works unchanged.

use std::sync::{mpsc, Arc, Mutex};

pub struct Media {
    pub json: Mutex<String>,
    pub tx: Mutex<Option<mpsc::Sender<String>>>,
}

impl Media {
    pub fn new() -> Arc<Self> {
        Arc::new(Media { json: Mutex::new(r#"{"access":false}"#.into()), tx: Mutex::new(None) })
    }
    pub fn command(&self, cmd: &str) {
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.send(cmd.to_string());
        }
    }
}

#[cfg(not(windows))]
pub fn spawn(_m: Arc<Media>) {}

#[cfg(windows)]
pub fn spawn(m: Arc<Media>) {
    let (tx, rx) = mpsc::channel::<String>();
    *m.tx.lock().unwrap() = Some(tx);
    std::thread::Builder::new()
        .name("slick-media".into())
        .spawn(move || win::run(m, rx))
        .ok();
}

#[cfg(windows)]
mod win {
    use super::Media;
    use base64::Engine as _;
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use windows::core::Interface;
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    };
    use windows::Storage::Streams::{DataReader, IInputStream};
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    pub fn run(m: Arc<Media>, rx: mpsc::Receiver<String>) {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let mgr = match Manager::RequestAsync().and_then(|op| op.get()) {
            Ok(x) => x,
            Err(_) => return,
        };
        let mut art_key = String::new();
        let mut art = String::new();
        loop {
            match rx.recv_timeout(Duration::from_millis(900)) {
                Ok(cmd) => {
                    if let Ok(s) = mgr.GetCurrentSession() {
                        let _ = transport(&s, &cmd);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return,
            }
            let json = match mgr.GetCurrentSession() {
                Ok(s) => snapshot(&s, &mut art_key, &mut art).unwrap_or_else(|_| r#"{"access":true}"#.into()),
                Err(_) => r#"{"access":true}"#.into(),
            };
            *m.json.lock().unwrap() = json;
        }
    }

    fn transport(s: &Session, cmd: &str) -> windows::core::Result<()> {
        match cmd {
            "play" => { s.TryPlayAsync()?.get()?; }
            "pause" => { s.TryPauseAsync()?.get()?; }
            "toggle" => { s.TryTogglePlayPauseAsync()?.get()?; }
            "next" => { s.TrySkipNextAsync()?.get()?; }
            "prev" => { s.TrySkipPreviousAsync()?.get()?; }
            _ => {}
        }
        Ok(())
    }

    /// "Spotify.exe" or "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify" -> "Spotify"
    fn app_name(id: &str) -> String {
        let s = id.rsplit('!').next().unwrap_or(id);
        let s = s.trim_end_matches(".exe").trim_end_matches(".EXE");
        let s = s.rsplit('.').next().unwrap_or(s);
        let s = s.split('_').next().unwrap_or(s);
        if id.to_lowercase().contains("spotify") { "Spotify".into() } else { s.to_string() }
    }

    fn snapshot(s: &Session, art_key: &mut String, art: &mut String) -> windows::core::Result<String> {
        let props = s.TryGetMediaPropertiesAsync()?.get()?;
        let title = props.Title()?.to_string_lossy();
        let artist = props.Artist()?.to_string_lossy();
        let app = app_name(&s.SourceAppUserModelId()?.to_string_lossy());
        let playing = s.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing;
        let tl = s.GetTimelineProperties()?;
        let mut pos = tl.Position()?.Duration / 10_000; // 100 ns ticks -> ms
        let dur = (tl.EndTime()?.Duration - tl.StartTime()?.Duration).max(0) / 10_000;
        // Position is a snapshot from LastUpdatedTime; bring it up to now while playing.
        if playing {
            let upd = tl.LastUpdatedTime()?.UniversalTime;
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as i64 / 100).unwrap_or(0) + 116_444_736_000_000_000;
            if upd > 0 && now > upd {
                pos += (now - upd) / 10_000;
            }
            if dur > 0 {
                pos = pos.min(dur);
            }
        }
        let key = format!("{title}\u{1}{artist}");
        if key != *art_key {
            *art_key = key;
            *art = thumbnail(&props).unwrap_or_default();
        }
        Ok(serde_json::json!({"access":true,"title":title,"artist":artist,"app":app,"playing":playing,"pos":pos,"dur":dur,"art":art}).to_string())
    }

    fn thumbnail(props: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties) -> windows::core::Result<String> {
        let stream = props.Thumbnail()?.OpenReadAsync()?.get()?;
        let size = stream.Size()? as u32;
        if size == 0 || size > 4_000_000 {
            return Ok(String::new());
        }
        let ctype = stream.ContentType().map(|c| c.to_string_lossy()).unwrap_or_default();
        let reader = DataReader::CreateDataReader(&stream.cast::<IInputStream>()?)?;
        reader.LoadAsync(size)?.get()?;
        let mut buf = vec![0u8; size as usize];
        reader.ReadBytes(&mut buf)?;
        let mime = if ctype.starts_with("image/") { ctype } else { "image/png".into() };
        Ok(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&buf)))
    }
}
