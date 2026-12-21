use crate::model::{PlayerSnapshot, format_time_us};

/// Renders a `playerctl`-compatible format string against a `PlayerSnapshot`.
///
/// Supported placeholders:
/// - `{{ status }}`, `{{ title }}`, `{{ artist }}`, `{{ album }}`
/// - `{{ xesam:title }}`, `{{ xesam:artist }}`, `{{ xesam:album }}`
/// - `{{ mpris:length }}`, `{{ mpris:artUrl }}`, `{{ mpris:trackid }}`
/// - `{{ playerName }}`, `{{ playerInstance }}`, `{{ position }}`
/// - `{{ shuffle }}`, `{{ loop }}`
/// - `{{ volume }}` (when compiled with `volume` feature)
///
/// Supported functions:
/// - `duration(expr)` — formats microseconds as `m:ss` / `h:mm:ss`
/// - `lc(expr)` / `uc(expr)` — lowercase / uppercase
/// - `default(expr, fallback)` — returns `fallback` when `expr` is empty
pub fn format_template(template: &str, snap: &PlayerSnapshot) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;

    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];
        if let Some(end) = after_open.find("}}") {
            let expr = after_open[..end].trim();
            out.push_str(&eval_expr(expr, snap));
            rest = &after_open[end + 2..];
        } else {
            out.push_str(&rest[start..]);
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn eval_expr(expr: &str, snap: &PlayerSnapshot) -> String {
    if let Some(inner) = strip_call(expr, "duration") {
        let raw = eval_expr(inner, snap);
        return raw
            .parse::<i64>()
            .map(format_time_us)
            .unwrap_or_default();
    }
    if let Some(inner) = strip_call(expr, "lc") {
        return eval_expr(inner, snap).to_lowercase();
    }
    if let Some(inner) = strip_call(expr, "uc") {
        return eval_expr(inner, snap).to_uppercase();
    }
    if let Some(inner) = strip_call(expr, "default")
        && let Some((lhs, rhs)) = split_two_args(inner)
    {
        let primary = eval_expr(lhs.trim(), snap);
        if !primary.is_empty() {
            return primary;
        }
        return unquote(rhs.trim()).to_string();
    }

    match expr {
        "status" => snap.status.to_string(),
        "title" | "xesam:title" => snap.metadata.title.clone(),
        "artist" | "xesam:artist" => snap.metadata.artist.clone(),
        "album" | "xesam:album" => snap.metadata.album.clone(),
        "playerName" => snap.player_name().to_string(),
        "playerInstance" => snap.player_instance().to_string(),
        "position" => snap
            .position_us()
            .map(|p| p.to_string())
            .unwrap_or_default(),
        "mpris:length" | "length" => snap
            .length_us()
            .map(|l| l.to_string())
            .unwrap_or_default(),
        "mpris:artUrl" | "artUrl" => snap.metadata.art_url.clone().unwrap_or_default(),
        "mpris:trackid" | "trackid" => snap.metadata.track_id.clone().unwrap_or_default(),
        "shuffle" => snap
            .shuffle
            .map(|b| if b { "On" } else { "Off" }.to_string())
            .unwrap_or_default(),
        "loop" => snap
            .loop_status
            .map(|l| l.to_string())
            .unwrap_or_default(),
        #[cfg(feature = "volume")]
        "volume" => snap
            .volume
            .map(|v| format!("{:.6}", (v as f64) / 100.0))
            .unwrap_or_default(),
        other => unquote(other).to_string(),
    }
}

fn strip_call<'a>(expr: &'a str, name: &str) -> Option<&'a str> {
    let rest = expr.strip_prefix(name)?.trim_start();
    let inner = rest.strip_prefix('(')?.strip_suffix(')')?;
    Some(inner.trim())
}

fn split_two_args(s: &str) -> Option<(&str, &str)> {
    let mut depth = 0usize;
    let mut in_quote: Option<char> = None;
    for (idx, ch) in s.char_indices() {
        match in_quote {
            Some(q) if ch == q => in_quote = None,
            Some(_) => {}
            None => match ch {
                '\'' | '"' => in_quote = Some(ch),
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => return Some((&s[..idx], &s[idx + 1..])),
                _ => {}
            },
        }
    }
    None
}

fn unquote(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| s.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LoopStatus, PlaybackStatus, Timeline, TrackMetadata};

    fn sample_snap() -> PlayerSnapshot {
        PlayerSnapshot {
            id: "mpris:org.mpris.MediaPlayer2.spotify".into(),
            app_key: "spotify".into(),
            app_name: "Spotify".into(),
            backend_id: "org.mpris.MediaPlayer2.spotify".into(),
            metadata: TrackMetadata {
                title: "Time".into(),
                artist: "Pink Floyd".into(),
                artists: vec!["Pink Floyd".into()],
                album: "The Dark Side of the Moon".into(),
                art_url: Some("file:///tmp/art.png".into()),
                track_id: Some("/track/1".into()),
                length_us: Some(413_000_000),
            },
            status: PlaybackStatus::Paused,
            timeline: Some(Timeline::with_rate_and_timestamp(
                65_000_000,
                Some(413_000_000),
                1.0,
                Some(0),
            )),
            shuffle: Some(true),
            loop_status: Some(LoopStatus::Playlist),
            can_seek: true,
            icon_path: None,
            icon_glyph: "♫".into(),
            #[cfg(feature = "volume")]
            volume: Some(75),
            #[cfg(feature = "volume")]
            muted: false,
            #[cfg(feature = "volume")]
            sink_input_id: None,
        }
    }

    #[test]
    fn formats_playerctl_templates_and_functions() {
        let snap = sample_snap();
        assert_eq!(
            format_template("{{ artist }} - {{ title }} [{{ status }}]", &snap),
            "Pink Floyd - Time [Paused]"
        );
        assert_eq!(
            format_template(
                "{{ duration(position) }}/{{ duration(mpris:length) }} ({{ lc(playerName) }})",
                &snap
            ),
            "1:05/6:53 (spotify)"
        );
        assert_eq!(
            format_template("{{ uc(shuffle) }}/{{ loop }}", &snap),
            "ON/Playlist"
        );
    }

    #[test]
    fn default_function_uses_fallback_when_empty() {
        let mut snap = sample_snap();
        snap.metadata.artist.clear();
        assert_eq!(
            format_template("{{ default(artist, 'Unknown Artist') }}", &snap),
            "Unknown Artist"
        );
    }

    #[cfg(feature = "volume")]
    #[test]
    fn formats_volume_placeholder_when_enabled() {
        let snap = sample_snap();
        assert_eq!(format_template("{{ volume }}", &snap), "0.750000");
    }
}
