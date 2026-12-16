//! The complete egui fonts, compressed at build time and shared by all windows.
//!
//! All font bytes are `'static`: egui copies owned font data every time a
//! context builds its fonts, which for the system CJK font (about 20 MB)
//! meant one private copy per window plus ours.
use egui::{FontData, FontDefinitions, FontFamily, FontTweak};
use std::{
    io::Read,
    path::PathBuf,
    sync::{Arc, LazyLock},
};

pub(crate) fn definitions() -> FontDefinitions {
    static FONTS: LazyLock<FontDefinitions> = LazyLock::new(|| {
        let mut fonts = FontDefinitions::empty();
        // Keep egui 0.36.1's exact font set, fallback order and emoji metrics.
        // Font sources and licenses come from epaint_default_fonts of that version.
        macro_rules! font {
            ($name:literal, $scale:expr) => {{
                let mut bytes = Vec::new();
                flate2::read::ZlibDecoder::new(
                    include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".zlib")).as_slice(),
                )
                .read_to_end(&mut bytes)
                .expect("invalid bundled font");
                // Decompressed once per process and kept for its lifetime.
                let bytes: &'static [u8] = Vec::leak(bytes);
                fonts.font_data.insert(
                    $name.into(),
                    Arc::new(FontData::from_static(bytes).tweak(FontTweak {
                        scale: $scale,
                        ..Default::default()
                    })),
                );
            }};
        }
        font!("Hack", 1.0);
        font!("Ubuntu-Light", 1.0);
        font!("NotoEmoji-Regular", 0.81);
        font!("emoji-icon-font", 0.90);
        fonts.families.insert(
            FontFamily::Monospace,
            [
                "Hack",
                "Ubuntu-Light",
                "NotoEmoji-Regular",
                "emoji-icon-font",
            ]
            .map(String::from)
            .into(),
        );
        fonts.families.insert(
            FontFamily::Proportional,
            ["Ubuntu-Light", "NotoEmoji-Regular", "emoji-icon-font"]
                .map(String::from)
                .into(),
        );
        fonts
    });
    FONTS.clone()
}

struct SystemCjkFont {
    path: PathBuf,
    map: memmap2::Mmap,
    index: u32,
    y_offset_factor: f32,
}

/// The system CJK font, mapped once per process: its pages belong to the
/// file (shared, read on demand), not to the process's private memory.
#[cfg(windows)]
fn system_cjk() -> Option<&'static SystemCjkFont> {
    static FONT: LazyLock<Option<SystemCjkFont>> = LazyLock::new(|| {
        let directory = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
            .join("Fonts");
        ["msyh.ttc", "msyhbd.ttc", "simhei.ttf", "simsun.ttc"]
            .into_iter()
            .find_map(|name| {
                let path = directory.join(name);
                let file = std::fs::File::open(&path).ok()?;
                // SAFETY: Windows keeps an installed font file in use; the
                // mapping is read-only and lives as long as the process.
                let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
                Some(SystemCjkFont {
                    path,
                    map,
                    index: 0,
                    y_offset_factor: 0.0,
                })
            })
    });
    FONT.as_ref()
}

/// Find a specific face index inside a TrueType/OpenType Collection (`.ttc`) by
/// inspecting each face's `name` table (name ID 4 = Full Font Name).
#[cfg(target_os = "macos")]
fn ttc_face_index(bytes: &[u8], preferred_names: &[&str]) -> u32 {
    if bytes.len() < 12 || &bytes[..4] != b"ttcf" {
        return 0;
    }
    let read_u16 = |off: usize| -> Option<u16> {
        let slice = bytes.get(off..off + 2)?;
        Some(u16::from_be_bytes([slice[0], slice[1]]))
    };
    let read_u32 = |off: usize| -> Option<u32> {
        let slice = bytes.get(off..off + 4)?;
        Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
    };
    let Some(num_fonts) = read_u32(8) else {
        return 0;
    };
    let count = (num_fonts as usize).min(64);
    let mut face_names = Vec::with_capacity(count);
    for i in 0..count {
        let Some(face_off) = read_u32(12 + i * 4).map(|v| v as usize) else {
            break;
        };
        let Some(num_tables) = read_u16(face_off + 4).map(usize::from) else {
            face_names.push(String::new());
            continue;
        };
        let mut full_name = String::new();
        for t in 0..num_tables {
            let entry = face_off + 12 + t * 16;
            if bytes.get(entry..entry + 4) != Some(b"name") {
                continue;
            }
            let Some(name_off) = read_u32(entry + 8).map(|v| v as usize) else {
                break;
            };
            let Some(rec_count) = read_u16(name_off + 2).map(usize::from) else {
                break;
            };
            let Some(str_off) = read_u16(name_off + 4).map(usize::from) else {
                break;
            };
            let mut fallback_mac = String::new();
            for r in 0..rec_count {
                let rec = name_off + 6 + r * 12;
                let (Some(pid), Some(eid), Some(lid), Some(nid), Some(len), Some(off)) = (
                    read_u16(rec),
                    read_u16(rec + 2),
                    read_u16(rec + 4),
                    read_u16(rec + 6),
                    read_u16(rec + 8).map(usize::from),
                    read_u16(rec + 10).map(usize::from),
                ) else {
                    break;
                };
                if nid != 4 {
                    continue;
                }
                let start = name_off + str_off + off;
                let Some(raw) = bytes.get(start..start + len) else {
                    continue;
                };
                if pid == 3 && eid == 1 && lid == 0x0409 && raw.len() % 2 == 0 {
                    let units: Vec<u16> = raw
                        .chunks_exact(2)
                        .map(|c| u16::from_be_bytes([c[0], c[1]]))
                        .collect();
                    full_name = String::from_utf16_lossy(&units);
                    break;
                } else if pid == 1 && eid == 0 && fallback_mac.is_empty() {
                    fallback_mac = raw.iter().map(|&b| b as char).collect();
                }
            }
            if full_name.is_empty() {
                full_name = fallback_mac;
            }
            break;
        }
        face_names.push(full_name);
    }
    for wanted in preferred_names {
        if let Some(idx) = face_names
            .iter()
            .position(|name| name.eq_ignore_ascii_case(wanted))
        {
            return idx as u32;
        }
    }
    for wanted in preferred_names {
        if let Some(idx) = face_names.iter().position(|name| name.contains(wanted)) {
            return idx as u32;
        }
    }
    0
}

#[cfg(target_os = "macos")]
fn macos_pingfang_paths() -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from("/System/Library/Fonts/PingFang.ttc")];
    if let Ok(assets) = std::fs::read_dir("/System/Library/AssetsV2") {
        for entry in assets.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !name.starts_with("com_apple_MobileAsset_Font") {
                continue;
            }
            if let Ok(sub) = std::fs::read_dir(entry.path()) {
                for asset in sub.flatten() {
                    let candidate = asset.path().join("AssetData/PingFang.ttc");
                    if candidate.is_file() {
                        paths.push(candidate);
                    }
                }
            }
        }
    }
    paths
}

#[cfg(target_os = "macos")]
fn system_cjk() -> Option<&'static SystemCjkFont> {
    static FONT: LazyLock<Option<SystemCjkFont>> = LazyLock::new(|| {
        // PingFang SC Regular (asc=1.060, desc=-0.340, gap=0) aligns within 0.03px of
        // Ubuntu-Light under epaint 0.36's valign-centered baseline calculation.
        // Hiragino Sans GB W3 has line_gap=500 which shifts CJK upward by ~0.22em unless compensated.
        let mut candidates: Vec<(PathBuf, &[&str], f32)> = macos_pingfang_paths()
            .into_iter()
            .map(|p| (p, &["PingFang SC Regular", "PingFang SC"][..], 0.0))
            .collect();
        candidates.extend([
            (
                PathBuf::from("/System/Library/Fonts/STHeiti Medium.ttc"),
                &["Heiti SC Medium", "STHeiti"][..],
                0.012,
            ),
            (
                PathBuf::from("/System/Library/Fonts/STHeiti Light.ttc"),
                &["Heiti SC Light", "STHeiti"][..],
                0.012,
            ),
            (
                PathBuf::from("/System/Library/Fonts/Hiragino Sans GB.ttc"),
                &["Hiragino Sans GB W3"][..],
                0.22,
            ),
            (
                PathBuf::from("/System/Library/Fonts/Supplemental/Songti.ttc"),
                &["Songti SC Regular"][..],
                0.0,
            ),
            (
                PathBuf::from("/System/Library/Fonts/Supplemental/Arial Unicode.ttf"),
                &[][..],
                0.0,
            ),
        ]);
        candidates
            .into_iter()
            .find_map(|(path, preferred, y_offset_factor)| {
                let file = std::fs::File::open(&path).ok()?;
                // SAFETY: System fonts under /System/Library are immutable on the
                // sealed macOS system volume / read-only asset bundle for process lifetime.
                let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
                let index = ttc_face_index(&map, preferred);
                Some(SystemCjkFont {
                    path,
                    map,
                    index,
                    y_offset_factor,
                })
            })
    });
    FONT.as_ref()
}

#[cfg(target_os = "macos")]
pub(crate) fn has_system_cjk() -> bool {
    system_cjk().is_some()
}

pub(crate) fn install(ctx: &egui::Context) {
    let mut fonts = definitions();
    if let Some(cjk) = system_cjk() {
        let name = "system-cjk".to_owned();
        let mut data = FontData::from_static(&cjk.map[..]);
        data.index = cjk.index;
        if cjk.y_offset_factor != 0.0 {
            data = data.tweak(FontTweak {
                y_offset_factor: cjk.y_offset_factor,
                ..Default::default()
            });
        }
        fonts.font_data.insert(name.clone(), Arc::new(data));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.entry(family).or_default().push(name.clone());
        }
        tracing::debug!(
            path = %cjk.path.display(),
            face_index = cjk.index,
            y_offset_factor = cjk.y_offset_factor,
            "installed system CJK font"
        );
    } else {
        tracing::warn!("no system CJK font found; non-Latin labels may be unavailable");
    }
    ctx.set_fonts(fonts);
    ctx.request_repaint();
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn macos_system_cjk_resolves_aligned_font() {
        let cjk = system_cjk().expect("macOS should resolve a system CJK font");
        assert!(!cjk.map.is_empty());
        if cjk.path.file_name().and_then(|n| n.to_str()) == Some("PingFang.ttc") {
            assert_eq!(cjk.y_offset_factor, 0.0);
            // Index 0 in macOS PingFang.ttc is PingFang HK Regular; SC Regular is non-zero.
            assert!(cjk.index > 0, "expected PingFang SC Regular face index, got 0");
        }
    }

    #[test]
    fn ttc_face_index_handles_invalid_bytes_safely() {
        assert_eq!(ttc_face_index(b"", &["PingFang SC Regular"]), 0);
        assert_eq!(ttc_face_index(b"ttcf\x00\x01\x00\x00\x00\x00\x00\x05", &["PingFang SC Regular"]), 0);
    }
}
