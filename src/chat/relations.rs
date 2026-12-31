use super::{Live, Mark, Metadata, WIDTH, on_chat, selections, shifted, windows};
use crate::browser::preview::Preview;
use die_core::{Ctx, Deco, Origin, Result, Sub, TextBuf, WindowId};
use std::time::Duration;

const PREVIEW_POLL: Duration = Duration::from_secs(1);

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

    fn is_parent(&self, id: &str) -> bool {
        self.symbols.starts_with('^') && self.id(0) == Some(id)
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
    timer: Option<Sub>,
    focus_tick: Option<Sub>,
    hint: Option<die_core::DecorationId>,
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
        if self.gone || (self.relations.links.is_empty() && self.relations.preview.id.is_empty()) {
            return Ok(());
        }
        let buf = self.buf;
        let window = ctx.focused().filter(|_| ctx.focused_buffer() == Some(buf));
        let id = self.relative(ctx, window).unwrap_or_default();
        if self.relations.preview.id != id {
            self.dismiss_preview(ctx)?;
            self.relations.preview.id = id.clone();
            if id.is_empty() {
                return Ok(());
            }
            self.relations.timer = Some(ctx.every(PREVIEW_POLL, move |ctx| {
                on_chat(ctx, buf, |chat, ctx| chat.hover(ctx, true))
            }));
            self.relations.focus_tick = Some(ctx.every(crate::indicator::TICK, move |ctx| {
                on_chat(ctx, buf, |chat, ctx| chat.preview_tick(ctx))
            }));
        } else if !refresh {
            return Ok(());
        }
        let preview = &mut self.relations.preview;
        if preview.job.is_some() {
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

    fn preview_tick(&mut self, ctx: &mut Ctx) -> Result {
        self.hover(ctx, false)?;
        if !self.relations.preview.running() {
            return Ok(());
        }
        self.relations.preview.advance_frame();
        self.draw_preview(ctx)
    }

    pub(super) fn dismiss_preview(&mut self, ctx: &mut Ctx) -> Result {
        self.relations.timer = None;
        self.relations.focus_tick = None;
        self.relations.preview = Preview::default();
        self.draw_preview(ctx)
    }

    pub(super) fn clear_links(&mut self, ctx: &mut Ctx) -> Result {
        self.dismiss_preview(ctx)?;
        self.refresh_links(ctx, Links::default())?;
        self.relations.at = Mark::default();
        Ok(())
    }

    pub(super) fn draw_preview(&mut self, ctx: &mut Ctx) -> Result {
        let r = &mut self.relations;
        if r.hint.is_none() && r.preview.id.is_empty() {
            return Ok(());
        }
        // Virtual text is shared by every window on the buffer.
        let t = ctx.text(self.buf)?;
        let width = windows(ctx, self.buf)
            .into_iter()
            .filter_map(|w| t.geometry(w))
            .fold(WIDTH, |width, g| width.min(g.text_w));
        let t = ctx.text_mut(self.buf)?;
        if let Some(old) = r.hint.take() {
            t.undecorate(old);
        }
        // Use the existing blank line above the indicator, never the transcript or input.
        if let Some(start) = r.at.pos(t)
            && let Some(at) = start.checked_sub(1)
            && t.line_start(t.line_of(at)) == at
            && let Some(hint) = r.preview.hint(width, r.links.is_parent(&r.preview.id))
        {
            r.hint = Some(t.decorate(at..start, Deco::Virtual(hint))?);
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn poll_before_send_callback_shares_the_turn_indicator() {
    for linked in [false, true] {
        check_poll_before_send_callback(linked);
    }
}

#[cfg(test)]
fn check_poll_before_send_callback(linked: bool) {
    use crate::{Orchid, chat, cli::FakeRunner, fixtures};
    use die_core::Harness;
    use serde_json::json;

    let root = fixtures::TempRoot::new("send-links");
    let id = "parent";
    let meta = fixtures::Meta::new(id);
    meta.write(root.path());
    fixtures::append(root.path(), id, &[]);
    let orchid = Orchid::for_tests(root.path(), FakeRunner::new());
    let mut h = Harness::new(vec![Box::new(orchid)]).unwrap();
    h.open_text("notes", "").unwrap();
    chat::open(&mut h, id).unwrap();
    let buf = h.focused_buffer().unwrap();
    let mut m: serde_json::Value = serde_json::from_str(&meta.json()).unwrap();
    if linked {
        m["children"] = json!({"child": {"status": "idle"}});
    }
    let path = crate::store::metadata_path(root.path(), id);
    chat::with_chat(&mut h, buf, |chat, ctx| {
        chat.begin_turn(ctx, "go", jiff::Timestamp::now(), None)?;
        chat.sending = 1;
        m["status"] = json!("idle");
        std::fs::write(&path, m.to_string()).unwrap();
        chat.tick(ctx)?;
        assert_eq!(chat.indicator.is_some(), linked);
        m["status"] = json!("running");
        std::fs::write(&path, m.to_string()).unwrap();
        chat.tick(ctx)?;
        assert!(chat.indicator.is_some());
        let before_callback = ctx.text(buf)?.rope().to_string();
        assert_eq!(before_callback.matches("[~63k][").count(), 1);
        chat.sent(ctx, "go", Ok(json!({"status": "running"})))?;
        assert_eq!(ctx.text(buf)?.rope().to_string(), before_callback);
        m["status"] = json!("idle");
        std::fs::write(&path, m.to_string()).unwrap();
        chat.tick(ctx)
    })
    .unwrap();
    let text = h.text(buf).unwrap().rope().to_string();
    assert_eq!(text.matches("[⣿]").count(), 1, "{text}");
    let row = text.lines().find(|s| s.ends_with("[⣿]")).unwrap();
    assert_eq!(row.starts_with('.'), linked);
    assert!(text.ends_with(&format!("{row}\n{}\n\n", chat::separator(Some("die")))));
}
