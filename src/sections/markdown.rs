//! Per-message projections, owned only while a section is open and rendered.
use super::{Entry, Piece, Sections};
use die_core::{
    BufferId, Ctx, Deco, DecorationId, FileTarget, Result, Reveal, Styled, TextBuf, WindowId,
};
use die_markdown::plan::{self, Options, Shown};
use std::path::PathBuf;
use std::rc::Rc;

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
    pub(super) fn render(&mut self, t: &mut TextBuf, markdown_link: bool) -> Result {
        let (Some(len), Some(tag)) = (self.markdown.len, t.decoration(self.tag)) else {
            return Ok(());
        };
        let end = tag.range.end;
        let start = end - len;
        let body = t.rope().byte_slice(start..end).to_string();
        let plan = plan::plan(&body, &Options::default());
        let mut decos = vec![];
        for (r, name) in plan.faces {
            if let Some(f) = face(name, markdown_link) {
                decos.push((start + r.start..start + r.end, Deco::Face(f)));
            }
        }
        for h in plan.hides {
            let hide = Deco::Hide {
                replacement: h.shown.map(|s| styled(s, markdown_link)),
                reveal: Reveal::Never,
            };
            decos.push((start + h.range.start..start + h.range.end, hide));
        }
        for v in plan.virtuals {
            let at = start + v.at;
            decos.push((at..at, Deco::Virtual(styled(v.shown, markdown_link))));
        }
        for link in plan.links {
            if !link.image && !link.text.is_empty() {
                let label = start + link.text.start..start + link.text.end;
                decos.push((label, Deco::Tag(Rc::new(Link(link.dest)))));
            }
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
                entry.render(t, self.markdown_link)?;
            }
        }
        Ok(())
    }
}

struct Link(String);

pub(crate) fn follow(ctx: &mut Ctx, buf: BufferId, w: WindowId) -> Result<bool> {
    let t = ctx.text(buf)?;
    let Some(pos) = t.cursor(w) else {
        return Ok(false);
    };
    let link = t.decorations_at(pos).find_map(|(_, d)| match &d.deco {
        Deco::Tag(tag) => tag.downcast_ref::<Link>(),
        _ => None,
    });
    let Some(Link(dest)) = link else {
        return Ok(false);
    };
    let Some(path) = local_path(dest) else {
        ctx.messages
            .push("Only absolute local file links are supported".into());
        return Ok(true);
    };
    if !path.is_file() {
        ctx.messages
            .push("Link target is not an existing file".into());
        return Ok(true);
    }
    ctx.open_target(&FileTarget {
        path,
        line: Some(1),
        col: None,
    })?;
    Ok(true)
}

fn local_path(dest: &str) -> Option<PathBuf> {
    let path = dest.strip_prefix("file://").unwrap_or(dest);
    if !path.starts_with('/') || path.contains(['?', '#']) {
        return None;
    }
    let mut decoded = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        decoded.push(if b == b'%' {
            let hi = (bytes.next()? as char).to_digit(16)?;
            let lo = (bytes.next()? as char).to_digit(16)?;
            (hi * 16 + lo) as u8
        } else {
            b
        });
    }
    let path = String::from_utf8(decoded).ok()?;
    if path.starts_with("//") || path.contains('\\') || path.chars().any(char::is_control) {
        return None;
    }
    let path = PathBuf::from(path);
    if path
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return None;
    }
    Some(path)
}

fn styled(shown: Shown, markdown_link: bool) -> Styled {
    let mut styled = Styled::default();
    if let Some(f) = face(shown.face, markdown_link) {
        styled.faces.push((0..shown.text.len(), f));
    }
    styled.text = shown.text;
    styled
}

fn face(name: &str, markdown_link: bool) -> Option<&'static str> {
    Some(match name {
        plan::BOLD | plan::TABLE_HEADER | plan::ALERT => "bold",
        plan::ITALIC | plan::QUOTE => "orchid-emphasis",
        plan::STRIKE => "orchid-strike",
        plan::CODE | plan::CODE_BLOCK => "highlight",
        plan::LINK if markdown_link => plan::LINK,
        plan::LINK => "link",
        plan::MARKER | plan::RULE | plan::META => "shadow",
        plan::PAPER => "default",
        h if plan::H.contains(&h) => "heading",
        _ => return None,
    })
}
