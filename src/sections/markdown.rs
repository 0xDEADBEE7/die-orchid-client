//! Per-message projections, owned only while a section is open and rendered.
use super::{Entry, Piece, Sections};
use die_core::{Deco, DecorationId, Result, Reveal, Styled, TextBuf};
use die_markdown::plan::{self, Options, Shown};

// The body ends at the moving section tag, after any assistant label.
pub(super) fn body_len(pieces: &[Piece]) -> Option<usize> {
    match pieces.last()? {
        Piece::Message(body) => Some(body.len()),
        _ => None,
    }
}

#[derive(Debug)]
pub(super) struct Message {
    len: Option<usize>,
    ids: Vec<DecorationId>,
}

impl Message {
    pub(super) fn new(len: Option<usize>) -> Self {
        Self { len, ids: vec![] }
    }

    pub(super) fn clear(&mut self, t: &mut TextBuf) -> Result {
        if !self.ids.is_empty() {
            t.redecorate(&self.ids, vec![])?;
            self.ids.clear();
        }
        Ok(())
    }
}

impl Entry {
    pub(super) fn render(&mut self, t: &mut TextBuf) -> Result {
        let (Some(len), Some(tag)) = (self.markdown.len, t.decoration(self.tag)) else {
            return Ok(());
        };
        let end = tag.range.end;
        let start = end - len;
        let body = t.rope().byte_slice(start..end).to_string();
        let plan = plan::plan(&body, &Options::default());
        let mut decos = vec![];
        for (r, name) in plan.faces {
            if let Some(f) = face(name) {
                decos.push((start + r.start..start + r.end, Deco::Face(f)));
            }
        }
        for h in plan.hides {
            let hide = Deco::Hide {
                replacement: h.shown.map(styled),
                reveal: Reveal::Never,
            };
            decos.push((start + h.range.start..start + h.range.end, hide));
        }
        for v in plan.virtuals {
            let at = start + v.at;
            decos.push((at..at, Deco::Virtual(styled(v.shown))));
        }
        self.markdown.ids = t.redecorate(&self.markdown.ids, decos)?;
        Ok(())
    }
}

impl Sections {
    pub(crate) fn toggle_markdown(&mut self, t: &mut TextBuf) -> Result {
        self.raw = !self.raw;
        for entry in self.by_id.values_mut().filter(|e| e.hide.is_none()) {
            if self.raw {
                entry.markdown.clear(t)?;
            } else {
                entry.render(t)?;
            }
        }
        Ok(())
    }
}

fn styled(shown: Shown) -> Styled {
    let mut styled = Styled::default();
    if let Some(f) = face(shown.face) {
        styled.faces.push((0..shown.text.len(), f));
    }
    styled.text = shown.text;
    styled
}

fn face(name: &str) -> Option<&'static str> {
    Some(match name {
        plan::BOLD | plan::TABLE_HEADER | plan::ALERT => "bold",
        plan::ITALIC | plan::QUOTE => "orchid-emphasis",
        plan::STRIKE => "orchid-strike",
        plan::CODE | plan::CODE_BLOCK => "highlight",
        plan::LINK => "link",
        plan::MARKER | plan::RULE | plan::META => "shadow",
        plan::PAPER => "default",
        h if plan::H.contains(&h) => "heading",
        _ => return None,
    })
}
