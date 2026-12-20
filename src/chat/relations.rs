use super::{Build, Live, Mark, Metadata, WIDTH, on_chat, selections, shifted, windows};
use crate::{browser::preview::Preview, seek};
use die_core::{Ctx, Deco, Origin, Result, Sub, TextBuf, WindowId};

#[derive(Default, PartialEq)]
pub(super) struct Links {
    symbols: String,
    ids: Vec<(usize, String)>,
}

impl Links {
    pub fn from_meta(meta: &Metadata) -> Self {
        let mut links = Self::default();
        let mut add = |symbol, id: &String| {
            if !links.symbols.is_empty() && !links.symbols.ends_with(symbol) {
                links.symbols.push(' ');
            }
            links.ids.push((links.symbols.len(), id.clone()));
            links.symbols.push(symbol);
        };
        if let Some(parent) = &meta.parent {
            add('^', parent);
        }
        for running in [true, false] {
            for (id, child) in &meta.children {
                if child.status.is_running() == running {
                    add(if running { ':' } else { '.' }, id);
                }
            }
        }
        links
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    fn id(&self, column: usize) -> Option<&str> {
        self.ids
            .iter()
            .find(|(col, _)| *col == column)
            .map(|(_, id)| id.as_str())
    }
}

#[derive(Default)]
pub(super) struct Relations {
    pub at: Mark,
    pub links: Links,
    hook: Option<Sub>,
    preview: Preview,
    inserted: Option<die_core::DecorationId>,
}

impl Relations {
    pub fn target(&self, t: &TextBuf, pos: usize) -> Option<&str> {
        let column = pos.checked_sub(self.at.pos(t)?)?;
        let id = self.links.id(column)?;
        (pos < t.len() && t.rope().byte(pos) == self.links.symbols.as_bytes()[column]).then_some(id)
    }
}

impl Live {
    pub(super) fn relative(&self, ctx: &Ctx, w: Option<WindowId>) -> Option<String> {
        let t = ctx.text(self.buf).ok()?;
        self.relations.target(t, t.cursor(w?)?).map(str::to_owned)
    }

    pub(super) fn sync_links(&mut self, ctx: &mut Ctx) -> Result {
        let Some(meta) = &self.meta else {
            return Ok(());
        };
        let links = Links::from_meta(meta);
        if !links.is_empty() && self.relations.at.pos(ctx.text(self.buf)?).is_none() {
            let line = crate::indicator::line_with_quota(
                0,
                true,
                meta.token_usage.marginal_input,
                meta.remaining_percent,
            );
            let mut b = Build::new();
            b.push("\n")
                .read_only(&line, Some(crate::indicator::FACE))
                .push("\n");
            let at = self.input.at(ctx.text(self.buf)?);
            self.above_input(ctx, b, None)?;
            self.relations.at.set(ctx.text_mut(self.buf)?, at + 1)?;
        }
        self.refresh_links(ctx, links)
    }

    pub(super) fn refresh_links(&mut self, ctx: &mut Ctx, next: Links) -> Result {
        let r = &mut self.relations;
        if next == r.links {
            return Ok(());
        }
        let wins = windows(ctx, self.buf);
        let t = ctx.text_mut(self.buf)?;
        let Some(start) = r.at.pos(t) else {
            return Ok(());
        };
        let end = t.line_start(t.line_of(start) + 1);
        let line = t.rope().byte_slice(start..end).to_string();
        let Some(width) = line.find('[') else {
            return Ok(());
        };
        if line[..width].trim_end() != r.links.symbols {
            return Ok(());
        }
        let right = line[width..].trim_end();
        let aligned = crate::parse::right_aligned(&next.symbols, right);
        let prefix = &aligned[..aligned.len() - right.len()];
        let keep = selections(t, &wins);
        if &line[..width] != prefix {
            t.tx(Origin::Extension)
                .silent()
                .replace(start..start + width, prefix)
                .commit()?;
        }
        let moved = |p: usize| {
            if p < start {
                return p;
            }
            if p >= start + width {
                return p - width + prefix.len();
            }
            let Some(id) = r.links.id(p - start) else {
                return p;
            };
            start
                + next
                    .ids
                    .iter()
                    .find(|(_, key)| key == id)
                    .map_or(next.symbols.len(), |(col, _)| *col)
        };
        for (w, sel) in keep {
            if (start..end).contains(&sel.head) || (start..end).contains(&sel.anchor) {
                t.set_selection(w, shifted(sel, moved));
            }
        }
        let buf = self.buf;
        if next.is_empty() {
            r.hook = None;
        } else if r.hook.is_none() {
            r.hook = Some(
                ctx.on_command_ended(move |ctx| on_chat(ctx, buf, |c, ctx| c.hover(ctx, false))),
            );
        }
        r.links = next;
        Ok(())
    }

    pub(super) fn hover(&mut self, ctx: &mut Ctx, refresh: bool) -> Result {
        if self.relations.links.is_empty() && self.relations.preview.id.is_empty() {
            return Ok(());
        }
        let buf = self.buf;
        let window = ctx.focused().filter(|_| ctx.focused_buffer() == Some(buf));
        let id = self.relative(ctx, window).unwrap_or_default();
        if self.relations.preview.id != id {
            self.relations.preview = Preview::default();
            self.draw_preview(ctx)?;
            self.relations.preview.id = id.clone();
        } else if !refresh {
            return Ok(());
        }
        let preview = &mut self.relations.preview;
        if id.is_empty() || preview.job.is_some() {
            return Ok(());
        }
        let work = preview.work(ctx)?;
        preview.job = Some(ctx.spawn(work, move |ctx, tail| {
            on_chat(ctx, buf, |chat, ctx| {
                let p = &mut chat.relations.preview;
                if p.id == id {
                    p.job = None;
                    if p.update(tail) {
                        chat.draw_preview(ctx)?;
                    }
                }
                Ok(())
            })
        }));
        Ok(())
    }

    pub(super) fn clear_links(&mut self, ctx: &mut Ctx) -> Result {
        self.relations.preview = Preview::default();
        self.draw_preview(ctx)?;
        self.refresh_links(ctx, Links::default())?;
        self.relations.at = Mark::default();
        Ok(())
    }

    fn draw_preview(&mut self, ctx: &mut Ctx) -> Result {
        let r = &mut self.relations;
        let t = ctx.text_mut(self.buf)?;
        let Some(start) = r.at.pos(t) else {
            return Ok(());
        };
        let at = t.line_start(t.line_of(start) + 1);
        let mut lines = vec![];
        r.preview.append(&mut lines, WIDTH);
        let (text, spans) = seek::join(&lines);
        let old = r.inserted.take().and_then(|id| t.undecorate(id));
        if text.is_empty() && old.is_none() {
            return Ok(());
        }
        let range = old.map_or(at..at, |d| d.range);
        let at = range.start;
        let end = at + text.len();
        t.tx(Origin::Extension)
            .silent()
            .replace(range, text)
            .commit()?;
        if at < end {
            r.inserted = Some(t.decorate(at..end, Deco::ReadOnly)?);
        }
        for (range, face) in spans {
            t.decorate(at + range.start..at + range.end, Deco::Face(face))?;
        }
        Ok(())
    }
}
