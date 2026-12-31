use super::{Build, New, Sections, Tag, hide};
use crate::parse;
use crate::store::{Event, EventKind};
use die_core::{Deco, Origin, Result, TextBuf};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use std::rc::Rc;

pub(crate) struct ToolGroup {
    id: u64,
    calls: usize,
    tokens: Option<u64>,
    time: Option<Timestamp>,
}

impl ToolGroup {
    pub(crate) fn includes(event: &Event) -> bool {
        matches!(
            event.kind,
            EventKind::ToolCall { .. } | EventKind::ToolResult { .. }
        )
    }

    fn record(&mut self, event: &Event) {
        if let EventKind::ToolCall { calls } = &event.kind {
            self.calls += calls.len();
        }
        self.tokens = event.marginal_input().or(self.tokens);
        self.time = event.timestamp.or(self.time);
    }

    pub(crate) fn stub(&self, zone: &TimeZone) -> String {
        parse::tool_stub(self.calls, self.time, self.tokens, zone)
    }

    pub(crate) fn summary<T: std::borrow::Borrow<Event>>(events: &[T]) -> Self {
        let mut group = Self {
            id: 0,
            calls: 0,
            tokens: None,
            time: None,
        };
        for event in events {
            group.record(event.borrow());
        }
        group
    }

    pub(crate) fn build(
        b: &mut Build,
        events: &[Rc<Event>],
        zone: &TimeZone,
        sections: &Sections,
    ) -> Self {
        let first = &events[0];
        let mut group = Self::summary(events);
        group.id = sections.next + b.sections.len() as u64;
        let start = b.len();
        b.styled(&group.stub(zone), parse::face::STUB);
        let stub_end = b.len();
        b.push("\n");
        let index = b.sections.len();
        b.sections.push(New {
            #[cfg(feature = "markdown")]
            body: None,
            start,
            stub_end,
            end: stub_end,
            lazy: None,
            key: first.event_id.as_ref().map(|id| format!("{id}#tools")),
            user_message: false,
        });
        for e in events {
            b.event_in(e, false, zone, true);
        }
        b.sections[index].end = b.len() - 1;
        group
    }

    pub(crate) fn append(
        &mut self,
        sections: &mut Sections,
        t: &mut TextBuf,
        event: &Rc<Event>,
        zone: &TimeZone,
    ) -> Result {
        self.record(event);
        let (start, stub_end, end) = sections.range(t, self.id).expect("active tool group");
        let mut child = Build::new();
        // Replace the trailing newline so marks at the assistant cursor follow the edit.
        child.push("\n");
        child.event_in(event, false, zone, true);
        let new_end = end + child.len() - 1;
        sections.place(t, end..end + 1, child)?;

        let entry = sections.by_id.get_mut(&self.id).unwrap();
        let tag = Deco::Tag(Rc::new(Tag(self.id, entry.key.clone())));
        let mut old = vec![entry.tag];
        let mut new = vec![(start..new_end, tag)];
        if let Some(h) = entry.hide {
            old.push(h);
            new.push((stub_end..new_end, hide()));
        }
        let ids = t.redecorate(&old, new)?;
        entry.tag = ids[0];
        entry.hide = ids.get(1).copied();
        t.tx(Origin::Extension)
            .silent()
            .replace(start..stub_end, self.stub(zone))
            .commit()?;
        Ok(())
    }
}
