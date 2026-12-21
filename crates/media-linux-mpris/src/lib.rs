#[cfg(target_os = "linux")]
mod client;
#[cfg(target_os = "linux")]
mod dbus;
pub mod discovery;
pub mod notify;
#[cfg(target_os = "linux")]
mod signals;
#[cfg(feature = "volume")]
pub mod volume;

#[cfg(target_os = "linux")]
pub use client::MprisBackend;
#[cfg(target_os = "linux")]
pub use discovery::{discover_media, fetch_mpris_entries_native};
#[cfg(all(target_os = "linux", feature = "volume"))]
pub use discovery::fetch_sink_inputs_raw;
#[cfg(target_os = "linux")]
pub use notify::notify_source_selected;
