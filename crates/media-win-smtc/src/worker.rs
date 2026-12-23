use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use anyhow::{Context, Result, anyhow, bail};
use media_core::{
    LoopStatus, MediaBackend, MediaEvent, PlayerSnapshot, SeekOffset, Timeline, TrackMetadata,
    app_glyph,
};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager, SessionsChangedEventArgs,
};
use windows::Media::MediaPlaybackAutoRepeatMode;
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

use crate::mapping::{
    loop_status_from_raw, loop_status_to_raw, normalize_aumid, playback_status_from_raw,
    thumbnail_cache_path, ticks_to_us, us_to_ticks, winrt_datetime_to_unix_ms,
};
use crate::protocol::{WorkerCommand, roundtrip};

/// RAII guard for the WinRT multithreaded apartment on the dedicated SMTC worker thread.
struct RoApartmentGuard {
    initialized: bool,
}

impl RoApartmentGuard {
    fn init_mta() -> Result<Self> {
        let res = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        match res {
            Ok(()) => Ok(Self { initialized: true }),
            Err(err) => {
                // RPC_E_CHANGED_MODE (0x80010106) means an apartment already exists on this thread.
                if err.code().0 as u32 == 0x8001_0106 {
                    Ok(Self { initialized: false })
                } else {
                    Err(anyhow!("RoInitialize(MTA) failed: {err}"))
                }
            }
        }
    }
}

impl Drop for RoApartmentGuard {
    fn drop(&mut self) {
        if self.initialized {
            unsafe {
                RoUninitialize();
            }
        }
    }
}

/// Thread-safe handle to the Windows GSMTC backend running on a dedicated WinRT MTA thread.
pub struct SmtcBackend {
    tx: Mutex<Sender<WorkerCommand>>,
    _worker: Arc<WorkerJoinGuard>,
}

struct WorkerJoinGuard {
    tx: Sender<WorkerCommand>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for WorkerJoinGuard {
    fn drop(&mut self) {
        let _ = self.tx.send(WorkerCommand::Shutdown);
        if let Ok(mut guard) = self.handle.lock()
            && let Some(h) = guard.take()
        {
            let _ = h.join();
        }
    }
}

impl SmtcBackend {
    pub fn new() -> Result<Self> {
        let (tx, rx) = mpsc::channel::<WorkerCommand>();
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<()>>(1);
        let notify_tx = tx.clone();

        let handle = thread::Builder::new()
            .name("media-win-smtc-worker".into())
            .spawn(move || {
                run_worker_thread(rx, notify_tx, init_tx);
            })
            .context("failed to spawn Windows SMTC worker thread")?;

        init_rx
            .recv()
            .map_err(|_| anyhow!("SMTC worker exited during initialization"))??;

        let guard = Arc::new(WorkerJoinGuard {
            tx: tx.clone(),
            handle: Mutex::new(Some(handle)),
        });

        Ok(Self {
            tx: Mutex::new(tx),
            _worker: guard,
        })
    }

    fn send_cmd<T>(
        &self,
        make_cmd: impl FnOnce(mpsc::SyncSender<Result<T>>) -> WorkerCommand,
    ) -> Result<T> {
        let tx = self
            .tx
            .lock()
            .map_err(|_| anyhow!("SMTC worker channel poisoned"))?;
        roundtrip(&tx, make_cmd)
    }

    pub fn fast_forward(&self, player_id: &str) -> Result<()> {
        let player_id = player_id.to_string();
        self.send_cmd(|reply| WorkerCommand::FastForward { player_id, reply })
    }

    pub fn rewind(&self, player_id: &str) -> Result<()> {
        let player_id = player_id.to_string();
        self.send_cmd(|reply| WorkerCommand::Rewind { player_id, reply })
    }
}

impl MediaBackend for SmtcBackend {
    fn list_players(&self) -> Result<Vec<PlayerSnapshot>> {
        self.send_cmd(|reply| WorkerCommand::ListPlayers { reply })
    }

    fn play(&self, player_id: &str) -> Result<()> {
        let player_id = player_id.to_string();
        self.send_cmd(|reply| WorkerCommand::Play { player_id, reply })
    }

    fn pause(&self, player_id: &str) -> Result<()> {
        let player_id = player_id.to_string();
        self.send_cmd(|reply| WorkerCommand::Pause { player_id, reply })
    }

    fn play_pause(&self, player_id: &str) -> Result<()> {
        let player_id = player_id.to_string();
        self.send_cmd(|reply| WorkerCommand::PlayPause { player_id, reply })
    }

    fn stop(&self, player_id: &str) -> Result<()> {
        let player_id = player_id.to_string();
        self.send_cmd(|reply| WorkerCommand::Stop { player_id, reply })
    }

    fn next(&self, player_id: &str) -> Result<()> {
        let player_id = player_id.to_string();
        self.send_cmd(|reply| WorkerCommand::Next { player_id, reply })
    }

    fn previous(&self, player_id: &str) -> Result<()> {
        let player_id = player_id.to_string();
        self.send_cmd(|reply| WorkerCommand::Previous { player_id, reply })
    }

    fn seek(&self, player_id: &str, offset: SeekOffset) -> Result<()> {
        let player_id = player_id.to_string();
        self.send_cmd(|reply| WorkerCommand::Seek {
            player_id,
            offset,
            reply,
        })
    }

    fn position(&self, player_id: &str) -> Result<Option<i64>> {
        let player_id = player_id.to_string();
        self.send_cmd(|reply| WorkerCommand::Position { player_id, reply })
    }

    fn set_shuffle(&self, player_id: &str, shuffle: bool) -> Result<()> {
        let player_id = player_id.to_string();
        self.send_cmd(|reply| WorkerCommand::SetShuffle {
            player_id,
            shuffle,
            reply,
        })
    }

    fn set_loop_status(&self, player_id: &str, status: LoopStatus) -> Result<()> {
        let player_id = player_id.to_string();
        self.send_cmd(|reply| WorkerCommand::SetLoopStatus {
            player_id,
            status,
            reply,
        })
    }

    fn watch(&self) -> Result<Receiver<MediaEvent>> {
        self.send_cmd(|reply| WorkerCommand::SubscribeEvents { reply })
    }
}

fn run_worker_thread(
    rx: Receiver<WorkerCommand>,
    notify_tx: Sender<WorkerCommand>,
    init_tx: mpsc::SyncSender<Result<()>>,
) {
    let _apartment = match RoApartmentGuard::init_mta() {
        Ok(guard) => guard,
        Err(err) => {
            let _ = init_tx.send(Err(err));
            return;
        }
    };

    let manager = match GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .and_then(|op| op.get())
    {
        Ok(mgr) => mgr,
        Err(err) => {
            let _ = init_tx.send(Err(anyhow!("GSMTC RequestAsync failed: {err}")));
            return;
        }
    };

    let sessions_tx = notify_tx.clone();
    let sessions_token = manager
        .SessionsChanged(&TypedEventHandler::<
            GlobalSystemMediaTransportControlsSessionManager,
            SessionsChangedEventArgs,
        >::new(move |_, _| {
            let _ = sessions_tx.send(WorkerCommand::NotifyChanged);
            Ok(())
        }))
        .ok();

    let current_tx = notify_tx;
    let current_token = manager
        .CurrentSessionChanged(&TypedEventHandler::<
            GlobalSystemMediaTransportControlsSessionManager,
            CurrentSessionChangedEventArgs,
        >::new(move |_, _| {
            let _ = current_tx.send(WorkerCommand::NotifyChanged);
            Ok(())
        }))
        .ok();

    let _ = init_tx.send(Ok(()));

    let mut subscribers: Vec<Sender<MediaEvent>> = Vec::new();

    while let Ok(cmd) = rx.recv() {
        match cmd {
            WorkerCommand::Shutdown => break,
            WorkerCommand::ListPlayers { reply } => {
                let _ = reply.send(collect_snapshots(&manager));
            }
            WorkerCommand::Play { player_id, reply } => {
                let res = find_session(&manager, &player_id).and_then(|s| {
                    s.TryPlayAsync()
                        .and_then(|op| op.get())
                        .map(|_| ())
                        .map_err(|e| anyhow!("TryPlayAsync failed: {e}"))
                });
                let _ = reply.send(res);
            }
            WorkerCommand::Pause { player_id, reply } => {
                let res = find_session(&manager, &player_id).and_then(|s| {
                    s.TryPauseAsync()
                        .and_then(|op| op.get())
                        .map(|_| ())
                        .map_err(|e| anyhow!("TryPauseAsync failed: {e}"))
                });
                let _ = reply.send(res);
            }
            WorkerCommand::PlayPause { player_id, reply } => {
                let res = find_session(&manager, &player_id).and_then(|s| {
                    s.TryTogglePlayPauseAsync()
                        .and_then(|op| op.get())
                        .map(|_| ())
                        .map_err(|e| anyhow!("TryTogglePlayPauseAsync failed: {e}"))
                });
                let _ = reply.send(res);
            }
            WorkerCommand::Stop { player_id, reply } => {
                let res = find_session(&manager, &player_id).and_then(|s| {
                    s.TryStopAsync()
                        .and_then(|op| op.get())
                        .map(|_| ())
                        .map_err(|e| anyhow!("TryStopAsync failed: {e}"))
                });
                let _ = reply.send(res);
            }
            WorkerCommand::Next { player_id, reply } => {
                let res = find_session(&manager, &player_id).and_then(|s| {
                    s.TrySkipNextAsync()
                        .and_then(|op| op.get())
                        .map(|_| ())
                        .map_err(|e| anyhow!("TrySkipNextAsync failed: {e}"))
                });
                let _ = reply.send(res);
            }
            WorkerCommand::Previous { player_id, reply } => {
                let res = find_session(&manager, &player_id).and_then(|s| {
                    s.TrySkipPreviousAsync()
                        .and_then(|op| op.get())
                        .map(|_| ())
                        .map_err(|e| anyhow!("TrySkipPreviousAsync failed: {e}"))
                });
                let _ = reply.send(res);
            }
            WorkerCommand::FastForward { player_id, reply } => {
                let res = find_session(&manager, &player_id).and_then(|s| {
                    s.TryFastForwardAsync()
                        .and_then(|op| op.get())
                        .map(|_| ())
                        .map_err(|e| anyhow!("TryFastForwardAsync failed: {e}"))
                });
                let _ = reply.send(res);
            }
            WorkerCommand::Rewind { player_id, reply } => {
                let res = find_session(&manager, &player_id).and_then(|s| {
                    s.TryRewindAsync()
                        .and_then(|op| op.get())
                        .map(|_| ())
                        .map_err(|e| anyhow!("TryRewindAsync failed: {e}"))
                });
                let _ = reply.send(res);
            }
            WorkerCommand::Seek {
                player_id,
                offset,
                reply,
            } => {
                let res = find_session(&manager, &player_id).and_then(|s| seek_session(&s, offset));
                let _ = reply.send(res);
            }
            WorkerCommand::Position { player_id, reply } => {
                let res = find_session(&manager, &player_id).map(|s| {
                    s.GetTimelineProperties()
                        .ok()
                        .and_then(|tl| tl.Position().ok())
                        .map(|ts| ticks_to_us(ts.Duration))
                });
                let _ = reply.send(res);
            }
            WorkerCommand::SetShuffle {
                player_id,
                shuffle,
                reply,
            } => {
                let res = find_session(&manager, &player_id).and_then(|s| {
                    s.TryChangeShuffleActiveAsync(shuffle)
                        .and_then(|op| op.get())
                        .map(|_| ())
                        .map_err(|e| anyhow!("TryChangeShuffleActiveAsync failed: {e}"))
                });
                let _ = reply.send(res);
            }
            WorkerCommand::SetLoopStatus {
                player_id,
                status,
                reply,
            } => {
                let mode = MediaPlaybackAutoRepeatMode(loop_status_to_raw(status));
                let res = find_session(&manager, &player_id).and_then(|s| {
                    s.TryChangeAutoRepeatModeAsync(mode)
                        .and_then(|op| op.get())
                        .map(|_| ())
                        .map_err(|e| anyhow!("TryChangeAutoRepeatModeAsync failed: {e}"))
                });
                let _ = reply.send(res);
            }
            WorkerCommand::SubscribeEvents { reply } => {
                let (ev_tx, ev_rx) = mpsc::channel();
                subscribers.push(ev_tx);
                let _ = reply.send(Ok(ev_rx));
            }
            WorkerCommand::NotifyChanged => {
                if !subscribers.is_empty()
                    && let Ok(snaps) = collect_snapshots(&manager)
                {
                    subscribers
                        .retain(|sub| sub.send(MediaEvent::SnapshotUpdated(snaps.clone())).is_ok());
                }
            }
        }
    }

    if let Some(tok) = sessions_token {
        let _ = manager.RemoveSessionsChanged(tok);
    }
    if let Some(tok) = current_token {
        let _ = manager.RemoveCurrentSessionChanged(tok);
    }
}

fn find_session(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
    player_id: &str,
) -> Result<GlobalSystemMediaTransportControlsSession> {
    let target_aumid = player_id.strip_prefix("smtc:").unwrap_or(player_id);
    if let Ok(sessions) = manager.GetSessions() {
        for session in sessions {
            if let Ok(aumid) = session.SourceAppUserModelId()
                && aumid.to_string_lossy() == target_aumid
            {
                return Ok(session);
            }
        }
    }
    if let Ok(current) = manager.GetCurrentSession()
        && let Ok(aumid) = current.SourceAppUserModelId()
        && (target_aumid.is_empty() || aumid.to_string_lossy() == target_aumid)
    {
        return Ok(current);
    }
    bail!("Windows SMTC session '{player_id}' not found")
}

fn seek_session(
    session: &GlobalSystemMediaTransportControlsSession,
    offset: SeekOffset,
) -> Result<()> {
    let target_ticks = match offset {
        SeekOffset::Absolute(us) => us_to_ticks(us.max(0)),
        SeekOffset::Relative(delta_us) => {
            let current_ticks = session
                .GetTimelineProperties()
                .ok()
                .and_then(|tl| tl.Position().ok())
                .map(|ts| ts.Duration)
                .unwrap_or(0);
            current_ticks.saturating_add(us_to_ticks(delta_us)).max(0)
        }
    };

    session
        .TryChangePlaybackPositionAsync(target_ticks)
        .and_then(|op| op.get())
        .map_err(|e| anyhow!("TryChangePlaybackPositionAsync failed: {e}"))?;
    Ok(())
}

fn collect_snapshots(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
) -> Result<Vec<PlayerSnapshot>> {
    let current_aumid = manager
        .GetCurrentSession()
        .ok()
        .and_then(|s| s.SourceAppUserModelId().ok())
        .map(|h| h.to_string_lossy());

    let sessions = manager
        .GetSessions()
        .map_err(|e| anyhow!("GetSessions failed: {e}"))?;

    let mut items = Vec::new();
    for session in sessions {
        if let Some(snap) = snapshot_session(&session) {
            items.push(snap);
        }
    }

    // Prioritize active/current GSMTC session, then status rank, then app name.
    items.sort_by(|a, b| {
        let a_current = current_aumid.as_deref() == Some(a.backend_id.as_str());
        let b_current = current_aumid.as_deref() == Some(b.backend_id.as_str());
        b_current
            .cmp(&a_current)
            .then_with(|| a.status.sort_rank().cmp(&b.status.sort_rank()))
            .then_with(|| a.app_name.cmp(&b.app_name))
            .then_with(|| a.id.cmp(&b.id))
    });

    Ok(items)
}

fn snapshot_session(session: &GlobalSystemMediaTransportControlsSession) -> Option<PlayerSnapshot> {
    let aumid = session.SourceAppUserModelId().ok()?.to_string_lossy();
    let (app_key, app_name) = normalize_aumid(&aumid);

    let playback_info = session.GetPlaybackInfo().ok();
    let status = playback_info
        .as_ref()
        .and_then(|info| info.PlaybackStatus().ok())
        .map(|s| playback_status_from_raw(s.0))
        .unwrap_or_default();

    let can_seek = playback_info
        .as_ref()
        .and_then(|info| info.Controls().ok())
        .and_then(|c| c.IsPlaybackPositionEnabled().ok())
        .unwrap_or(false);

    let shuffle = playback_info
        .as_ref()
        .and_then(|info| info.IsShuffleActive().ok())
        .and_then(|r| r.Value().ok());

    let loop_status = playback_info
        .as_ref()
        .and_then(|info| info.AutoRepeatMode().ok())
        .and_then(|r| r.Value().ok())
        .map(|mode| loop_status_from_raw(mode.0));

    let rate = playback_info
        .as_ref()
        .and_then(|info| info.PlaybackRate().ok())
        .and_then(|r| r.Value().ok())
        .filter(|r| r.is_finite() && *r > 0.0)
        .unwrap_or(1.0);

    let timeline = session.GetTimelineProperties().ok().and_then(|tl| {
        let pos_us = ticks_to_us(tl.Position().ok()?.Duration);
        let start_us = tl
            .StartTime()
            .ok()
            .map(|t| ticks_to_us(t.Duration))
            .unwrap_or(0);
        let end_us = tl
            .EndTime()
            .ok()
            .map(|t| ticks_to_us(t.Duration))
            .unwrap_or(0);
        let length_us = (end_us > start_us).then_some(end_us - start_us);
        let updated_ms = tl
            .LastUpdatedTime()
            .ok()
            .and_then(|dt| winrt_datetime_to_unix_ms(dt.UniversalTime));
        Some(Timeline::with_rate_and_timestamp(
            (pos_us - start_us).max(0),
            length_us,
            rate,
            updated_ms,
        ))
    });

    let mut metadata = TrackMetadata {
        length_us: timeline.and_then(|t| t.length_us),
        ..TrackMetadata::default()
    };
    let mut icon_path: Option<PathBuf> = None;

    if let Ok(props) = session
        .TryGetMediaPropertiesAsync()
        .and_then(|op| op.get())
    {
        if let Ok(title) = props.Title() {
            metadata.title = title.to_string_lossy().trim().to_string();
        }
        if let Ok(artist) = props.Artist() {
            let a = artist.to_string_lossy().trim().to_string();
            if !a.is_empty() {
                metadata.artists = vec![a.clone()];
                metadata.artist = a;
            }
        }
        if let Ok(album) = props.AlbumTitle() {
            metadata.album = album.to_string_lossy().trim().to_string();
        }
        if let Ok(thumb_ref) = props.Thumbnail() {
            icon_path = cache_thumbnail(&aumid, &thumb_ref);
            if let Some(p) = &icon_path {
                metadata.art_url = Some(format!("file://{}", p.to_string_lossy()));
            }
        }
    }

    #[cfg(feature = "volume")]
    let (volume, muted) = crate::volume::query_app_volume(&aumid)
        .map(|(v, m)| (Some(v), m))
        .unwrap_or((None, false));

    Some(PlayerSnapshot {
        id: format!("smtc:{aumid}"),
        app_key: app_key.clone(),
        app_name,
        backend_id: aumid,
        metadata,
        status,
        timeline,
        shuffle,
        loop_status,
        can_seek,
        icon_path,
        icon_glyph: app_glyph(&app_key),
        #[cfg(feature = "volume")]
        volume,
        #[cfg(feature = "volume")]
        muted,
        #[cfg(feature = "volume")]
        sink_input_id: None,
    })
}

fn cache_thumbnail(aumid: &str, thumb_ref: &IRandomAccessStreamReference) -> Option<PathBuf> {
    let stream = thumb_ref.OpenReadAsync().ok()?.get().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > 8 * 1024 * 1024 {
        return None;
    }
    let len = u32::try_from(size).ok()?;
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    let loaded = reader.LoadAsync(len).ok()?.get().ok()?;
    if loaded == 0 {
        return None;
    }
    let mut buf = vec![0u8; loaded as usize];
    reader.ReadBytes(&mut buf).ok()?;

    let path = thumbnail_cache_path(aumid, &buf);
    if !path.is_file() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&path, &buf).ok()?;
    }
    Some(path)
}
