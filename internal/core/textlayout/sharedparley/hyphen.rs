// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

//! The hyphen at a line break taken at a soft hyphen (U+00AD).
//! parley breaks there but draws nothing (linebender/parley#704),
//! so the line is broken narrower by the hyphen's advance and the hyphen is drawn after its last
//! glyph.

use super::shaping::{Brush, TextParagraph};
use skrifa::MetadataProvider as _;

pub(super) const SOFT_HYPHEN: char = '\u{AD}';

/// Whether `c` is a space a line may break after: any but the no-break spaces of UAX #14.
pub(super) fn breaks_after(c: char) -> bool {
    c.is_whitespace() && !matches!(c, '\u{A0}' | '\u{2007}' | '\u{202F}')
}

/// The hyphen glyph that closes line `line` of a paragraph, in the font of the line's last run.
/// Its position is the line's, set as the line is drawn.
#[derive(Clone, Copy, Debug)]
pub(super) struct LineHyphen {
    pub(super) line: usize,
    pub(super) glyph: parley::layout::Glyph,
}

/// A line broken narrower than the paragraph.
#[derive(Clone, Copy)]
struct Narrowed {
    line: usize,
    width: f32,
    word_moves_down: bool,
}

impl TextParagraph {
    /// Breaks the paragraph's lines at `max_width`, with room for the hyphen of a line broken at a
    /// soft hyphen.
    /// A word splits at a soft hyphen only where it's too long for a line of its own.
    pub(super) fn break_lines(&mut self, max_width: Option<f32>) {
        self.hyphens.clear();
        self.layout.break_all_lines(max_width);
        let Some(max_width) = max_width else { return };
        if self.soft_hyphens.is_empty() {
            return;
        }
        let mut narrowed: alloc::vec::Vec<Narrowed> = alloc::vec::Vec::new();
        loop {
            let from = narrowed.last().map_or(0, |narrowed| narrowed.line + 1);
            let next = self.layout.lines().enumerate().skip(from).find_map(|(line, metrics)| {
                let hyphen = self.hyphen_closing(line, &metrics)?;
                Some(match self.before_last_word(&metrics) {
                    Some(width) => Narrowed { line, width, word_moves_down: true },
                    None => {
                        Narrowed { line, width: max_width - hyphen.advance, word_moves_down: false }
                    }
                })
            });
            let Some(next) = next else { break };
            narrowed.push(next);
            if !self.break_narrowed(max_width, &narrowed) {
                narrowed.clear();
                break;
            }
        }
        self.hyphens = narrowed
            .iter()
            .filter_map(|&Narrowed { line: index, .. }| {
                let line = self.layout.get(index)?;
                let glyph = self.hyphen_closing(index, &line)?;
                Some(LineHyphen { line: index, glyph })
            })
            .collect();
    }

    /// The advance of `line` up to its last space where the line may break, with that space.
    fn before_last_word(&self, line: &parley::layout::Line<'_, Brush>) -> Option<f32> {
        let mut x = 0.0;
        let mut before = None;
        let mut word_seen = false;
        for run in line.runs() {
            for cluster in run.visual_clusters() {
                x += cluster.advance();
                if self.breaking_spaces.binary_search(&cluster.text_range().start).is_ok() {
                    before = word_seen.then_some(x);
                } else {
                    word_seen = true;
                }
            }
        }
        before
    }

    /// Breaks the lines at `max_width`, each line of `narrowed` at its width.
    /// Returns false, with the lines broken at `max_width` alone, where the paragraph holds an
    /// inline box.
    fn break_narrowed(&mut self, max_width: f32, narrowed: &[Narrowed]) -> bool {
        let mut lines = self.layout.break_lines();
        lines.state_mut().set_layout_max_advance(max_width);
        let mut index = 0;
        loop {
            let this = narrowed.iter().find(|narrowed| narrowed.line == index);
            lines.state_mut().set_line_max_advance(this.map_or(max_width, |this| this.width));
            match lines.break_next() {
                None => break,
                Some(parley::layout::YieldData::LineBreak(_)) => {
                    // parley aligns a line within the width it was broken at.
                    if this.is_some_and(|this| this.word_moves_down) {
                        lines.set_prior_line_width(max_width);
                    }
                    index += 1;
                }
                Some(parley::layout::YieldData::MaxHeightExceeded(_)) => {}
                Some(parley::layout::YieldData::InlineBoxBreak(_)) => {
                    drop(lines);
                    self.layout.break_all_lines(Some(max_width));
                    return false;
                }
            }
        }
        lines.finish();
        true
    }

    /// The hyphen that closes `line`, the line at `index`, where it ends at a soft hyphen.
    /// U+2010 HYPHEN where the font has it, as CSS draws it, else U+002D HYPHEN-MINUS.
    fn hyphen_closing(
        &self,
        index: usize,
        line: &parley::layout::Line<'_, Brush>,
    ) -> Option<parley::layout::Glyph> {
        if index + 1 >= self.layout.len() {
            return None;
        }
        let soft_hyphen = line.text_range().end.checked_sub(SOFT_HYPHEN.len_utf8())?;
        self.soft_hyphens.binary_search(&soft_hyphen).ok()?;
        let run = line.runs().last().filter(|run| !run.is_rtl())?;
        let font = run.font();
        let face = skrifa::FontRef::from_index(font.data.data(), font.index).ok()?;
        let charmap = face.charmap();
        let id = charmap.map('\u{2010}').or_else(|| charmap.map('-'))?;
        let coords: alloc::vec::Vec<skrifa::raw::types::F2Dot14> = run
            .normalized_coords()
            .iter()
            .map(|coord| skrifa::raw::types::F2Dot14::from_bits(bytemuck::cast(*coord)))
            .collect();
        let advance = face
            .glyph_metrics(
                skrifa::instance::Size::new(run.font_size()),
                skrifa::instance::LocationRef::new(&coords),
            )
            .advance_width(id)?;
        Some(parley::layout::Glyph { id: id.to_u32(), x: 0.0, y: 0.0, advance })
    }

    /// The hyphen that closes line `index`, if any, placed after `glyph_run`, the line's last run.
    pub(super) fn hyphen_after(
        &self,
        index: usize,
        glyph_run: &parley::layout::GlyphRun<'_, Brush>,
    ) -> Option<parley::layout::Glyph> {
        let hyphen = self.hyphens.iter().find(|hyphen| hyphen.line == index)?;
        Some(parley::layout::Glyph {
            x: glyph_run.offset() + glyph_run.advance(),
            y: glyph_run.baseline(),
            ..hyphen.glyph
        })
    }
}
