//! Font dell'interfaccia per le lingue internazionali.
//!
//! I font inclusi in egui coprono sostanzialmente solo il latino: senza fallback
//! i caratteri cirillici, greci, arabi, devanagari e CJK verrebbero disegnati come
//! quadratini. Qui si chiedono a fontconfig i font di sistema per ogni scrittura e li
//! si aggiunge in coda alle famiglie `Proportional` e `Monospace`: egui prova i font
//! nell'ordine della lista e usa il primo font che contiene il glifo, quindi l'ordine
//! preserva emoji e font latini già presenti. Se fontconfig non è disponibile si
//! usano i percorsi Debian più comuni; una lingua senza font disponibile non blocca
//! l'avvio dell'applicazione.
//!
//! Prima di registrare un font in `FontDefinitions` i byte vengono validati con lo
//! stesso parser usato da egui (`ab_glyph`): su alcune derivate Debian, ad esempio
//! MX Linux, `fc-match` può restituire un file bitmap o corrotto e `set_fonts` va in
//! panic con `InvalidFont`. Un candidato non valido viene scartato e si prova il
//! successivo, senza mai propagare il panic.

use eframe::egui::{Context, FontData, FontDefinitions, FontFamily};
use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

/// Tag interno, query fontconfig, indice della faccia nei file `.ttc` (CJK).
const SCRIPTS: &[(&str, &str, u32)] = &[
    ("latin-ext", "sans-serif:lang=pl", 0),
    ("cyrillic", "sans-serif:lang=ru", 0),
    ("greek", "sans-serif:lang=el", 0),
    ("arabic", "sans-serif:lang=ar", 0),
    ("devanagari", "sans-serif:lang=hi", 0),
    ("cjk-sc", "sans-serif:lang=zh-cn", 2),
    ("cjk-jp", "sans-serif:lang=ja", 0),
    ("cjk-kr", "sans-serif:lang=ko", 1),
];

/// Percorsi usati quando `fc-match` non è installato o non trova nulla.
const GENERIC: &[&str] = &[
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/liberation2/LiberationSans-Regular.ttf",
    "/usr/share/fonts/truetype/freefont/FreeSans.ttf",
];
const ARABIC: &[&str] = &[
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansArabic-Regular.ttf",
    "/usr/share/fonts/truetype/freefont/FreeSans.ttf",
];
const DEVANAGARI: &[&str] = &[
    "/usr/share/fonts/truetype/lohit-devanagari/Lohit-Devanagari.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansDevanagari-Regular.ttf",
];
const CJK_SC: &[&str] = &[
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    "/usr/share/fonts/truetype/arphic/uming.ttc",
];
const CJK_JP: &[&str] = &[
    "/usr/share/fonts/truetype/vlgothic/VL-Gothic-Regular.ttf",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
];
const CJK_KR: &[&str] = &[
    "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
];

/// Estensioni di font che egui non sa disegnare (bitmap o archivi compressi).
const UNSUPPORTED_EXTENSIONS: &[&str] = &[
    "pcf", "bdf", "gz", "xz", "bz2", "zip", "pfa", "pfb", "dfont",
];

fn extension(path: &str) -> String {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// `true` per i file che egui non può caricare anche se i byte sembrassero validi.
fn is_unsupported_font_path(path: &str) -> bool {
    let ext = extension(path);
    UNSUPPORTED_EXTENSIONS.iter().any(|unsupported| *unsupported == ext)
}

fn is_font_collection(path: &str) -> bool {
    matches!(extension(path).as_str(), "ttc" | "otc")
}

/// L'indice di una faccia ha senso solo per le collezioni `.ttc`/`.otc`.
fn font_index_for_path(path: &str, ttc_index: u32) -> u32 {
    if is_font_collection(path) {
        ttc_index
    } else {
        0
    }
}

/// Valida i byte con lo stesso parser usato da `epaint` (ab_glyph/ttf-parser).
pub fn font_bytes_are_valid(bytes: &[u8], index: u32) -> bool {
    ab_glyph::FontRef::try_from_slice_and_index(bytes, index).is_ok()
}

fn first_existing(paths: &[&'static str]) -> Option<&'static str> {
    paths.iter().copied().find(|p| Path::new(p).is_file())
}

fn from_fontconfig(query: &str) -> Option<String> {
    let out = Command::new("fc-match")
        .arg("-f")
        .arg("%{file}")
        .arg(query)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path.is_empty() || !Path::new(&path).is_file() {
        return None;
    }
    Some(path)
}

fn fallback_paths(tag: &str) -> &'static [&'static str] {
    match tag {
        "arabic" => ARABIC,
        "devanagari" => DEVANAGARI,
        "cjk-sc" => CJK_SC,
        "cjk-jp" => CJK_JP,
        "cjk-kr" => CJK_KR,
        _ => GENERIC,
    }
}

/// Candidati in ordine di preferenza: prima fontconfig, poi i percorsi Debian.
fn font_candidates(tag: &str, query: &str) -> Vec<String> {
    let mut paths = Vec::new();
    if let Some(path) = from_fontconfig(query) {
        paths.push(path);
    }
    for path in fallback_paths(tag) {
        if !paths.iter().any(|candidate| candidate == path) {
            paths.push((*path).to_string());
        }
    }
    paths
}

/// Aggiunge un file di font a una famiglia, ma solo se i byte sono validi.
/// Restituisce `true` quando il font è stato registrato.
fn add_font(
    fonts: &mut FontDefinitions,
    seen: &mut HashSet<(String, u32)>,
    name: &str,
    path: &str,
    index: u32,
) -> bool {
    if is_unsupported_font_path(path) {
        return false;
    }
    if !seen.insert((path.to_string(), index)) {
        return false;
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(_) => return false,
    };
    if !font_bytes_are_valid(&bytes, index) {
        return false;
    }
    let mut data = FontData::from_owned(bytes);
    data.index = index;
    fonts.font_data.insert(name.to_string(), data);
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        let key = family;
        match fonts.families.get_mut(&key) {
            Some(list) => {
                if !list.iter().any(|n| n == name) {
                    list.push(name.to_string());
                }
            }
            None => {
                fonts.families.insert(key, vec![name.to_string()]);
            }
        }
    }
    true
}

/// Installa i fallback UTF-8. Da chiamare una sola volta, prima del primo frame.
pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let mut seen = HashSet::new();
    for &(tag, query, ttc_index) in SCRIPTS {
        for path in font_candidates(tag, query) {
            let index = font_index_for_path(&path, ttc_index);
            let name = format!("debutility-intl-{tag}-{index}");
            if add_font(&mut fonts, &mut seen, &name, &path, index) {
                break;
            }
        }
    }
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_non_validi_vengono_scartati_senza_panic() {
        for bytes in [
            b"".as_slice(),
            b"non sono un font".as_slice(),
            &[0u8; 64][..],
            b"\x00\x01\x00\x00dati corrotti".as_slice(),
        ] {
            assert!(
                !font_bytes_are_valid(bytes, 0),
                "byte non validi accettati: {bytes:?}"
            );
        }
    }

    #[test]
    fn bitmap_e_font_compressi_sono_esclusi() {
        for path in [
            "/usr/share/fonts/X11/misc/font.pcf",
            "/usr/share/fonts/X11/misc/font.bdf",
            "/usr/share/fonts/truetype/font.ttf.gz",
            "/usr/share/fonts/truetype/font.otf.xz",
            "/usr/share/fonts/truetype/font.tar.bz2",
        ] {
            assert!(is_unsupported_font_path(path), "accettato {path}");
        }
        for path in [
            "/usr/share/fonts/truetype/NotoSans-Regular.ttf",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        ] {
            assert!(!is_unsupported_font_path(path), "rifiutato {path}");
        }
    }

    #[test]
    fn indice_ttc_applicato_solo_alle_collezioni() {
        assert_eq!(font_index_for_path("/fonts/cjk.ttc", 2), 2);
        assert_eq!(font_index_for_path("/fonts/cjk.OTC", 1), 1);
        assert_eq!(font_index_for_path("/fonts/latin.ttf", 2), 0);
    }

    #[test]
    fn font_invalido_non_finisce_in_font_definitions() {
        let tmp = crate::test_support::TempDir::new("font-invalido");
        let path = tmp.join("rotto.ttf");
        std::fs::write(&path, b"byte non validi").expect("scrivo il font di prova");
        let mut fonts = FontDefinitions::default();
        let mut seen = HashSet::new();
        let added = add_font(
            &mut fonts,
            &mut seen,
            "debutility-intl-test",
            path.to_str().expect("percorso UTF-8"),
            0,
        );
        assert!(!added, "un font invalido non deve essere registrato");
        assert!(!fonts.font_data.contains_key("debutility-intl-test"));
        assert!(!fonts
            .families
            .values()
            .flatten()
            .any(|name| name == "debutility-intl-test"));
    }
}
