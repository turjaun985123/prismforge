//! MP4 video export: deterministic animation frames piped as raw
//! RGB24 into an external ffmpeg (libx264, yuv420p, BT.709).
//!
//! PrismForge does not bundle ffmpeg and never falls back to a
//! different codec silently: discovery is `--ffmpeg`, then
//! `$PRISMFORGE_FFMPEG`, then `PATH`, and the binary is verified
//! (`-version` plus libx264 in `-encoders`) before frame 0 renders.
//!
//! Loop closure is by construction: exactly frames `0..N` are
//! encoded (frame `i` at `t = i / fps`, period `T = N / fps`), so
//! the seam step from frame `N-1` back to frame 0 is one ordinary
//! frame step. Frame `N` is rendered in memory only, diffed
//! against frame 0, and reported; it is never encoded, because
//! for a periodic scene it duplicates frame 0 and would dwell for
//! two frame durations at every loop.

use crate::engine::Framebuffer;
use crate::export;
use crate::script::AnimationSpec;
use anyhow::{Context, Result, bail};
use std::io::{ErrorKind, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

/// Same bound as the `animation` declaration and `run --frames`.
pub const MAX_VIDEO_FRAMES: u32 = 100_000;
/// Near-visually-lossless for high-frequency content (halftone dot
/// fields smear and moire at x264's default CRF 23).
pub const DEFAULT_CRF: u8 = 18;
pub const DEFAULT_PRESET: &str = "medium";
pub const X264_PRESETS: [&str; 10] = [
    "ultrafast",
    "superfast",
    "veryfast",
    "faster",
    "fast",
    "medium",
    "slow",
    "slower",
    "veryslow",
    "placebo",
];
/// Same per-axis bound as a scene `resolution` declaration.
const MAX_VIDEO_DIMENSION: u32 = 16_384;
/// Mean per-channel |delta| (0..=255) at or below which the loop
/// seam counts as seamless.
const SEAMLESS_MEAN_ABS_DIFF: f64 = 0.5;

/// Fully resolved encode parameters. Build via
/// [`VideoRequest::resolve`] so declaration defaults, overrides
/// and validation stay in one place.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoSpec {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub frames: u32,
    pub crf: u8,
    pub preset: String,
    /// Scene name for the mp4 `title` metadata, if any.
    pub title: Option<String>,
}

impl VideoSpec {
    /// Loop period `T = frames / fps` in seconds.
    pub fn duration_seconds(&self) -> f64 {
        f64::from(self.frames) / f64::from(self.fps)
    }

    /// Frames to encode: half-open `0..frames`. Frame `frames`
    /// itself is the loop-check frame and is never encoded.
    pub fn frame_range(&self) -> Range<u32> {
        0..self.frames
    }

    /// Raw RGB24 bytes per frame.
    pub fn frame_bytes(&self) -> usize {
        self.width as usize * self.height as usize * 3
    }

    pub fn validate(&self) -> Result<()> {
        validate_fps(self.fps)?;
        if self.frames == 0 || self.frames > MAX_VIDEO_FRAMES {
            bail!(
                "--frames must be in 1..={MAX_VIDEO_FRAMES}, got {}",
                self.frames
            );
        }
        if self.width == 0 || self.height == 0 {
            bail!(
                "video dimensions must be greater than zero, got {}x{}",
                self.width,
                self.height
            );
        }
        if self.width > MAX_VIDEO_DIMENSION || self.height > MAX_VIDEO_DIMENSION {
            bail!(
                "video dimensions must be at most {MAX_VIDEO_DIMENSION} per axis, got {}x{}",
                self.width,
                self.height
            );
        }
        if self.width % 2 != 0 || self.height % 2 != 0 {
            // yuv420p subsamples chroma 2x2, so both axes must be
            // even. Bail with the exact fix instead of silently
            // cropping or padding the art.
            bail!(
                "video dimensions must be even for yuv420p chroma subsampling, got {}x{}; \
                 pass an even --resolution, e.g. --resolution {}x{}",
                self.width,
                self.height,
                even_near(self.width),
                even_near(self.height)
            );
        }
        if self.crf > 51 {
            bail!("--crf must be in 0..=51, got {}", self.crf);
        }
        if !X264_PRESETS.contains(&self.preset.as_str()) {
            bail!(
                "unknown --preset '{}' ({})",
                self.preset,
                X264_PRESETS.join("|")
            );
        }
        Ok(())
    }
}

fn validate_fps(fps: f32) -> Result<()> {
    if !fps.is_finite() || fps <= 0.0 || fps > 240.0 {
        bail!("--fps must be in (0, 240], got {fps}");
    }
    Ok(())
}

fn even_near(value: u32) -> u32 {
    if value % 2 == 0 {
        value
    } else if value > 1 {
        value - 1
    } else {
        2
    }
}

/// Format an fps for display and for ffmpeg's `-framerate`:
/// `24` not `24.0`, `29.97` stays fractional. The encode rate is
/// the sampling rate, so this string must round-trip the value.
pub fn format_fps(fps: f32) -> String {
    if fps.fract() == 0.0 {
        format!("{}", fps as i64)
    } else {
        format!("{fps}")
    }
}

/// What the caller asked for: the scene's declared animation (if
/// any), its resolution, and the CLI overrides.
#[derive(Clone, Debug)]
pub struct VideoRequest {
    pub declared: Option<AnimationSpec>,
    pub scene_width: u32,
    pub scene_height: u32,
    pub fps: Option<f32>,
    pub frames: Option<u32>,
    pub duration: Option<f64>,
    pub resolution: Option<(u32, u32)>,
    pub crf: u8,
    pub preset: String,
    pub title: Option<String>,
}

impl Default for VideoRequest {
    fn default() -> Self {
        Self {
            declared: None,
            scene_width: 0,
            scene_height: 0,
            fps: None,
            frames: None,
            duration: None,
            resolution: None,
            crf: DEFAULT_CRF,
            preset: DEFAULT_PRESET.to_string(),
            title: None,
        }
    }
}

/// A resolved spec plus the facts the CLI must state out loud:
/// whether the overrides changed the declared loop period, and
/// the requested duration when frame quantization moved it.
#[derive(Clone, Debug)]
pub struct ResolvedVideo {
    pub spec: VideoSpec,
    pub period_changed: bool,
    pub requested_duration: Option<f64>,
}

impl VideoRequest {
    pub fn resolve(self) -> Result<ResolvedVideo> {
        if self.frames.is_some() && self.duration.is_some() {
            bail!("--frames and --duration are mutually exclusive");
        }
        let fps = self
            .fps
            .or_else(|| self.declared.map(|spec| spec.fps))
            .unwrap_or(30.0);
        validate_fps(fps)?;
        let frames = if let Some(frames) = self.frames {
            frames
        } else if let Some(duration) = self.duration {
            if !duration.is_finite() || duration <= 0.0 {
                bail!("--duration must be a positive number of seconds, got {duration}");
            }
            let rounded = (duration * f64::from(fps)).round();
            if rounded < 1.0 {
                bail!(
                    "--duration {duration}s at {} fps rounds to 0 frames; \
                     pass a longer --duration or an explicit --frames",
                    format_fps(fps)
                );
            }
            if rounded > f64::from(MAX_VIDEO_FRAMES) {
                bail!(
                    "--duration {duration}s at {} fps exceeds the \
                     {MAX_VIDEO_FRAMES} frame limit",
                    format_fps(fps)
                );
            }
            rounded as u32
        } else if let Some(declared) = self.declared {
            declared.frames
        } else {
            // Plain `run` falls back to 60 frames; video must not
            // guess a loop length.
            bail!(
                "no animation declaration and no --frames/--duration: declare \
                 `animation {{ fps 24; frames 48; }}` in the scene or pass --frames N"
            );
        };
        let (width, height) = self
            .resolution
            .unwrap_or((self.scene_width, self.scene_height));
        let period_changed = self
            .declared
            .is_some_and(|declared| declared.fps != fps || declared.frames != frames);
        let spec = VideoSpec {
            width,
            height,
            fps,
            frames,
            crf: self.crf,
            preset: self.preset,
            title: self.title,
        };
        spec.validate()?;
        Ok(ResolvedVideo {
            spec,
            period_changed,
            requested_duration: self.duration,
        })
    }
}

/// Default output: `<input-stem>.mp4` beside the input.
pub fn default_output_path(input: &Path) -> PathBuf {
    input.with_extension("mp4")
}

/// The frames-only alternative named in ffmpeg error messages.
pub fn frames_fallback_command(file: &Path, frames: u32) -> String {
    format!(
        "prismforge run {} --frames 0..{frames} -o 'frames/frame-{{frame:04}}.png'",
        file.display()
    )
}

/// A verified ffmpeg: located, runnable, and built with libx264.
#[derive(Clone, Debug)]
pub struct Ffmpeg {
    pub path: PathBuf,
    /// First line of `ffmpeg -version`.
    pub version: String,
}

enum FfmpegProblem {
    NotFound { searched: String },
    Unusable { path: PathBuf, detail: String },
    NoLibx264 { path: PathBuf, version: String },
}

impl FfmpegProblem {
    fn into_error(self, frames_fallback: Option<&str>) -> anyhow::Error {
        let mut message = match self {
            Self::NotFound { searched } => format!(
                "ffmpeg not found (looked at {searched}). PrismForge does not bundle ffmpeg. \
                 Install it (e.g. apt install ffmpeg / brew install ffmpeg / \
                 winget install ffmpeg) or pass --ffmpeg /path/to/ffmpeg."
            ),
            Self::Unusable { path, detail } => format!(
                "ffmpeg at {} is unusable: {detail}. PrismForge does not bundle ffmpeg; \
                 install a working ffmpeg (e.g. apt install ffmpeg / brew install ffmpeg / \
                 winget install ffmpeg) or pass --ffmpeg /path/to/ffmpeg.",
                path.display()
            ),
            Self::NoLibx264 { path, version } => format!(
                "ffmpeg at {} ({version}) was built without libx264; PrismForge will not \
                 silently fall back to another codec. Install a full ffmpeg build with \
                 libx264 (e.g. apt install ffmpeg / brew install ffmpeg / \
                 winget install ffmpeg) or pass --ffmpeg /path/to/ffmpeg.",
                path.display()
            ),
        };
        if let Some(fallback) = frames_fallback {
            message.push_str(&format!("\nFrames-only alternative: {fallback}"));
        }
        anyhow::anyhow!(message)
    }
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn search_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let mut names = vec![name.to_string()];
    if cfg!(windows) && !name.to_ascii_lowercase().ends_with(".exe") {
        names.push(format!("{name}.exe"));
    }
    for dir in std::env::split_paths(&path_var) {
        for candidate_name in &names {
            let candidate = dir.join(candidate_name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// An explicit `--ffmpeg`/`$PRISMFORGE_FFMPEG` value: a path is
/// taken as-is, a bare name is searched on `PATH`.
fn resolve_ffmpeg_candidate(path: &Path) -> Option<PathBuf> {
    if is_executable_file(path) {
        return Some(path.to_path_buf());
    }
    let bare_name = path
        .parent()
        .is_none_or(|parent| parent.as_os_str().is_empty());
    if bare_name {
        return path
            .file_name()
            .and_then(|name| search_path(&name.to_string_lossy()));
    }
    None
}

fn locate_ffmpeg(explicit: Option<&Path>) -> Result<PathBuf, FfmpegProblem> {
    if let Some(path) = explicit {
        return resolve_ffmpeg_candidate(path).ok_or_else(|| FfmpegProblem::NotFound {
            searched: format!("--ffmpeg {}", path.display()),
        });
    }
    if let Some(value) = std::env::var_os("PRISMFORGE_FFMPEG").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(&value);
        return resolve_ffmpeg_candidate(&path).ok_or_else(|| FfmpegProblem::NotFound {
            searched: format!("$PRISMFORGE_FFMPEG={}", path.display()),
        });
    }
    search_path("ffmpeg").ok_or_else(|| FfmpegProblem::NotFound {
        searched: "--ffmpeg, $PRISMFORGE_FFMPEG, PATH".to_string(),
    })
}

/// Discovery only (`--ffmpeg` -> `$PRISMFORGE_FFMPEG` -> `PATH`),
/// without the version/libx264 verification.
pub fn find_ffmpeg(explicit: Option<&Path>) -> Result<PathBuf> {
    locate_ffmpeg(explicit).map_err(|problem| problem.into_error(None))
}

fn encoders_list_has_libx264(encoders: &str) -> bool {
    encoders
        .lines()
        .any(|line| line.split_whitespace().nth(1) == Some("libx264"))
}

fn verify_ffmpeg(path: &Path) -> Result<Ffmpeg, FfmpegProblem> {
    let unusable = |detail: String| FfmpegProblem::Unusable {
        path: path.to_path_buf(),
        detail,
    };
    let version_output = Command::new(path)
        .arg("-version")
        .output()
        .map_err(|error| unusable(format!("could not run `ffmpeg -version`: {error}")))?;
    if !version_output.status.success() {
        return Err(unusable(format!(
            "`ffmpeg -version` exited with {}",
            version_output.status
        )));
    }
    let version = String::from_utf8_lossy(&version_output.stdout)
        .lines()
        .next()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .unwrap_or("ffmpeg (unknown version)")
        .to_string();
    let encoders_output = Command::new(path)
        .args(["-hide_banner", "-encoders"])
        .output()
        .map_err(|error| unusable(format!("could not run `ffmpeg -encoders`: {error}")))?;
    if !encoders_output.status.success() {
        return Err(unusable(format!(
            "`ffmpeg -encoders` exited with {}",
            encoders_output.status
        )));
    }
    if !encoders_list_has_libx264(&String::from_utf8_lossy(&encoders_output.stdout)) {
        return Err(FfmpegProblem::NoLibx264 {
            path: path.to_path_buf(),
            version,
        });
    }
    Ok(Ffmpeg {
        path: path.to_path_buf(),
        version,
    })
}

/// Locate and verify ffmpeg before any rendering: a build without
/// libx264 must be discovered now, not after 10,000 frames.
/// `frames_fallback` is appended to error messages.
pub fn probe_ffmpeg(explicit: Option<&Path>, frames_fallback: Option<&str>) -> Result<Ffmpeg> {
    let path = locate_ffmpeg(explicit).map_err(|problem| problem.into_error(frames_fallback))?;
    verify_ffmpeg(&path).map_err(|problem| problem.into_error(frames_fallback))
}

/// One honest line for `prismforge doctor`.
pub fn ffmpeg_status_line() -> String {
    match locate_ffmpeg(None) {
        Err(_) => "ffmpeg: not found (export-video unavailable)".to_string(),
        Ok(path) => match verify_ffmpeg(&path) {
            Ok(ffmpeg) => format!("ffmpeg: {} (libx264 ok)", ffmpeg.version),
            Err(FfmpegProblem::NoLibx264 { .. }) => format!(
                "ffmpeg: {} (built without libx264; export-video unavailable)",
                path.display()
            ),
            Err(_) => format!(
                "ffmpeg: {} (unusable; export-video unavailable)",
                path.display()
            ),
        },
    }
}

/// The exact ffmpeg argument list (without the binary name).
/// Raw RGB24 arrives on stdin; the mp4 lands in `tmp_output`
/// (explicit `-f mp4`, since the temp extension lies) and is
/// renamed into place by the caller on success. Colour: input is
/// full-range sRGB, so the scale filter converts to limited-range
/// BT.709 and the stream is tagged to match; without this ffmpeg
/// defaults to BT.601 and colours shift. `+faststart` needs the
/// seekable temp file.
pub fn encode_args(spec: &VideoSpec, tmp_output: &Path) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "warning".to_string(),
        "-nostats".to_string(),
        "-y".to_string(),
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pix_fmt".to_string(),
        "rgb24".to_string(),
        "-s".to_string(),
        format!("{}x{}", spec.width, spec.height),
        "-framerate".to_string(),
        format_fps(spec.fps),
        "-i".to_string(),
        "-".to_string(),
        "-an".to_string(),
        "-vf".to_string(),
        "scale=in_range=pc:out_range=tv:out_color_matrix=bt709".to_string(),
        "-c:v".to_string(),
        "libx264".to_string(),
        "-pix_fmt".to_string(),
        "yuv420p".to_string(),
        "-profile:v".to_string(),
        "high".to_string(),
        "-crf".to_string(),
        spec.crf.to_string(),
        "-preset".to_string(),
        spec.preset.clone(),
        "-colorspace".to_string(),
        "bt709".to_string(),
        "-color_primaries".to_string(),
        "bt709".to_string(),
        "-color_trc".to_string(),
        "bt709".to_string(),
        "-color_range".to_string(),
        "tv".to_string(),
    ];
    if let Some(title) = &spec.title
        && !title.is_empty()
    {
        args.push("-metadata".to_string());
        args.push(format!("title={title}"));
    }
    args.push("-metadata".to_string());
    args.push(format!(
        "comment=PrismForge deterministic render; {} frames @ {} fps loop",
        spec.frames,
        format_fps(spec.fps)
    ));
    args.push("-movflags".to_string());
    args.push("+faststart".to_string());
    args.push("-f".to_string());
    args.push("mp4".to_string());
    args.push(tmp_output.to_string_lossy().into_owned());
    args
}

/// Loop-closure metric: frame `N` (in memory only) vs frame 0,
/// per channel on the 0..=255 scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoopClosure {
    pub mean_abs_diff: f64,
    pub max_abs_diff: u8,
}

impl LoopClosure {
    pub fn is_seamless(&self) -> bool {
        self.mean_abs_diff <= SEAMLESS_MEAN_ABS_DIFF
    }
}

pub fn loop_closure(frame0_rgb: &[u8], frame_n_rgb: &[u8]) -> Result<LoopClosure> {
    if frame0_rgb.len() != frame_n_rgb.len() {
        bail!(
            "loop closure needs equal frame sizes, got {} and {} bytes",
            frame0_rgb.len(),
            frame_n_rgb.len()
        );
    }
    if frame0_rgb.is_empty() {
        bail!("loop closure needs non-empty frames");
    }
    let mut total: u64 = 0;
    let mut max: u8 = 0;
    for (a, b) in frame0_rgb.iter().zip(frame_n_rgb) {
        let diff = a.abs_diff(*b);
        total += u64::from(diff);
        max = max.max(diff);
    }
    Ok(LoopClosure {
        mean_abs_diff: total as f64 / frame0_rgb.len() as f64,
        max_abs_diff: max,
    })
}

#[derive(Clone, Debug)]
pub struct VideoReport {
    pub output: PathBuf,
    pub bytes: u64,
    pub frames_written: u32,
    pub elapsed_ms: u128,
    pub loop_closure: LoopClosure,
}

fn temp_sibling(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "video".to_string());
    name.push_str(".tmp");
    path.with_file_name(name)
}

enum StepError {
    /// ffmpeg closed its stdin: it died (bad codec, disk full).
    FfmpegDied(u32),
    Other(anyhow::Error),
}

/// Encode frames `0..spec.frames` by piping raw RGB24 to ffmpeg,
/// then verify loop closure against frame `spec.frames` rendered
/// in memory only. The mp4 is written to a temp sibling and
/// renamed on success, so a failed export never leaves a
/// plausible-looking file. `on_frame` runs after each frame is
/// handed to ffmpeg (progress, `--keep-frames`); returning an
/// error aborts the export. ffmpeg inherits stderr so its
/// warnings are visible live and the pipe cannot deadlock.
pub fn export_video<F, G>(
    ffmpeg: &Ffmpeg,
    spec: &VideoSpec,
    output: &Path,
    overwrite: bool,
    mut render_frame: F,
    mut on_frame: G,
) -> Result<VideoReport>
where
    F: FnMut(u32) -> Result<Framebuffer>,
    G: FnMut(u32, &Framebuffer) -> Result<()>,
{
    spec.validate()?;
    if output.exists() && !overwrite {
        bail!(
            "{} already exists (pass --overwrite to replace it)",
            output.display()
        );
    }
    if let Some(parent) = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let tmp = temp_sibling(output);
    let started = Instant::now();
    let mut child = Command::new(&ffmpeg.path)
        .args(encode_args(spec, &tmp))
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| format!("starting ffmpeg at {}", ffmpeg.path.display()))?;
    let mut stdin = child.stdin.take().expect("ffmpeg stdin was piped");
    let mut first_frame_rgb: Option<Vec<u8>> = None;
    let mut failure: Option<StepError> = None;
    for frame in spec.frame_range() {
        let framebuffer = match render_frame(frame) {
            Ok(framebuffer) => framebuffer,
            Err(error) => {
                failure = Some(StepError::Other(error));
                break;
            }
        };
        if framebuffer.width != spec.width || framebuffer.height != spec.height {
            failure = Some(StepError::Other(anyhow::anyhow!(
                "renderer returned a {}x{} frame {frame}, expected {}x{}",
                framebuffer.width,
                framebuffer.height,
                spec.width,
                spec.height
            )));
            break;
        }
        // The exact bytes PNG export writes (same sRGB conversion,
        // same fixed per-pixel dither, so no temporal flicker).
        let rgb = export::to_rgb_image(&framebuffer);
        debug_assert_eq!(rgb.as_raw().len(), spec.frame_bytes());
        if rgb.as_raw().len() != spec.frame_bytes() {
            failure = Some(StepError::Other(anyhow::anyhow!(
                "frame {frame} converted to {} RGB bytes, expected {}",
                rgb.as_raw().len(),
                spec.frame_bytes()
            )));
            break;
        }
        if let Err(error) = stdin.write_all(rgb.as_raw()) {
            failure = Some(if error.kind() == ErrorKind::BrokenPipe {
                StepError::FfmpegDied(frame)
            } else {
                StepError::Other(error.into())
            });
            break;
        }
        if frame == 0 {
            first_frame_rgb = Some(rgb.as_raw().to_vec());
        }
        if let Err(error) = on_frame(frame, &framebuffer) {
            failure = Some(StepError::Other(error));
            break;
        }
    }
    drop(stdin);
    if matches!(failure, Some(StepError::Other(_))) {
        // Our side failed; do not let ffmpeg finalize a partial
        // video. On a broken pipe it is already exiting and its
        // real exit status is the useful diagnostic.
        let _ = child.kill();
    }
    let status = match child.wait() {
        Ok(status) => status,
        Err(error) => {
            let _ = std::fs::remove_file(&tmp);
            bail!("waiting for ffmpeg at {}: {error}", ffmpeg.path.display());
        }
    };
    if let Some(failure) = failure {
        let _ = std::fs::remove_file(&tmp);
        return Err(match failure {
            StepError::FfmpegDied(frame) => anyhow::anyhow!(
                "ffmpeg exited early ({status}) while receiving frame {frame}; \
                 no video written (see ffmpeg output above)"
            ),
            StepError::Other(error) => error,
        });
    }
    if !status.success() {
        let _ = std::fs::remove_file(&tmp);
        bail!("ffmpeg failed ({status}); no video written (see ffmpeg output above)");
    }
    // Loop verification: frame N in memory only, never encoded.
    let closure = (|| -> Result<LoopClosure> {
        let framebuffer = render_frame(spec.frames)
            .with_context(|| format!("rendering loop-check frame {}", spec.frames))?;
        if framebuffer.width != spec.width || framebuffer.height != spec.height {
            bail!(
                "renderer returned a {}x{} loop-check frame {}, expected {}x{}",
                framebuffer.width,
                framebuffer.height,
                spec.frames,
                spec.width,
                spec.height
            );
        }
        let rgb = export::to_rgb_image(&framebuffer);
        let first = first_frame_rgb
            .as_deref()
            .expect("frame 0 was encoded before loop verification");
        loop_closure(first, rgb.as_raw())
    })();
    let closure = match closure {
        Ok(closure) => closure,
        Err(error) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(error);
        }
    };
    if let Err(error) = std::fs::rename(&tmp, output) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error)
            .with_context(|| format!("moving {} to {}", tmp.display(), output.display()));
    }
    Ok(VideoReport {
        output: output.to_path_buf(),
        bytes: std::fs::metadata(output)?.len(),
        frames_written: spec.frames,
        elapsed_ms: started.elapsed().as_millis(),
        loop_closure: closure,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> VideoSpec {
        VideoSpec {
            width: 640,
            height: 360,
            fps: 24.0,
            frames: 48,
            crf: DEFAULT_CRF,
            preset: DEFAULT_PRESET.to_string(),
            title: Some("Halftone Sunrise".to_string()),
        }
    }

    fn request() -> VideoRequest {
        VideoRequest {
            declared: Some(AnimationSpec {
                fps: 24.0,
                frames: 48,
            }),
            scene_width: 640,
            scene_height: 360,
            ..VideoRequest::default()
        }
    }

    #[test]
    fn encode_args_exact() {
        let args = encode_args(&spec(), Path::new("out.mp4.tmp"));
        let expected: Vec<String> = [
            "-hide_banner",
            "-loglevel",
            "warning",
            "-nostats",
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-s",
            "640x360",
            "-framerate",
            "24",
            "-i",
            "-",
            "-an",
            "-vf",
            "scale=in_range=pc:out_range=tv:out_color_matrix=bt709",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-profile:v",
            "high",
            "-crf",
            "18",
            "-preset",
            "medium",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-color_range",
            "tv",
            "-metadata",
            "title=Halftone Sunrise",
            "-metadata",
            "comment=PrismForge deterministic render; 48 frames @ 24 fps loop",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "out.mp4.tmp",
        ]
        .iter()
        .map(|arg| arg.to_string())
        .collect();
        assert_eq!(args, expected);
    }

    #[test]
    fn encode_args_fractional_fps_and_no_title() {
        let mut spec = spec();
        spec.fps = 29.97;
        spec.crf = 23;
        spec.preset = "slow".to_string();
        spec.title = None;
        let args = encode_args(&spec, Path::new("out.mp4.tmp"));
        let framerate = args.iter().position(|arg| arg == "-framerate").unwrap();
        assert_eq!(args[framerate + 1], "29.97");
        assert!(args.iter().any(|arg| arg == "23"));
        assert!(args.iter().any(|arg| arg == "slow"));
        assert!(!args.iter().any(|arg| arg.starts_with("title=")));
        assert!(args.iter().any(|arg| arg.starts_with("comment=")));
    }

    #[test]
    fn frame_range_excludes_loop_frame() {
        let spec = spec();
        assert_eq!(spec.frame_range(), 0..48);
        assert_eq!(spec.frame_range().count(), 48);
        assert_eq!(spec.frame_range().last(), Some(47));
        assert!(!spec.frame_range().contains(&48));
        assert_eq!(spec.duration_seconds(), 2.0);
        assert_eq!(spec.frame_bytes(), 640 * 360 * 3);
    }

    #[test]
    fn format_fps_trims_integral_values() {
        assert_eq!(format_fps(24.0), "24");
        assert_eq!(format_fps(30.0), "30");
        assert_eq!(format_fps(29.97), "29.97");
        assert_eq!(format_fps(23.976), "23.976");
    }

    #[test]
    fn resolve_uses_declared_animation_and_scene_resolution() {
        let resolved = request().resolve().unwrap();
        assert_eq!(resolved.spec.fps, 24.0);
        assert_eq!(resolved.spec.frames, 48);
        assert_eq!((resolved.spec.width, resolved.spec.height), (640, 360));
        assert_eq!(resolved.spec.crf, DEFAULT_CRF);
        assert_eq!(resolved.spec.preset, DEFAULT_PRESET);
        assert!(!resolved.period_changed);
        assert_eq!(resolved.requested_duration, None);
    }

    #[test]
    fn resolve_undeclared_requires_frames_or_duration() {
        let mut req = request();
        req.declared = None;
        let error = req.resolve().unwrap_err().to_string();
        assert!(error.contains("animation"), "{error}");
        assert!(error.contains("--frames"), "{error}");
    }

    #[test]
    fn resolve_undeclared_with_frames_defaults_fps_30() {
        let mut req = request();
        req.declared = None;
        req.frames = Some(90);
        let resolved = req.resolve().unwrap();
        assert_eq!(resolved.spec.fps, 30.0);
        assert_eq!(resolved.spec.frames, 90);
        assert!(!resolved.period_changed);
    }

    #[test]
    fn resolve_duration_quantizes_to_frames() {
        let mut req = request();
        req.duration = Some(2.04);
        let resolved = req.resolve().unwrap();
        // round(2.04 * 24) = round(48.96) = 49; the effective
        // duration moves and both numbers are reported.
        assert_eq!(resolved.spec.frames, 49);
        assert_eq!(resolved.requested_duration, Some(2.04));
        assert!((resolved.spec.duration_seconds() - 49.0 / 24.0).abs() < 1e-12);
        assert!(resolved.period_changed);
    }

    #[test]
    fn resolve_frames_and_duration_are_mutually_exclusive() {
        let mut req = request();
        req.frames = Some(48);
        req.duration = Some(2.0);
        let error = req.resolve().unwrap_err().to_string();
        assert!(error.contains("mutually exclusive"), "{error}");
    }

    #[test]
    fn resolve_rejects_out_of_range_fps() {
        for fps in [0.0, -1.0, 240.1, f32::NAN, f32::INFINITY] {
            let mut req = request();
            req.fps = Some(fps);
            assert!(req.resolve().is_err(), "fps {fps} must be rejected");
        }
        let mut req = request();
        req.fps = Some(240.0);
        assert!(req.resolve().is_ok());
    }

    #[test]
    fn resolve_rejects_out_of_range_frames() {
        for frames in [0, MAX_VIDEO_FRAMES + 1] {
            let mut req = request();
            req.frames = Some(frames);
            assert!(req.resolve().is_err(), "frames {frames} must be rejected");
        }
        let mut req = request();
        req.frames = Some(MAX_VIDEO_FRAMES);
        assert!(req.resolve().is_ok());
    }

    #[test]
    fn resolve_duration_rounding_to_zero_or_over_limit_errors() {
        let mut req = request();
        req.duration = Some(0.01);
        let error = req.resolve().unwrap_err().to_string();
        assert!(error.contains("rounds to 0 frames"), "{error}");

        let mut req = request();
        req.duration = Some(10_000.0);
        assert!(req.resolve().is_err());

        let mut req = request();
        req.duration = Some(-1.0);
        assert!(req.resolve().is_err());
    }

    #[test]
    fn odd_dimensions_bail_with_even_fix() {
        let mut req = request();
        req.resolution = Some((641, 360));
        let error = req.resolve().unwrap_err().to_string();
        assert!(error.contains("even"), "{error}");
        assert!(error.contains("640x360"), "{error}");

        let mut req = request();
        req.scene_width = 640;
        req.scene_height = 361;
        let error = req.resolve().unwrap_err().to_string();
        assert!(error.contains("even"), "{error}");
        assert!(error.contains("640x360"), "{error}");
    }

    #[test]
    fn crf_and_preset_validation() {
        let mut bad = spec();
        bad.crf = 52;
        assert!(bad.validate().is_err());
        bad.crf = 51;
        assert!(bad.validate().is_ok());
        bad.crf = 0;
        assert!(bad.validate().is_ok());

        for preset in X264_PRESETS {
            let mut ok = spec();
            ok.preset = preset.to_string();
            assert!(ok.validate().is_ok(), "preset {preset}");
        }
        let mut bad = spec();
        bad.preset = "ludicrous".to_string();
        let error = bad.validate().unwrap_err().to_string();
        assert!(error.contains("ludicrous"), "{error}");
        assert!(error.contains("medium"), "{error}");
    }

    #[test]
    fn period_changed_only_when_overrides_differ_from_declaration() {
        let mut req = request();
        req.fps = Some(24.0);
        req.frames = Some(48);
        assert!(!req.resolve().unwrap().period_changed);

        let mut req = request();
        req.fps = Some(30.0);
        assert!(req.resolve().unwrap().period_changed);

        let mut req = request();
        req.frames = Some(60);
        assert!(req.resolve().unwrap().period_changed);
    }

    #[test]
    fn loop_closure_metric_on_synthetic_buffers() {
        let identical = loop_closure(&[10, 20, 30], &[10, 20, 30]).unwrap();
        assert_eq!(identical.mean_abs_diff, 0.0);
        assert_eq!(identical.max_abs_diff, 0);
        assert!(identical.is_seamless());

        let shifted = loop_closure(&[0, 10, 255], &[10, 10, 245]).unwrap();
        assert!((shifted.mean_abs_diff - 20.0 / 3.0).abs() < 1e-12);
        assert_eq!(shifted.max_abs_diff, 10);
        assert!(!shifted.is_seamless());

        assert!(loop_closure(&[0, 1], &[0]).is_err());
        assert!(loop_closure(&[], &[]).is_err());
    }

    #[test]
    fn missing_explicit_ffmpeg_errors_with_install_hint_and_fallback() {
        let missing = Path::new("/nonexistent/prismforge-ffmpeg-test");
        let error = find_ffmpeg(Some(missing)).unwrap_err().to_string();
        assert!(error.contains("does not bundle ffmpeg"), "{error}");
        assert!(error.contains("apt install ffmpeg"), "{error}");
        assert!(error.contains("--ffmpeg"), "{error}");

        let fallback = frames_fallback_command(Path::new("scene.pf"), 48);
        let error = probe_ffmpeg(Some(missing), Some(&fallback))
            .unwrap_err()
            .to_string();
        assert!(error.contains("does not bundle ffmpeg"), "{error}");
        assert!(error.contains(&fallback), "{error}");
    }

    #[test]
    fn missing_bare_ffmpeg_name_searches_path_and_errors() {
        let missing = Path::new("prismforge-definitely-not-a-real-binary-xyz");
        let error = find_ffmpeg(Some(missing)).unwrap_err().to_string();
        assert!(error.contains("does not bundle ffmpeg"), "{error}");
    }

    #[test]
    fn frames_fallback_command_exact() {
        assert_eq!(
            frames_fallback_command(Path::new("examples/halftone-sunrise.pf"), 48),
            "prismforge run examples/halftone-sunrise.pf --frames 0..48 \
             -o 'frames/frame-{frame:04}.png'"
        );
    }

    #[test]
    fn encoders_list_libx264_detection() {
        let with = "Encoders:\n V..... libx264              libx264 H.264 / AVC\n \
                    A..... aac                  AAC\n";
        assert!(encoders_list_has_libx264(with));
        let without = "Encoders:\n V..... libx265              libx265 HEVC\n \
                       V..... mpeg4                MPEG-4 part 2\n";
        assert!(!encoders_list_has_libx264(without));
        assert!(!encoders_list_has_libx264(""));
    }

    #[test]
    fn default_output_and_temp_sibling_names() {
        assert_eq!(
            default_output_path(Path::new("examples/halftone-sunrise.pf")),
            PathBuf::from("examples/halftone-sunrise.mp4")
        );
        assert_eq!(
            default_output_path(Path::new("scene")),
            PathBuf::from("scene.mp4")
        );
        assert_eq!(
            temp_sibling(Path::new("output/video/loop.mp4")),
            PathBuf::from("output/video/loop.mp4.tmp")
        );
    }
}
