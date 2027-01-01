//! Cross-platform system font enumeration and BiDi text-to-Bezier outline conversion.
//!
//! Replaces WPF's Windows-only `FormattedText` / `GetOutlinedPathGeometry` using:
//! - `fontdb` for cross-platform font discovery (fontconfig on Debian, DirectWrite/files on Windows)
//! - `unicode-bidi` for Arabic/Hebrew/mixed LTR-RTL reordering
//! - `rustybuzz` (and its re-exported `ttf_parser`) for shaping & glyph outline extraction

use fontdb::{Database, Family, Query, Weight, ID as FontId};
use rustybuzz::{ttf_parser, Direction, Face as RbFace, UnicodeBuffer};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::OnceLock;
use unicode_bidi::BidiInfo;

#[derive(Debug, Clone, Deserialize)]
pub struct TextRequest {
    pub s: String,
    pub font: String,
    #[serde(default)]
    pub bold: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TextLoop {
    pub start: [f64; 2],
    pub segs: Vec<Vec<f64>>,
}

fn system_db() -> &'static Database {
    static FONT_DB: OnceLock<Database> = OnceLock::new();
    FONT_DB.get_or_init(|| {
        let mut db = Database::new();
        db.load_system_fonts();
        db
    })
}

/// Lists all unique system font family names sorted alphabetically.
pub fn list_system_fonts() -> Vec<String> {
    let db = system_db();
    let mut names = BTreeSet::new();
    for face in db.faces() {
        for (family, _) in &face.families {
            let trimmed = family.trim();
            if !trimmed.is_empty() {
                names.insert(trimmed.to_string());
            }
        }
    }
    if names.is_empty() {
        names.insert("sans-serif".to_string());
    }
    names.into_iter().collect()
}

fn face_covers_text(db: &Database, id: FontId, text: &str) -> bool {
    let chars: Vec<char> = text
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect();
    if chars.is_empty() {
        return true;
    }
    db.with_face_data(id, |data, face_index| {
        let Some(rb_face) = RbFace::from_slice(data, face_index) else {
            return false;
        };
        chars.iter().all(|&ch| rb_face.glyph_index(ch).is_some())
    })
    .unwrap_or(false)
}

fn find_fallback_face(db: &Database, text: &str, weight: Weight) -> Option<FontId> {
    let chars: Vec<char> = text
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect();
    if chars.is_empty() {
        return None;
    }
    let preferred = ["Noto", "DejaVu", "Liberation", "Sans", "Arial", "Segoe"];
    let mut best: Option<(i32, FontId)> = None;
    for face in db.faces() {
        let weight_diff = (face.weight.0 as i32 - weight.0 as i32).abs();
        let mut score = -weight_diff;
        if face.families.iter().any(|(f, _)| {
            preferred.iter().any(|p| f.contains(p))
        }) {
            score += 500;
        }
        if face.style == fontdb::Style::Normal {
            score += 50;
        }
        if let Some((best_score, _)) = best {
            if score <= best_score {
                continue;
            }
        }
        let covers = db
            .with_face_data(face.id, |data, face_index| {
                let Some(rb_face) = RbFace::from_slice(data, face_index) else {
                    return false;
                };
                chars.iter().all(|&ch| rb_face.glyph_index(ch).is_some())
            })
            .unwrap_or(false);
        if covers {
            best = Some((score, face.id));
        }
    }
    best.map(|(_, id)| id)
}

struct LoopBuilder {
    loops: Vec<TextLoop>,
    cur_start: Option<[f64; 2]>,
    cur_segs: Vec<Vec<f64>>,
    cur_pt: [f64; 2],
    ox: f64,
    oy: f64,
    scale: f64,
}

impl LoopBuilder {
    fn new(ox: f64, oy: f64, scale: f64) -> Self {
        Self {
            loops: Vec::new(),
            cur_start: None,
            cur_segs: Vec::new(),
            cur_pt: [0.0, 0.0],
            ox,
            oy,
            scale,
        }
    }

    #[inline]
    fn tx(&self, x: f32) -> f64 {
        self.ox + x as f64 * self.scale
    }

    #[inline]
    fn ty(&self, y: f32) -> f64 {
        self.oy - y as f64 * self.scale
    }

    fn flush(&mut self) {
        if let Some(start) = self.cur_start.take() {
            if !self.cur_segs.is_empty() {
                self.loops.push(TextLoop {
                    start,
                    segs: std::mem::take(&mut self.cur_segs),
                });
            } else {
                self.cur_segs.clear();
            }
        }
    }
}

impl ttf_parser::OutlineBuilder for LoopBuilder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.flush();
        let pt = [self.tx(x), self.ty(y)];
        self.cur_start = Some(pt);
        self.cur_pt = pt;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let pt = [self.tx(x), self.ty(y)];
        self.cur_segs.push(vec![pt[0], pt[1]]);
        self.cur_pt = pt;
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        // Degree-elevate quadratic Bezier (P0, Q1, P2) -> cubic Bezier (P0, C1, C2, P2)
        let p0 = self.cur_pt;
        let q1 = [self.tx(x1), self.ty(y1)];
        let p2 = [self.tx(x), self.ty(y)];
        let c1x = p0[0] + (2.0 / 3.0) * (q1[0] - p0[0]);
        let c1y = p0[1] + (2.0 / 3.0) * (q1[1] - p0[1]);
        let c2x = p2[0] + (2.0 / 3.0) * (q1[0] - p2[0]);
        let c2y = p2[1] + (2.0 / 3.0) * (q1[1] - p2[1]);
        self.cur_segs.push(vec![c1x, c1y, c2x, c2y, p2[0], p2[1]]);
        self.cur_pt = p2;
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let p1 = [self.tx(x1), self.ty(y1)];
        let p2 = [self.tx(x2), self.ty(y2)];
        let p3 = [self.tx(x), self.ty(y)];
        self.cur_segs
            .push(vec![p1[0], p1[1], p2[0], p2[1], p3[0], p3[1]]);
        self.cur_pt = p3;
    }

    fn close(&mut self) {
        self.flush();
    }
}

/// Converts text into Bezier loops scaled to 100 em-units height.
pub fn text_to_loops(req: &TextRequest) -> Result<Vec<TextLoop>, String> {
    if req.s.chars().count() > 2000 {
        return Err("The text is too long.".to_string());
    }
    let text = req.s.replace("\r\n", "\n").replace('\r', "\n");
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }

    let db = system_db();

    let weight = if req.bold {
        Weight::BOLD
    } else {
        Weight::NORMAL
    };
    let family_name = req.font.trim();
    let face_id = db
        .query(&Query {
            families: &[Family::Name(family_name), Family::SansSerif],
            weight,
            ..Default::default()
        })
        .or_else(|| {
            db.query(&Query {
                families: &[Family::SansSerif],
                weight: Weight::NORMAL,
                ..Default::default()
            })
        })
        .ok_or_else(|| "No system font available.".to_string())?;

    let (ascender, line_height) = db
        .with_face_data(face_id, |data, face_index| -> Result<(f64, f64), String> {
            let rb_face = RbFace::from_slice(data, face_index)
                .ok_or_else(|| "Could not parse font data.".to_string())?;
            let upem = rb_face.units_per_em() as f64;
            let scale = if upem > 0.0 { 100.0 / upem } else { 1.0 / 10.0 };
            let asc = rb_face.ascender() as f64 * scale;
            let lh = ((rb_face.ascender() - rb_face.descender() + rb_face.line_gap()) as f64 * scale)
                .max(115.0);
            Ok((asc, lh))
        })
        .ok_or_else(|| "Font face could not be read.".to_string())??;

    let mut all_loops = Vec::new();
    for (line_idx, line) in text.split('\n').enumerate() {
        if line.is_empty() {
            continue;
        }
        let bidi = BidiInfo::new(line, None);
        let para = &bidi.paragraphs[0];
        let line_range = para.range.clone();
        let (_levels, runs) = bidi.visual_runs(para, line_range);

        let baseline_y = ascender + line_idx as f64 * line_height;
        let mut cursor_x = 0.0f64;

        for run in runs {
            let slice = &line[run.clone()];
            if slice.is_empty() {
                continue;
            }
            let level = bidi.levels[run.start];
            let run_face_id = if face_covers_text(db, face_id, slice) {
                face_id
            } else {
                find_fallback_face(db, slice, weight).unwrap_or(face_id)
            };

            let advance = db
                .with_face_data(run_face_id, |data, face_index| -> f64 {
                    let Some(rb_face) = RbFace::from_slice(data, face_index) else {
                        return 0.0;
                    };
                    let upem = rb_face.units_per_em() as f64;
                    let scale = if upem > 0.0 { 100.0 / upem } else { 1.0 / 10.0 };

                    let mut buf = UnicodeBuffer::new();
                    buf.push_str(slice);
                    buf.set_direction(if level.is_rtl() {
                        Direction::RightToLeft
                    } else {
                        Direction::LeftToRight
                    });
                    buf.guess_segment_properties();

                    let output = rustybuzz::shape(&rb_face, &[], buf);
                    let positions = output.glyph_positions();
                    let infos = output.glyph_infos();
                    let mut x = cursor_x;
                    for (info, pos) in infos.iter().zip(positions.iter()) {
                        let gx = x + pos.x_offset as f64 * scale;
                        let gy = baseline_y - pos.y_offset as f64 * scale;
                        let mut builder = LoopBuilder::new(gx, gy, scale);
                        let gid = ttf_parser::GlyphId(info.glyph_id as u16);
                        let _ = rb_face.outline_glyph(gid, &mut builder);
                        builder.flush();
                        all_loops.extend(builder.loops);
                        x += pos.x_advance as f64 * scale;
                    }
                    x - cursor_x
                })
                .unwrap_or(0.0);
            cursor_x += advance;
        }
    }

    Ok(all_loops)
}
