//! A turn's right-aligned marginal input and activity spinner.

use crate::sections::{Build, Mark};
use crate::{face, parse};
use die_core::{BufferId, Ctx, Deco, Origin, Result, Selection, Sub, WindowId};
use std::time::Duration;

/// The dim face for the status outside an active spinner.
pub const FACE: &str = "shadow";

/// How often the line is drawn again while the turn runs.
pub const TICK: Duration = Duration::from_millis(100);
const FRAMES: [char; 8] = ['⢹', '⣸', '⣴', '⣦', '⣇', '⡏', '⠟', '⠻'];

/// One frame, ending at column 80.
pub fn line(frame: usize, finished: bool, tokens: u64) -> String {
    line_with_quota(frame, finished, tokens, None)
}

pub(crate) fn line_with_quota(
    frame: usize,
    finished: bool,
    tokens: u64,
    remaining: Option<u8>,
) -> String {
    let dot = if finished {
        '⣿'
    } else {
        FRAMES[frame % FRAMES.len()]
    };
    let count = match tokens {
        0 => String::new(),
        n => format!("[~{}]", parse::format_tokens(n).trim_start()),
    };
    let quota = remaining.map_or_else(String::new, |n| format!("[{n}%]"));
    parse::right_aligned("", &format!("{count}{quota}[{dot}]"))
}

/// Split a status row into its dim prefix and, while running, the bright bracketed spinner.
pub(crate) fn segments(row: &str, finished: bool) -> impl Iterator<Item = (&str, &'static str)> {
    let split = if finished {
        row.len()
    } else {
        row.rfind('[').expect("bracketed spinner")
    };
    let (dim, spinner) = row.split_at(split);
    [(dim, FACE), (spinner, face::RUNNING_SPINNER)]
        .into_iter()
        .filter(|(text, _)| !text.is_empty())
}

pub(crate) fn push(b: &mut Build, row: &str, finished: bool) {
    for (text, face) in segments(row, finished) {
        b.styled(text, face);
    }
}

/// A turn's indicator, while it runs.
pub struct Indicator {
    /// The line's start.
    at: Mark,
    /// When it started counting, on the editor's clock.
    since: Duration,
    /// Latest marginal input.
    pub tokens: u64,
    pub(crate) remaining: Option<u8>,
    /// Dropped when the turn ends.
    pub timer: Option<Sub>,
}

impl Indicator {
    /// Start at the first frame.
    pub fn new(ctx: &Ctx, at: Mark, tokens: u64) -> Indicator {
        Indicator {
            at,
            since: ctx.now(),
            tokens,
            remaining: None,
            timer: None,
        }
    }

    /// Draw the line again in `buf`, silently, keeping each window's selection where it was on
    /// it, both ends, its shape and its goal column, as Emacs saved and restored every window's
    /// point and its region went on. Nothing if the text there isn't the indicator's any more, as
    /// after you deleted it.
    pub fn draw(&self, ctx: &mut Ctx, buf: BufferId, finished: bool) -> Result {
        let elapsed = ctx.now().saturating_sub(self.since);
        let frame = (elapsed.as_millis() / TICK.as_millis()) as usize;
        let mut new = line_with_quota(frame, finished, self.tokens, self.remaining);
        let windows: Vec<WindowId> = ctx
            .window_list()
            .into_iter()
            .filter(|w| ctx.window_buffer(*w) == Some(buf))
            .collect();
        let t = ctx.text_mut(buf)?;
        let Some(start) = self.at.pos(t) else {
            return Ok(());
        };
        let rest = t.rope().byte_slice(start..).to_string();
        let end = start + rest.find('\n').unwrap_or(rest.len());
        let old = &rest[..end - start];
        let prefix = old.trim_start_matches(['^', ':', '.', ' ']);
        let links = old[..old.len() - prefix.len()].trim_end();
        if !prefix
            .strip_suffix(']')
            .is_some_and(|s| s.ends_with(FRAMES) || s.ends_with('⣿'))
        {
            return Ok(());
        }
        new = parse::right_aligned(links, new.trim_start());
        if old == new {
            return Ok(());
        }
        let on = |p: &usize| (start..=end).contains(p);
        let on_it: Vec<(WindowId, Selection)> = crate::chat::selections(t, &windows)
            .into_iter()
            .filter(|(_, s)| on(&s.anchor) || on(&s.head))
            .collect();
        // Rebuild the row's faces: replacement collapses interior span endpoints.
        let line_end = start + (end - start + 1).min(rest.len());
        let old_faces: Vec<_> = t
            .decorations()
            .filter(|(_, d)| {
                start <= d.range.start
                    && d.range.start < end
                    && d.range.end <= line_end
                    && matches!(d.deco, Deco::Face(FACE | face::RUNNING_SPINNER))
            })
            .map(|(id, _)| id)
            .collect();
        let mut at = start;
        let new_faces = segments(&new, finished)
            .map(|(text, face)| {
                let range = at..at + text.len();
                at = range.end;
                (range, Deco::Face(face))
            })
            .collect();
        let len = new.len();
        t.tx(Origin::Extension)
            .silent()
            .replace(start..end, new)
            .commit()?;
        t.redecorate(&old_faces, new_faces)?;
        let moved = |p: usize| match p {
            p if p < start => p,
            p if p <= end => start + (p - start).min(len),
            p => p - end + start + len,
        };
        for (w, sel) in on_it {
            t.set_selection(w, crate::chat::shifted(sel, moved));
        }
        Ok(())
    }

    /// Whether a window shows `buf`, so drawing it is worth it.
    pub fn seen(ctx: &Ctx, buf: BufferId) -> bool {
        let windows = ctx.window_list();
        windows.iter().any(|w| ctx.window_buffer(*w) == Some(buf))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snake_wraps_and_stops_at_column_80() {
        for (frame, dot) in "⢹⣸⣴⣦⣇⡏⠟⠻⢹".chars().enumerate() {
            let row = line(frame, false, 76_123);
            assert_eq!(row.trim_start(), format!("[~76k][{dot}]"));
            assert_eq!(parse::width(&row), 80);
        }
        assert_eq!(line(4, true, 0), format!("{}[⣿]", " ".repeat(77)));
    }
}
