use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use super::{Request, State, VIDEO};

pub(super) fn capture(
    request: &Request,
    html: &Path,
    directory: &Path,
    state: &State,
    on_line: impl FnMut(&str),
) -> Result<(), String> {
    let executable = crate::platform::process::require_program("ada-render", "Video frame rendering")?;
    let mut command = Command::new(executable);
    command.arg(html).arg(directory).args([
        "--fps",
        &request.fps.to_string(),
        "--frames",
        &request.frames.to_string(),
    ]);
    run(&mut command, render_label(), directory, state, on_line)
}

fn render_label() -> &'static str {
    #[cfg(target_os = "linux")]
    {
        "ada-render (WebKitGTK 4.1)"
    }
    #[cfg(target_os = "macos")]
    {
        "ada-render (WKWebView)"
    }
    #[cfg(target_os = "windows")]
    {
        "ada-render (WebView2)"
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        "ada-render"
    }
}

pub(super) fn encode(request: &Request, directory: &Path, state: &State) -> Result<(), String> {
    let ffmpeg = crate::platform::process::require_program("ffmpeg", "Video encoding")?;
    let mut command = Command::new(ffmpeg);
    command.current_dir(directory).args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-n",
        "-f",
        "image2",
        "-framerate",
        &request.fps.to_string(),
        "-start_number",
        "1",
        "-i",
        "frame-%04d.png",
        "-frames:v",
        &request.frames.to_string(),
        "-c:v",
        "libvpx-vp9",
        "-pix_fmt",
        "yuv420p",
        "-an",
        VIDEO,
    ]);
    run(
        &mut command,
        "FFmpeg with libvpx-vp9",
        directory,
        state,
        |_| {},
    )
}

/// One process group per tool. Cancellation and any I/O error kill and reap it on the worker.
struct Running(Option<Child>);

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            crate::platform::process::kill_process_group(child.id());
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn run(
    command: &mut Command,
    name: &str,
    directory: &Path,
    state: &State,
    mut on_line: impl FnMut(&str),
) -> Result<(), String> {
    state.check()?;
    let describe = |err: io::Error| format!("{name}: {err}");
    let mut stderr = tempfile::tempfile_in(directory).map_err(describe)?;
    crate::platform::process::set_new_process_group(command);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(stderr.try_clone().map_err(describe)?)
        .spawn()
        .map_err(describe)?;
    let Some(mut stdout) = child.stdout.take() else {
        let _ = Running(Some(child));
        return Err(format!("{name}: stdout pipe unavailable"));
    };
    let mut running = Running(Some(child));
    crate::platform::fs::set_nonblocking(&stdout).map_err(describe)?;

    let mut line = Vec::new();
    let mut buf = [0; 4096];
    let mut status: Option<std::process::ExitStatus> = None;
    loop {
        state.check()?;
        match stdout.read(&mut buf) {
            Ok(0) => {}
            Ok(read) => {
                for &byte in &buf[..read] {
                    if byte == b'\n' {
                        on_line(&String::from_utf8_lossy(&line));
                        line.clear();
                    } else {
                        line.push(byte);
                        if line.len() > 4096 {
                            return Err(format!("{name}: oversized progress line"));
                        }
                    }
                }
                continue;
            }
            Err(err) if crate::platform::fs::is_would_block(&err) => {}
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(describe(err)),
        }
        if let Some(status) = status {
            if status.success() {
                return Ok(());
            }
            stderr.seek(SeekFrom::Start(0)).map_err(describe)?;
            let mut details = Vec::new();
            stderr
                .take(8192)
                .read_to_end(&mut details)
                .map_err(describe)?;
            let details = String::from_utf8_lossy(&details);
            return Err(format!("{name} exited with {status}: {}", details.trim()));
        }
        let Some(child) = running.0.as_mut() else {
            return Err(format!("{name}: child handle missing"));
        };
        if let Some(exit) = child.try_wait().map_err(describe)? {
            // Read once more after exit to collect any progress written between read and wait.
            status = Some(exit);
            running.0 = None;
        } else {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}
