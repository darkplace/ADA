//! Local target identification and legacy engine catalog.

use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

use ada_domain::{Goal, MachineFamily, TargetKind};

// Includes the last SNES title the detector inspects.
const HEADER_BYTES: usize = 0xffc0 + 21;

pub(crate) fn console_format(head: &[u8]) -> Option<MachineFamily> {
    use MachineFamily::*;
    if head.len() < 16 {
        return None;
    }
    if head.starts_with(b"NES\x1a") {
        return Some(Nes);
    }
    if head.len() >= 0x150 && head[0x104..].starts_with(b"\xce\xed\x66\x66") {
        return Some(Gb);
    }
    if head[..16].windows(4).any(|window| window == b"SEGA") {
        return Some(Genesis);
    }
    if head.starts_with(&0x080240ea_u32.to_le_bytes()) {
        return Some(Gba);
    }
    if head.starts_with(&0x80371240_u32.to_be_bytes()) {
        return Some(N64);
    }
    [0x7fc0, 0xffc0, 0x81c0]
        .into_iter()
        .any(|offset| {
            head.get(offset..offset + 21).is_some_and(|title| {
                title
                    .iter()
                    .all(|&byte| byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'.'))
                    && title.iter().any(|&byte| byte != b' ')
            })
        })
        .then_some(Snes)
}

fn console_extension(ext: &str) -> Option<MachineFamily> {
    use MachineFamily::*;
    Some(match ext {
        "nes" => Nes,
        "sfc" | "smc" => Snes,
        "gb" | "gbc" => Gb,
        "md" | "gen" => Genesis,
        "gba" => Gba,
        "n64" | "z64" => N64,
        _ => return None,
    })
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn is_dotnet(head: &[u8]) -> bool {
    let Some(pe) = head.get(0x3c..0x40) else {
        return false;
    };
    let Ok(pe_bytes): Result<[u8; 4], _> = pe.try_into() else {
        return false;
    };
    let pe = u32::from_le_bytes(pe_bytes) as usize;
    let Some(header) = head.get(pe..) else {
        return false;
    };
    if !header.starts_with(b"PE\0\0") {
        return false;
    }
    let directories = match header.get(24..26) {
        Some([0x0b, 0x02]) => 24 + 112,
        Some([0x0b, 0x01]) => 24 + 96,
        _ => return false,
    };
    let clr = directories + 14 * 8;
    header
        .get(clr..clr + 8)
        .is_some_and(|entry| entry[..4] != [0; 4] && entry[4..] != [0; 4])
}

fn kind_of(ext: &str, head: &[u8]) -> (TargetKind, Option<MachineFamily>) {
    use TargetKind::{
        Android, Archive, Console, Dotnet, Electron, Elf, File, Firmware, Javascript, Macho, Pe,
    };
    if let Some(family) = console_format(head).or_else(|| console_extension(ext)) {
        return (Console, Some(family));
    }
    let kind = match ext {
        "apk" | "xapk" | "apks" | "aab" | "apkm" => Android,
        "asar" => Electron,
        _ if head.starts_with(b"\x7fELF") => Elf,
        _ if head.starts_with(b"MZ") => {
            if is_dotnet(head) {
                Dotnet
            } else {
                Pe
            }
        }
        _ if matches!(
            head.get(..4),
            Some([0xfe, 0xed, 0xfa, 0xce | 0xcf] | [0xce | 0xcf, 0xfa, 0xed, 0xfe])
        ) || (head.starts_with(b"\xca\xfe\xba\xbe") && ext != "class") =>
        {
            Macho
        }
        "js" | "mjs" | "cjs" => Javascript,
        "zip" | "jar" | "ipa" | "tar" | "gz" | "tgz" | "xz" | "7z" | "rar" | "zst" => Archive,
        _ if [b"PK\x03\x04", b"\xfd7zX", b"7z\xbc\xaf", b"Rar!"]
            .iter()
            .any(|magic| head.starts_with(*magic))
            || head.starts_with(b"\x1f\x8b") =>
        {
            Archive
        }
        "bin" | "img" | "fw" | "hex" | "dfu" | "rom" | "elf32" => Firmware,
        _ => File,
    };
    (kind, None)
}

pub(crate) fn file_kind(path: &Path) -> io::Result<(TargetKind, Option<MachineFamily>)> {
    let mut head = Vec::new();
    File::open(path)?
        .take(HEADER_BYTES as u64)
        .read_to_end(&mut head)?;
    Ok(kind_of(&extension(path), &head))
}

pub(crate) fn folder_kind(path: &Path) -> TargetKind {
    if path.join("resources/app.asar").exists() || path.join("app.asar").exists() {
        TargetKind::Electron
    } else if path.join("package.json").exists() {
        TargetKind::Javascript
    } else {
        TargetKind::Folder
    }
}

/// Recovers the family from metadata when the bytes do not already identify one.
pub(crate) fn family_of(kind: TargetKind, path: &Path, goal: Goal) -> Option<MachineFamily> {
    use MachineFamily::*;
    if matches!(kind, TargetKind::None | TargetKind::Url) {
        return None;
    }
    if matches!(
        kind,
        TargetKind::File | TargetKind::Firmware | TargetKind::Console
    ) && let Some(family) = console_extension(&extension(path))
    {
        return Some(family);
    }
    if kind == TargetKind::Archive {
        let name = path.file_name()?.to_str()?.to_ascii_lowercase();
        let words = || name.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_');
        if let Some(family) = [
            (
                Cps2,
                &["cps2", "ssf2", "vsav", "mvsc", "ddsom", "xmvsf", "sfa"][..],
            ),
            (
                Cps1,
                &[
                    "cps1", "sf2", "ffight", "dino", "knights", "captcomm", "wof",
                ],
            ),
            (NeoGeo, &["neogeo", "mvs", "aes", "mslug", "samsho"]),
            (
                System16,
                &[
                    "system16", "sys16", "shinobi", "goldnaxe", "altbeast", "outrun",
                ],
            ),
        ]
        .into_iter()
        .find_map(|(family, aliases)| {
            words()
                .any(|word| {
                    aliases.contains(&word)
                        || (family == Cps2
                            && matches!(word.as_bytes(), [b's', b'f', b'a', b'0'..=b'9']))
                        || (family == NeoGeo
                            && matches!(word.as_bytes(), [b'k', b'o', b'f', b'0'..=b'9']))
                })
                .then_some(family)
        }) {
            return Some(family);
        }
        return (goal == Goal::Recomp).then_some(Arcade);
    }
    match kind {
        TargetKind::Dotnet => Some(Dotnet),
        TargetKind::Elf | TargetKind::Pe | TargetKind::Macho => Some(X86),
        TargetKind::Android => Some(Arm),
        _ => None,
    }
}

/// The same lines the legacy target selector offers.
pub(crate) fn engines(kind: TargetKind) -> &'static [&'static str] {
    use TargetKind::*;
    match kind {
        None => &[],
        Android => &[
            "REA Android tools",
            "JADX",
            "Apktool",
            "Ghidra for native libraries",
        ],
        Elf | Pe | Macho => &["REA native tools", "Ghidra"],
        Dotnet => &["REA managed .NET tools"],
        Electron => &["REA JavaScript and Electron tools"],
        Javascript => &["REA JavaScript tools"],
        Archive => &["REA artifact inventory"],
        Firmware => &["REA firmware tools", "Ghidra"],
        Console => &[
            "The console's own disassembly and cartridge layout tools",
            "Ghidra with the console's processor module",
        ],
        Folder => &["REA routes each file it finds"],
        Url => &["URL fetch"],
        File => &["REA routes the file by its content"],
    }
}

