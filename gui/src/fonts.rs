//! Fonts: the ones macOS itself uses. SF Pro for Latin text, PingFang SC for Chinese, SF Mono
//! for code, plus Phosphor for icons. A `semibold` family pairs SF at weight 590 with PingFang
//! SC Semibold, for titles. Elsewhere (Linux) Noto CJK and egui's own fonts stand in.
//! Font files are mapped, not read: PingFang alone is 74 MB, of which a session touches little.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{
    FontData, FontDefinitions, FontFamily, FontTweak, epaint::text::VariationCoords,
};

pub const SEMIBOLD: &str = "semibold";

/// Faces in PingFang.ttc: HK, MO, TC, SC for each weight in turn.
const PINGFANG_SC_REGULAR: u32 = 3;
const PINGFANG_SC_SEMIBOLD: u32 = 11;

pub fn semibold() -> FontFamily {
    FontFamily::Name(SEMIBOLD.into())
}

struct Candidate {
    path: PathBuf,
    /// Face within a collection (`.ttc`).
    index: u32,
}

impl Candidate {
    fn new(path: impl Into<PathBuf>, index: u32) -> Self {
        Self {
            path: path.into(),
            index,
        }
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// PingFang. Recent macOS keeps it in a downloadable asset directory whose name changes, so
/// it is looked for there first.
fn pingfang(index: u32) -> Vec<Candidate> {
    let mut out = Vec::new();
    for dir in ["/System/Library/AssetsV2", "/System/Library/Assets"] {
        let Ok(assets) = std::fs::read_dir(dir) else {
            continue;
        };
        for asset in assets.flatten() {
            if !asset
                .file_name()
                .to_string_lossy()
                .starts_with("com_apple_MobileAsset_Font")
            {
                continue;
            }
            for entry in std::fs::read_dir(asset.path())
                .into_iter()
                .flatten()
                .flatten()
            {
                let path = entry.path().join("AssetData/PingFang.ttc");
                if path.exists() {
                    out.push(Candidate::new(path, index));
                }
            }
        }
    }
    out.push(Candidate::new("/System/Library/Fonts/PingFang.ttc", index));
    out
}

fn cjk_regular() -> Vec<Candidate> {
    let mut out = pingfang(PINGFANG_SC_REGULAR);
    out.extend([
        Candidate::new("/System/Library/Fonts/Hiragino Sans GB.ttc", 0),
        Candidate::new("/System/Library/Fonts/STHeiti Light.ttc", 0),
        // Linux
        Candidate::new("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
        Candidate::new("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 2),
    ]);
    out
}

fn cjk_semibold() -> Vec<Candidate> {
    let mut out = pingfang(PINGFANG_SC_SEMIBOLD);
    out.extend([
        Candidate::new("/System/Library/Fonts/Hiragino Sans GB.ttc", 1),
        Candidate::new("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", 2),
        Candidate::new("/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc", 2),
    ]);
    out
}

fn sf() -> Vec<Candidate> {
    vec![Candidate::new("/System/Library/Fonts/SFNS.ttf", 0)]
}

fn mono() -> Vec<Candidate> {
    let maple = "MapleMono-NF-CN-Regular.ttf";
    vec![
        Candidate::new("/System/Library/Fonts/SFNSMono.ttf", 0),
        Candidate::new(home().join("Library/Fonts").join(maple), 0),
        Candidate::new(PathBuf::from("/Library/Fonts").join(maple), 0),
        Candidate::new(home().join(".local/share/fonts").join(maple), 0),
    ]
}

/// The file's bytes for the lifetime of the process.
fn map(path: &Path) -> Option<&'static [u8]> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: system and user font files are not rewritten while we run; if one were, glyphs
    // would come out wrong but memory stays valid (the mapping is private and read-only).
    let mmap = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    Some(Box::leak(Box::new(mmap)))
}

fn load(candidates: Vec<Candidate>) -> Option<FontData> {
    candidates.into_iter().find_map(|c| {
        let bytes = map(&c.path)?;
        let mut data = FontData::from_static(bytes);
        data.index = c.index;
        Some(data)
    })
}

/// SF at a weight on its `wght` axis (400 regular, 590 semibold).
fn sf_at(data: &FontData, weight: f32) -> FontData {
    let mut data = data.clone();
    data.tweak = FontTweak {
        coords: VariationCoords::new([(b"wght", weight)]),
        ..data.tweak
    };
    data
}

pub fn definitions() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    let defaults = fonts.families[&FontFamily::Proportional].clone();

    let mut proportional = Vec::new();
    let mut bold = Vec::new();
    if let Some(sf) = load(sf()) {
        fonts
            .font_data
            .insert("sf".into(), Arc::new(sf_at(&sf, 400.0)));
        fonts
            .font_data
            .insert("sf-semibold".into(), Arc::new(sf_at(&sf, 590.0)));
        proportional.push("sf".to_string());
        bold.push("sf-semibold".to_string());
    }
    if let Some(cjk) = load(cjk_regular()) {
        fonts.font_data.insert("cjk".into(), Arc::new(cjk));
        proportional.push("cjk".into());
    }
    match load(cjk_semibold()) {
        Some(cjk) => {
            fonts.font_data.insert("cjk-semibold".into(), Arc::new(cjk));
            bold.push("cjk-semibold".into());
        }
        None if proportional.contains(&"cjk".to_string()) => bold.push("cjk".into()),
        None => {}
    }
    // egui's own fonts (and the icons) after: they fill in emoji and symbols.
    let fallback: Vec<String> = defaults
        .into_iter()
        .filter(|f| !proportional.contains(f))
        .collect();
    proportional.extend(fallback.iter().cloned());
    bold.extend(fallback.iter().cloned());

    let mut monospace = Vec::new();
    if let Some(mono) = load(mono()) {
        fonts.font_data.insert("mono".into(), Arc::new(mono));
        monospace.push("mono".to_string());
    }
    monospace.extend(fonts.families[&FontFamily::Monospace].iter().cloned());
    // Chinese in code and tool output.
    if proportional.contains(&"cjk".to_string()) {
        monospace.push("cjk".into());
    }
    monospace.push("phosphor".into());

    fonts
        .families
        .insert(FontFamily::Proportional, proportional);
    fonts.families.insert(semibold(), bold);
    fonts.families.insert(FontFamily::Monospace, monospace);
    fonts
}
