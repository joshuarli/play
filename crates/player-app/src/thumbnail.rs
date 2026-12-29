use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use player_media::{HwRequest, MediaSession, PumpResult, StreamKind, VideoSession};

const DEFAULT_WIDTH: u32 = 144;
const DEFAULT_HEIGHT: u32 = 88;
const MAX_DIMENSION: u32 = 512;
const MAX_PIXELS: usize = 262_144;
const PREVIEW_SECONDS: f64 = 15.0;
const PREVIEW_FRAMES_PER_SECOND: f64 = 15.0;

struct FrameOutput {
    width: u32,
    height: u32,
    rotation: u16,
}

enum Command {
    Thumbnail,
    Preview,
}

enum SizeOption {
    Width,
    Height,
}

fn command(args: &[OsString]) -> Option<Command> {
    match args.first()?.to_str()? {
        "thumbnail" => Some(Command::Thumbnail),
        "preview" => Some(Command::Preview),
        _ => None,
    }
}

struct Size {
    width: u32,
    height: u32,
}

fn parse_size(value: &OsString, option: &str) -> Result<u32, String> {
    let value = value.to_str().ok_or_else(|| format!("{option} must be an integer"))?;
    let size = value.parse::<u32>().map_err(|_| format!("{option} must be an integer"))?;
    if !(1..=MAX_DIMENSION).contains(&size) {
        return Err(format!("{option} must be between 1 and {MAX_DIMENSION}"));
    }
    Ok(size)
}

fn parse(args: &[OsString], default_width: u32, default_height: u32) -> Result<Option<(Size, &Path)>, String> {
    let mut width = default_width;
    let mut height = default_height;
    let mut path = None;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--help" || arg == "-h" {
            return Ok(None);
        }
        if arg == "--" {
            if args.len() != index + 2 {
                return Err("player thumbnail expects one path after --".to_owned());
            }
            path = Some(Path::new(&args[index + 1]));
            break;
        }
        let name = arg.to_str().ok_or_else(|| "thumbnail options must be UTF-8".to_owned())?;
        let (name, inline) = name.split_once('=').map_or((name, None), |(name, value)| (name, Some(value.to_owned())));
        let option = match name {
            "--width" => SizeOption::Width,
            "--height" => SizeOption::Height,
            _ => return Err(format!("unknown thumbnail option '{name}'")),
        };
        let value = if let Some(inline) = inline {
            OsString::from(inline)
        } else {
            index += 1;
            args.get(index).cloned().ok_or_else(|| format!("{name} needs a value"))?
        };
        let size = parse_size(&value, name)?;
        match option {
            SizeOption::Width => width = size,
            SizeOption::Height => height = size,
        }
        index += 1;
    }
    let path = path.ok_or_else(|| "player thumbnail needs -- PATH".to_owned())?;
    Ok(Some((Size { width, height }, path)))
}

fn target_size(width: u32, height: u32, size: &Size, pixel_aspect: f64, rotation: u16) -> (u32, u32) {
    let pixel_aspect = if pixel_aspect.is_finite() && pixel_aspect > 0.0 { pixel_aspect } else { 1.0 };
    let (display_width, display_height) = (f64::from(width) * pixel_aspect, f64::from(height));
    let (display_width, display_height) = if rotation == 90 || rotation == 270 {
        (display_height, display_width)
    } else {
        (display_width, display_height)
    };
    let scale = (f64::from(size.width) / display_width)
        .min(f64::from(size.height) / display_height)
        .min(1.0);
    let scaled_width = (f64::from(width) * pixel_aspect * scale).round().max(1.0) as u32;
    let scaled_height = (f64::from(height) * scale).round().max(1.0) as u32;
    (scaled_width, scaled_height)
}

fn rotate_rgb(pixels: Vec<u8>, width: u32, height: u32, rotation: u16) -> (Vec<u8>, u32, u32) {
    let rotation = rotation % 360;
    if rotation == 0 {
        return (pixels, width, height);
    }
    let (out_width, out_height) = if rotation == 90 || rotation == 270 { (height, width) } else { (width, height) };
    let mut output = vec![0; pixels.len()];
    for y in 0..height {
        for x in 0..width {
            let (out_x, out_y) = match rotation {
                90 => (height - 1 - y, x),
                180 => (width - 1 - x, height - 1 - y),
                270 => (y, width - 1 - x),
                _ => (x, y),
            };
            let from = ((y * width + x) * 3) as usize;
            let to = ((out_y * out_width + out_x) * 3) as usize;
            output[to..to + 3].copy_from_slice(&pixels[from..from + 3]);
        }
    }
    (output, out_width, out_height)
}

fn open_video(path: &Path, size: &Size) -> Result<(VideoSession, FrameOutput, f64), String> {
    let metadata = std::fs::metadata(path).map_err(|error| format!("read media metadata: {error}"))?;
    if !metadata.is_file() {
        return Err("media input is not a regular file".to_owned());
    }
    let session = MediaSession::open(path).map_err(|error| error.to_string())?;
    let stream = session
        .streams()
        .into_iter()
        .find(|stream| stream.kind == StreamKind::Video && !stream.attached)
        .ok_or_else(|| "media has no video stream".to_owned())?;
    if stream.width <= 0 || stream.height <= 0 {
        return Err("video stream has no dimensions".to_owned());
    }
    let geometry = session.video_geometry(stream.index);
    let (width, height) = target_size(stream.width as u32, stream.height as u32, size, geometry.pixel_aspect, geometry.rotation);
    let (output_width, output_height) = if geometry.rotation == 90 || geometry.rotation == 270 {
        (height, width)
    } else {
        (width, height)
    };
    if output_width > size.width || output_height > size.height {
        return Err("thumbnail exceeds the requested dimensions".to_owned());
    }
    let pixels = width as usize * height as usize;
    if pixels > MAX_PIXELS {
        return Err("thumbnail exceeds the pixel limit".to_owned());
    }
    let frame_rate = if stream.framerate.0 > 0 && stream.framerate.1 > 0 {
        f64::from(stream.framerate.0) / f64::from(stream.framerate.1)
    } else {
        30.0
    };
    let decoder = VideoSession::open(path, stream.index, HwRequest::None)?;
    Ok((decoder, FrameOutput { width, height, rotation: geometry.rotation }, frame_rate))
}

fn ppm_frame(frame: &player_media::VideoFrame, output: &FrameOutput) -> Result<Vec<u8>, String> {
    let pixels = frame.to_rgb24(output.width as i32, output.height as i32)?;
    let (pixels, width, height) = rotate_rgb(pixels, output.width, output.height, output.rotation);
    let mut image = format!("P6\n{width} {height}\n255\n").into_bytes();
    image.extend_from_slice(&pixels);
    Ok(image)
}

fn ppm(path: &Path, size: &Size) -> Result<Vec<u8>, String> {
    let (mut decoder, output, _) = open_video(path, size)?;
    let frame = loop {
        match decoder.pump()? {
            PumpResult::Frame(frame) => break frame,
            PumpResult::NeedMore => continue,
            PumpResult::Ended => return Err("media ended before a video frame was decoded".to_owned()),
        }
    };
    ppm_frame(&frame, &output)
}

fn preview_to(path: &Path, size: &Size, writer: &mut impl Write) -> Result<(), String> {
    let start = Instant::now();
    let (mut decoder, output, frame_rate) = open_video(path, size)?;
    let (num, den) = decoder.time_base();
    let mut first_pts = None;
    let mut decoded = 0u64;
    let mut emitted = false;
    let mut last_emitted = -1.0 / PREVIEW_FRAMES_PER_SECOND;
    loop {
        match decoder.pump()? {
            PumpResult::NeedMore => continue,
            PumpResult::Ended => {
                return if emitted { Ok(()) } else { Err("media ended before a video frame was decoded".to_owned()) };
            }
            PumpResult::Frame(frame) => {
                let pts = frame.best_effort_ticks();
                let fallback = decoded as f64 / frame_rate;
                decoded += 1;
                let elapsed = if pts == i64::MIN || den <= 0 || num <= 0 {
                    fallback
                } else {
                    let first = *first_pts.get_or_insert(pts);
                    (pts.saturating_sub(first) as f64 * f64::from(num) / f64::from(den)).max(0.0)
                };
                if elapsed >= PREVIEW_SECONDS {
                    return Ok(());
                }
                if elapsed - last_emitted < 1.0 / PREVIEW_FRAMES_PER_SECOND {
                    continue;
                }
                let due = start + Duration::from_secs_f64(elapsed);
                if start.elapsed() >= Duration::from_secs_f64(PREVIEW_SECONDS) {
                    return Ok(());
                }
                if due > Instant::now() {
                    thread::sleep(due.saturating_duration_since(Instant::now()));
                }
                let image = ppm_frame(&frame, &output)?;
                match writer.write_all(&image) {
                    Ok(()) => {
                        match writer.flush() {
                            Ok(()) => {
                                emitted = true;
                                last_emitted = elapsed;
                            }
                            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Ok(()),
                            Err(error) => return Err(format!("flush preview frame: {error}")),
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Ok(()),
                    Err(error) => return Err(format!("write preview frame: {error}")),
                }
            }
        }
    }
}

pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    let Some((size, path)) = parse(args, DEFAULT_WIDTH, DEFAULT_HEIGHT)? else {
        print!("Usage: player thumbnail [--width 144] [--height 88] -- PATH\n");
        return Ok(());
    };
    let mut output = std::io::stdout().lock();
    output.write_all(&ppm(path, &size)?).map_err(|error| format!("write thumbnail: {error}"))?;
    output.flush().map_err(|error| format!("flush thumbnail: {error}"))
}

pub(crate) fn run_preview(args: &[OsString]) -> Result<(), String> {
    let Some((size, path)) = parse(args, MAX_DIMENSION, MAX_DIMENSION)? else {
        print!("Usage: player preview [--width 512] [--height 512] -- PATH (15 seconds maximum)\n");
        return Ok(());
    };
    preview_to(path, &size, &mut std::io::stdout().lock())
}

pub(crate) fn run_subcommand(args: &[OsString]) -> Option<Result<(), String>> {
    let command = command(args)?;
    Some(match command {
        Command::Thumbnail => run(&args[1..]),
        Command::Preview => run_preview(&args[1..]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../player-media/tests/fixtures").join(name)
    }

    #[test]
    fn thumbnail_is_a_bounded_ppm_of_the_first_video_frame() {
        let image = ppm(&fixture("picture-mpeg4.mp4"), &Size { width: 144, height: 88 }).expect("video thumbnail");
        assert!(image.starts_with(b"P6\n64 48\n255\n"), "{}", String::from_utf8_lossy(&image[..image.len().min(16)]));
        assert!(image.len() <= 144 * 88 * 3 + 32);
        assert!(image["P6\n64 48\n255\n".len()..].iter().any(|pixel| *pixel != 0));
    }

    #[test]
    fn thumbnail_applies_video_rotation_and_pixel_aspect() {
        let image = ppm(&fixture("geometry-rotated.mp4"), &Size { width: 32, height: 24 }).expect("rotated video thumbnail");
        assert!(image.starts_with(b"P6\n6 24\n255\n"), "{}", String::from_utf8_lossy(&image[..image.len().min(16)]));
    }

    #[test]
    fn thumbnail_rejects_audio_only_media() {
        assert!(ppm(&fixture("joined.mp3"), &Size { width: 144, height: 88 }).is_err());
    }

    #[test]
    fn thumbnail_rejects_directories_before_opening_them_as_media() {
        assert_eq!(ppm(&fixture("."), &Size { width: 144, height: 88 }), Err("media input is not a regular file".to_owned()));
    }

    #[test]
    fn command_requires_one_path_after_separator_and_bounded_dimensions() {
        let path = OsString::from("clip.mkv");
        assert!(parse(&[OsString::from("--width=513"), OsString::from("--"), path.clone()], DEFAULT_WIDTH, DEFAULT_HEIGHT).is_err());
        assert!(parse(&[OsString::from("--"), path.clone(), path], DEFAULT_WIDTH, DEFAULT_HEIGHT).is_err());
    }

    #[test]
    fn only_the_two_media_commands_select_frame_output() {
        assert!(matches!(command(&[OsString::from("thumbnail")]), Some(Command::Thumbnail)));
        assert!(matches!(command(&[OsString::from("preview")]), Some(Command::Preview)));
        assert!(command(&[OsString::from("movie.mkv")]).is_none());
    }

    struct CloseAfterFrame {
        bytes: Vec<u8>,
    }

    impl Write for CloseAfterFrame {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::from(io::ErrorKind::BrokenPipe))
        }
    }

    #[test]
    fn preview_stops_when_its_consumer_closes_the_pipe() {
        let mut output = CloseAfterFrame { bytes: Vec::new() };
        assert_eq!(
            preview_to(&fixture("picture-mpeg4.mp4"), &Size { width: 64, height: 48 }, &mut output),
            Ok(())
        );
        assert!(output.bytes.starts_with(b"P6\n64 48\n255\n"));
        assert_eq!(output.bytes.len(), "P6\n64 48\n255\n".len() + 64 * 48 * 3);
    }
}
