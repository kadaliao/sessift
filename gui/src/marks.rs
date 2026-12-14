//! Highlighting the words searched for. The text is drawn first, by whatever widget draws it
//! (labels, the Markdown viewer, its code boxes); then the matches are looked up in the glyphs
//! that ended up in the paint list, and get a background there. So every kind of text is
//! covered, and what is marked is what is on screen.

use std::ops::Range;
use std::sync::Arc;

use eframe::egui::epaint::{ClippedShape, TextShape};
use eframe::egui::layers::ShapeIdx;
use eframe::egui::{Color32, Rect, Shape, Ui, pos2};

use crate::mac::Palette;
use crate::thread::{Place, Spot, fold, fold_char};

#[derive(Default)]
pub struct Marks {
    /// What to mark, folded ([`fold`]).
    terms: Vec<String>,
    /// The match the find bar is on, drawn in a stronger colour.
    pub current: Option<Spot>,
    /// A match to scroll to. Its text is drawn whole, in view or not, to learn where it is.
    pub wanted: Option<Spot>,
    /// Where the wanted match was drawn, once its text has been.
    pub found: Option<Rect>,
}

/// Where one character of the collected text is: shape in the paint list, row, glyph.
#[derive(Clone, Copy)]
struct At {
    shape: usize,
    row: usize,
    glyph: usize,
}

impl Marks {
    pub fn set_terms<'a>(&mut self, terms: impl IntoIterator<Item = &'a str>) {
        self.terms = terms
            .into_iter()
            .map(|t| fold(t.trim()))
            .filter(|t| !t.is_empty())
            .collect();
    }

    /// Draw `contents` and mark the matches in its text. `place` names the text, for telling
    /// the current and the wanted match; without one, matches are only marked.
    pub fn show<R>(
        &mut self,
        ui: &mut Ui,
        place: Option<Place>,
        contents: impl FnOnce(&mut Ui) -> R,
    ) -> R {
        if self.terms.is_empty() {
            return contents(ui);
        }
        let nth = |spot: Option<Spot>| spot.filter(|s| Some(s.place) == place).map(|s| s.nth);
        let (current, wanted) = (nth(self.current), nth(self.wanted));
        let clip = ui.clip_rect();
        if wanted.is_some() {
            // Widgets out of view paint nothing, and then their text could not be searched.
            ui.set_clip_rect(Rect::EVERYTHING);
        }
        let layer = ui.layer_id();
        let next = |ui: &Ui| ui.ctx().graphics_mut(|g| g.entry(layer).next_idx().0);
        let from = next(ui);
        let result = contents(ui);
        let to = next(ui);
        ui.set_clip_rect(clip);

        let p = Palette::of(ui);
        ui.ctx().graphics_mut(|g| {
            let list = g.entry(layer);
            if wanted.is_some() {
                for i in from..to {
                    list.mutate_shape(ShapeIdx(i), |s| s.clip_rect = s.clip_rect.intersect(clip));
                }
            }
            let (text, at) = collect(list.all_entries().enumerate().take(to).skip(from));
            let matches = matches(&text, &self.terms);
            // When the text as drawn has fewer matches than its source (Markdown syntax, link
            // addresses), the last one stands in for those past it.
            let last = matches.len().saturating_sub(1);
            for (n, range) in matches.iter().enumerate() {
                let (back, front) = if current.is_some_and(|c| c.min(last) == n) {
                    (p.mark_current, p.mark_current_text)
                } else {
                    (p.mark, p.mark_text)
                };
                for piece in pieces(&at[range.clone()]) {
                    let mut drawn = None;
                    list.mutate_shape(ShapeIdx(piece.start.shape), |s| {
                        drawn = mark(s, &piece, back, front);
                    });
                    if wanted.is_some_and(|w| w.min(last) == n) && self.found.is_none() {
                        self.found = drawn;
                    }
                }
            }
        });
        result
    }
}

/// The text of the shapes, folded, and where each of its characters is. Pieces that do not
/// read on from one another (other lines, table cells) are kept apart by a newline.
fn collect<'a>(shapes: impl Iterator<Item = (usize, &'a ClippedShape)>) -> (String, Vec<At>) {
    let mut text = String::new();
    let mut at = Vec::new();
    let mut end: Option<Rect> = None;
    for (shape, clipped) in shapes {
        let Shape::Text(t) = &clipped.shape else {
            continue;
        };
        if end.is_some_and(|end| !reads_on(end, t)) {
            text.push('\n');
            at.push(At {
                shape,
                row: 0,
                glyph: 0,
            });
        }
        for (row, placed) in t.galley.rows.iter().enumerate() {
            for (glyph, g) in placed.glyphs.iter().enumerate() {
                text.push(fold_char(g.chr));
                at.push(At { shape, row, glyph });
            }
            if placed.ends_with_newline {
                text.push('\n');
                at.push(At {
                    shape,
                    row,
                    glyph: placed.glyphs.len(),
                });
            }
        }
        end = t
            .galley
            .rows
            .last()
            .map(|row| row.rect().translate(t.pos.to_vec2()));
    }
    (text, at)
}

/// Whether `next` continues the line that stops at the right edge of `end`: the Markdown
/// viewer draws a paragraph as one label per run of a style.
fn reads_on(end: Rect, next: &TextShape) -> bool {
    let Some(row) = next.galley.rows.first() else {
        return true;
    };
    let rect = row.rect().translate(next.pos.to_vec2());
    let same_line =
        rect.y_range().contains(end.center().y) || end.y_range().contains(rect.center().y);
    // A first row without glyphs: the text did not fit on the line and went to the next.
    let x = row.glyphs.first().map(|g| rect.left() + g.pos.x);
    same_line && x.is_none_or(|x| (x - end.right()).abs() < 2.0)
}

/// Where the terms are in `text`, in characters, in order.
fn matches(text: &str, terms: &[String]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for term in terms {
        let length = term.chars().count();
        // Characters counted as far as byte `seen`.
        let (mut seen, mut chars) = (0, 0);
        for (byte, _) in text.match_indices(term.as_str()) {
            chars += text[seen..byte].chars().count();
            seen = byte;
            out.push(chars..chars + length);
        }
    }
    out.sort_by_key(|r| (r.start, r.end));
    out
}

/// Glyphs next to each other in one row.
struct Piece {
    start: At,
    /// One past the last glyph.
    end: usize,
}

/// A match by rows: it can wrap, and run over several labels.
fn pieces(at: &[At]) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for &a in at {
        match out.last_mut() {
            Some(p) if (p.start.shape, p.start.row) == (a.shape, a.row) => p.end = a.glyph + 1,
            _ => out.push(Piece {
                start: a,
                end: a.glyph + 1,
            }),
        }
    }
    out
}

/// Put a background behind the glyphs of `piece` and colour them, in the row's own mesh. Says
/// where on screen it is; nothing is painted when that is out of view.
fn mark(clipped: &mut ClippedShape, piece: &Piece, back: Color32, front: Color32) -> Option<Rect> {
    let Shape::Text(text) = &mut clipped.shape else {
        return None;
    };
    let placed = text.galley.rows.get(piece.start.row)?;
    let first = placed.glyphs.get(piece.start.glyph)?;
    let last = placed.glyphs.get(piece.end.checked_sub(1)?)?;
    let rect = Rect::from_min_max(pos2(first.pos.x, 0.0), pos2(last.max_x(), placed.size.y));
    let on_screen = rect.translate(text.pos.to_vec2() + placed.pos.to_vec2());
    if !clipped.clip_rect.intersects(on_screen) {
        return Some(on_screen);
    }
    let galley = Arc::make_mut(&mut text.galley);
    let row = Arc::make_mut(&mut galley.rows[piece.start.row].row);
    let glyphs = &row.glyphs;
    let visuals = &mut row.visuals;
    let vertex = |glyph: usize| {
        glyphs
            .get(glyph)
            .map_or(visuals.glyph_vertex_range.end, |g| g.first_vertex as usize)
    };
    for v in vertex(piece.start.glyph)..vertex(piece.end) {
        visuals.mesh.vertices[v].color = front;
    }
    // Behind the glyphs, in front of a background the text has already. The new vertices stay
    // at the end: a text selection remembers its own by position.
    let before = visuals.mesh.indices.len();
    visuals.mesh.add_colored_rect(rect, back);
    let added = visuals.mesh.indices.split_off(before);
    let start = visuals.glyph_index_start;
    visuals.mesh.indices.splice(start..start, added);
    visuals.mesh_bounds = visuals.mesh_bounds.union(rect);
    Some(on_screen)
}

#[cfg(test)]
pub mod tests {
    use eframe::egui::{self, Label, epaint::WHITE_UV, vec2};
    use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

    use super::*;

    #[derive(Debug, Clone, PartialEq)]
    pub struct Marked {
        pub text: String,
        pub current: bool,
        pub rect: Rect,
    }

    /// The marked pieces of text wholly in view, as drawn: each background with the glyphs on it.
    pub fn marked(shapes: &[ClippedShape]) -> Vec<Marked> {
        let mut out = Vec::new();
        for clipped in shapes {
            let Shape::Text(t) = &clipped.shape else {
                continue;
            };
            for row in &t.galley.rows {
                let mut rest = row.visuals.mesh.vertices.as_slice();
                while let Some((first, others)) = rest.split_first() {
                    let is = |color: fn(&Palette) -> Color32| {
                        first.uv == WHITE_UV
                            && [Palette::light(), Palette::dark()]
                                .iter()
                                .any(|p| color(p) == first.color)
                    };
                    let current = is(|p| p.mark_current);
                    if !current && !is(|p| p.mark) {
                        rest = others;
                        continue;
                    }
                    // A background is four vertices in a row.
                    let (quad, others) = rest.split_at(4);
                    rest = others;
                    let rect = Rect::from_points(&quad.iter().map(|v| v.pos).collect::<Vec<_>>());
                    let text = row
                        .glyphs
                        .iter()
                        .filter(|g| rect.x_range().contains(g.pos.x + g.advance_width / 2.0))
                        .map(|g| g.chr)
                        .collect();
                    let rect = rect.translate(t.pos.to_vec2() + row.pos.to_vec2());
                    if clipped.clip_rect.contains_rect(rect) {
                        out.push(Marked {
                            text,
                            current,
                            rect,
                        });
                    }
                }
            }
        }
        out
    }

    fn draw(marks: &mut Marks, width: f32, contents: impl Fn(&mut Ui)) -> Vec<ClippedShape> {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 300.0))),
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            marks.show(ui, Some(Place::Record(0)), |ui| contents(ui));
        })
        .shapes
    }

    fn texts(shapes: &[ClippedShape]) -> Vec<String> {
        marked(shapes).into_iter().map(|m| m.text).collect()
    }

    fn markdown(text: &'static str) -> impl Fn(&mut Ui) {
        move |ui| {
            CommonMarkViewer::new().show(ui, &mut CommonMarkCache::default(), text);
        }
    }

    #[test]
    fn marks_every_match_whatever_its_case() {
        let mut marks = Marks::default();
        let label = |ui: &mut Ui| {
            ui.label("Deploy it, then deploy again: 部署");
        };
        assert!(texts(&draw(&mut marks, 600.0, label)).is_empty());
        marks.set_terms(["DEPLOY"]);
        assert_eq!(
            texts(&draw(&mut marks, 600.0, label)),
            vec!["Deploy", "deploy"]
        );
        marks.set_terms(["部署", " "]);
        assert_eq!(texts(&draw(&mut marks, 600.0, label)), vec!["部署"]);
        marks.set_terms([""]);
        assert!(texts(&draw(&mut marks, 600.0, label)).is_empty());
    }

    #[test]
    fn marks_across_styles_code_and_lines() {
        let mut marks = Marks::default();
        marks.set_terms(["bold word"]);
        let text = "a **bold** word\n\n- an item, bold\n- word\n\n```sh\necho bold word\n```\n";
        assert_eq!(
            texts(&draw(&mut marks, 600.0, markdown(text))),
            vec!["bold", " word", "bold word"],
            "over two styles and in a code box, not from one item to the next"
        );
        marks.set_terms(["abcdefghij"]);
        let wrapped = texts(&draw(&mut marks, 50.0, |ui| {
            ui.add(Label::new("abcdefghij").wrap());
        }));
        assert!(wrapped.len() > 1, "a mark on each line");
        assert_eq!(wrapped.concat(), "abcdefghij");
    }

    #[test]
    fn tells_the_current_match_and_finds_the_wanted_one_out_of_view() {
        let mut marks = Marks::default();
        marks.set_terms(["needle"]);
        let spot = |nth| {
            Some(Spot {
                place: Place::Record(0),
                nth,
            })
        };
        marks.current = spot(1);
        marks.wanted = spot(1);
        let shapes = draw(&mut marks, 600.0, |ui| {
            ui.label("needle");
            ui.add_space(2000.0);
            ui.label("needle");
        });
        let seen = marked(&shapes);
        assert_eq!(seen.len(), 1, "the second is below the view");
        assert!(!seen[0].current);
        let found = marks.found.take().expect("found");
        assert!(found.top() > 2000.0);
        assert!(
            shapes.iter().all(|s| s.clip_rect.bottom() <= 300.0),
            "nothing is drawn out of view"
        );

        // Fewer matches than expected: the last stands in.
        marks.current = spot(5);
        marks.wanted = spot(5);
        let shapes = draw(&mut marks, 600.0, |ui| {
            ui.label("needle, needle");
        });
        let seen = marked(&shapes);
        assert_eq!(
            seen.iter().map(|m| m.current).collect::<Vec<_>>(),
            vec![false, true]
        );
        assert_eq!(marks.found, Some(seen[1].rect));
    }
}
