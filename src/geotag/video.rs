use chrono::{DateTime, LocalResult, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use std::{error::Error, fmt, path::Path};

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

fn parse_timestamp(
    kind: TimestampKind,
    value: &str,
    fallback_timezone: Tz,
) -> Result<DateTime<Utc>, VideoError> {
    match kind {
        TimestampKind::OffsetAware => DateTime::parse_from_str(value, "%Y:%m:%d %H:%M:%S%:z")
            .map(|value| value.to_utc())
            .map_err(|error| VideoError(format!("Invalid offset-aware video timestamp: {error}"))),
        TimestampKind::Utc => NaiveDateTime::parse_from_str(value, "%Y:%m:%d %H:%M:%S")
            .map(|value| value.and_utc())
            .map_err(|error| VideoError(format!("Invalid UTC video timestamp: {error}"))),
        TimestampKind::Local => {
            let naive = NaiveDateTime::parse_from_str(value, "%Y:%m:%d %H:%M:%S")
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
}
