# VideoTool Pro

An FFmpeg wrapper built using Rust (`eframe`/`egui`) for fast video trimming / compression, audio track mixing / muting, and converting all video filetypes to `.mp4`.

<img width="462" height="766" alt="VTP_Window" src="https://github.com/user-attachments/assets/90f05ca5-4f0e-48ed-8348-61edae50bfe2" />

## Features

- **Quick Trimming:** Set optional start and end timestamps (typed as "90" or "1:30").
- **Audio Track Management:** Toggle individual audio tracks and customize track labels.
- **Export Settings:**
  - Convert to `.mp4` (stream copy when re-encoding isn't needed).
  - Save a(n optional) custom export folder, filename prefix, and a filename suffix.
  - Optional **Hardware Acceleration** (`NVIDIA`, `AMD`, `Intel`) with automatic CPU fallback.
- **Resolution, FPS, and Compression:** Set resolution to a few presets such as 480p, 720p, 1080p. Change FPS with common values like 24, 30, and 60 FPS, and compress with CRF compression using the slider.

## Download & Installation

1. Go to the [Releases](../../releases) page and download `VideoToolPro-Setup-1.0.0.exe`.
2. Run the installer and follow the setup prompts.
   - *Note:* If Windows SmartScreen appears on first launch, select **More info → Run anyway**.

`ffmpeg.exe` and `ffprobe.exe` (via [Tyrrrz/FFmpegBin](https://github.com/Tyrrrz/FFmpegBin)) are included by the installer.

## Configuration

Settings and custom audio track labels are stored at `%APPDATA%\VideoToolPro\config.json`. You can open and edit them from **Advanced Audio Settings → Edit Audio Track Labels**, then click **Update Custom Track Labels** to reload.
