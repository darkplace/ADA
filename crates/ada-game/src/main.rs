
mod export;
mod game;
mod level;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

enum Mode {
    Play,
    Export(PathBuf),
}

fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<(Mode, PathBuf), &'static str> {
    match args.into_iter().collect::<Vec<_>>().as_slice() {
        [level] if level != "--export" => Ok((Mode::Play, level.into())),
        [flag, dir, level] if flag == "--export" => Ok((Mode::Export(dir.into()), level.into())),
        _ => Err("Usage: ada-game <level.json> | ada-game --export <dir> <level.json>"),
    }
}

fn run() -> Result<ExitCode, String> {
    let (mode, path) = parse_args(std::env::args_os().skip(1))?;
    let json = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let level =
        level::Level::parse(&json).map_err(|error| format!("{}: {error}", path.display()))?;
    match mode {
        Mode::Play => {
            let status = game::run(level);
            Ok(ExitCode::from(match status {
                bevy::prelude::AppExit::Success => 0,
                bevy::prelude::AppExit::Error(code) => code.get(),
            }))
        }
        Mode::Export(dir) => {
            export::write(&dir, &json).map_err(|error| format!("{}: {error}", dir.display()))?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(status) => status,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

