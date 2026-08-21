use chrono::{DateTime, LocalResult, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use std::{
    error::Error,
    ffi::OsString,
    fmt, fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::line::Point;
use crate::timeline::Timeline;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TimestampKind {
    OffsetAware,
    Utc,
    Local,
}

#[derive(Debug)]
pub(super) struct VideoError(String);

impl fmt::Display for VideoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Error for VideoError {}

fn format_iso6709(point: &Point) -> Result<String, VideoError> {
    if !point.lat.is_finite() || !(-90.0..=90.0).contains(&point.lat) {
        return Err(VideoError(format!("Invalid latitude: {}", point.lat)));
    }
    if !point.lng.is_finite() || !(-180.0..=180.0).contains(&point.lng) {
        return Err(VideoError(format!("Invalid longitude: {}", point.lng)));
    }

    match point.altitude {
        Some(altitude) if altitude.is_finite() => Ok(format!(
            "{:+09.5}{:+010.5}{:+.2}/",
            point.lat, point.lng, altitude
        )),
        Some(altitude) => Err(VideoError(format!("Invalid altitude: {altitude}"))),
        None => Ok(format!("{:+09.5}{:+010.5}/", point.lat, point.lng)),
    }
}

fn parse_iso6709_coordinates(value: &str) -> Result<(f64, f64), VideoError> {
    let value = value.trim();
    if !matches!(value.as_bytes().first(), Some(b'+' | b'-')) {
        return Err(VideoError(format!("Invalid ISO 6709 coordinates: {value}")));
    }

    let longitude_start = value
        .char_indices()
        .skip(1)
        .find_map(|(index, character)| matches!(character, '+' | '-').then_some(index))
        .ok_or_else(|| VideoError(format!("Invalid ISO 6709 coordinates: {value}")))?;
    let longitude_end = value[longitude_start + 1..]
        .char_indices()
        .find_map(|(index, character)| {
            matches!(character, '+' | '-' | '/').then_some(longitude_start + 1 + index)
        })
        .unwrap_or(value.len());

    let latitude = value[..longitude_start]
        .parse::<f64>()
        .map_err(|error| VideoError(format!("Invalid ISO 6709 latitude: {error}")))?;
    let longitude = value[longitude_start..longitude_end]
        .parse::<f64>()
        .map_err(|error| VideoError(format!("Invalid ISO 6709 longitude: {error}")))?;
    Ok((latitude, longitude))
}

fn verify_location(video_path: &Path, expected: &Point) -> Result<(), VideoError> {
    let tags = exiftool_rs::ExifTool::new()
        .extract_info(video_path)
        .map_err(|error| {
            VideoError(format!(
                "Could not verify video location in {}: {error}",
                video_path.display()
            ))
        })?;
    let coordinates = tags
        .iter()
        .find(|tag| tag.group.family1 == "Keys" && tag.name == "GPSCoordinates")
        .ok_or_else(|| {
            VideoError(format!(
                "Written video {} has no Keys:GPSCoordinates tag",
                video_path.display()
            ))
        })?;
    let (latitude, longitude) = parse_iso6709_coordinates(&coordinates.print_value)?;
    const TOLERANCE: f64 = 0.00001;
    if (latitude - expected.lat).abs() > TOLERANCE || (longitude - expected.lng).abs() > TOLERANCE {
        return Err(VideoError(format!(
            "Written video location differs from expected coordinates: \
             expected ({}, {}), found ({latitude}, {longitude})",
            expected.lat, expected.lng
        )));
    }
    Ok(())
}

fn replace_with_rollback(original: &Path, replacement: &Path) -> Result<(), VideoError> {
    let parent = original.parent().unwrap_or_else(|| Path::new("."));
    let suffix = original
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| format!(".{value}"))
        .ok_or_else(|| VideoError("Video has no valid extension".to_string()))?;
    let backup_file = tempfile::Builder::new()
        .prefix(".timeline-geotagger-backup-")
        .suffix(&suffix)
        .tempfile_in(parent)
        .map_err(|error| VideoError(format!("Could not reserve video backup path: {error}")))?;
    let backup_path = backup_file.path().to_path_buf();
    backup_file
        .close()
        .map_err(|error| VideoError(format!("Could not prepare video backup path: {error}")))?;

    fs::rename(original, &backup_path).map_err(|error| {
        VideoError(format!(
            "Could not move original video {} to backup {}: {error}",
            original.display(),
            backup_path.display()
        ))
    })?;

    if let Err(replace_error) = fs::rename(replacement, original) {
        return match fs::rename(&backup_path, original) {
            Ok(()) => Err(VideoError(format!(
                "Could not replace video {} with verified output {}: {replace_error}; \
                 restored the original",
                original.display(),
                replacement.display()
            ))),
            Err(rollback_error) => Err(VideoError(format!(
                "Could not replace video {} with verified output {}: {replace_error}; \
                 rollback from backup {} also failed: {rollback_error}",
                original.display(),
                replacement.display(),
                backup_path.display()
            ))),
        };
    }

    fs::remove_file(&backup_path).map_err(|error| {
        VideoError(format!(
            "Video was replaced, but backup {} could not be deleted: {error}",
            backup_path.display()
        ))
    })
}

fn missing_exiftool_message() -> &'static str {
    "Video geotagging requires ExifTool on PATH \
     (https://exiftool.org/). Photo geotagging does not."
}

fn resolve_exiftool_with(
    finder: impl Fn(&str) -> Result<PathBuf, which::Error>,
) -> Result<PathBuf, VideoError> {
    finder("exiftool")
        .or_else(|_| finder("exiftool.exe"))
        .map_err(|_| VideoError(missing_exiftool_message().to_string()))
}

fn resolve_exiftool() -> Result<PathBuf, VideoError> {
    resolve_exiftool_with(|name| which::which(name))
}

fn exiftool_write_args(iso6709: &str, temp_path: &Path, video_path: &Path) -> Vec<OsString> {
    vec![
        format!("-Keys:GPSCoordinates={iso6709}").into(),
        "-o".into(),
        temp_path.as_os_str().to_owned(),
        video_path.as_os_str().to_owned(),
    ]
}

pub(super) fn write_location(video_path: &Path, point: &Point) -> Result<(), VideoError> {
    let exiftool = resolve_exiftool()?;
    let parent = video_path.parent().unwrap_or_else(|| Path::new("."));
    let suffix = video_path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| format!(".{value}"))
        .ok_or_else(|| VideoError("Video has no valid extension".to_string()))?;
    let temp = tempfile::Builder::new()
        .prefix(".timeline-geotagger-")
        .suffix(&suffix)
        .tempfile_in(parent)
        .map_err(|error| VideoError(format!("Could not create temporary video: {error}")))?;
    let temp_path = temp.into_temp_path();
    fs::remove_file(&temp_path)
        .map_err(|error| VideoError(format!("Could not prepare temporary video: {error}")))?;

    let coordinates = format_iso6709(point)?;
    let output = Command::new(&exiftool)
        .args(exiftool_write_args(&coordinates, &temp_path, video_path))
        .output()
        .map_err(|error| {
            VideoError(format!(
                "Failed to run ExifTool for {}: {error}",
                video_path.display()
            ))
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(VideoError(format!(
            "ExifTool failed writing location for {}: {stderr}\n{stdout}",
            video_path.display()
        )));
    }

    verify_location(&temp_path, point)?;
    replace_with_rollback(video_path, &temp_path)
}

fn parse_timestamp(
    kind: TimestampKind,
    value: &str,
    fallback_timezone: Tz,
) -> Result<DateTime<Utc>, VideoError> {
    match kind {
        // exiftool-rs surfaces raw ISO 8601 values for Keys tags (e.g.
        // "2026-07-28T20:12:30+0200"), while exiftool print values use a space
        // separator, and offsets may or may not carry the colon. RFC 3339 covers
        // the ISO 8601 forms; the strftime formats cover the rest.
        TimestampKind::OffsetAware => DateTime::parse_from_rfc3339(value)
            .or_else(|_| DateTime::parse_from_str(value, "%Y:%m:%d %H:%M:%S%:z"))
            .or_else(|_| DateTime::parse_from_str(value, "%Y:%m:%d %H:%M:%S%z"))
            .or_else(|_| DateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%z"))
            .map(|value| value.to_utc())
            .map_err(|error| {
                VideoError(format!(
                    "Invalid offset-aware video timestamp {value}: {error}"
                ))
            }),
        TimestampKind::Utc => NaiveDateTime::parse_from_str(value, "%Y:%m:%d %H:%M:%S")
            .map(|value| value.and_utc())
            .map_err(|error| VideoError(format!("Invalid UTC video timestamp: {error}"))),
        TimestampKind::Local => {
            let naive = NaiveDateTime::parse_from_str(value, "%Y:%m:%d %H:%M:%S")
                .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S"))
                .map_err(|error| VideoError(format!("Invalid local video timestamp: {error}")))?;
            match fallback_timezone.from_local_datetime(&naive) {
                LocalResult::Single(value) => Ok(value.to_utc()),
                LocalResult::Ambiguous(_, _) => {
                    Err(VideoError(format!("Video timestamp {value} is ambiguous")))
                }
                LocalResult::None => Err(VideoError(format!(
                    "Video timestamp {value} does not exist"
                ))),
            }
        }
    }
}

fn candidate_parts<'a>(
    family1: &str,
    name: &str,
    value: &'a str,
) -> Option<(u8, TimestampKind, &'a str)> {
    match (family1, name) {
        ("Keys", "CreationDate") if has_utc_offset(value) => {
            Some((0, TimestampKind::OffsetAware, value))
        }
        ("QuickTime", "CreateDate" | "MediaCreateDate") => Some((1, TimestampKind::Utc, value)),
        (_, "CreationDate" | "DateTimeOriginal") => Some((2, TimestampKind::Local, value)),
        _ => None,
    }
}

fn timestamp_candidate(tag: &exiftool_rs::tag::Tag) -> Option<(u8, TimestampKind, &str)> {
    candidate_parts(
        tag.group.family1.as_str(),
        tag.name.as_str(),
        tag.print_value.as_str(),
    )
}

fn has_utc_offset(value: &str) -> bool {
    value.ends_with('Z')
        || value
            .get(19..)
            .is_some_and(|suffix| suffix.contains('+') || suffix.contains('-'))
}

fn parse_candidate(
    kind: TimestampKind,
    value: &str,
    fallback_timezone: Tz,
) -> Result<DateTime<Utc>, VideoError> {
    if kind == TimestampKind::OffsetAware && value.ends_with('Z') {
        let normalized = format!("{}+00:00", &value[..value.len() - 1]);
        parse_timestamp(kind, &normalized, fallback_timezone)
    } else {
        parse_timestamp(kind, value, fallback_timezone)
    }
}

fn select_candidates<'a, I>(
    candidates: I,
    fallback_timezone: Tz,
) -> Result<DateTime<Utc>, VideoError>
where
    I: IntoIterator<Item = (u8, TimestampKind, &'a str, &'a str)>,
{
    let mut candidates = candidates.into_iter().collect::<Vec<_>>();
    candidates.sort_by_key(|(precedence, _, _, _)| *precedence);

    let mut attempts = Vec::new();
    for (_, kind, name, value) in candidates {
        match parse_candidate(kind, value, fallback_timezone) {
            Ok(timestamp) => return Ok(timestamp),
            Err(error) => attempts.push(format!("{name} ({error})")),
        }
    }

    let attempted = if attempts.is_empty() {
        "none".to_string()
    } else {
        attempts.join(", ")
    };
    Err(VideoError(format!(
        "No parseable video creation timestamp; attempted tags: {attempted}"
    )))
}

#[cfg(test)]
fn select_creation_time<'a, I>(tags: I, fallback_timezone: Tz) -> Result<DateTime<Utc>, VideoError>
where
    I: IntoIterator<Item = (&'a str, &'a str, &'a str)>,
{
    select_candidates(
        tags.into_iter().filter_map(|(family1, name, value)| {
            candidate_parts(family1, name, value)
                .map(|(precedence, kind, value)| (precedence, kind, name, value))
        }),
        fallback_timezone,
    )
}

pub(super) fn extract_creation_time(
    path: &Path,
    fallback_timezone: Tz,
) -> Result<DateTime<Utc>, VideoError> {
    let tags = exiftool_rs::ExifTool::new()
        .extract_info(path)
        .map_err(|error| {
            VideoError(format!(
                "Failed to extract video metadata from {}: {error}",
                path.display()
            ))
        })?;

    select_candidates(
        tags.iter().filter_map(|tag| {
            timestamp_candidate(tag)
                .map(|(precedence, kind, value)| (precedence, kind, tag.name.as_str(), value))
        }),
        fallback_timezone,
    )
    .map_err(|error| VideoError(format!("Video {}: {error}", path.display())))
}

pub(super) fn geotag_video(
    timeline: &Timeline,
    video_path: &Path,
    media_timezone: Tz,
) -> Result<(), VideoError> {
    let creation_time = extract_creation_time(video_path, media_timezone)?;
    let point = timeline.get_point_at(&creation_time).map_err(|error| {
        VideoError(format!(
            "No location found for video {} at {}: {error}",
            video_path.display(),
            creation_time
        ))
    })?;
    write_location(video_path, &point)?;
    println!(
        "Successfully wrote metadata to video: {}",
        video_path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use chrono_tz::Europe::London;

    #[test]
    fn parses_offset_aware_creation_date() {
        let parsed = parse_timestamp(
            TimestampKind::OffsetAware,
            "2026:07:28 20:12:30+02:00",
            London,
        )
        .unwrap();
        assert_eq!(
            parsed,
            Utc.with_ymd_and_hms(2026, 7, 28, 18, 12, 30).unwrap()
        );
    }

    #[test]
    fn parses_offset_aware_creation_date_without_offset_colon() {
        let parsed = parse_timestamp(
            TimestampKind::OffsetAware,
            "2026:07:28 20:12:30+0200",
            London,
        )
        .unwrap();
        assert_eq!(
            parsed,
            Utc.with_ymd_and_hms(2026, 7, 28, 18, 12, 30).unwrap()
        );
    }

    #[test]
    fn parses_iso8601_offset_aware_creation_date() {
        let parsed = parse_timestamp(
            TimestampKind::OffsetAware,
            "2026-07-28T20:12:30+02:00",
            London,
        )
        .unwrap();
        assert_eq!(
            parsed,
            Utc.with_ymd_and_hms(2026, 7, 28, 18, 12, 30).unwrap()
        );
    }

    #[test]
    fn parses_iso8601_offset_aware_creation_date_without_offset_colon() {
        let parsed = parse_timestamp(
            TimestampKind::OffsetAware,
            "2026-07-28T20:12:30+0200",
            London,
        )
        .unwrap();
        assert_eq!(
            parsed,
            Utc.with_ymd_and_hms(2026, 7, 28, 18, 12, 30).unwrap()
        );
    }

    #[test]
    fn parses_iso8601_zulu_creation_date() {
        let parsed =
            parse_candidate(TimestampKind::OffsetAware, "2026-07-28T20:12:30Z", London).unwrap();
        assert_eq!(
            parsed,
            Utc.with_ymd_and_hms(2026, 7, 28, 20, 12, 30).unwrap()
        );
    }

    #[test]
    fn parses_exiftool_zulu_creation_date() {
        let parsed =
            parse_candidate(TimestampKind::OffsetAware, "2026:07:28 20:12:30Z", London).unwrap();
        assert_eq!(
            parsed,
            Utc.with_ymd_and_hms(2026, 7, 28, 20, 12, 30).unwrap()
        );
    }

    #[test]
    fn treats_quicktime_epoch_dates_as_utc() {
        let parsed = parse_timestamp(TimestampKind::Utc, "2026:07:28 20:12:30", London).unwrap();
        assert_eq!(
            parsed,
            Utc.with_ymd_and_hms(2026, 7, 28, 20, 12, 30).unwrap()
        );
    }

    #[test]
    fn applies_fallback_timezone_only_to_local_values() {
        let parsed = parse_timestamp(TimestampKind::Local, "2026:01:28 20:12:30", London).unwrap();
        assert_eq!(
            parsed,
            Utc.with_ymd_and_hms(2026, 1, 28, 20, 12, 30).unwrap()
        );
    }

    #[test]
    fn rejects_ambiguous_local_time() {
        let error =
            parse_timestamp(TimestampKind::Local, "2026:10:25 01:30:00", London).unwrap_err();
        assert!(error.to_string().contains("ambiguous"));
    }

    #[test]
    fn applies_fallback_timezone_to_naive_iso8601_creation_date() {
        let tags = [("Keys", "CreationDate", "2026-07-28T20:12:30")];
        let parsed = select_creation_time(tags, London).unwrap();
        assert_eq!(
            parsed,
            Utc.with_ymd_and_hms(2026, 7, 28, 19, 12, 30).unwrap()
        );
    }

    #[test]
    fn rejects_ambiguous_naive_iso8601_local_time() {
        let error =
            parse_timestamp(TimestampKind::Local, "2026-10-25T01:30:00", London).unwrap_err();
        assert!(error.to_string().contains("ambiguous"));
    }

    #[test]
    fn offset_aware_key_wins_over_quicktime_utc_timestamp() {
        let tags = [
            ("QuickTime", "CreateDate", "2026:07:28 20:12:30"),
            ("Keys", "CreationDate", "2026:07:28 20:12:30+02:00"),
        ];
        let parsed = select_creation_time(tags, London).unwrap();
        assert_eq!(
            parsed,
            Utc.with_ymd_and_hms(2026, 7, 28, 18, 12, 30).unwrap()
        );
    }

    #[test]
    fn raw_iso8601_key_wins_over_quicktime_utc_timestamp() {
        let tags = [
            ("QuickTime", "CreateDate", "2026:07:28 20:12:30"),
            ("Keys", "CreationDate", "2026-07-28T20:12:30+0200"),
        ];
        let parsed = select_creation_time(tags, London).unwrap();
        assert_eq!(
            parsed,
            Utc.with_ymd_and_hms(2026, 7, 28, 18, 12, 30).unwrap()
        );
    }

    #[test]
    fn formats_iso6709_with_fixed_coordinate_width_and_altitude() {
        let point = Point {
            lat: -33.8688,
            lng: 151.2093,
            altitude: Some(58.2),
            timestamp: Utc.with_ymd_and_hms(2026, 7, 28, 18, 12, 30).unwrap(),
            relative_seconds: 0,
        };
        assert_eq!(
            format_iso6709(&point).unwrap(),
            "-33.86880+151.20930+58.20/"
        );
    }

    #[test]
    fn rejects_out_of_range_coordinates() {
        let point = Point {
            lat: 91.0,
            lng: 0.0,
            altitude: None,
            timestamp: Utc::now(),
            relative_seconds: 0,
        };
        assert!(format_iso6709(&point).is_err());
    }

    #[test]
    fn parses_iso6709_coordinates_with_altitude() {
        assert_eq!(
            parse_iso6709_coordinates("-33.86880+151.20930+58.20/").unwrap(),
            (-33.8688, 151.2093)
        );
    }

    #[test]
    fn builds_exiftool_write_argv_without_shell() {
        let args = exiftool_write_args(
            "-33.86880+151.20930+58.20/",
            Path::new("out.mp4"),
            Path::new("in.mp4"),
        );
        assert_eq!(
            args,
            [
                OsString::from("-Keys:GPSCoordinates=-33.86880+151.20930+58.20/"),
                OsString::from("-o"),
                OsString::from("out.mp4"),
                OsString::from("in.mp4"),
            ]
        );
    }

    #[test]
    fn reports_missing_exiftool_with_install_url() {
        let error = resolve_exiftool_with(|_| Err(which::Error::CannotFindBinaryPath)).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("https://exiftool.org/"));
        assert!(message.contains("Photo geotagging does not"));
    }

    #[test]
    fn resolve_exiftool_finds_system_binary_when_present() {
        let Ok(path) = resolve_exiftool() else {
            // Skip when ExifTool is not on PATH (CI without the binary).
            return;
        };
        assert!(
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("exiftool")
                    || name.eq_ignore_ascii_case("exiftool.exe"))
        );
    }

    fn exiftool_available() -> bool {
        resolve_exiftool().is_ok()
    }

    fn fixture_path(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join(name)
    }

    fn expected_creation_time() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 7, 28, 18, 12, 30).unwrap()
    }

    fn sydney_point() -> Point {
        Point {
            lat: -33.8688,
            lng: 151.2093,
            altitude: Some(58.2),
            timestamp: expected_creation_time(),
            relative_seconds: 0,
        }
    }

    fn assert_keys_gps_coordinates(path: &Path, expected: &Point) {
        let tags = exiftool_rs::ExifTool::new()
            .extract_info(path)
            .expect("read-back extract_info");
        let coordinates = tags
            .iter()
            .find(|tag| tag.group.family1 == "Keys" && tag.name == "GPSCoordinates")
            .expect("Keys:GPSCoordinates after write");
        let (latitude, longitude) =
            parse_iso6709_coordinates(&coordinates.print_value).expect("parse GPSCoordinates");
        const TOLERANCE: f64 = 0.00001;
        assert!(
            (latitude - expected.lat).abs() <= TOLERANCE,
            "latitude {latitude} not within {TOLERANCE} of {}",
            expected.lat
        );
        assert!(
            (longitude - expected.lng).abs() <= TOLERANCE,
            "longitude {longitude} not within {TOLERANCE} of {}",
            expected.lng
        );
    }

    fn round_trip_location(fixture_name: &str) {
        let temp = tempfile::tempdir().expect("tempdir");
        let video_path = temp.path().join(fixture_name);
        fs::copy(fixture_path(fixture_name), &video_path).expect("copy fixture");

        let created = extract_creation_time(&video_path, chrono_tz::UTC)
            .expect("extract_creation_time on fixture");
        assert_eq!(created, expected_creation_time());

        if !exiftool_available() {
            eprintln!("skipping: ExifTool not on PATH");
            return;
        }

        let point = sydney_point();
        write_location(&video_path, &point).expect("write_location");
        assert_keys_gps_coordinates(&video_path, &point);
    }

    #[test]
    fn round_trips_mp4_location() {
        round_trip_location("video.mp4");
    }

    #[test]
    fn round_trips_mov_location() {
        round_trip_location("video.mov");
    }
}
