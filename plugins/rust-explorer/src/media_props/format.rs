//! Human-readable formatting helpers for `MediaMeta` values.

use winrust_common::{tr, trf};

use super::MediaMeta;

pub(crate) fn format_duration(ticks_100ns: u64) -> String {
    let total_secs = (ticks_100ns + 5_000_000) / 10_000_000;
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

pub(crate) fn format_fps(fps_milli: u32) -> String {
    let fps = fps_milli as f64 / 1000.0;
    trf!("rust_explorer.media_fps", fps)
}

pub(crate) fn format_fps_short(fps_milli: u32) -> String {
    let fps = fps_milli as f64 / 1000.0;
    if fps_milli.is_multiple_of(1000) {
        format!("{} fps", fps_milli / 1000)
    } else {
        format!("{fps:.2} fps")
    }
}

pub(crate) fn format_bitrate(bps: u32) -> String {
    let kbps = (bps as u64).div_ceil(1000);
    format!("{kbps} kbps")
}

pub(crate) fn format_dims(w: u32, h: u32) -> String {
    format!("{w} × {h}")
}

pub(crate) fn format_audio_summary(meta: &MediaMeta) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(bps) = meta.audio_bitrate.filter(|&b| b > 0) {
        parts.push(format_bitrate(bps));
    }
    if let Some(ch) = meta.audio_channels.filter(|&c| c > 0) {
        let lbl = match ch {
            1 => tr!("rust_explorer.media_mono").to_string(),
            2 => tr!("rust_explorer.media_stereo").to_string(),
            n => trf!("rust_explorer.media_channels", n),
        };
        parts.push(lbl);
    }
    if let Some(sr) = meta.audio_sample_rate.filter(|&s| s > 0) {
        let khz = sr as f64 / 1000.0;
        if sr.is_multiple_of(1000) {
            parts.push(format!("{} kHz", sr / 1000));
        } else {
            parts.push(format!("{khz:.3} kHz"));
        }
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::media_props::{is_audio, is_video};

    #[test]
    fn formats_duration_fps_bitrate_and_audio_cleanly() {
        assert_eq!(format_duration(0), "00:00:00");
        assert_eq!(format_duration(65_000_000_000), "01:48:20");
        assert_eq!(format_duration(90 * 10_000_000), "00:01:30");
        assert_eq!(format_fps_short(60_000), "60 fps");
        assert_eq!(format_fps_short(29_970), "29.97 fps");
        assert_eq!(format_bitrate(12_345_678), "12346 kbps");
        assert_eq!(format_dims(3840, 2160), "3840 × 2160");

        let m = MediaMeta {
            video_bitrate: Some(8_000_000),
            audio_bitrate: Some(192_000),
            audio_channels: Some(2),
            audio_sample_rate: Some(48_000),
            ..Default::default()
        };
        assert_eq!(m.effective_total_bitrate(), Some(8_192_000));
        assert!(format_audio_summary(&m).unwrap().contains("192 kbps"));
        assert!(format_audio_summary(&m).unwrap().contains("48 kHz"));
    }

    #[test]
    fn recognizes_video_and_audio_extensions() {
        assert!(is_video(Path::new("clip.MP4")));
        assert!(is_video(Path::new("movie.mkv")));
        assert!(is_audio(Path::new("track.flac")));
        assert!(is_audio(Path::new("song.mp3")));
        assert!(!is_video(Path::new("readme.txt")));
        assert!(!is_audio(Path::new("photo.png")));
    }
}
