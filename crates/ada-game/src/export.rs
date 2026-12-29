use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

const NOTICE: &str = include_str!("../LICENSES.md");

pub fn write(dir: &Path, level: &[u8]) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let name = format!("ada-game{}", std::env::consts::EXE_SUFFIX);
    let program = std::env::current_exe()?;
    let readme = format!(
        "# ADA Game\n\nRun `./{name} level.json` from this directory. On Windows use `{name} level.json`.\n\nMove with the arrow keys or WASD. Collect every item and reach the exit. Press Escape to close.\n\n{NOTICE}"
    );

    // Prepare the complete export before publishing and never replace an existing file.
    let mut binary = tempfile::NamedTempFile::new_in(dir)?;
    io::copy(&mut File::open(&program)?, &mut binary)?;
    binary
        .as_file()
        .set_permissions(fs::metadata(program)?.permissions())?;
    let mut level_file = tempfile::NamedTempFile::new_in(dir)?;
    level_file.write_all(level)?;
    let mut readme_file = tempfile::NamedTempFile::new_in(dir)?;
    readme_file.write_all(readme.as_bytes())?;

    let destinations = [
        dir.join(name),
        dir.join("level.json"),
        dir.join("README.md"),
    ];
    for (index, (file, destination)) in [binary, level_file, readme_file]
        .into_iter()
        .zip(&destinations)
        .enumerate()
    {
        if let Err(error) = file.persist_noclobber(destination) {
            for path in &destinations[..index] {
                let _ = fs::remove_file(path);
            }
            return Err(io::Error::new(
                error.error.kind(),
                format!("{}: {}", destination.display(), error.error),
            ));
        }
    }
    Ok(())
}
