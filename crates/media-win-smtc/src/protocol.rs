use std::sync::mpsc::{Receiver, Sender, SyncSender};

use anyhow::Result;
use media_core::{LoopStatus, MediaEvent, PlayerSnapshot, SeekOffset};

/// Channel protocol between callers (`SmtcBackend`) and the dedicated COM/WinRT worker thread.
///
/// Notice that volume control is intentionally omitted at compile time: Windows GSMTC/SMTC
/// does not expose per-session volume or mute.
pub enum WorkerCommand {
    ListPlayers {
        reply: SyncSender<Result<Vec<PlayerSnapshot>>>,
    },
    Play {
        player_id: String,
        reply: SyncSender<Result<()>>,
    },
    Pause {
        player_id: String,
        reply: SyncSender<Result<()>>,
    },
    PlayPause {
        player_id: String,
        reply: SyncSender<Result<()>>,
    },
    Stop {
        player_id: String,
        reply: SyncSender<Result<()>>,
    },
    Next {
        player_id: String,
        reply: SyncSender<Result<()>>,
    },
    Previous {
        player_id: String,
        reply: SyncSender<Result<()>>,
    },
    FastForward {
        player_id: String,
        reply: SyncSender<Result<()>>,
    },
    Rewind {
        player_id: String,
        reply: SyncSender<Result<()>>,
    },
    Seek {
        player_id: String,
        offset: SeekOffset,
        reply: SyncSender<Result<()>>,
    },
    Position {
        player_id: String,
        reply: SyncSender<Result<Option<i64>>>,
    },
    SetShuffle {
        player_id: String,
        shuffle: bool,
        reply: SyncSender<Result<()>>,
    },
    SetLoopStatus {
        player_id: String,
        status: LoopStatus,
        reply: SyncSender<Result<()>>,
    },
    SubscribeEvents {
        reply: SyncSender<Result<Receiver<MediaEvent>>>,
    },
    NotifyChanged,
    Shutdown,
}

/// Sends a request over a `Sender<WorkerCommand>` and waits synchronously for the worker reply.
pub fn roundtrip<T>(
    tx: &Sender<WorkerCommand>,
    make_cmd: impl FnOnce(SyncSender<Result<T>>) -> WorkerCommand,
) -> Result<T> {
    let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
    tx.send(make_cmd(reply_tx))
        .map_err(|_| anyhow::anyhow!("SMTC worker thread has exited"))?;
    reply_rx
        .recv()
        .map_err(|_| anyhow::anyhow!("SMTC worker dropped reply channel"))?
}
