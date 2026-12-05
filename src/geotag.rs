use std::{fs, path::Path};

use chrono::{DateTime, LocalResult, NaiveDateTime, Timelike, TimeZone, Utc};
use chrono_tz::Tz;
use little_exif::{exif_tag::ExifTag, metadata::Metadata};

use crate::timeline::Timeline;

mod video;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MediaKind {
    Image,
    Video,
}

impl MediaKind {
    fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" | "png" => Some(Self::Image),
            "mp4" | "mov" => Some(Self::Video),
            _ => None,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct FileFailure {
    pub path: std::path::PathBuf,
    pub message: String,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct GeotagSummary {
    pub succeeded: usize,
    pub skipped: usize,
    pub failures: Vec<FileFailure>,
}

fn process_paths<I, F>(paths: I, mut process: F) -> GeotagSummary
where
    I: IntoIterator<Item = std::path::PathBuf>,
    F: FnMut(&Path, MediaKind) -> Result<(), String>,
{
    let mut summary = GeotagSummary::default();

    for path in paths {
        let Some(kind) = MediaKind::from_path(&path) else {
            summary.skipped += 1;
            continue;
        };

        match process(&path, kind) {
            Ok(()) => summary.succeeded += 1,
            Err(message) => summary.failures.push(FileFailure { path, message }),
        }
    }

    summary
}

/// Convert decimal degrees to degrees, minutes, seconds
fn decimal_to_dms(decimal: f64) -> (u32, u32, f64) {
    let degrees = decimal.abs().floor() as u32;
    let minutes_float = (decimal.abs() - degrees as f64) * 60.0;
    let minutes = minutes_float.floor() as u32;
    let seconds = (minutes_float - minutes as f64) * 60.0;
    (degrees, minutes, seconds)
}

/// Get GPS latitude hemisphere reference (N/S)
fn get_latitude_ref(latitude: f64) -> String {
    if latitude >= 0.0 {
        "N".to_string()
    } else {
        "S".to_string()
    }
}

/// Get GPS longitude hemisphere reference (E/W)
fn get_longitude_ref(longitude: f64) -> String {
    if longitude >= 0.0 {
        "E".to_string()
    } else {
        "W".to_string()
    }
}

pub fn geotag_files(
    timeline: &Timeline,
    media_path: &Path,
    media_timezone: Tz,
) -> Result<GeotagSummary, Box<dyn std::error::Error>> {
    let paths = fs::read_dir(media_path)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect::<Vec<_>>();

    if paths.is_empty() {
        return Err("No files found in the specified directory".into());
    }

    Ok(process_paths(paths, |path, kind| match kind {
        MediaKind::Image => {
            geotag_photo(timeline, path, media_timezone).map_err(|error| error.to_string())
        }
        MediaKind::Video => {
            video::geotag_video(timeline, path, media_timezone).map_err(|error| error.to_string())
        }
    }))
}

/// Parse an EXIF `DateTimeOriginal` value (e.g. `2026:01:28 20:12:30`) as a naive
/// local datetime and convert it to UTC using the provided timezone.
///
/// Returns an error for timestamps that are ambiguous (a DST fall-back) or do
/// not exist (a DST spring-forward) instead of panicking.
fn parse_photo_time(value: &str, timezone: Tz) -> Result<DateTime<Utc>, String> {
    let naive = NaiveDateTime::parse_from_str(value, "%Y:%m:%d %H:%M:%S")
        .map_err(|e| format!("Failed to parse photo time: {e}"))?;
    match timezone.from_local_datetime(&naive) {
        LocalResult::Single(datetime) => Ok(datetime.to_utc()),
        LocalResult::Ambiguous(_, _) => Err(format!("Photo time {value} is ambiguous")),
        LocalResult::None => Err(format!("Photo time {value} does not exist")),
    }
}

fn geotag_photo(
    timeline: &Timeline,
    photo_path: &Path,
    photo_timezone: Tz,
) -> Result<(), Box<dyn std::error::Error>> {
    let metadata = Metadata::new_from_path(photo_path);

    if metadata.is_err() {
        let error = metadata.err().unwrap();
        eprintln!("Problem parsing arguments: {error}");
        return Err(format!(
            "Failed to read metadata for photo: {}",
            photo_path.display()
        )
        .into());
    }

    let mut metadata = metadata.unwrap();
    let photo_time = metadata
        .get_tag(&ExifTag::DateTimeOriginal(String::new()))
        .next();

    let Some(ExifTag::DateTimeOriginal(photo_time)) = photo_time else {
        return Err(format!(
            "Photo {} does not have DateTimeOriginal tag",
            photo_path.display()
        )
        .into());
    };

    let photo_time = parse_photo_time(photo_time, photo_timezone)?;

    let result = timeline.get_point_at(&photo_time);

    if result.is_err() {
        return Err(format!(
            "No location found for photo {} at time {}",
            photo_path.display(),
            photo_time
        )
        .into());
    }

    let point = result.unwrap();

    // Convert decimal degrees to DMS format (required by EXIF GPS standard)
    // GPS coordinates must be stored as degrees, minutes, seconds in rational format
    let (lat_degrees, lat_minutes, lat_seconds) = decimal_to_dms(point.lat);
    let (lng_degrees, lng_minutes, lng_seconds) = decimal_to_dms(point.lng);

    // Set GPS coordinates in DMS format (3 rational numbers: degrees, minutes, seconds)
    metadata.set_tag(ExifTag::GPSLatitude(vec![
        lat_degrees.into(),
        lat_minutes.into(),
        lat_seconds.into(),
    ]));
    metadata.set_tag(ExifTag::GPSLatitudeRef(get_latitude_ref(point.lat)));

    metadata.set_tag(ExifTag::GPSLongitude(vec![
        lng_degrees.into(),
        lng_minutes.into(),
        lng_seconds.into(),
    ]));
    metadata.set_tag(ExifTag::GPSLongitudeRef(get_longitude_ref(point.lng)));
    if let Some(altitude) = point.altitude {
        metadata.set_tag(ExifTag::GPSAltitude(vec![altitude.abs().into()]));
        metadata.set_tag(ExifTag::GPSAltitudeRef(vec![if altitude >= 0.0 {
            0 // Above sea level
        } else {
            1 // Below sea level
        }]));
    }
    metadata.set_tag(ExifTag::GPSTimeStamp(vec![
        photo_time.hour().into(),
        photo_time.minute().into(),
        photo_time.second().into(),
    ]));
    metadata.set_tag(ExifTag::GPSDateStamp(
        photo_time.date_naive().format("%Y:%m:%d").to_string(),
    ));
    metadata.set_tag(ExifTag::GPSVersionID(vec![2, 2, 0, 0]));

    metadata.write_to_file(photo_path).map_err(|error| {
        format!(
            "Failed to write metadata to photo {}: {error}",
            photo_path.display()
        )
    })?;
    println!(
        "Successfully wrote metadata to photo: {}",
        photo_path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use chrono_tz::Europe::London;
    use chrono_tz::UTC;
    use std::path::Path;

    #[test]
    fn classifies_supported_media_case_insensitively() {
        assert_eq!(
            MediaKind::from_path(Path::new("photo.JPG")),
            Some(MediaKind::Image)
        );
        assert_eq!(
            MediaKind::from_path(Path::new("photo.png")),
            Some(MediaKind::Image)
        );
        assert_eq!(
            MediaKind::from_path(Path::new("clip.MP4")),
            Some(MediaKind::Video)
        );
        assert_eq!(
            MediaKind::from_path(Path::new("clip.mov")),
            Some(MediaKind::Video)
        );
    }

    #[test]
    fn rejects_unsupported_or_extensionless_paths() {
        assert_eq!(MediaKind::from_path(Path::new("notes.txt")), None);
        assert_eq!(MediaKind::from_path(Path::new("README")), None);
    }

    #[test]
    fn parses_photo_time_uses_given_timezone() {
        // January: London is on GMT (UTC+0), so the naive time is unchanged.
        let parsed = parse_photo_time("2026:01:28 20:12:30", London).unwrap();
        assert_eq!(
            parsed,
            Utc.with_ymd_and_hms(2026, 1, 28, 20, 12, 30).unwrap()
        );
        // July: London is on BST (UTC+1), so 20:12 local is 19:12 UTC. This pins
        // down that the timezone is actually applied, not just the naive value.
        let parsed = parse_photo_time("2026:07:28 20:12:30", London).unwrap();
        assert_eq!(
            parsed,
            Utc.with_ymd_and_hms(2026, 7, 28, 19, 12, 30).unwrap()
        );
    }

    #[test]
    fn rejects_ambiguous_photo_time_on_dst_fallback() {
        // London falls back from BST to GMT on 2026-10-25, so 01:30 occurs twice.
        let error = parse_photo_time("2026:10:25 01:30:00", London).unwrap_err();
        assert!(error.contains("ambiguous"));
    }

    #[test]
    fn rejects_nonexistent_photo_time_on_dst_spring_forward() {
        // London springs forward on 2026-03-29, so 01:30 does not exist.
        let error = parse_photo_time("2026:03:29 01:30:00", London).unwrap_err();
        assert!(error.contains("does not exist"));
    }

    #[test]
    fn batch_continues_after_a_file_failure_and_counts_outcomes() {
        let paths = vec![
            Path::new("one.jpg").to_path_buf(),
            Path::new("broken.mp4").to_path_buf(),
            Path::new("two.mov").to_path_buf(),
            Path::new("notes.txt").to_path_buf(),
        ];

        let summary = process_paths(paths, |path, _kind| {
            if path.file_name().and_then(|name| name.to_str()) == Some("broken.mp4") {
                Err("invalid video".to_string())
            } else {
                Ok(())
            }
        });

        assert_eq!(summary.succeeded, 2);
        assert_eq!(summary.skipped, 1);
        assert_eq!(summary.failures.len(), 1);
        assert_eq!(summary.failures[0].path, Path::new("broken.mp4"));
    }

    #[test]
    fn corrupt_video_failure_isolation() {
        let temp = tempfile::tempdir().expect("tempdir");
        let broken = temp.path().join("broken.mp4");
        fs::write(&broken, b"this is not a video").expect("write broken.mp4");
        let valid = temp.path().join("video.mp4");
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/video.mp4"),
            &valid,
        )
        .expect("copy fixture");

        let point = crate::line::Point {
            lat: -33.8688,
            lng: 151.2093,
            altitude: Some(58.2),
            timestamp: Utc.with_ymd_and_hms(2026, 7, 28, 18, 12, 30).unwrap(),
            relative_seconds: 0,
        };

        let paths = vec![broken.clone(), valid.clone()];
        let summary = process_paths(paths, |path, kind| {
            assert_eq!(kind, MediaKind::Video);
            video::extract_creation_time(path, UTC).map_err(|error| error.to_string())?;
            video::write_location(path, &point).map_err(|error| error.to_string())
        });

        assert!(
            summary
                .failures
                .iter()
                .any(|failure| failure.path == broken),
            "broken.mp4 should appear in failures: {:?}",
            summary.failures
        );

        if which::which("exiftool")
            .or_else(|_| which::which("exiftool.exe"))
            .is_err()
        {
            eprintln!("skipping success assert: ExifTool not on PATH");
            return;
        }

        assert_eq!(summary.succeeded, 1);
        assert_eq!(summary.failures.len(), 1);
        assert_eq!(summary.failures[0].path, broken);
    }
}
