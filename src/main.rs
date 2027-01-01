#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::thread;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum GpuVendor {
    #[default]
    Auto,
    Nvidia,
    Amd,
    Intel,
}

impl GpuVendor {
    const ALL: [Self; 4] = [Self::Auto, Self::Nvidia, Self::Amd, Self::Intel];

    fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Nvidia => "NVIDIA",
            Self::Amd => "AMD",
            Self::Intel => "Intel",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub export_dir: Option<String>,
    #[serde(default)]
    pub use_custom_export_dir: bool,
    #[serde(default)]
    pub custom_prefix: String,
    #[serde(default)]
    pub custom_suffix: String,
    #[serde(default)]
    pub use_hardware_acceleration: bool,
    #[serde(default)]
    pub gpu_vendor: GpuVendor,
    #[serde(default)]
    pub audio_labels: BTreeMap<String, String>,
}

#[derive(Clone)]
struct AudioTrack {
    relative_index: usize,
    codec: String,
    enabled: bool,
    volume: f32, // 1.0 = 100%
}


impl AppConfig {
    pub fn default_path() -> PathBuf {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            PathBuf::from(appdata)
                .join("VideoToolPro")
                .join("config.json")
        } else {
            PathBuf::from("config.json")
        }
    }

    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::default());
        }

        let content = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;

        serde_json::from_str(&content)
            .map_err(|e| format!("Invalid JSON in {}: {e}", path.display()))
    }

    pub fn save_to_path(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
            }
        }

        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize config: {e}"))?;

        fs::write(path, json)
            .map_err(|e| format!("Failed to write {}: {e}", path.display()))
    }
}

pub fn ensure_and_open_config(path: &Path, current_config: &AppConfig) -> Result<(), String> {
    if !path.exists() {
        let mut starter = current_config.clone();
        if starter.audio_labels.is_empty() {
            starter
                .audio_labels
                .insert("track_1".to_string(), "Combined Audio Track".to_string());
            starter
                .audio_labels
                .insert("track_2".to_string(), "Microphone".to_string());
        }
        starter.save_to_path(path)?;
    }

    Command::new("explorer.exe")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open {}: {e}", path.display()))
}

pub fn format_audio_track_label(
    audio_labels: &BTreeMap<String, String>,
    track_index: usize,
    codec: &str,
) -> String {
    let key = format!("track_{track_index}");
    if let Some(custom) = audio_labels.get(&key) {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    let codec_display = if codec.trim().is_empty() {
        "unknown"
    } else {
        codec.trim()
    };
    format!("Track{track_index} ({codec_display})")
}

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

fn open_in_default_viewer(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("File not found: {}", path.display()));
    }
    let path_str = path.to_string_lossy().into_owned();
    Command::new("cmd")
        .creation_flags(CREATE_NO_WINDOW)
        .args(["/C", "start", "", &path_str])
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open {}: {e}", path.display()))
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

fn push_video_encoder_args(cmd: &mut Command, encoder: &str, crf: u8, vf_filters: &[String]) {
    if !vf_filters.is_empty() {
        cmd.args(["-vf", &vf_filters.join(",")]);
    }

    match encoder {
        "h264_nvenc" => {
            let cq = crf.clamp(18, 36);
            cmd.args([
                "-c:v",
                "h264_nvenc",
                "-rc",
                "vbr",
                "-cq",
                &cq.to_string(),
                "-b:v",
                "0",
                "-preset",
                "p4",
            ]);
        }
        "h264_amf" => {
            let qp = crf.clamp(18, 36).to_string();
            cmd.args([
                "-c:v",
                "h264_amf",
                "-rc",
                "cqp",
                "-qp_i",
                &qp,
                "-qp_p",
                &qp,
                "-qp_b",
                &qp,
            ]);
        }
        "h264_qsv" => {
            let gq = crf.clamp(18, 36);
            cmd.args([
                "-c:v",
                "h264_qsv",
                "-global_quality",
                &gq.to_string(),
                "-preset",
                "medium",
            ]);
        }
        _ => {
            cmd.args(["-c:v", "libx264", "-crf", &crf.to_string(), "-preset", "fast"]);
        }
    }
}

struct AppState {
    input_path: Option<PathBuf>,
    audio_tracks: Vec<AudioTrack>,
    start_time: String,
    end_time: String,
    output_filename: String,
    custom_prefix: String,
    custom_suffix: String,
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
    config: AppConfig,
    config_path: PathBuf,
}

impl Default for AppState {
    fn default() -> Self {
        let config_path = AppConfig::default_path();
        let config = AppConfig::load_from_path(&config_path).unwrap_or_default();
        let custom_prefix = config.custom_prefix.clone();
        let custom_suffix = config.custom_suffix.clone();

        let mut state = Self {
            input_path: None,
            audio_tracks: Vec::new(),
            start_time: String::new(),
            end_time: String::new(),
            output_filename: String::new(),
            custom_prefix,
            custom_suffix,
            close_on_complete: true,
            compress: false,
            convert_to_mp4: true,
            resolution: ResolutionPreset::Source,
            fps: FpsPreset::Source,
            crf: 23,
            status: "Ready.".to_string(),
            busy: false,
            rx: None,
            last_auto_height: None,
            config,
            config_path,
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

    fn resolve_export_dir(&self, input: &Path) -> PathBuf {
        if self.config.use_custom_export_dir {
            if let Some(dir_str) = self.config.export_dir.as_deref() {
                let trimmed = dir_str.trim();
                if !trimmed.is_empty() {
                    let candidate = PathBuf::from(trimmed);
                    if candidate.exists() {
                        return candidate;
                    }
                }
            }
        }
        input
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    }


    fn run_ffmpeg(&mut self) {
        
        let Some(input) = self.input_path.clone() else {
            return;
        };  
        let dir = self.resolve_export_dir(&input);
        let source_stem = input
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("output");
        let ext = if self.convert_to_mp4 {
            "mp4"
        } else {
            input.extension().and_then(|e| e.to_str()).unwrap_or("mp4")
        };

        let trimmed_name = self.output_filename.trim();
        let (base_stem, explicit_ext) = if trimmed_name.is_empty() {
            (source_stem.to_string(), None)
        } else if self.convert_to_mp4 {
            let custom_stem = Path::new(trimmed_name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(trimmed_name);
            (custom_stem.to_string(), None)
        } else if let Some(dot_pos) = trimmed_name.rfind('.') {
            (
                trimmed_name[..dot_pos].to_string(),
                Some(trimmed_name[dot_pos + 1..].to_string()),
            )
        } else {
            (trimmed_name.to_string(), None)
        };

        let final_ext = explicit_ext.unwrap_or_else(|| ext.to_string());
        let out_name = format!(
            "{}{base_stem}{}.{}",
            self.custom_prefix.trim(),
            self.custom_suffix.trim(),
            final_ext
        );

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
        let tracks: Vec<AudioTrack> = self.audio_tracks.clone();
        let use_hw = self.config.use_hardware_acceleration;
        let gpu_vendor = self.config.gpu_vendor;

        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.busy = true;
        self.status = "Processing...".to_string();

        thread::spawn(move || {
            let ffmpeg_bin = tool_path("ffmpeg.exe");
            let reencode_video =
                compress || resolution != ResolutionPreset::Source || fps != FpsPreset::Source;

            let mut vf_filters: Vec<String> = Vec::new();
            if let Some(scale) = resolution.scale_filter() {
                vf_filters.push(scale.to_string());
            }
            if let Some(fps_val) = fps.value() {
                vf_filters.push(format!("fps={fps_val}"));
            }

            let enabled_audio: Vec<AudioTrack> = tracks.into_iter().filter(|t| t.enabled).collect();


            let candidate_encoders: Vec<&'static str> = if use_hw {
                match gpu_vendor {
                    GpuVendor::Auto => vec!["h264_nvenc", "h264_amf", "h264_qsv", "libx264"],
                    GpuVendor::Nvidia => vec!["h264_nvenc", "libx264"],
                    GpuVendor::Amd => vec!["h264_amf", "libx264"],
                    GpuVendor::Intel => vec!["h264_qsv", "libx264"],
                }
            } else if reencode_video {
                vec!["libx264"]
            } else {
                vec![]
            };

            let run_attempt = |encoder: Option<&str>| -> Result<(), String> {
                let mut cmd = Command::new(&ffmpeg_bin);
                cmd.creation_flags(CREATE_NO_WINDOW).arg("-y");

                if !start.is_empty() {
                    cmd.args(["-ss", &start]);
                }
                if !end.is_empty() {
                    cmd.args(["-to", &end]);
                }

                cmd.arg("-i").arg(&input);
                cmd.args(["-map", "0:v:0"]);

                if enabled_audio.is_empty() {
                    cmd.arg("-an");
                    if let Some(enc) = encoder {
                        push_video_encoder_args(&mut cmd, enc, crf, &vf_filters);
                    } else if !convert_to_mp4 {
                        cmd.args(["-c:v", "copy"]);
                    }
                } else if enabled_audio.len() == 1 {
                    let track = &enabled_audio[0];
                    cmd.args(["-map", &format!("0:a:{}", track.relative_index)]);
                    let needs_vol = (track.volume - 1.0).abs() > 0.005;

                    if let Some(enc) = encoder {
                        push_video_encoder_args(&mut cmd, enc, crf, &vf_filters);
                        if needs_vol {
                            cmd.args(["-af", &format!("volume={:.3}", track.volume)]);
                        }
                        cmd.args(["-c:a", "aac", "-b:a", "192k"]);
                    } else if convert_to_mp4 {
                        if needs_vol {
                            cmd.args(["-af", &format!("volume={:.3}", track.volume)]);
                        }
                        cmd.args(["-c:a", "aac", "-b:a", "192k"]);
                    } else if needs_vol {
                        cmd.args([
                            "-c:v",
                            "copy",
                            "-af",
                            &format!("volume={:.3}", track.volume),
                            "-c:a",
                            "aac",
                            "-b:a",
                            "192k",
                        ]);
                    } else {
                        cmd.args(["-c:v", "copy", "-c:a", "copy"]);
                    }
                } else {
                    let mut parts: Vec<String> = Vec::with_capacity(enabled_audio.len() + 1);
                    let mut mix_inputs = String::new();
                    for (i, track) in enabled_audio.iter().enumerate() {
                        let pin = format!("a{i}");
                        parts.push(format!(
                            "[0:a:{}]volume={:.3}[{pin}]",
                            track.relative_index, track.volume
                        ));
                        mix_inputs.push_str(&format!("[{pin}]"));
                    }
                    parts.push(format!(
                        "{mix_inputs}amix=inputs={}:duration=first:normalize=0,alimiter=limit=0.95[aout]",
                        enabled_audio.len()
                    ));
                    let filter = parts.join(";");

                    cmd.args(["-filter_complex", &filter, "-map", "[aout]"]);
                    if let Some(enc) = encoder {
                        push_video_encoder_args(&mut cmd, enc, crf, &vf_filters);
                    } else if !convert_to_mp4 {
                        cmd.args(["-c:v", "copy"]);
                    }
                    cmd.args(["-c:a", "aac", "-b:a", "192k"]);
                }


                let out = cmd
                    .arg(&output_path)
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .output()
                    .map_err(|e| format!("Could not start ffmpeg: {e}"))?;

                if out.status.success() {
                    Ok(())
                } else {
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
            };

            let msg = if candidate_encoders.is_empty() {
                run_attempt(None).map(|()| format!("Saved {out_name}"))
            } else {
                let mut last_err = String::new();
                let mut result = Err(String::new());
                for (idx, enc) in candidate_encoders.iter().enumerate() {
                    match run_attempt(Some(enc)) {
                        Ok(()) => {
                            let suffix = if idx > 0 && *enc == "libx264" {
                                " (CPU fallback)"
                            } else {
                                ""
                            };
                            result = Ok(format!("Saved {out_name}{suffix}"));
                            break;
                        }
                        Err(err) => {
                            last_err = err;
                        }
                    }
                }
                if result.is_err() {
                    result = Err(last_err);
                }
                result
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
            let _lang = s.tags.as_ref().and_then(|t| t.language.as_ref());
            let _title = s.tags.as_ref().and_then(|t| t.title.as_ref());
            AudioTrack {
                relative_index: i,
                codec,
                enabled: true,
                volume: 1.0,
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
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(label).truncate());
                    });
                });


                ui.add_space(4.0);
                let has_file = self.input_path.is_some();
                if ui
                    .add_enabled(has_file && !self.busy, egui::Button::new("Play Video"))
                    .clicked()
                {
                    if let Some(path) = self.input_path.as_deref() {
                        if let Err(err) = open_in_default_viewer(path) {
                            self.status = err;
                        }
                    }
                }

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
                        let track_number = track.relative_index + 1;
                        let label = format_audio_track_label(
                            &self.config.audio_labels,
                            track_number,
                            &track.codec,
                        );
                        ui.checkbox(&mut track.enabled, label);
                        ui.add_enabled_ui(track.enabled, |ui| {
                            ui.horizontal(|ui| {
                                ui.add_space(18.0);
                                ui.label("Vol:");
                                let mut pct = (track.volume * 100.0).round();
                                if ui
                                    .add(egui::Slider::new(&mut pct, 0.0..=200.0).suffix("%"))
                                    .changed()
                                {
                                    track.volume = pct / 100.0;
                                }
                            });
                        });
                    }
                }

                ui.add_space(6.0);
                ui.collapsing("Advanced Audio Settings", |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Edit Audio Track Labels").clicked() {
                            match ensure_and_open_config(&self.config_path, &self.config) {
                                Ok(()) => {
                                    self.status = format!("Opened {}", self.config_path.display());
                                }
                                Err(err) => {
                                    self.status = err;
                                }
                            }
                        }

                        if ui.button("Update Custom Track Labels").clicked() {
                            match AppConfig::load_from_path(&self.config_path) {
                                Ok(loaded) => {
                                    self.config = loaded;
                                    self.custom_prefix = self.config.custom_prefix.clone();
                                    self.custom_suffix = self.config.custom_suffix.clone();
                                    self.status =
                                        "Updated audio track labels from config.json".to_string();
                                }
                                Err(err) => {
                                    self.status = err;
                                }
                            }
                        }
                    });
                });

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label("New filename (optional):");
                    ui.add(egui::TextEdit::singleline(&mut self.output_filename));
                });

                ui.add_space(6.0);
                ui.collapsing("Export Settings", |ui| {
                    ui.checkbox(&mut self.convert_to_mp4, "Convert to .mp4");
                    if ui
                        .checkbox(
                            &mut self.config.use_custom_export_dir,
                            "Use Custom Export Folder",
                        )
                        .changed()
                    {
                        if let Err(err) = self.config.save_to_path(&self.config_path) {
                            self.status = err;
                        }
                    }

                    if self.config.use_custom_export_dir {
                        ui.horizontal(|ui| {
                            if ui.button("Set Export Folder").clicked() {
                                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                    self.config.export_dir = Some(folder.to_string_lossy().into_owned());
                                    match self.config.save_to_path(&self.config_path) {
                                        Ok(()) => {
                                            self.status = format!("Export folder: {}", folder.display());
                                        }
                                        Err(err) => {
                                            self.status = err;
                                        }
                                    }
                                }
                            }
                            if let Some(dir) = self.config.export_dir.as_deref() {
                                ui.add(egui::Label::new(dir).truncate());
                            }
                        });
                    }

                    let mut prefix_changed = false;
                    ui.horizontal(|ui| {
                        ui.label("Set Custom Prefix (optional):");
                        let res = ui.add(egui::TextEdit::singleline(&mut self.custom_prefix));
                        if res.changed() || res.lost_focus() {
                            prefix_changed = true;
                        }
                    });

                    let mut suffix_changed = false;
                    ui.horizontal(|ui| {
                        ui.label("Set Custom Suffix (optional):");
                        let res = ui.add(egui::TextEdit::singleline(&mut self.custom_suffix));
                        if res.changed() || res.lost_focus() {
                            suffix_changed = true;
                        }
                    });

                    if prefix_changed || suffix_changed {
                        self.config.custom_prefix = self.custom_prefix.trim().to_string();
                        self.config.custom_suffix = self.custom_suffix.trim().to_string();
                        if let Err(err) = self.config.save_to_path(&self.config_path) {
                            self.status = err;
                        }
                    }

                    let mut hw_changed = false;
                    if ui
                        .checkbox(
                            &mut self.config.use_hardware_acceleration,
                            "Use Hardware Acceleration",
                        )
                        .changed()
                    {
                        hw_changed = true;
                    }

                    if self.config.use_hardware_acceleration {
                        ui.horizontal(|ui| {
                            ui.label("GPU:");
                            egui::ComboBox::from_id_salt("gpu_vendor_preset")
                                .selected_text(self.config.gpu_vendor.label())
                                .show_ui(ui, |ui| {
                                    for vendor in GpuVendor::ALL {
                                        if ui
                                            .selectable_value(
                                                &mut self.config.gpu_vendor,
                                                vendor,
                                                vendor.label(),
                                            )
                                            .changed()
                                        {
                                            hw_changed = true;
                                        }
                                    }
                                });
                        });
                    }

                    if hw_changed {
                        if let Err(err) = self.config.save_to_path(&self.config_path) {
                            self.status = err;
                        }
                    }
                });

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
