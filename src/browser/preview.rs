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
    pub(crate) animation: Option<Sub>,
    poll: Option<poll::Polling>,
    tail: Option<Tail>,
    frame: usize,
}

#[derive(PartialEq)]
pub(crate) struct Tail {
    lines: Vec<Entry>,
    stamp: Option<(u64, SystemTime)>,
    workspace: String,
    label: Option<String>,
    tokens: u64,
    running: bool,
}

#[derive(Clone, PartialEq)]
struct Entry {
    line: Line,
    kind: &'static str,
    excerpt: parse::Excerpt,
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
                label: meta.label,
                workspace: parse::workspace_name(meta.working_dir.as_deref()),
                tokens: meta.token_usage.marginal_input,
                running: meta.status.is_running(),
            })
        };
        Ok(work)
    }

    pub(crate) fn update(&mut self, tail: Option<Tail>) -> bool {
        if self.tail == tail {
            return false;
        }
        self.tail = tail;
        true
    }

    pub(crate) fn running(&self) -> bool {
        self.tail.as_ref().is_some_and(|t| t.running)
    }

    pub(crate) fn advance_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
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
                if p.update(tail) || running {
                    p.advance_frame();
                    b.schedule(ctx, buf);
                }
                Ok(())
            }))?
            .transpose()?;
            Ok(())
        }));
        Ok(())
    }

    pub(crate) fn hint(&self, width: usize) -> Option<die_core::Styled> {
        let tail = self.tail.as_ref()?;
        let status = indicator::line(self.frame, !tail.running, tail.tokens);
        let status = status.trim_start();
        let label = tail
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let label = single_line(label.unwrap_or(&tail.workspace));
        let label_field = |available: usize| {
            let cols = available.min(13);
            parse::pad(&parse::truncate_width(&label, cols, ""), cols)
        };
        let room = width.checked_sub(parse::width(status) + 6)?;
        let Some(entry) = tail.lines.last() else {
            let name = label_field(room);
            let gap = width - parse::width(status) - parse::width(&name) - 2;
            let mut hint = die_core::Styled::from(format!("[{name}]{:gap$}", ""));
            append_status(&mut hint, status, !tail.running);
            return Some(hint);
        };
        // Two bracket pairs and the second four-space gap.
        let fields = room.checked_sub(8)?;
        let kind = parse::truncate_width(entry.kind, fields.checked_sub(2)?, "");
        let left = fields - parse::width(&kind);
        let name = label_field(left.saturating_sub(4).max(1));
        let cols = left - parse::width(&name);
        let text = entry.excerpt.fit(cols);
        let pad = cols - parse::width(&text);
        let prefix = format!("[{name}]    ");
        let stub = format!("[{kind}][{text}{:pad$}]", "");
        let mut hint = die_core::Styled::from(format!("{prefix}{stub}    "));
        if matches!(entry.kind, "stop" | "fail") {
            hint.faces
                .push((prefix.len()..prefix.len() + stub.len(), face::FAILURE_STUB));
        }
        append_status(&mut hint, status, !tail.running);
        Some(hint)
    }

    pub fn append(&self, lines: &mut Vec<Line>, width: usize) {
        let Some(t) = &self.tail else { return };
        let end = lines.len() + HEIGHT;
        lines.push(Line::default());
        lines.push(Line::new(&"─".repeat(width), Some(seek::face::SEPARATOR)));
        lines.push(Line::default());
        lines.extend(t.lines.iter().map(|e| e.line.clone().truncated(width)));
        lines.resize(end - 2, Line::default());
        let status = indicator::line(self.frame, !t.running, t.tokens);
        let mut line = Line::default();
        for (text, face) in indicator::segments(&status[parse::WIDTH - width..], !t.running) {
            line.push(text, Some(face));
        }
        lines.push(line);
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

fn append_status(hint: &mut die_core::Styled, status: &str, finished: bool) {
    for (text, face) in indicator::segments(status, finished) {
        let at = hint.text.len();
        hint.text.push_str(text);
        hint.faces.push((at..hint.text.len(), face));
    }
}

fn latest_tool(run: &[store::Event]) -> (&'static str, parse::Excerpt) {
    let call = run.iter().rev().find_map(|event| match &event.kind {
        store::EventKind::ToolCall { calls } => calls.last(),
        _ => None,
    });
    use parse::Excerpt::{Path, Text};
    let Some(call) = call else {
        return ("rslt", Text(String::new()));
    };
    let (kind, excerpt) = parse::call_parts(call);
    let excerpt = match excerpt {
        Text(text) => Text(single_line(&text)),
        Path(path) => Path(single_line(&path)),
    };
    (kind, excerpt)
}

// Virtual text displays tabs and newlines as one space, unlike transcript text.
fn single_line(text: &str) -> String {
    text.replace(['\n', '\t'], " ")
}

fn recent(path: &Path, bytes: u64, zone: &TimeZone) -> Vec<Entry> {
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
                let stub = ToolGroup::summary(run).stub(zone);
                let (kind, excerpt) = latest_tool(run);
                return Entry {
                    line: Line::new(&stub, Some(parse::face::STUB)),
                    kind,
                    excerpt,
                };
            }
            let line = match parse::shown(&run[0], true, zone) {
                parse::Shown::Sections(s) => Line::new(&s[0].stub, Some(s[0].face)),
                parse::Shown::Raw(s) => Line::new(&parse::preview(&s), None),
                parse::Shown::Nothing => Line::default(),
            };
            let (kind, text) = match &run[0].kind {
                store::EventKind::Message { role, content } if role == "user" => {
                    match parse::child_body(content) {
                        Some(body) => ("chld", body.trim()),
                        None => ("user", content.as_str()),
                    }
                }
                store::EventKind::Message { content, .. } => ("agnt", content.as_str()),
                store::EventKind::Termination { reason } => {
                    (parse::termination_kind(reason), reason.as_str())
                }
                store::EventKind::Failure { message } => ("fail", message.as_str()),
                _ => ("event", line.text.as_str()),
            };
            let text = parse::truncate_width(&single_line(text), parse::WIDTH, "");
            let excerpt = parse::Excerpt::Text(text);
            Entry {
                line,
                kind,
                excerpt,
            }
        })
        .collect();
    lines.reverse();
    lines
}
