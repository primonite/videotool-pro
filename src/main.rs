#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use serde::Deserialize;
use std::env;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::thread;

const CREATE_NO_WINDOW: u32 = 0x08000000;
const APP_TITLE: &str = "VideoTool Pro";

#[derive(Deserialize)]
struct FfprobeOutput {
    streams: Vec<FfprobeStream>,
}

#[derive(Deserialize)]
struct FfprobeStream {
    codec_name: Option<String>,
    tags: Option<FfprobeTags>,
}

#[derive(Deserialize)]
struct FfprobeTags {
    language: Option<String>,
    title: Option<String>,
}

#[derive(Clone)]
struct AudioTrack {
    relative_index: usize,
    label: String,
    enabled: bool,
}

fn tool_path(binary_name: &str) -> PathBuf {
    if let Ok(exe_path) = env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            let local = exe_dir.join(binary_name);
            if local.exists() {
                return local;
            }
        }
    }
    PathBuf::from(binary_name)
}

struct AppState {
    input_path: Option<PathBuf>,
    audio_tracks: Vec<AudioTrack>,
    start_time: String,
    end_time: String,
    output_filename: String,
    compress: bool,
    crf: u8,
    status: String,
    busy: bool,
    rx: Option<Receiver<Result<String, String>>>,
}

impl Default for AppState {
    fn default() -> Self {
        let mut state = Self {
            input_path: None,
            audio_tracks: Vec::new(),
            start_time: String::new(),
            end_time: String::new(),
            output_filename: String::new(),
            compress: false,
            crf: 23,
            status: "Ready.".to_string(),
            busy: false,
            rx: None,
        };

        if let Some(arg) = env::args().nth(1) {
            let path = PathBuf::from(arg);
            if path.exists() {
                state.load_file(path);
            }
        }

        state
    }
}

impl AppState {
    fn load_file(&mut self, path: PathBuf) {
        self.input_path = Some(path.clone());
        self.audio_tracks.clear();
        self.output_filename.clear();

        match probe_audio_tracks(&path) {
            Ok(tracks) => {
                self.status = format!("Loaded {} audio track(s).", tracks.len());
                self.audio_tracks = tracks;
            }
            Err(err) => self.status = format!("ffprobe error: {err}"),
        }
    }

    fn run_ffmpeg(&mut self) {
        let Some(input) = self.input_path.clone() else {
            return;
        };

        let dir = input.parent().unwrap_or_else(|| Path::new("."));
        let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("output");
        let ext = input.extension().and_then(|e| e.to_str()).unwrap_or("mp4");

        let out_name = if self.output_filename.trim().is_empty() {
            format!("{stem}_pro.{ext}")
        } else {
            let trimmed = self.output_filename.trim();
            if trimmed.contains('.') {
                trimmed.to_string()
            } else {
                format!("{trimmed}.{ext}")
            }
        };

        let output_path = dir.join(&out_name);
        let start = self.start_time.trim().to_string();
        let end = self.end_time.trim().to_string();
        let compress = self.compress;
        let crf = self.crf;
        let tracks = self.audio_tracks.clone();

        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.busy = true;
        self.status = "Processing...".to_string();

        thread::spawn(move || {
            let ffmpeg_bin = tool_path("ffmpeg.exe");
            let mut cmd = Command::new(ffmpeg_bin);
            cmd.creation_flags(CREATE_NO_WINDOW).arg("-y");

            if !compress && !start.is_empty() {
                cmd.args(["-ss", &start]);
            }
            cmd.arg("-i").arg(&input);
            if compress && !start.is_empty() {
                cmd.args(["-ss", &start]);
            }
            if !end.is_empty() {
                cmd.args(["-to", &end]);
            }

            cmd.args(["-map", "0:v:0"]);
            for track in tracks.into_iter().filter(|t| t.enabled) {
                cmd.args(["-map", &format!("0:a:{}", track.relative_index)]);
            }

            if compress {
                cmd.args([
                    "-c:v",
                    "libx264",
                    "-crf",
                    &crf.to_string(),
                    "-preset",
                    "fast",
                    "-c:a",
                    "aac",
                    "-b:a",
                    "192k",
                ]);
            } else {
                cmd.args(["-c", "copy"]);
            }

            let res = cmd
                .arg(&output_path)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .output();

            let msg = match res {
                Ok(out) if out.status.success() => Ok(format!("Saved {out_name}")),
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let tail: String = stderr
                        .lines()
                        .rev()
                        .take(2)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect::<Vec<_>>()
                        .join(" | ");
                    Err(format!("FFmpeg failed: {tail}"))
                }
                Err(e) => Err(format!("Could not start ffmpeg: {e}")),
            };
            let _ = tx.send(msg);
        });
    }
}

fn probe_audio_tracks(path: &Path) -> Result<Vec<AudioTrack>, String> {
    let ffprobe_bin = tool_path("ffprobe.exe");
    let out = Command::new(ffprobe_bin)
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_streams",
            "-select_streams",
            "a",
        ])
        .arg(path)
        .output()
        .map_err(|e| e.to_string())?;

    if !out.status.success() {
        return Err("ffprobe exited with an error".to_string());
    }

    let parsed: FfprobeOutput =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("JSON parse error: {e}"))?;

    Ok(parsed
        .streams
        .into_iter()
        .enumerate()
        .map(|(i, s)| {
            let codec = s.codec_name.unwrap_or_else(|| "unknown".into());
            let lang = s
                .tags
                .as_ref()
                .and_then(|t| t.language.clone())
                .unwrap_or_else(|| "und".into());
            let title = s.tags.as_ref().and_then(|t| t.title.clone());
            let label = match title {
                Some(t) if !t.is_empty() => format!("Track {} - {t} ({lang}, {codec})", i + 1),
                _ => format!("Track {} - {lang} ({codec})", i + 1),
            };
            AudioTrack {
                relative_index: i,
                label,
                enabled: true,
            }
        })
        .collect())
}

impl eframe::App for AppState {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(rx) = &self.rx {
            if let Ok(result) = rx.try_recv() {
                self.busy = false;
                self.status = result.unwrap_or_else(|e| e);
                self.rx = None;
            }
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading(APP_TITLE);
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                if ui.add_enabled(!self.busy, egui::Button::new("Open Video...")).clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Video", &["mp4", "mkv", "webm", "mov", "avi"])
                        .pick_file()
                    {
                        self.load_file(path);
                    }
                }
                let label = self
                    .input_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .unwrap_or("No file selected");
                ui.label(label);
            });

            ui.separator();

            ui.label("Trim (optional, e.g. 00:01:30 or 90)");
            ui.horizontal(|ui| {
                ui.label("Start:");
                ui.add(egui::TextEdit::singleline(&mut self.start_time).desired_width(100.0));
                ui.add_space(12.0);
                ui.label("End:");
                ui.add(egui::TextEdit::singleline(&mut self.end_time).desired_width(100.0));
            });

            ui.add_space(8.0);
            ui.checkbox(&mut self.compress, "Compress video (H.264 / AAC)");
            if self.compress {
                ui.horizontal(|ui| {
                    ui.label("CRF:");
                    ui.add(egui::Slider::new(&mut self.crf, 18..=32));
                });
            }

            ui.add_space(8.0);
            ui.label("Audio Tracks:");
            if self.audio_tracks.is_empty() {
                ui.weak("None loaded.");
            } else {
                for track in &mut self.audio_tracks {
                    ui.checkbox(&mut track.enabled, &track.label);
                }
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("New filename (optional):");
                ui.add(egui::TextEdit::singleline(&mut self.output_filename).hint_text("*_pro"));
            });

            ui.add_space(12.0);
            let button_text = if self.busy { "Processing..." } else { "Process Video" };
            if ui
                .add_enabled(self.input_path.is_some() && !self.busy, egui::Button::new(button_text))
                .clicked()
            {
                self.run_ffmpeg();
            }

            ui.add_space(8.0);
            ui.label(&self.status);
        });
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([460.0, 360.0]),
        ..Default::default()
    };
    eframe::run_native(
        APP_TITLE,
        options,
        Box::new(|_cc| Ok(Box::<AppState>::default())),
    )
}
