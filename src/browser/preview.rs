use super::{Browser, Line, quiet};
use crate::{Orchid, face, indicator, parse, poll, sections::ToolGroup, seek, store};
use die_core::{BufferId, Ctx, Result, Sub};
use jiff::tz::TimeZone;
use std::path::Path;
use std::time::SystemTime;

const HEIGHT: usize = 9;
const MAX_SESSIONS: usize = 8;

pub(super) fn list_height((width, height): (usize, usize)) -> usize {
    if width >= 60 && height >= seek::chrome(0) + 4 + HEIGHT {
        (height - HEIGHT).min(seek::chrome(0) + MAX_SESSIONS)
    } else {
        height
    }
}

#[derive(Default)]
pub(crate) struct Preview {
    pub(crate) id: String,
    pub(crate) job: Option<Sub>,
    poll: Option<poll::Polling>,
    tail: Option<Tail>,
    frame: usize,
}

#[derive(PartialEq)]
pub(crate) struct Tail {
    lines: Vec<Line>,
    stamp: Option<(u64, SystemTime)>,
    workspace: String,
    tokens: u64,
    running: bool,
}

impl Preview {
    pub fn select(&mut self, ctx: &mut Ctx, buf: BufferId, id: Option<&str>) -> Result {
        let Some(id) = id else {
            *self = Self::default();
            return Ok(());
        };
        if self.id == id {
            return Ok(());
        }
        self.id = id.to_owned();
        self.tail = None;
        self.job = None;
        if self.poll.is_none() {
            self.poll = Some(poll::subscribe(ctx, move |ctx| {
                if ctx
                    .window_list()
                    .iter()
                    .any(|w| ctx.window_buffer(*w) == Some(buf))
                {
                    quiet(ctx.with_mode(buf, |b: &mut Browser, ctx| b.preview.load(ctx, buf)))?
                        .transpose()?;
                }
                Ok(())
            })?);
        }
        self.load(ctx, buf)
    }

    pub(crate) fn work(
        &self,
        ctx: &mut Ctx,
    ) -> Result<impl FnOnce() -> Option<Tail> + Send + 'static + use<>> {
        let (root, zone, bytes) = ctx.with_ext(|o: &mut Orchid, _| {
            (
                o.root().to_owned(),
                o.zone().clone(),
                o.options.restore_max_bytes,
            )
        })?;
        let id = self.id.clone();
        let cached = self
            .tail
            .as_ref()
            .and_then(|t| t.stamp.map(|s| (s, t.lines.clone())));
        let work = move || {
            let meta = store::read_metadata(&root, &id).ok()?;
            let path = store::events_path(&root, &id);
            let stamp = path
                .metadata()
                .ok()
                .and_then(|m| Some((m.len(), m.modified().ok()?)));
            let lines = match cached {
                Some((old, lines)) if Some(old) == stamp => lines,
                _ => recent(&path, bytes, &zone),
            };
            Some(Tail {
                lines,
                stamp,
                workspace: parse::workspace_name(meta.working_dir.as_deref()),
                tokens: meta.token_usage.marginal_input,
                running: meta.status.is_running(),
            })
        };
        Ok(work)
    }

    pub(crate) fn update(&mut self, tail: Option<Tail>) -> bool {
        if !tail.as_ref().is_some_and(|t| t.running) && self.tail == tail {
            return false;
        }
        self.tail = tail;
        self.frame = self.frame.wrapping_add(1);
        true
    }

    fn load(&mut self, ctx: &mut Ctx, buf: BufferId) -> Result {
        if self.job.is_some() {
            return Ok(());
        }
        let work = self.work(ctx)?;
        self.job = Some(ctx.spawn(work, move |ctx, tail| {
            quiet(ctx.with_mode(buf, |b: &mut Browser, ctx| -> Result {
                let p = &mut b.preview;
                p.job = None;
                let running = tail.as_ref().is_some_and(|t| t.running);
                if let Some(poll) = &p.poll {
                    poll::set_fast(ctx, poll, running)?;
                }
                if p.update(tail) {
                    b.schedule(ctx, buf);
                }
                Ok(())
            }))?
            .transpose()?;
            Ok(())
        }));
        Ok(())
    }

    pub(crate) fn hint(&self, width: usize) -> Option<String> {
        let tail = self.tail.as_ref()?;
        let last = tail.lines.last().map_or("", |line| line.text.as_str());
        let hint = format!("{}: {last}", tail.workspace);
        Some(parse::truncate_width(&hint, width, ".."))
    }

    pub fn append(&self, lines: &mut Vec<Line>, width: usize) {
        let Some(t) = &self.tail else { return };
        let end = lines.len() + HEIGHT;
        lines.push(Line::default());
        lines.push(Line::new(&"─".repeat(width), Some(seek::face::SEPARATOR)));
        lines.push(Line::default());
        lines.extend(t.lines.iter().cloned().map(|l| l.truncated(width)));
        lines.resize(end - 2, Line::default());
        let status = indicator::line(self.frame, !t.running, t.tokens);
        lines.push(Line::new(
            &status[parse::WIDTH - width..],
            Some(indicator::FACE),
        ));
        let name = parse::truncate_width(&t.workspace, width - 4, "..");
        let pad = width - parse::width(&name) - 4;
        let label = format!(
            "{}  {name}  {}",
            "─".repeat(pad / 2),
            "─".repeat(pad - pad / 2)
        );
        lines.push(Line::new(&label, Some(face::SEPARATOR)));
    }
}

fn recent(path: &Path, bytes: u64, zone: &TimeZone) -> Vec<Line> {
    let Ok(history) = store::restore(path, bytes, 128, |e| parse::shows(e, true)) else {
        return vec![];
    };
    let mut lines: Vec<_> = history
        .events
        .chunk_by(|a, b| ToolGroup::includes(a) && ToolGroup::includes(b))
        .rev()
        .take(3)
        .map(|run| {
            if ToolGroup::includes(&run[0]) {
                return Line::new(&ToolGroup::summary(run).stub(zone), Some(parse::face::STUB));
            }
            match parse::shown(&run[0], true, zone) {
                parse::Shown::Sections(s) => Line::new(&s[0].stub, Some(s[0].face)),
                parse::Shown::Raw(s) => Line::new(&parse::preview(&s), None),
                parse::Shown::Nothing => Line::default(),
            }
        })
        .collect();
    lines.reverse();
    lines
}
