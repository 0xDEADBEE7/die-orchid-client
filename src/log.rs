//! Recent client diagnostics, exposed on demand by `orchid-client-log`.

use crate::Orchid;
use die_core::{Ctx, Origin, Result};
use jiff::Timestamp;

/// Its name.
pub const BUFFER: &str = "*Orchid Log*";

impl Orchid {
    /// Keep recent lines even when the log buffer isn't open.
    pub fn log(&mut self, ctx: &mut Ctx, what: &str) -> Result {
        let time = crate::parse::local_time(Timestamp::now(), self.zone());
        let entry = format!("[{time}] {what}\n");
        self.recent_log
            .extend(entry.split_inclusive('\n').map(String::from));
        self.recent_log
            .drain(..self.recent_log.len().saturating_sub(self.options.log_lines));
        let Some(buf) = ctx.find_buffer(BUFFER) else {
            return Ok(());
        };
        ctx.append_output(buf, &entry);
        let t = ctx.text_mut(buf)?;
        // The line after the last newline is empty, and doesn't count.
        let lines = t.line_count().saturating_sub(1);
        if lines > self.options.log_lines {
            let cut = t.line_start(lines - self.options.log_lines);
            t.tx(Origin::Extension).silent().delete(0..cut).commit()?;
            t.set_modified(false);
        }
        Ok(())
    }
}

/// Open the diagnostic buffer without changing windows.
pub fn buffer(ctx: &mut Ctx) -> Result<die_core::BufferId> {
    ctx.with_ext(|o: &mut Orchid, ctx| {
        let text: String = o.recent_log.iter().map(String::as_str).collect();
        ctx.output_buffer(BUFFER, &text, o.root())
    })?
}

pub(crate) fn show(ctx: &mut Ctx, _: &die_core::Args) -> Result {
    let buf = buffer(ctx)?;
    crate::display_buffer(ctx, buf)
}

/// [`Orchid::log`], from outside the extension.
pub fn log(ctx: &mut Ctx, what: &str) -> Result {
    ctx.with_ext(|o: &mut Orchid, ctx| o.log(ctx, what))?
}
