# Timeline Geotagger

An easy-to-use CLI tool to geotag your photos and videos using Google Maps Timeline data. It parses your exported `Timeline.json` and writes GPS metadata to matching media based on capture or creation time.

## Install

```bash
cargo install --path .
```

Alternatively, build and run locally:

```bash
cargo run --release
```

### Download (prebuilt binaries)

Grab the latest release from `https://github.com/imrlyunoriginal/timeline_geotagger/releases`.

Artifacts:
- `timeline_geotagger-windows-x86_64.exe` (Windows)
- `timeline_geotagger-macos-x86_64` (macOS, Intel)
- `timeline_geotagger-linux-x86_64` (Linux)

**Note:** Prebuilt binaries geotag photos without extra tools. **Video geotagging requires [ExifTool](https://exiftool.org/) on `PATH`** — the binary is not fully self-contained for video.

## Usage

You will be prompted for:
- Path to your `Timeline.json` (from Google Takeout)
- Path to the directory containing your media (photos and/or videos)
- Fallback timezone for media timestamps that do not include an offset (e.g. `Europe/London`)

The tool will locate your position at each file's timestamp and write GPS metadata.

Supported formats:
- Photos: JPG/JPEG/PNG
- Videos: MP4/MOV

## Behavior

- Scanning is **non-recursive** — only files directly in the chosen directory are considered.
- Unsupported files are skipped; per-file failures are summarized after remaining files run.
- Videos receive **one location** at their creation/start timestamp, not a time-varying GPS track.
- Offset-aware video timestamps take precedence; QuickTime epoch timestamps are treated as UTC; the selected timezone is only a fallback for timezone-naive values.
- Files are replaced only after output metadata verifies, but you should still back up media first.

## Dependencies

| Media | Requirement |
|-------|-------------|
| Photos | None beyond this tool (`little_exif`) |
| Videos | **[ExifTool](https://exiftool.org/) must be on `PATH`** |

FFmpeg is **not** required to run the tool (it is only used to regenerate test fixtures).

## Exporting Timeline.json

- Export timeline data by following the instructions at https://support.google.com/maps/answer/6258979.
- Place the exported `Timeline.json` somewhere accessible and select it when prompted.

## Notes

- Photo EXIF writing uses `little_exif`; photos must include `DateTimeOriginal`.
- Video GPS is written as QuickTime `Keys:GPSCoordinates` via system ExifTool.

## License

MIT. See `LICENSE`.
