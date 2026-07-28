# Video fixtures

Tiny generated black-frame clips used for MP4/MOV geotagging round-trip tests.
They are not real recordings; FFmpeg is only required to regenerate these files, not to build or run the tool.

## Generation

FFmpeg version used: `7.1-essentials_build-www.gyan.dev`

```powershell
ffmpeg -f lavfi -i "color=c=black:s=16x16:d=0.1" -an -c:v libx264 -pix_fmt yuv420p -metadata creation_time="2026-07-28T18:12:30Z" -y tests/fixtures/video.mp4
ffmpeg -f lavfi -i "color=c=black:s=16x16:d=0.1" -an -c:v libx264 -pix_fmt yuv420p -metadata creation_time="2026-07-28T18:12:30Z" -y tests/fixtures/video.mov
```

If your FFmpeg build lacks `libx264`, substitute `-c:v mpeg4`. Metadata/container behavior is under test, not codec behavior.

Expected embedded creation time: `2026-07-28T18:12:30Z` (QuickTime `CreateDate` / `MediaCreateDate` as UTC).
