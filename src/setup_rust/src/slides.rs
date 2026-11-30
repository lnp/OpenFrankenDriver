//! Slide deck selection, baked V12+ RLE binary decoder, and JSON fallback.

use std::fs;
use std::path::Path;

use crate::i18n;
use crate::json_mini;

const EMBEDDED_V12_PACK: &[u8] = include_bytes!("../../../data/showcase_v12.bin");
const V12_MAGIC: &[u8; 8] = b"OFD_V12\x02";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlideItem {
    pub id: String,
    pub title: String,
    pub quote: String,
    pub author: String,
    pub slide_file: String,
    pub kind: String,
    pub pinned: bool,
    pub cols: usize,
    pub rows: usize,
    pub grid: Vec<u8>,
}

/// Parse showcase JSON array into SlideItem records (preferring `*_en` strings when UI language is English).
pub fn parse_slides(json_text: &str) -> Result<Vec<SlideItem>, String> {
    parse_slides_for_lang(json_text, i18n::is_ru())
}

fn pick_loc_field<'a>(obj: &'a json_mini::JsonValue, base_key: &str, en_key: &str, is_ru: bool) -> &'a str {
    if !is_ru {
        if let Some(en) = obj.get_str(en_key) {
            if !en.is_empty() {
                return en;
            }
        }
    }
    obj.get_str(base_key).unwrap_or("")
}

pub fn parse_slides_for_lang(json_text: &str, is_ru: bool) -> Result<Vec<SlideItem>, String> {
    let root = json_mini::parse(json_text)?;
    let arr = root.as_arr().ok_or("showcase.json root is not an array")?;
    let mut items = Vec::with_capacity(arr.len());
    for obj in arr {
        items.push(SlideItem {
            id: obj.get_str("id").unwrap_or("").to_string(),
            title: pick_loc_field(obj, "title", "title_en", is_ru).to_string(),
            quote: pick_loc_field(obj, "quote", "quote_en", is_ru).to_string(),
            author: pick_loc_field(obj, "author", "author_en", is_ru).to_string(),
            slide_file: obj.get_str("slide_file").unwrap_or("").to_string(),
            kind: obj.get_str("kind").unwrap_or("classic").to_string(),
            pinned: obj.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false),
            cols: 0,
            rows: 0,
            grid: Vec::new(),
        });
    }
    Ok(items)
}

fn read_u16_le(data: &[u8], off: &mut usize) -> Result<u16, String> {
    if *off + 2 > data.len() {
        return Err("Unexpected EOF reading u16".to_string());
    }
    let val = u16::from_le_bytes([data[*off], data[*off + 1]]);
    *off += 2;
    Ok(val)
}

fn read_u32_le(data: &[u8], off: &mut usize) -> Result<u32, String> {
    if *off + 4 > data.len() {
        return Err("Unexpected EOF reading u32".to_string());
    }
    let val = u32::from_le_bytes([data[*off], data[*off + 1], data[*off + 2], data[*off + 3]]);
    *off += 4;
    Ok(val)
}

fn read_u8(data: &[u8], off: &mut usize) -> Result<u8, String> {
    if *off >= data.len() {
        return Err("Unexpected EOF reading u8".to_string());
    }
    let val = data[*off];
    *off += 1;
    Ok(val)
}

fn read_str(data: &[u8], off: &mut usize) -> Result<String, String> {
    let n = read_u16_le(data, off)? as usize;
    if *off + n > data.len() {
        return Err("Unexpected EOF reading string".to_string());
    }
    let s = std::str::from_utf8(&data[*off..*off + n])
        .map_err(|e| format!("Invalid UTF-8 in showcase pack: {e}"))?
        .to_string();
    *off += n;
    Ok(s)
}

fn decode_cells_rle(rle: &[u8], expected_cells: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(expected_cells * 6);
    let mut i = 0usize;
    let mut cells_done = 0usize;
    while i < rle.len() {
        let tag = rle[i];
        i += 1;
        if tag < 128 {
            let run = (tag as usize) + 1;
            cells_done += run;
            out.resize(out.len() + run * 6, 0);
        } else {
            let run = (tag as usize - 128) + 1;
            let bytes_need = run * 6;
            if i + bytes_need > rle.len() {
                return Err("Truncated V12+ RLE literal block".to_string());
            }
            out.extend_from_slice(&rle[i..i + bytes_need]);
            i += bytes_need;
            cells_done += run;
        }
    }
    if cells_done != expected_cells {
        return Err(format!("V12+ RLE cell count mismatch: got {cells_done}, expected {expected_cells}"));
    }
    Ok(out)
}

/// Decode compact binary V12+ showcase dataset into SlideItem deck.
pub fn decode_v12_pack(data: &[u8], is_ru: bool) -> Result<Vec<SlideItem>, String> {
    if data.len() < 12 || &data[..8] != V12_MAGIC {
        return Err("Invalid V12+ showcase binary magic".to_string());
    }
    let mut off = 8usize;
    let count = read_u16_le(data, &mut off)? as usize;
    let cols = read_u8(data, &mut off)? as usize;
    let rows = read_u8(data, &mut off)? as usize;
    if cols == 0 || rows == 0 {
        return Err("Invalid V12+ showcase dimensions".to_string());
    }
    let expected_cells = cols * rows;
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        let id = read_str(data, &mut off)?;
        let title_ru = read_str(data, &mut off)?;
        let title_en = read_str(data, &mut off)?;
        let quote_ru = read_str(data, &mut off)?;
        let quote_en = read_str(data, &mut off)?;
        let author_ru = read_str(data, &mut off)?;
        let author_en = read_str(data, &mut off)?;
        let kind = read_str(data, &mut off)?;
        let flags = read_u8(data, &mut off)?;
        let rle_len = read_u32_le(data, &mut off)? as usize;
        if off + rle_len > data.len() {
            return Err("Truncated V12+ slide payload".to_string());
        }
        let grid = decode_cells_rle(&data[off..off + rle_len], expected_cells)?;
        off += rle_len;
        let title = if !is_ru && !title_en.is_empty() { title_en } else { title_ru };
        let quote = if !is_ru && !quote_en.is_empty() { quote_en } else { quote_ru };
        let author = if !is_ru && !author_en.is_empty() { author_en } else { author_ru };
        items.push(SlideItem {
            id,
            title,
            quote,
            author,
            slide_file: String::new(),
            kind,
            pinned: (flags & 1) != 0,
            cols,
            rows,
            grid,
        });
    }
    Ok(items)
}

/// Build the full playback deck:
/// - Always starts on one of the classic games (shuffled using `seed`).
/// - Shuffles all remaining games (including any `pinned` game like Path of Exile 2).
pub fn select_deck(all: &[SlideItem], seed: u64) -> Vec<SlideItem> {
    if all.is_empty() {
        return Vec::new();
    }

    let mut classics: Vec<SlideItem> = all
        .iter()
        .filter(|s| !s.pinned && s.kind.eq_ignore_ascii_case("classic"))
        .cloned()
        .collect();
    let other: Vec<SlideItem> = all
        .iter()
        .filter(|s| s.pinned || !s.kind.eq_ignore_ascii_case("classic"))
        .cloned()
        .collect();

    let mut rng = if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed };
    for i in (1..classics.len()).rev() {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        let j = (rng as usize) % (i + 1);
        classics.swap(i, j);
    }

    let mut deck = Vec::with_capacity(all.len());
    let mut tail: Vec<SlideItem> = Vec::with_capacity(all.len());
    if !classics.is_empty() {
        deck.push(classics.remove(0));
        tail.extend(classics);
        tail.extend(other);
    } else {
        tail.extend(other);
    }

    for i in (1..tail.len()).rev() {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        let j = (rng as usize) % (i + 1);
        tail.swap(i, j);
    }

    deck.extend(tail);
    deck
}

/// Load slides from `Showcase\showcase_v12.bin` (if overridden) or embedded V12+ dataset.
pub fn load_from_package(pkg_root: &Path, seed: u64) -> Vec<SlideItem> {
    let is_ru = i18n::is_ru();
    let bin_path = pkg_root.join("Showcase").join("showcase_v12.bin");
    if let Ok(raw) = fs::read(&bin_path) {
        if let Ok(items) = decode_v12_pack(&raw, is_ru) {
            return select_deck(&items, seed);
        }
    }
    if let Ok(items) = decode_v12_pack(EMBEDDED_V12_PACK, is_ru) {
        return select_deck(&items, seed);
    }
    let json_path = pkg_root.join("Showcase").join("showcase.json");
    if let Ok(text) = fs::read_to_string(&json_path) {
        if let Ok(items) = parse_slides(&text) {
            return select_deck(&items, seed);
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_items() -> Vec<SlideItem> {
        let json = r#"[
          {"id":"homm3","title":"HoMM3","quote":"q1","author":"","slide_file":"slide_homm3.jpg","kind":"classic"},
          {"id":"fallout2","title":"Fallout 2","quote":"q2","author":"","slide_file":"slide_fallout2.jpg","kind":"classic"},
          {"id":"planescape","title":"Planescape","quote":"q3","author":"","slide_file":"slide_planescape.jpg","kind":"classic"},
          {"id":"poe2","title":"Path of Exile 2","quote":"q4","author":"Hooded","slide_file":"slide_poe2.jpg","kind":"poe","pinned":true}
        ]"#;
        parse_slides(json).unwrap()
    }

    #[test]
    fn deck_starts_with_classic_and_includes_all_items() {
        let items = sample_items();
        for seed in 1..=20 {
            let deck = select_deck(&items, seed);
            assert_eq!(deck.len(), items.len());
            assert_eq!(deck[0].kind, "classic");
            assert!(deck[1..].iter().any(|s| s.id == "poe2"));
        }
    }

    #[test]
    fn localized_slides_use_english_fields_when_not_ru() {
        let json = r#"[{"id":"homm3","title":"Герои","quote":"Цитата","quote_en":"Astrologers proclaim","kind":"classic"}]"#;
        let ru = parse_slides_for_lang(json, true).unwrap();
        let en = parse_slides_for_lang(json, false).unwrap();
        assert_eq!(ru[0].quote, "Цитата");
        assert_eq!(en[0].quote, "Astrologers proclaim");
        assert_eq!(en[0].title, "Герои");
    }

    #[test]
    fn embedded_v12_pack_decodes_all_17_covers_cleanly() {
        let items_ru = decode_v12_pack(EMBEDDED_V12_PACK, true).expect("RU V12 decode failed");
        let items_en = decode_v12_pack(EMBEDDED_V12_PACK, false).expect("EN V12 decode failed");
        assert_eq!(items_ru.len(), 17);
        assert_eq!(items_en.len(), 17);
        for item in &items_ru {
            assert_eq!(item.cols, 82);
            assert_eq!(item.rows, 38);
            assert_eq!(item.grid.len(), 82 * 38 * 6);
        }
        assert_ne!(items_ru[0].quote, items_en[0].quote);
        let sea_ru = items_ru.iter().find(|s| s.id == "sea_legends").unwrap();
        let sea_en = items_en.iter().find(|s| s.id == "sea_legends").unwrap();
        assert_eq!(sea_ru.title, "Морские легенды");
        assert_eq!(sea_en.title, "Sea Legends");
    }
}
