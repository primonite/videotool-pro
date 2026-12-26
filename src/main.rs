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

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResolutionPreset {
    Source,
    P480,
    P720,
    P1080,
}

impl ResolutionPreset {
    const ALL: [Self; 4] = [Self::Source, Self::P480, Self::P720, Self::P1080];
    fn label(self) -> &'static str {
        match self {
            Self::Source => "Source",
            Self::P480 => "480p",
            Self::P720 => "720p",
            Self::P1080 => "1080p",
        }
    }
    fn scale_filter(self) -> Option<&'static str> {
        match self {
            Self::Source => None,
            Self::P480 => Some("scale=-2:480"),
            Self::P720 => Some("scale=-2:720"),
            Self::P1080 => Some("scale=-2:1080"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FpsPreset {
    Source,
    Fps15,
    Fps24,
    Fps30,
    Fps60,
    Fps120,
}

impl FpsPreset {
    const ALL: [Self; 6] = [
        Self::Source,
        Self::Fps15,
        Self::Fps24,
        Self::Fps30,
        Self::Fps60,
        Self::Fps120,
    ];
    fn label(self) -> &'static str {
        match self {
            Self::Source => "Source",
            Self::Fps15 => "15 fps",
            Self::Fps24 => "24 fps",
            Self::Fps30 => "30 fps",
            Self::Fps60 => "60 fps",
            Self::Fps120 => "120 fps",
        }
    }
    fn value(self) -> Option<&'static str> {
        match self {
            Self::Source => None,
            Self::Fps15 => Some("15"),
            Self::Fps24 => Some("24"),
            Self::Fps30 => Some("30"),
            Self::Fps60 => Some("60"),
            Self::Fps120 => Some("120"),
        }
    }
}

struct AppState {
    input_path: Option<PathBuf>,
    audio_tracks: Vec<AudioTrack>,
    start_time: String,
    end_time: String,
    output_filename: String,
    close_on_complete: bool,
    compress: bool,
    convert_to_mp4: bool,
    resolution: ResolutionPreset,
    fps: FpsPreset,
    crf: u8,
    status: String,
    busy: bool,
    rx: Option<Receiver<Result<String, String>>>,
    last_auto_height: Option<f32>,
}


impl Default for AppState {
    fn default() -> Self {
        let mut state = Self {
            input_path: None,
            audio_tracks: Vec::new(),
            start_time: String::new(),
            end_time: String::new(),
            output_filename: String::new(),
            close_on_complete: true,
            compress: false,
            convert_to_mp4: true,
            crf: 23,
            status: "Ready.".to_string(),
            busy: false,
            rx: None,
            last_auto_height: None,
            resolution: ResolutionPreset::Source,
            fps: FpsPreset::Source,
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
        let ext = if self.convert_to_mp4 {
            "mp4"
        } else {
            input.extension().and_then(|e| e.to_str()).unwrap_or("mp4")
        };

        let out_name = if self.output_filename.trim().is_empty() {
            format!("{stem}_pro.{ext}")
        } else {
            let trimmed = self.output_filename.trim();
            if self.convert_to_mp4 {
                let custom_stem = Path::new(trimmed)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(trimmed);
                format!("{custom_stem}.mp4")
            } else if trimmed.contains('.') {
                trimmed.to_string()
            } else {
                format!("{trimmed}.{ext}")
            }
        };

        let output_path = dir.join(&out_name);
        if output_path == input {
            self.status = "Output path matches input file; choose a different filename.".to_string();
            return;
        }

        let start = self.start_time.trim().to_string();
        let end = self.end_time.trim().to_string();
        let compress = self.compress;
        let convert_to_mp4 = self.convert_to_mp4;
        let resolution = self.resolution;
        let fps = self.fps;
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

            if !start.is_empty() {
                cmd.args(["-ss", &start]);
            }
            if !end.is_empty() {
                cmd.args(["-to", &end]);
            }

            cmd.arg("-i").arg(&input);
            cmd.args(["-map", "0:v:0"]);

            let reencode_video =
                compress || resolution != ResolutionPreset::Source || fps != FpsPreset::Source;

            let mut vf_filters: Vec<String> = Vec::new();
            if let Some(scale) = resolution.scale_filter() {
                vf_filters.push(scale.to_string());
            }
            if let Some(fps_val) = fps.value() {
                vf_filters.push(format!("fps={fps_val}"));
            }

            let enabled_audio: Vec<usize> = tracks
                .into_iter()
                .filter(|t| t.enabled)
                .map(|t| t.relative_index)
                .collect();

            if enabled_audio.is_empty() {
                cmd.arg("-an");
                if !vf_filters.is_empty() {
                    cmd.args(["-vf", &vf_filters.join(",")]);
                }
                if reencode_video {
                    cmd.args(["-c:v", "libx264", "-crf", &crf.to_string(), "-preset", "fast"]);
                } else if !convert_to_mp4 {
                    cmd.args(["-c:v", "copy"]);
                }
            } else if enabled_audio.len() == 1 {
                cmd.args(["-map", &format!("0:a:{}", enabled_audio[0])]);
                if !vf_filters.is_empty() {
                    cmd.args(["-vf", &vf_filters.join(",")]);
                }
                if reencode_video {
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
                } else if convert_to_mp4 {
                    cmd.args(["-c:a", "aac", "-b:a", "192k"]);
                } else {
                    cmd.args(["-c:v", "copy", "-c:a", "copy"]);
                }
            } else {
                let inputs: String = enabled_audio
                    .iter()
                    .map(|idx| format!("[0:a:{idx}]"))
                    .collect();
                let filter = format!(
                    "{inputs}amix=inputs={}:duration=first[aout]",
                    enabled_audio.len()
                );

                cmd.args(["-filter_complex", &filter, "-map", "[aout]"]);
                if !vf_filters.is_empty() {
                    cmd.args(["-vf", &vf_filters.join(",")]);
                }
                if reencode_video {
                    cmd.args(["-c:v", "libx264", "-crf", &crf.to_string(), "-preset", "fast"]);
                } else if !convert_to_mp4 {
                    cmd.args(["-c:v", "copy"]);
                }
                cmd.args(["-c:a", "aac", "-b:a", "192k"]);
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
                self.rx = None;
                match result {
                    Ok(msg) => {
                        self.status = msg;
                        if self.close_on_complete {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            return;
                        }
                    }
                    Err(err) => self.status = err,
                }
            } else if self.busy {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }


        egui::CentralPanel::default().show(ctx, |ui| {
            let content = ui.vertical(|ui| {
                ui.heading(APP_TITLE);
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!self.busy, egui::Button::new("Open Video..."))
                        .clicked()
                    {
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
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Start:");
                    ui.add(egui::TextEdit::singleline(&mut self.start_time).desired_width(100.0));
                    ui.add_space(12.0);
                    ui.label("End:");
                    ui.add(egui::TextEdit::singleline(&mut self.end_time).desired_width(100.0));
                });

                ui.add_space(8.0);
                ui.checkbox(&mut self.compress, "Compress video");
                let prev_crf = self.crf;
                ui.horizontal(|ui| {
                    ui.label("CRF:");
                    if ui.add(egui::Slider::new(&mut self.crf, 18..=32)).changed()
                        && self.crf != prev_crf
                    {
                        self.compress = true;
                    }
                });

                ui.add_space(4.0);
                ui.collapsing("Resolution & FPS", |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Resolution:");
                        egui::ComboBox::from_id_salt("resolution_preset")
                            .selected_text(self.resolution.label())
                            .show_ui(ui, |ui| {
                                for preset in ResolutionPreset::ALL {
                                    ui.selectable_value(&mut self.resolution, preset, preset.label());
                                }
                            });
                    });
                    ui.horizontal(|ui| {
                        ui.label("Frame rate:");
                        egui::ComboBox::from_id_salt("fps_preset")
                            .selected_text(self.fps.label())
                            .show_ui(ui, |ui| {
                                for preset in FpsPreset::ALL {
                                    ui.selectable_value(&mut self.fps, preset, preset.label());
                                }
                            });
                    });
                });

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

                ui.add_space(8.0);
                ui.checkbox(&mut self.convert_to_mp4, "Convert to MP4");

                ui.add_space(8.0);
                ui.checkbox(&mut self.close_on_complete, "Close program when completed");

                ui.add_space(12.0);
                let button_text = if self.busy {
                    "Processing..."
                } else {
                    "Process Video"
                };

                let enabled = self.input_path.is_some() && !self.busy;
                let fill_color = if enabled {
                    egui::Color32::from_rgb(37, 99, 235)
                } else {
                    egui::Color32::from_rgb(75, 85, 99)
                };

                let desired_size = egui::vec2(ui.available_width(), 38.0);
                let (rect, response) = ui.allocate_exact_size(
                    desired_size,
                    if enabled {
                        egui::Sense::click()
                    } else {
                        egui::Sense::hover()
                    },
                );

                if ui.is_rect_visible(rect) {
                    let bg = if enabled && response.hovered() {
                        egui::Color32::from_rgb(29, 78, 216)
                    } else {
                        fill_color
                    };
                    ui.painter()
                        .rect_filled(rect, egui::Rounding::same(6.0), bg);

                    let galley = ui.painter().layout_no_wrap(
                        button_text.to_string(),
                        egui::FontId::proportional(15.0),
                        egui::Color32::WHITE,
                    );
                    let text_pos = egui::pos2(
                        rect.center().x - galley.size().x * 0.5,
                        rect.center().y - galley.size().y * 0.5,
                    );
                    ui.painter().galley(text_pos, galley, egui::Color32::WHITE);
                }

                if enabled && response.clicked() {
                    self.run_ffmpeg();
                }

                ui.add_space(8.0);
                ui.label(&self.status);
            });

            let desired_height = (content.response.rect.height() + 24.0).ceil();
            let current_width = ctx.input(|i| {
                i.viewport()
                    .inner_rect
                    .map(|r| r.width())
                    .unwrap_or(460.0)
            });

            let should_resize = self
                .last_auto_height
                .map(|prev| (prev - desired_height).abs() > 2.0)
                .unwrap_or(true);

            if should_resize && !ctx.input(|i| i.pointer.any_down()) {
                self.last_auto_height = Some(desired_height);
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                    current_width,
                    desired_height,
                )));
            }
        });
    }
}

fn load_icon() -> egui::IconData {
    let bytes = include_bytes!("../assets/icon.ico");
    let img = image::load_from_memory(bytes)
        .expect("failed to decode assets/icon.ico")
        .into_rgba8();
    let (width, height) = img.dimensions();
    egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([460.0, 460.0])
            .with_icon(load_icon()),
        ..Default::default()
    };
    eframe::run_native(
        APP_TITLE,
        options,
        Box::new(|_cc| Ok(Box::<AppState>::default())),
    )
}
