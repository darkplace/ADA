
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::ffi::{CString, c_char, c_int};

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!("ada-render supports Linux, macOS and Windows");

#[cfg(target_os = "windows")]
mod windows_backend;

const USAGE: &str = "\
Usage: ada-render <html> <outdir> --fps N --frames N [--width W --height H] [--start N]
       ada-render --pdf <input.html> <output.pdf>";

#[cfg(target_os = "linux")]
const VIEWPORT_RANGE_ERROR: &str = "viewport exceeds the GTK size range";
#[cfg(not(target_os = "linux"))]
const VIEWPORT_RANGE_ERROR: &str = "viewport exceeds the supported size range";

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Frames(Args),
    Pdf(PdfArgs),
}

#[derive(Debug, PartialEq, Eq)]
struct PdfArgs {
    html: PathBuf,
    output: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
struct Args {
    html: PathBuf,
    outdir: PathBuf,
    fps: u32,
    frames: u32,
    width: u32,
    height: u32,
    start: u32,
}

impl Command {
    fn parse(args: impl Iterator<Item = OsString>) -> Result<Self, String> {
        let mut args = args.peekable();
        if args.peek().is_some_and(|arg| arg == "--pdf") {
            let _ = args.next();
            let html = args.next().ok_or("missing HTML file for --pdf")?.into();
            let output = args.next().ok_or("missing output PDF path for --pdf")?.into();
            if let Some(extra) = args.next() {
                return Err(format!("unexpected option {extra:?} for --pdf"));
            }
            return Ok(Self::Pdf(PdfArgs { html, output }));
        }
        Args::parse(args).map(Self::Frames)
    }

    fn run(self) -> Result<ExitCode, String> {
        match self {
            Self::Frames(args) => args.run(),
            Self::Pdf(args) => args.run(),
        }
    }
}

impl PdfArgs {
    fn run(self) -> Result<ExitCode, String> {
        let html = self
            .html
            .canonicalize()
            .map_err(|err| format!("cannot open HTML file {}: {err}", self.html.display()))?;
        if !html.is_file() {
            return Err(format!("{} is not a file", html.display()));
        }
        let output = if self.output.is_absolute() {
            self.output
        } else {
            std::env::current_dir()
                .map_err(|err| format!("cannot resolve working directory: {err}"))?
                .join(&self.output)
        };
        if let Some(parent) = output.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|err| {
                format!(
                    "cannot create output directory {}: {err}",
                    parent.display()
                )
            })?;
        }
        let status = run_pdf(&html, &output)?;
        if status != 0 {
            return Ok(ExitCode::FAILURE);
        }
        let meta = std::fs::metadata(&output)
            .map_err(|err| format!("PDF output {} was not created: {err}", output.display()))?;
        if meta.len() == 0 {
            return Err(format!("PDF output {} is empty", output.display()));
        }
        Ok(ExitCode::SUCCESS)
    }
}

impl Args {
    fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Self, String> {
        let html = args.next().ok_or("missing HTML file")?.into();
        let outdir = args.next().ok_or("missing output directory")?.into();
        let (mut fps, mut frames, mut width, mut height, mut start) =
            (None, None, None, None, None);

        while let Some(flag) = args.next() {
            let slot = match flag.to_str() {
                Some("--fps") => &mut fps,
                Some("--frames") => &mut frames,
                Some("--width") => &mut width,
                Some("--height") => &mut height,
                Some("--start") => &mut start,
                _ => return Err(format!("unknown option {flag:?}")),
            };
            if slot.is_some() {
                return Err(format!("duplicate option {flag:?}"));
            }
            *slot = Some(
                args.next()
                    .and_then(|value| value.to_str()?.parse::<u32>().ok())
                    .filter(|&value| flag == "--start" || value > 0)
                    .ok_or_else(|| format!("invalid or missing value for {flag:?}"))?,
            );
        }

        let fps = fps.ok_or("--fps is required")?;
        let frames = frames.ok_or("--frames is required")?;
        let start = start.unwrap_or(0);
        if start.checked_add(frames - 1).is_none() {
            return Err("frame index exceeds the supported range".into());
        }
        let width = width.unwrap_or(1920);
        let height = height.unwrap_or(1080);
        if width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(VIEWPORT_RANGE_ERROR.into());
        }
        Ok(Self {
            html,
            outdir,
            fps,
            frames,
            width,
            height,
            start,
        })
    }

    fn run(self) -> Result<ExitCode, String> {
        let html = self
            .html
            .canonicalize()
            .map_err(|err| format!("cannot open HTML file {}: {err}", self.html.display()))?;
        if !html.is_file() {
            return Err(format!("{} is not a file", html.display()));
        }
        std::fs::create_dir_all(&self.outdir).map_err(|err| {
            format!(
                "cannot create output directory {}: {err}",
                self.outdir.display()
            )
        })?;
        let status = run_frames(
            &html,
            &self.outdir,
            self.fps,
            self.frames,
            self.width,
            self.height,
            self.start,
        )?;
        // The Windows backend reports failures on stderr itself; the C backends do the same.
        Ok(if status == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        })
    }
}

fn run_frames(
    html: &std::path::Path,
    outdir: &std::path::Path,
    fps: u32,
    frames: u32,
    width: u32,
    height: u32,
    start: u32,
) -> Result<i32, String> {
    #[cfg(target_os = "windows")]
    {
        let _ = (html, outdir, fps, frames, width, height, start);
        Ok(windows_backend::render_frames(
            html, outdir, fps, frames, width, height, start,
        ))
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let html_c =
            CString::new(html.as_os_str().as_encoded_bytes()).map_err(|err| err.to_string())?;
        let outdir_c =
            CString::new(outdir.as_os_str().as_encoded_bytes()).map_err(|err| err.to_string())?;
        // SAFETY: `html_c` and `outdir_c` are valid, NUL-terminated C strings that remain live
        // until the synchronous backend call returns; `width` and `height` were validated to fit
        // in `c_int`.
        Ok(unsafe {
            ada_render_webkit(
                html_c.as_ptr(),
                outdir_c.as_ptr(),
                fps,
                frames,
                width as c_int,
                height as c_int,
                start,
            )
        })
    }
}

fn run_pdf(html: &std::path::Path, output: &std::path::Path) -> Result<i32, String> {
    #[cfg(target_os = "windows")]
    {
        let _ = (html, output);
        Ok(windows_backend::render_pdf(html, output))
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let html_c =
            CString::new(html.as_os_str().as_encoded_bytes()).map_err(|err| err.to_string())?;
        let output_c =
            CString::new(output.as_os_str().as_encoded_bytes()).map_err(|err| err.to_string())?;
        // SAFETY: `html_c` and `output_c` are valid, NUL-terminated C strings that remain live
        // for the full duration of the synchronous `ada_render_pdf` FFI call.
        Ok(unsafe { ada_render_pdf(html_c.as_ptr(), output_c.as_ptr()) })
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
unsafe extern "C" {
    fn ada_render_webkit(
        html: *const c_char,
        outdir: *const c_char,
        fps: u32,
        frames: u32,
        width: c_int,
        height: c_int,
        start: u32,
    ) -> c_int;
    fn ada_render_pdf(html: *const c_char, output_pdf: *const c_char) -> c_int;
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).peekable();
    if args
        .peek()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let command = match Command::parse(args) {
        Ok(command) => command,
        Err(err) => {
            eprintln!("ada-render: {err}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    command.run().unwrap_or_else(|err| {
        eprintln!("ada-render: {err}");
        ExitCode::FAILURE
    })
}

