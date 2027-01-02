//! The faces titles are set in: the three shipped with the editor, or any installed on the
//! computer; and, for a character the chosen face does not have (an arrow, a tick, a letter of
//! another script), an installed face that does.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use ab_glyph::{Font, FontArc, FontRef, FontVec};
use cannotcut_timeline::TitleFont;
use fontdb::{Database, FaceInfo, ID, Stretch, Style};

/// Tried first for a character the chosen face lacks, in this order: broad faces that come with
/// Windows, then those for symbols and for other scripts. Any other installed face after them.
const FALLBACKS: [&str; 16] = [
    "Segoe UI",
    "Segoe UI Symbol",
    "Segoe UI Emoji",
    "Arial",
    "Nirmala UI",
    "Ebrima",
    "Gadugi",
    "Leelawadee UI",
    "Microsoft YaHei",
    "Microsoft JhengHei",
    "Yu Gothic",
    "Malgun Gothic",
    "Microsoft Himalaya",
    "Mongolian Baiti",
    "Segoe UI Historic",
    "Cambria Math",
];

/// The faces installed on this computer, looked through once, when first needed.
fn database() -> &'static Database {
    static DATABASE: OnceLock<Database> = OnceLock::new();
    DATABASE.get_or_init(|| {
        let mut database = Database::new();
        database.load_system_fonts();
        database
    })
}

/// Looks through the installed faces now, rather than when a title first needs them; for a
/// thread of its own as the editor starts.
pub fn warm_fonts() {
    let _ = installed_fonts();
}

/// What a face that gives no full name of its own is called: its family, then how heavy, wide
/// and slanted it is when that is not plain ("Segoe UI Bold Italic", "Bahnschrift Condensed").
fn face_name(face: &FaceInfo) -> Option<String> {
    let (family, _) = face.families.first()?;
    let mut name = family.trim().to_string();
    if name.is_empty() || name.starts_with('.') {
        return None;
    }
    let weight = match (face.weight.0 + 50) / 100 {
        0 | 1 => "Thin",
        2 => "ExtraLight",
        3 => "Light",
        4 => "",
        5 => "Medium",
        6 => "SemiBold",
        7 => "Bold",
        8 => "ExtraBold",
        _ => "Black",
    };
    let stretch = match face.stretch {
        Stretch::UltraCondensed => "UltraCondensed",
        Stretch::ExtraCondensed => "ExtraCondensed",
        Stretch::Condensed => "Condensed",
        Stretch::SemiCondensed => "SemiCondensed",
        Stretch::Normal => "",
        Stretch::SemiExpanded => "SemiExpanded",
        Stretch::Expanded => "Expanded",
        Stretch::ExtraExpanded => "ExtraExpanded",
        Stretch::UltraExpanded => "UltraExpanded",
    };
    let slant = if face.style == Style::Normal { "" } else { "Italic" };
    for word in [stretch, weight, slant] {
        // A family named for its weight already ("Arial Black") is not named for it twice.
        if !word.is_empty() && !name.split(' ').any(|part| part.eq_ignore_ascii_case(word)) {
            name.push(' ');
            name.push_str(word);
        }
    }
    Some(name)
}

/// The full name a face gives itself, in English ("Arial Narrow Bold", "Segoe UI Semibold"):
/// what Windows and other programs call it.
fn full_name(id: ID) -> Option<String> {
    database()
        .with_face_data(id, |data, index| {
            let raw = ttf_parser::RawFace::parse(data, index).ok()?;
            let table = ttf_parser::name::Table::parse(raw.table(ttf_parser::Tag::from_bytes(b"name"))?)?;
            let full = |english: bool| {
                table.names.into_iter().find_map(|name| {
                    let wanted = name.name_id == ttf_parser::name_id::FULL_NAME
                        && (!english || name.language() == fontdb::Language::English_UnitedStates);
                    wanted.then(|| name.to_string()).flatten()
                })
            };
            full(true).or_else(|| full(false))
        })
        .flatten()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty() && !name.starts_with('.'))
}

/// The installed faces, each once, by name: A to Z, and by their names in lower case.
struct Installed {
    names: Vec<String>,
    ids: HashMap<String, (ID, usize)>,
}

fn installed() -> &'static Installed {
    static INSTALLED: OnceLock<Installed> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        let mut named: Vec<(String, ID)> = database()
            .faces()
            .filter_map(|face| Some((full_name(face.id).or_else(|| face_name(face))?, face.id)))
            .collect();
        named.sort_by_key(|(name, _)| name.to_lowercase());
        named.dedup_by_key(|(name, _)| name.to_lowercase());
        let ids = named
            .iter()
            .enumerate()
            .map(|(place, (name, id))| (name.to_lowercase(), (*id, place)))
            .collect();
        Installed {
            names: named.into_iter().map(|(name, _)| name).collect(),
            ids,
        }
    })
}

/// The installed face called `name`, in any case.
fn installed_id(name: &str) -> Option<ID> {
    installed().ids.get(&name.trim().to_lowercase()).map(|(id, _)| *id)
}

/// The names of the faces installed on this computer, A to Z, each once.
pub fn installed_fonts() -> &'static [String] {
    &installed().names
}

/// The installed face called `name`, any case, as it is called.
pub fn installed_font(name: &str) -> Option<&'static str> {
    let installed = installed();
    let (_, place) = installed.ids.get(&name.trim().to_lowercase())?;
    Some(&installed.names[*place])
}

/// The installed face `id`, read in once and kept.
pub(crate) fn load(id: ID) -> Option<FontArc> {
    static LOADED: OnceLock<Mutex<HashMap<ID, Option<FontArc>>>> = OnceLock::new();
    let loaded = LOADED.get_or_init(Mutex::default);
    if let Some(font) = loaded.lock().ok()?.get(&id) {
        return font.clone();
    }
    let font = database()
        .with_face_data(id, |data, index| FontVec::try_from_vec_and_index(data.to_vec(), index).ok())
        .flatten()
        .map(FontArc::new);
    loaded.lock().ok()?.insert(id, font.clone());
    font
}

/// The faces that have emoji in colour, by what they are called on Windows and elsewhere; only
/// one that keeps them as outlines will do.
const COLORED: [&str; 3] = ["Segoe UI Emoji", "Noto Color Emoji", "Twemoji Mozilla"];

/// The installed face emoji are drawn from in colour, read in once and kept; None when there is
/// none.
pub(crate) fn color_face() -> Option<&'static (ID, rustybuzz::Face<'static>)> {
    static FACE: OnceLock<Option<(ID, rustybuzz::Face<'static>)>> = OnceLock::new();
    FACE.get_or_init(|| {
        let known = |name: &&str| {
            let named = |face: &&FaceInfo| face.families.iter().any(|(family, _)| family.eq_ignore_ascii_case(name));
            database().faces().find(named).map(|face| face.id)
        };
        COLORED.iter().filter_map(known).find_map(|id| {
            let (data, index) = database().with_face_data(id, |data, index| {
                let face = ttf_parser::Face::parse(data, index).ok()?;
                face.tables().colr.is_some().then(|| (data.to_vec(), index))
            })??;
            // As long as the program runs, which it is used for.
            Some((id, rustybuzz::Face::from_slice(Vec::leak(data), index)?))
        })
    })
    .as_ref()
}

/// The face file of one of the faces shipped with the editor, which uses them for its own
/// words too.
pub fn font_file(font: &TitleFont) -> &'static [u8] {
    match font {
        TitleFont::Antonio => include_bytes!("../../cannotcut-app/fonts/Antonio-Regular.ttf"),
        TitleFont::AntonSc => include_bytes!("../../cannotcut-app/fonts/AntonSC-Regular.ttf"),
        TitleFont::Oswald | TitleFont::Installed(_) => {
            include_bytes!("../../cannotcut-app/fonts/Oswald-Regular.ttf")
        }
    }
}

/// The face a title is set in. An installed face that is not on this computer (the project
/// was made on another) is set in Oswald, keeping its name for when the project goes back.
pub fn title_face(font: &TitleFont) -> FontArc {
    if let TitleFont::Installed(name) = font
        && let Some(face) = installed_id(name).and_then(load)
    {
        return face;
    }
    FontArc::new(FontRef::try_from_slice(font_file(font)).expect("a shipped font reads"))
}

/// Characters that are never drawn, so no face is looked for to draw them: joiners, variation
/// selectors, marks of direction.
pub(crate) fn unseen(letter: char) -> bool {
    letter.is_control()
        || letter.is_whitespace()
        || matches!(letter, '\u{200B}'..='\u{200F}' | '\u{2060}'..='\u{2064}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}')
        || ('\u{E0100}'..='\u{E01EF}').contains(&letter)
}

/// An installed face that has `letter`, and which one it is; none when no face has it. What is
/// found is kept for the next time.
pub(crate) fn fallback(letter: char) -> Option<(ID, FontArc)> {
    static FOUND: OnceLock<Mutex<HashMap<char, Option<ID>>>> = OnceLock::new();
    let found = FOUND.get_or_init(Mutex::default);
    let known = found.lock().ok()?.get(&letter).copied();
    let id = match known {
        Some(id) => id,
        None => {
            let id = find(letter);
            found.lock().ok()?.insert(letter, id);
            id
        }
    }?;
    Some((id, load(id)?))
}

/// Looks for an installed face with `letter`: those in [`FALLBACKS`] first, then the rest,
/// plain upright ones before others.
fn find(letter: char) -> Option<ID> {
    let database = database();
    let has = |id: ID| {
        database
            .with_face_data(id, |data, index| {
                FontRef::try_from_slice_and_index(data, index).is_ok_and(|font| font.glyph_id(letter).0 != 0)
            })
            .unwrap_or(false)
    };
    let plainness = |face: &FaceInfo| {
        (i32::from(face.weight.0) - 400).abs() + if face.style == Style::Normal { 0 } else { 1000 }
    };
    // A face by its full name, else the plainest of the family by that name.
    let of_family = |family: &str| {
        installed_id(family).or_else(|| {
            database
                .faces()
                .filter(|face| face.families.iter().any(|(name, _)| name.eq_ignore_ascii_case(family)))
                .min_by_key(|face| plainness(face))
                .map(|face| face.id)
        })
    };
    for id in FALLBACKS.iter().filter_map(|family| of_family(family)) {
        if has(id) {
            return Some(id);
        }
    }
    let mut rest: Vec<&FaceInfo> = database.faces().collect();
    rest.sort_by_key(|face| plainness(face));
    rest.into_iter().map(|face| face.id).find(|id| has(*id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faces_are_named_by_family_weight_and_slant() {
        let face = |family: &str, weight: u16, style: Style, stretch: Stretch| FaceInfo {
            id: ID::dummy(),
            source: fontdb::Source::Binary(std::sync::Arc::new(Vec::<u8>::new())),
            index: 0,
            families: vec![(family.to_string(), fontdb::Language::English_UnitedStates)],
            post_script_name: String::new(),
            style,
            weight: fontdb::Weight(weight),
            stretch,
            monospaced: false,
        };
        let name = |family, weight, style, stretch| face_name(&face(family, weight, style, stretch));
        assert_eq!(name("Segoe UI", 400, Style::Normal, Stretch::Normal).as_deref(), Some("Segoe UI"));
        assert_eq!(
            name("Segoe UI", 700, Style::Italic, Stretch::Normal).as_deref(),
            Some("Segoe UI Bold Italic")
        );
        assert_eq!(name("Arial Black", 900, Style::Normal, Stretch::Normal).as_deref(), Some("Arial Black"));
        assert_eq!(
            name("Bahnschrift", 350, Style::Normal, Stretch::Condensed).as_deref(),
            Some("Bahnschrift Condensed")
        );
        assert_eq!(name(".Hidden", 400, Style::Normal, Stretch::Normal), None);
    }

    #[test]
    fn what_is_never_drawn_is_not_looked_for() {
        assert!(unseen(' ') && unseen('\u{FE0F}') && unseen('\u{200D}'));
        assert!(!unseen('→') && !unseen('✓') && !unseen('A'));
    }
}
