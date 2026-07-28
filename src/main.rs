pub mod file_system_autocomplete;
pub mod geotag;
pub mod line;
pub mod timeline;
pub mod timezone_autocomplete;

use crate::{
    file_system_autocomplete::FileSystemAutocomplete, timeline::Timeline,
    timezone_autocomplete::TimezoneAutocomplete,
};
use chrono_tz::Tz;
use inquire::{Text, validator::Validation};
use std::{path::Path, str::FromStr};

fn main() {
    println!("----- GOOGLE MAPS GEOTAGGER -----");

    let timeline_path = Text::new("Path to Timeline.json file:")
        .with_autocomplete(FileSystemAutocomplete::files())
        .with_validator(|input: &str| {
            if input.is_empty() {
                Ok(Validation::Valid)
            } else if Path::new(input).exists() && Path::new(input).is_file() {
                Ok(Validation::Valid)
            } else {
                Ok(Validation::Invalid("File does not exist".into()))
            }
        })
        .prompt()
        .expect("Failed to read input");

    let timeline_path = Path::new(&timeline_path);

    println!("Parsing timeline file: {}", timeline_path.display());

    let timeline = match Timeline::from_path(timeline_path) {
        Ok(json) => json,
        Err(e) => {
            eprintln!("Error parsing timeline file: {}", e);
            return;
        }
    };

    let media_path = Text::new("Path to your media directory:")
        .with_autocomplete(FileSystemAutocomplete::directories())
        .with_validator(|input: &str| {
            if input.is_empty() {
                Ok(Validation::Valid)
            } else if Path::new(input).exists() && Path::new(input).is_dir() {
                Ok(Validation::Valid)
            } else {
                Ok(Validation::Invalid("Directory does not exist".into()))
            }
        })
        .prompt()
        .expect("Failed to read input");

    let media_path = Path::new(&media_path);

    println!("Using media directory: {}", media_path.display());

    let media_timezone = Text::new(
        "Fallback timezone for media timestamps that do not include an offset?",
    )
    .with_autocomplete(TimezoneAutocomplete)
    .with_validator(|input: &str| {
        if input.is_empty() {
            Ok(Validation::Valid)
        } else if Tz::from_str(input).is_ok() {
            Ok(Validation::Valid)
        } else {
            Ok(Validation::Invalid("Invalid timezone".into()))
        }
    })
    .prompt()
    .expect("Failed to read input");

    let media_timezone = Tz::from_str(&media_timezone).expect("Failed to parse timezone");

    match geotag::geotag_files(&timeline, media_path, media_timezone) {
        Ok(summary) => {
            println!(
                "Geotagging complete: {} succeeded, {} skipped, {} failed.",
                summary.succeeded,
                summary.skipped,
                summary.failures.len()
            );
            for failure in summary.failures {
                eprintln!("{}: {}", failure.path.display(), failure.message);
            }
        }
        Err(error) => eprintln!("Error geotagging media: {error}"),
    }
}
