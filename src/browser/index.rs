use super::{Browser, Row, quiet, schedule};
use crate::cli::{Cmd, Outcome};
use crate::store::Status;
use crate::{Orchid, cli};
use die_core::{BufferId, Ctx, Result, Sub};
use jiff::Timestamp;
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Deserialize)]
pub(super) struct Candidate {
    pub id: String,
    label: Option<String>,
    #[serde(flatten)]
    summary: Summary,
}

#[derive(Clone, Copy, Default, Deserialize)]
struct Summary {
    status: Option<Status>,
    #[serde(default, deserialize_with = "crate::store::timestamp")]
    updated_at: Option<Timestamp>,
}

impl Candidate {
    fn text(&self) -> &str {
        self.label
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.id)
    }
}

impl Index {
    fn summary(&self, id: &str, o: &Orchid) -> Summary {
        let page = self.summaries.get(id).copied().unwrap_or_default();
        let Some(known) = o.session(id) else {
            return page;
        };
        let status = if known.updated_at >= page.updated_at {
            Some(known.status)
        } else {
            page.status.or(Some(known.status))
        };
        Summary {
            status,
            updated_at: page.updated_at.max(known.updated_at),
        }
    }

    pub fn running(&self, id: &str, o: &Orchid) -> Option<bool> {
        self.summary(id, o).status.map(Status::is_running)
    }

    pub fn row(&self, c: &Candidate, o: &Orchid, ctx: &Ctx) -> Row {
        let summary = self.summary(&c.id, o);
        Row {
            id: c.id.clone(),
            label: c.text().to_owned(),
            active: o.chat_buffer(ctx, &c.id).is_some(),
            running: summary.status.is_some_and(Status::is_running),
            updated_at: summary.updated_at,
        }
    }
}

#[derive(Deserialize)]
struct Page {
    sessions: Vec<Candidate>,
    cursor: Option<String>,
}

#[derive(Default)]
pub(super) struct Index {
    sessions: Vec<Candidate>,
    summaries: HashMap<String, Summary>,
    cursor: Option<String>,
    labels: Option<Vec<Candidate>>,
    page_job: Option<Sub>,
    label_job: Option<Sub>,
}

impl Index {
    pub fn rows(&self, query: &str) -> Vec<&Candidate> {
        if query.is_empty() {
            return self.sessions.iter().collect();
        }
        let query = query.to_lowercase();
        let mut matches: Vec<_> = self
            .labels
            .iter()
            .flatten()
            .filter_map(|c| score(&query, c.text()).map(|rank| (rank, c)))
            .collect();
        matches.sort_by_key(|(rank, _)| *rank);
        matches.into_iter().map(|(_, c)| c).collect()
    }

    pub fn waiting(&self, query: &str) -> bool {
        if query.is_empty() {
            self.sessions.is_empty() && self.page_job.is_some()
        } else {
            self.label_job.is_some()
        }
    }

    pub fn labels(&mut self, ctx: &mut Ctx, buf: BufferId) -> Result {
        if self.labels.is_none() && self.label_job.is_none() {
            self.request(ctx, buf, Cmd::Labels)?;
        }
        Ok(())
    }

    pub fn prefetch(&mut self, ctx: &mut Ctx, buf: BufferId, end: usize) -> Result {
        if self.page_job.is_none()
            && end.saturating_add(5) >= self.sessions.len()
            && let Some(token) = &self.cursor
        {
            self.request(ctx, buf, Cmd::ListPage(token.clone()))?;
        }
        Ok(())
    }

    fn request(&mut self, ctx: &mut Ctx, buf: BufferId, cmd: Cmd) -> Result {
        let labels = cmd == Cmd::Labels;
        let done = move |ctx: &mut Ctx, out: Outcome| {
            let result = out
                .map_err(|e| e.to_string())
                .and_then(|v| serde_json::from_value::<Page>(v).map_err(|e| e.to_string()));
            quiet(ctx.with_mode(buf, |b: &mut Browser, ctx| {
                let index = &mut b.index;
                if labels {
                    index.label_job = None;
                } else {
                    index.page_job = None;
                }
                match result {
                    Ok(page) if labels => index.labels = Some(page.sessions),
                    Ok(page) => {
                        index
                            .summaries
                            .extend(page.sessions.iter().map(|c| (c.id.clone(), c.summary)));
                        index.sessions.extend(page.sessions);
                        index.cursor = page.cursor;
                    }
                    Err(e) => {
                        if !labels {
                            index.cursor = None;
                        }
                        ctx.messages
                            .push(format!("Session browser: {e}. Press g to refresh."));
                    }
                }
            }))?;
            schedule(ctx, buf)
        };
        let job = cli(ctx)?.run(ctx, cmd, None, done);
        if labels {
            self.label_job = Some(job);
        } else {
            self.page_job = Some(job);
        }
        Ok(())
    }
}

pub(super) fn refresh(ctx: &mut Ctx, buf: BufferId) -> Result {
    quiet(ctx.with_mode(buf, |b: &mut Browser, ctx| -> Result {
        b.index = Index::default();
        b.index.request(ctx, buf, Cmd::List)?;
        if b.searching || !b.query.is_empty() {
            b.index.labels(ctx, buf)?;
        }
        Ok(())
    }))?
    .transpose()?;
    Ok(())
}

// Prefer exact, then compact, early subsequences. Stable ties retain CLI order.
pub(super) fn score(query: &str, text: &str) -> Option<(bool, usize, usize)> {
    let text = text.to_lowercase();
    let mut chars = text.chars().enumerate();
    let mut start = 0;
    let mut gaps = 0;
    for (i, q) in query.chars().enumerate() {
        let (at, _) = chars.find(|(_, c)| *c == q)?;
        if i == 0 {
            start = at;
        }
        gaps = at - start - i;
    }
    Some((text != query, gaps, start))
}
