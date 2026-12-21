/// Compile-time capability flag: whether per-player/stream volume control is compiled in.
///
/// Enabled on Linux (MPRIS / PipeWire) via the `volume` Cargo feature; omitted at compile time
/// on Windows SMTC/GSMTC builds.
pub const SUPPORTS_VOLUME: bool = cfg!(feature = "volume");

/// Human-readable summary of compiled-in backend capabilities.
pub fn capability_summary() -> &'static [&'static str] {
    #[cfg(feature = "volume")]
    {
        &["playback", "metadata", "timeline", "shuffle", "loop", "volume"]
    }
    #[cfg(not(feature = "volume"))]
    {
        &["playback", "metadata", "timeline", "shuffle", "loop"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_summary_matches_feature_flag() {
        let caps = capability_summary();
        assert!(caps.contains(&"playback"));
        assert!(caps.contains(&"timeline"));
        assert_eq!(caps.contains(&"volume"), SUPPORTS_VOLUME);
    }
}
