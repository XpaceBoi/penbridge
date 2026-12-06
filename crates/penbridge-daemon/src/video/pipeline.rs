//! GStreamer low-latency screen capture and hardware/software H.264 encoder pipeline.

use std::process::{Child, Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncoderKind {
    Va,
    Vaapi,
    Nvenc,
    X264,
    OpenH264,
    FfmpegX264,
}

impl EncoderKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Va => "vah264enc",
            Self::Vaapi => "vaapih264enc",
            Self::Nvenc => "nvh264enc",
            Self::X264 => "x264enc",
            Self::OpenH264 => "openh264enc",
            Self::FfmpegX264 => "ffmpeg-libx264",
        }
    }

    pub fn raw_format(self) -> &'static str {
        match self {
            Self::OpenH264 | Self::FfmpegX264 => "I420",
            Self::Va | Self::Vaapi | Self::Nvenc | Self::X264 => "NV12",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PipelineConfig {
    pub bitrate_kbps: u32,
    pub fps: u32,
    pub pipewire_fd: Option<i32>,
    pub pipewire_node_id: Option<u32>,
    pub use_ximagesrc: bool,
    pub demo_width: u32,
    pub demo_height: u32,
    pub preferred_encoder: Option<EncoderKind>,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            bitrate_kbps: 12_000,
            fps: 60,
            pipewire_fd: None,
            pipewire_node_id: None,
            use_ximagesrc: false,
            demo_width: 1920,
            demo_height: 1200,
            preferred_encoder: None,
        }
    }
}

pub fn gst_element_available(name: &str) -> bool {
    Command::new("gst-inspect-1.0")
        .arg(name)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn ffmpeg_libx264_available() -> bool {
    Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .map(|o| {
            o.status.success() && String::from_utf8_lossy(&o.stdout).contains("libx264")
        })
        .unwrap_or(false)
}

/// Runs a 1-frame smoke test to confirm the encoder initializes and produces H.264 bytes.
pub fn probe_encoder(encoder: EncoderKind) -> bool {
    probe_encoder_with_converter(encoder, false)
}

/// Checks if GPU `vapostproc` BGRx -> NV12 conversion works with `Va` or `Vaapi` encoders.
pub fn probe_va_gpu_convert(encoder: EncoderKind) -> bool {
    matches!(encoder, EncoderKind::Va | EncoderKind::Vaapi)
        && gst_element_available("vapostproc")
        && probe_encoder_with_converter(encoder, true)
}

fn probe_encoder_with_converter(encoder: EncoderKind, use_vapostproc: bool) -> bool {
    if encoder == EncoderKind::FfmpegX264 {
        return ffmpeg_libx264_available();
    }
    if !gst_element_available(encoder.label()) {
        return false;
    }
    if use_vapostproc && !gst_element_available("vapostproc") {
        return false;
    }

    let mut cfg = PipelineConfig {
        bitrate_kbps: 2_000,
        fps: 30,
        demo_width: 320,
        demo_height: 240,
        ..Default::default()
    };
    cfg.pipewire_fd = None;
    cfg.pipewire_node_id = None;
    cfg.use_ximagesrc = false;

    let mut args = build_gst_args_with_converter(&cfg, encoder, use_vapostproc);
    // Replace videotestsrc live mode with a bounded 1-frame BGRx probe (matching PipeWire desktop caps).
    for arg in &mut args {
        if arg == "is-live=true" {
            *arg = "num-buffers=1".to_string();
        } else if use_vapostproc && arg.starts_with("video/x-raw,width=") {
            *arg = arg.replacen("video/x-raw,", "video/x-raw,format=BGRx,", 1);
        }
    }

    Command::new("gst-launch-1.0")
        .args(&args)
        .output()
        .map(|out| {
            out.status.success()
                && out.stdout.windows(3).any(|w| w == [0, 0, 1])
        })
        .unwrap_or(false)
}

pub fn detect_best_encoder(preferred: Option<EncoderKind>, allow_ffmpeg: bool) -> EncoderKind {
    if let Some(pref) = preferred {
        if probe_encoder(pref) {
            return pref;
        }
    }
    let candidates = [
        EncoderKind::Va,
        EncoderKind::Vaapi,
        EncoderKind::Nvenc,
        EncoderKind::X264,
        EncoderKind::OpenH264,
    ];
    for candidate in candidates {
        if probe_encoder(candidate) {
            return candidate;
        }
    }
    if allow_ffmpeg && ffmpeg_libx264_available() {
        return EncoderKind::FfmpegX264;
    }
    EncoderKind::X264
}

#[allow(dead_code)]
pub fn build_gst_args(cfg: &PipelineConfig, encoder: EncoderKind) -> Vec<String> {
    build_gst_args_with_options(cfg, encoder, false, false)
}

#[allow(dead_code)]
pub fn build_gst_args_with_converter(
    cfg: &PipelineConfig,
    encoder: EncoderKind,
    use_vapostproc: bool,
) -> Vec<String> {
    build_gst_args_with_options(cfg, encoder, use_vapostproc, false)
}

pub fn build_gst_args_with_options(
    cfg: &PipelineConfig,
    encoder: EncoderKind,
    use_vapostproc: bool,
    use_videorate: bool,
) -> Vec<String> {
    let mut args = vec!["-q".to_string()];

    if let (Some(fd), Some(node_id)) = (cfg.pipewire_fd, cfg.pipewire_node_id) {
        args.extend([
            "pipewiresrc".into(),
            format!("fd={fd}"),
            format!("path={node_id}"),
            "always-copy=true".into(),
            "do-timestamp=true".into(),
            "keepalive-time=250".into(),
        ]);
        if use_videorate {
            args.extend([
                "!".into(),
                "videorate".into(),
                "drop-only=true".into(),
                format!("max-rate={}", cfg.fps.max(1)),
            ]);
        }
    } else if cfg.use_ximagesrc {
        args.extend([
            "ximagesrc".into(),
            "use-damage=false".into(),
            "!".into(),
            format!("video/x-raw,framerate={}/1", cfg.fps.max(1)),
        ]);
    } else {
        args.extend([
            "videotestsrc".into(),
            "is-live=true".into(),
            "pattern=ball".into(),
            "!".into(),
            format!(
                "video/x-raw,width={},height={},framerate={}/1",
                cfg.demo_width, cfg.demo_height, cfg.fps.max(1)
            ),
        ]);
    }

    let converter = if use_vapostproc && matches!(encoder, EncoderKind::Va | EncoderKind::Vaapi) {
        "vapostproc"
    } else {
        "videoconvert"
    };

    args.extend([
        "!".into(),
        converter.into(),
        "!".into(),
        format!("video/x-raw,format={}", encoder.raw_format()),
        "!".into(),
    ]);

    // 1-second IDR cadence so USB/client queue jumps recover within <= 1s.
    let keyint = cfg.fps.max(30);
    match encoder {
        EncoderKind::Va => {
            args.extend([
                "vah264enc".into(),
                "rate-control=cbr".into(),
                format!("bitrate={}", cfg.bitrate_kbps),
                format!("key-int-max={keyint}"),
                "b-frames=0".into(),
                "target-usage=7".into(),
            ]);
        }
        EncoderKind::Vaapi => {
            // Note: gstreamer-vaapi's `tune` enum does NOT accept `low-latency`
            // (valid values are none / high-compression / low-power).
            args.extend([
                "vaapih264enc".into(),
                "rate-control=cbr".into(),
                format!("bitrate={}", cfg.bitrate_kbps),
                format!("keyframe-period={keyint}"),
                "max-bframes=0".into(),
            ]);
        }
        EncoderKind::Nvenc => {
            // Avoid `preset=low-latency-hq` which fails with "Selected preset not supported"
            // on newer NVIDIA drivers in GStreamer 1.24+.
            args.extend([
                "nvh264enc".into(),
                "rc-mode=cbr".into(),
                format!("bitrate={}", cfg.bitrate_kbps),
                format!("gop-size={keyint}"),
                "zerolatency=true".into(),
            ]);
        }
        EncoderKind::X264 => {
            args.extend([
                "x264enc".into(),
                "tune=zerolatency".into(),
                "speed-preset=ultrafast".into(),
                format!("bitrate={}", cfg.bitrate_kbps),
                format!("key-int-max={keyint}"),
                "bframes=0".into(),
            ]);
        }
        EncoderKind::OpenH264 => {
            let bps = cfg.bitrate_kbps.saturating_mul(1000).max(500_000);
            args.extend([
                "openh264enc".into(),
                "rate-control=bitrate".into(),
                format!("bitrate={bps}"),
                format!("gop-size={keyint}"),
                "complexity=low".into(),
            ]);
        }
        EncoderKind::FfmpegX264 => {
            // Handled by `build_ffmpeg_demo_args` in `spawn_gst_pipeline`.
            args.extend([
                "x264enc".into(),
                "tune=zerolatency".into(),
                "speed-preset=ultrafast".into(),
            ]);
        }
    }

    args.extend([
        "!".into(),
        "h264parse".into(),
        "config-interval=-1".into(),
        "!".into(),
        "video/x-h264,stream-format=byte-stream,alignment=au,profile=constrained-baseline".into(),
        "!".into(),
        "fdsink".into(),
        "fd=1".into(),
        "sync=false".into(),
    ]);

    args
}

pub fn build_ffmpeg_demo_args(cfg: &PipelineConfig) -> Vec<String> {
    let keyint = (cfg.fps * 2).max(30);
    vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "warning".into(),
        "-re".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        format!(
            "testsrc2=size={}x{}:rate={}",
            cfg.demo_width,
            cfg.demo_height,
            cfg.fps.max(1)
        ),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-c:v".into(),
        "libx264".into(),
        "-tune".into(),
        "zerolatency".into(),
        "-preset".into(),
        "ultrafast".into(),
        "-profile:v".into(),
        "baseline".into(),
        "-g".into(),
        keyint.to_string(),
        "-b:v".into(),
        format!("{}k", cfg.bitrate_kbps),
        "-f".into(),
        "h264".into(),
        "pipe:1".into(),
    ]
}

pub fn spawn_gst_pipeline(cfg: &PipelineConfig) -> Result<(Child, EncoderKind), String> {
    let is_demo = cfg.pipewire_fd.is_none() && !cfg.use_ximagesrc;
    let encoder = detect_best_encoder(cfg.preferred_encoder, is_demo);

    if encoder == EncoderKind::FfmpegX264 {
        let args = build_ffmpeg_demo_args(cfg);
        let child = Command::new("ffmpeg")
            .args(&args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to launch ffmpeg fallback: {e}"))?;
        return Ok((child, encoder));
    }

    let use_gpu_vpp = probe_va_gpu_convert(encoder);
    let use_videorate = cfg.pipewire_fd.is_some() && gst_element_available("videorate");
    let args = build_gst_args_with_options(cfg, encoder, use_gpu_vpp, use_videorate);
    let child = Command::new("gst-launch-1.0")
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to launch gst-launch-1.0: {e}"))?;
    Ok((child, encoder))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_pipewire_and_demo_pipelines() {
        let demo = build_gst_args(&PipelineConfig::default(), EncoderKind::X264);
        assert!(demo.contains(&"videotestsrc".to_string()));
        assert!(demo.contains(&"x264enc".to_string()));
        assert!(demo.contains(&"fdsink".to_string()));

        let pw_cfg = PipelineConfig {
            pipewire_fd: Some(7),
            pipewire_node_id: Some(42),
            ..Default::default()
        };
        let pw = build_gst_args(&pw_cfg, EncoderKind::Nvenc);
        assert!(pw.contains(&"fd=7".to_string()));
        assert!(pw.contains(&"path=42".to_string()));
        assert!(pw.contains(&"always-copy=true".to_string()));
        assert!(pw.contains(&"keepalive-time=250".to_string()));
        assert!(pw.contains(&"nvh264enc".to_string()));
        assert!(!pw.iter().any(|a| a.starts_with("preset=")));
    }

    #[test]
    fn vaapi_does_not_use_invalid_tune_and_openh264_uses_i420() {
        let vaapi = build_gst_args(&PipelineConfig::default(), EncoderKind::Vaapi);
        assert!(!vaapi.iter().any(|a| a == "tune=low-latency"));
        assert!(vaapi.contains(&"vaapih264enc".to_string()));
        assert!(vaapi.contains(&"video/x-raw,format=NV12".to_string()));

        let va = build_gst_args(&PipelineConfig::default(), EncoderKind::Va);
        assert!(va.contains(&"vah264enc".to_string()));
        assert!(va.contains(&"b-frames=0".to_string()));

        let oh = build_gst_args(&PipelineConfig::default(), EncoderKind::OpenH264);
        assert!(oh.contains(&"openh264enc".to_string()));
        assert!(oh.contains(&"video/x-raw,format=I420".to_string()));
    }

    #[test]
    fn builds_ximagesrc_and_ffmpeg_demo_args() {
        let x11 = build_gst_args(
            &PipelineConfig {
                use_ximagesrc: true,
                ..Default::default()
            },
            EncoderKind::Va,
        );
        assert!(x11.contains(&"ximagesrc".to_string()));

        let ff = build_ffmpeg_demo_args(&PipelineConfig::default());
        assert!(ff.contains(&"libx264".to_string()));
        assert!(ff.contains(&"pipe:1".to_string()));
    }

    #[test]
    fn uses_vapostproc_for_va_and_falls_back_to_videoconvert_for_other_encoders() {
        let va_vpp = build_gst_args_with_converter(&PipelineConfig::default(), EncoderKind::Va, true);
        assert!(va_vpp.contains(&"vapostproc".to_string()));
        assert!(!va_vpp.contains(&"videoconvert".to_string()));
        assert!(va_vpp.contains(&"b-frames=0".to_string()));
        assert!(va_vpp.contains(&"target-usage=7".to_string()));

        let va_cpu = build_gst_args_with_converter(&PipelineConfig::default(), EncoderKind::Va, false);
        assert!(va_cpu.contains(&"videoconvert".to_string()));
        assert!(!va_cpu.contains(&"vapostproc".to_string()));

        let x264 = build_gst_args_with_converter(&PipelineConfig::default(), EncoderKind::X264, true);
        assert!(x264.contains(&"videoconvert".to_string()));
        assert!(!x264.contains(&"vapostproc".to_string()));
    }

    #[test]
    fn inserts_videorate_cap_for_pipewire_and_uses_1s_idr_cadence() {
        let pw_cfg = PipelineConfig {
            pipewire_fd: Some(7),
            pipewire_node_id: Some(42),
            fps: 60,
            ..Default::default()
        };
        let args = build_gst_args_with_options(&pw_cfg, EncoderKind::Va, true, true);
        assert!(args.contains(&"videorate".to_string()));
        assert!(args.contains(&"drop-only=true".to_string()));
        assert!(args.contains(&"max-rate=60".to_string()));
        assert!(args.contains(&"key-int-max=60".to_string()));
    }
}
