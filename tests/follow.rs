//! A chat following its session, on the harness's fake clock, with die-vim: events streaming in
//! while you type, sending, `[SYSTEM]`, the processing indicator and each of orchid's ends, a
//! session already running when it opens (B2), the restore meeting the follow (B9), an archived
//! session (B8), a turn sent from elsewhere, a new session's pending chat, and a restart. The
//! Emacs client's `orchid-chat-send-test`, `orchid-chat-display-test`,
//! `orchid-processing-indicator-test` and `orchid-log-*-test` specs that hold for orchid 0.2 are
//! here. orchid is faked: a test plays its part by writing the session's files.

use die_test_cap as _;

use die_core::{BufferId, Deco, Harness, Rgb, Side, State, WindowId, parse_keys};
use die_orchid_client::cli::{Call, FakeRunner, Reply};
use die_orchid_client::fixtures::{self, Meta, TempRoot};
use die_orchid_client::poll::{FAST, SLOW};
use die_orchid_client::store::{self, Status};
use die_orchid_client::{Kind, Orchid, chat, indicator, log, parse};
use die_vim::Vim;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

const ID: &str = "0f1e2d3c-aaaa-bbbb-cccc-123456789abc";
const NAME: &str = "*orchid-chat-default-die-89abc*";
const SECOND: Duration = Duration::from_secs(1);

fn harness(root: &TempRoot, fake: &FakeRunner) -> Harness {
    let orchid = Orchid::for_tests(root.path(), fake.clone());
    let mut h = Harness::new(vec![Box::new(Vim::default()), Box::new(orchid)]).unwrap();
    h.open_text("notes", "").unwrap();
    h.set_window_size(80, 40);
    h
}

fn meta(status: &str) -> Meta {
    let mut m = Meta::new(ID);
    m.status = status.into();
    m
}

/// orchid's part in a send: the session runs, and `send` says so.
fn sends(fake: &FakeRunner, root: &TempRoot) {
    let root = root.path().to_path_buf();
    fake.on("send", move |_: &Call| {
        meta("running").write(&root);
        Reply::ok(&json!({"id": ID, "status": "running", "pid": 4242}).to_string())
    });
}

/// A chat on a session in `status` with these events.
fn opened(h: &mut Harness, root: &TempRoot, m: Meta, events: &[String]) -> (BufferId, WindowId) {
    m.write(root.path());
    fixtures::append(root.path(), &m.id, events);
    chat::open(h, &m.id).unwrap();
    h.run_until_idle();
    assert!(h.take_errors().is_empty());
    (h.focused_buffer().unwrap(), h.focused().unwrap())
}

fn text(h: &Harness, b: BufferId) -> String {
    h.text(b).unwrap().rope().to_string()
}

/// What follows the last separator's blank line: your input.
fn input(h: &Harness, b: BufferId) -> String {
    let t = text(h, b);
    let sep = chat::separator(Some("die"));
    let after = t.rsplit_once(&format!("{sep}\n\n")).map(|x| x.1);
    after.unwrap_or_default().to_string()
}

fn rows(h: &mut Harness) -> Vec<String> {
    let screen = h.screen();
    let mut all: Vec<String> = screen.lines().map(String::from).collect();
    all.truncate(all.len().saturating_sub(2));
    while all.last().is_some_and(String::is_empty) {
        all.pop();
    }
    all
}

fn keys(h: &mut Harness, k: &str) -> Vec<String> {
    let log = h.type_keys(k).unwrap();
    log.into_iter().flat_map(|k| k.errors).collect()
}

/// Keys, each taken in turn without waiting for a job, as typed while one is out.
fn keys_now(h: &mut Harness, k: &str) {
    for ev in parse_keys(k).unwrap() {
        h.input(ev);
        while h.step() {}
    }
}

fn cursor(h: &Harness, b: BufferId, w: WindowId) -> usize {
    h.text(b).unwrap().cursor(w).unwrap()
}

/// The indicator's row, if it shows.
fn indicator_row(h: &mut Harness) -> Option<String> {
    let all = rows(h);
    all.into_iter()
        .rev()
        .find(|r| r.trim_start().starts_with("[~"))
}

/// Check the rendered status and return its row so callers can check its neighbors.
fn assert_status_colors(h: &mut Harness, status: &str, running: bool) -> usize {
    let shadow = h.face_style("shadow").unwrap().fg.unwrap();
    let scene = h.scene();
    let row = (0..scene.rows)
        .find(|&row| scene.row_text(row).ends_with(status))
        .expect("status on screen");
    let fg = if running { Rgb::hex("#ffffff") } else { shadow };
    for (col, cell) in scene.row(row)[..80].iter().enumerate() {
        assert_eq!(cell.fg, fg, "status row {row}, column {col}");
    }
    row
}

fn assert_status_separator_colors(h: &mut Harness, status_row: usize, running: bool) {
    let grey = h.face_style("orchid-chat-separator").unwrap().fg.unwrap();
    let scene = h.scene();
    let active = status_row + 1;
    let separator = chat::separator(Some("die"));
    assert_eq!(scene.row_text(active), separator);
    for row in 0..scene.rows {
        let line = scene.row_text(row);
        if line != separator && line != chat::rule() {
            continue;
        }
        let fg = if running && row == active {
            Rgb::hex("#ffffff")
        } else {
            grey
        };
        for (col, cell) in scene.row(row)[..80].iter().enumerate() {
            assert_eq!(cell.fg, fg, "separator row {row}, column {col}");
        }
    }
}

fn assert_white_hover(h: &mut Harness, marker: &str) -> String {
    let scene = h.scene();
    let (row, line) = (0..scene.rows)
        .map(|row| (row, scene.row_text(row)))
        .find(|(_, line)| line.contains(marker))
        .expect("hover preview on screen");
    assert_eq!(parse::width(&line), 80, "{line}");
    for (col, cell) in scene.row(row)[..80].iter().enumerate() {
        assert_eq!(cell.fg, Rgb::hex("#ffffff"), "column {col}: {line}");
    }
    line
}

fn period(h: &mut Harness) -> Option<Duration> {
    h.with_ext(|o: &mut Orchid, _| o.poll.period()).unwrap()
}

fn log_lines(h: &mut Harness) -> Vec<String> {
    let b = log::buffer(h).unwrap();
    text(h, b).lines().map(|l| l[11..].to_string()).collect()
}

/// A line of `events.jsonl` that happened `ago` before now, on the wall clock.
fn message_ago(id: &str, role: &str, content: &str, ago: Duration) -> String {
    let at = jiff::Timestamp::now() - jiff::SignedDuration::try_from(ago).unwrap();
    let fields = json!({"type": "message", "role": role, "content": content});
    fixtures::line(id, &at.to_string(), fixtures::MARGINAL, fields)
}

// ------------------------------------------------------------------ streaming and typing

fn linked_session(root: &TempRoot, status: &str) {
    let mut m: serde_json::Value = serde_json::from_str(&meta(status).json()).unwrap();
    m["children"] = json!({"alpha": {"status": "idle"}});
    m["subscription"] = json!({"windows": [{"remaining_percent": 94}]});
    std::fs::write(store::metadata_path(root.path(), ID), m.to_string()).unwrap();
}

fn check_linked_turn(h: &Harness, b: BufferId, w: WindowId, history: usize) {
    let t = text(h, b);
    let row = t.lines().find(|s| s.starts_with('.')).unwrap();
    assert!(row.ends_with("[~63k][94%][⣿]"), "{row}");
    assert_eq!(t.matches("[⣿]").count(), history + 1, "{t}");
    let sep = chat::separator(Some("die"));
    assert!(t.ends_with(&format!("{row}\n{sep}\n\ndraft")), "{t}");
    assert_eq!(cursor(h, b, w), t.len());
}

#[test]
fn completed_external_turn_keeps_links_above_the_rule() {
    let root = TempRoot::new("external-links");
    let mut h = harness(&root, &FakeRunner::new());
    let (b, w) = opened(
        &mut h,
        &root,
        meta("idle"),
        &[fixtures::message("old", "assistant", "history")],
    );
    keys(&mut h, "idraft");
    linked_session(&root, "idle");
    fixtures::append(
        root.path(),
        ID,
        &[
            fixtures::message("u", "user", "external"),
            fixtures::message("a", "assistant", "answer"),
        ],
    );
    h.advance(SLOW);
    check_linked_turn(&h, b, w, 1);
    assert!(text(&h, b).contains("history"));
}

#[test]
fn late_events_stay_above_the_restored_indicator() {
    let root = TempRoot::new("late-links");
    let mut h = harness(&root, &FakeRunner::new());
    let (b, w) = opened(
        &mut h,
        &root,
        meta("idle"),
        &[fixtures::message("u", "user", "question")],
    );
    keys(&mut h, "idraft");
    linked_session(&root, "idle");
    fixtures::append(
        root.path(),
        ID,
        &[fixtures::message("a", "assistant", "answer")],
    );
    h.advance(SLOW);
    let t = text(&h, b);
    assert!(t.find("answer").unwrap() < t.find("[⣿]").unwrap(), "{t}");
    assert_eq!(input(&h, b), "draft");
    assert_eq!(cursor(&h, b, w), t.len());
}

fn child_notice(id: &str, body: &str) -> String {
    let content = format!(r#"<subagent id="{ID}" status="idle">{body}</subagent>"#);
    fixtures::message(id, "user", &content)
}

fn check_notices(h: &mut Harness, b: BufferId, w: WindowId) {
    let t = text(h, b);
    assert_eq!(t.matches("[chld]").count(), 2, "{t}");
    assert!(!t.contains("subagent"));
    let first = t.lines().find(|s| s.starts_with("[chld]")).unwrap();
    assert!(first.starts_with("[chld]    [Committed locally"));
    assert!(first.ends_with("[ 63k] [11:16:46]"));
    assert_eq!(parse::width(first), 80);
    assert!(t.contains("[chld]    [Second child"));
    assert!(
        !h.screen()
            .lines()
            .any(|l| l.starts_with("  indented detail"))
    );
    h.text_mut(b).unwrap().set_cursor(w, t.find(first).unwrap());
    assert!(keys(h, "<Tab>").is_empty());
    assert!(text(h, b).contains("\nCommitted locally\n\n  indented detail <ok> & done\n"));
    assert!(h.screen().contains("  indented detail <ok> & done"));
}

#[test]
fn child_notifications_stream_inline_and_reopen_without_turn_boundaries() {
    let root = TempRoot::new("child-notices");
    let fake = FakeRunner::new();
    let mut h = harness(&root, &fake);
    let (b, w) = opened(
        &mut h,
        &root,
        meta("running"),
        &[fixtures::message("u", "user", "start")],
    );
    keys(&mut h, "idraft");
    linked_session(&root, "running");
    fixtures::append(
        root.path(),
        ID,
        &[
            child_notice("c1", "Committed locally\n\n  indented detail <ok> & done"),
            child_notice("c2", "Second child"),
        ],
    );
    h.advance(FAST);
    let live = text(&h, b);
    let sep = chat::separator(Some("die"));
    assert_eq!(live.matches(&sep).count(), 2, "{live}");
    assert_eq!(live.matches("[~").count(), 1);
    assert_eq!(live.matches("[user]").count(), 1);
    assert!(live.find("Second child").unwrap() < live.find("\n.").unwrap());
    assert_eq!(input(&h, b), "draft");
    assert_eq!(cursor(&h, b, w), live.len());
    linked_session(&root, "idle");
    h.advance(FAST);
    check_linked_turn(&h, b, w, 0);
    keys(&mut h, "<Esc>");
    check_notices(&mut h, b, w);

    fixtures::append(
        root.path(),
        ID,
        &[fixtures::message("next", "user", "next turn")],
    );
    h.advance(SLOW);
    assert_eq!(text(&h, b).matches(&sep).count(), 3);
    assert_eq!(input(&h, b), "draft");
    let mut reopened = harness(&root, &fake);
    chat::open(&mut reopened, ID).unwrap();
    let b = reopened.focused_buffer().unwrap();
    let w = reopened.focused().unwrap();
    let restored = text(&reopened, b);
    assert_eq!(restored.matches(&sep).count(), 2);
    assert_eq!(restored.matches(&chat::rule()).count(), 1, "{restored}");
    assert_eq!(restored.matches("[user]").count(), 2);
    assert_eq!(restored.matches("[⣿]").count(), 1);
    assert!(restored.find("Second child").unwrap() < restored.find(&chat::rule()).unwrap());
    check_notices(&mut reopened, b, w);
}

#[test]
fn idle_child_report_does_not_arm_a_later_metadata_only_turn() {
    let root = TempRoot::new("idle-report");
    let mut h = harness(&root, &FakeRunner::new());
    let (b, _) = opened(&mut h, &root, meta("idle"), &[child_notice("old", "past")]);
    fixtures::append(root.path(), ID, &[child_notice("c", "context only")]);
    h.advance(SLOW);
    h.advance(SLOW);
    let idle = text(&h, b);
    assert!(idle.contains("context only"));
    meta("running").write(root.path());
    h.advance(SLOW);
    h.advance(indicator::TICK);
    assert_eq!(text(&h, b), idle);
    assert_status_colors(&mut h, "[~63k][⣿]", false);
}

#[test]
fn running_before_child_report_waits_for_the_new_notice() {
    let root = TempRoot::new("child-running-first");
    let mut h = harness(&root, &FakeRunner::new());
    let (b, _) = opened(&mut h, &root, meta("idle"), &[child_notice("old", "past")]);
    linked_session(&root, "running");
    h.advance(SLOW);
    assert_status_colors(&mut h, "[~63k][⣿]", false);
    fixtures::append(root.path(), ID, &[child_notice("c", "wake")]);
    h.advance(FAST);
    let first = text(&h, b);
    assert!(first.contains("wake"));
    h.advance(indicator::TICK);
    assert_ne!(text(&h, b), first);
    linked_session(&root, "idle");
    h.advance(FAST);
    assert_status_colors(&mut h, "[~63k][94%][⣿]", false);
}

#[test]
fn child_wakes_idle_parent_only_when_running_is_confirmed() {
    for idle_polls in [0, 1, 4] {
        let root = TempRoot::new("child-wake");
        let mut h = harness(&root, &FakeRunner::new());
        let (b, _) = opened(&mut h, &root, meta("idle"), &[child_notice("old", "past")]);
        linked_session(&root, "idle");
        fixtures::append(root.path(), ID, &[child_notice("c", "wake")]);
        for _ in 0..idle_polls {
            h.advance(SLOW);
            assert_status_colors(&mut h, "[~63k][⣿]", false);
        }
        if idle_polls > 0 {
            h.open_text("other", "").unwrap();
        }
        linked_session(&root, "running");
        h.advance(SLOW);
        fixtures::append(
            root.path(),
            ID,
            &[fixtures::message("a", "assistant", "reply")],
        );
        h.advance(FAST);
        if idle_polls > 0 {
            chat::open(&mut h, ID).unwrap();
            assert_eq!(h.focused_buffer(), Some(b));
        }
        h.advance(indicator::TICK);
        let first = text(&h, b);
        assert!(first.contains("reply"));
        h.advance(indicator::TICK);
        let live = text(&h, b);
        assert_ne!(first, live);
        let row = live.lines().find(|l| l.contains("[~63k][94%]")).unwrap();
        let y = assert_status_colors(&mut h, row, true);
        assert_status_separator_colors(&mut h, y, true);
        linked_session(&root, "idle");
        h.advance(FAST);
        let y = assert_status_colors(&mut h, "[~63k][94%][⣿]", false);
        assert_status_separator_colors(&mut h, y, false);
        assert_eq!(period(&mut h), Some(SLOW));
        assert!(h.take_errors().is_empty());
    }
}

#[test]
fn unlinked_external_turn_gets_a_status_when_running_metadata_arrives_late() {
    let root = TempRoot::new("late-running-unlinked");
    let mut h = harness(&root, &FakeRunner::new());
    let (b, w) = opened(
        &mut h,
        &root,
        meta("idle"),
        &[fixtures::message("old", "assistant", "earlier answer")],
    );
    let history = text(&h, b);
    let historical_row = history.lines().find(|row| row.ends_with("[⣿]")).unwrap();
    let y = assert_status_colors(&mut h, historical_row, false);
    assert_status_separator_colors(&mut h, y, false);
    keys(&mut h, "idraft");
    fixtures::append(root.path(), ID, &[fixtures::message("u", "user", "go")]);
    h.advance(SLOW);
    let before_running = text(&h, b);
    assert_eq!(before_running.matches("[⣿]").count(), 1);
    assert!(before_running.contains("[user]    [go"));

    let write_status = |status| {
        let mut m = meta(status);
        m.marginal_input = 38_000;
        let mut m: serde_json::Value = serde_json::from_str(&m.json()).unwrap();
        m["subscription"] = json!({"windows": [{"remaining_percent": 63}]});
        std::fs::write(store::metadata_path(root.path(), ID), m.to_string()).unwrap();
    };
    write_status("running");
    fixtures::append(
        root.path(),
        ID,
        &[fixtures::message("a", "assistant", "new answer")],
    );
    h.advance(SLOW);

    let check = |h: &mut Harness, running: bool| {
        let transcript = text(h, b);
        assert!(transcript.starts_with(history.trim_end_matches('\n')));
        assert_eq!(transcript.matches("[~38k][63%]").count(), 1);
        let row = indicator_row(h).unwrap();
        assert!(row.trim_start().starts_with("[~38k][63%]["), "{row}");
        assert_eq!(row.ends_with("[⣿]"), !running);
        assert!(transcript.find("new answer").unwrap() < transcript.find(&row).unwrap());
        let rule = chat::separator(Some("die"));
        assert!(transcript.ends_with(&format!("{row}\n{rule}\n\ndraft")));
        assert_eq!(cursor(h, b, w), transcript.len());
        assert_status_colors(h, historical_row, false);
        assert_status_colors(h, &row, running);
        row
    };
    let first = check(&mut h, true);
    h.advance(indicator::TICK);
    assert_ne!(first, check(&mut h, true));
    write_status("idle");
    h.advance(FAST);
    let finished = check(&mut h, false);
    h.advance(SLOW);
    assert_eq!(finished, check(&mut h, false));
}

#[test]
fn metadata_first_preserves_completed_status_with_and_without_links() {
    for linked in [false, true] {
        let root = TempRoot::new("metadata-first");
        let mut h = harness(&root, &FakeRunner::new());
        let write_status = |status, tokens, quota| {
            let mut m = meta(status);
            m.marginal_input = tokens;
            let mut m: serde_json::Value = serde_json::from_str(&m.json()).unwrap();
            m["subscription"] = json!({"windows": [{"remaining_percent": quota}]});
            if linked {
                m["children"] = json!({"alpha": {"status": "idle"}});
            }
            std::fs::write(store::metadata_path(root.path(), ID), m.to_string()).unwrap();
        };
        meta("idle").write(root.path());
        write_status("idle", 31_000, 62);
        fixtures::append(
            root.path(),
            ID,
            &[fixtures::message("old", "assistant", "earlier answer")],
        );
        chat::open(&mut h, ID).unwrap();
        h.run_until_idle();
        let b = h.focused_buffer().unwrap();
        let w = h.focused().unwrap();
        keys(&mut h, "idraft");
        let historical = "[~31k][62%][⣿]";
        assert_status_colors(&mut h, historical, false);

        write_status("running", 39_000, 55);
        h.advance(SLOW);
        h.advance(indicator::TICK);
        assert_status_colors(&mut h, historical, false);
        assert!(!text(&h, b).contains("[~39k][55%]"));
        assert_eq!(input(&h, b), "draft");
        fixtures::append(
            root.path(),
            ID,
            &[
                fixtures::message("u", "user", "next question"),
                fixtures::message("a", "assistant", "next answer"),
            ],
        );
        h.advance(FAST);

        let check = |h: &mut Harness, running: bool| {
            let transcript = text(h, b);
            assert_eq!(transcript.matches(historical).count(), 1, "{transcript}");
            assert_eq!(transcript.matches("[~39k][55%]").count(), 1, "{transcript}");
            let row = transcript
                .lines()
                .find(|r| r.contains("[~39k][55%]"))
                .unwrap();
            assert_eq!(row.starts_with('.'), linked);
            assert_eq!(row.ends_with("[⣿]"), !running);
            let order = [
                "earlier answer",
                historical,
                "next question",
                "next answer",
                row,
            ]
            .map(|s| transcript.find(s).unwrap());
            assert!(
                order.windows(2).all(|pair| pair[0] < pair[1]),
                "{transcript}"
            );
            let rule = chat::separator(Some("die"));
            assert!(transcript.ends_with(&format!("{row}\n{rule}\n\ndraft")));
            assert_eq!(cursor(h, b, w), transcript.len());
            assert_status_colors(h, historical, false);
            assert_status_colors(h, row, running);
            row.to_owned()
        };
        let first = check(&mut h, true);
        h.advance(indicator::TICK);
        assert_ne!(first, check(&mut h, true));
        write_status("idle", 39_000, 55);
        h.advance(FAST);
        let finished = check(&mut h, false);
        h.advance(SLOW);
        assert_eq!(finished, check(&mut h, false));
    }
}

#[test]
fn linked_external_turn_restarts_when_running_metadata_arrives_late() {
    let root = TempRoot::new("late-running");
    let mut h = harness(&root, &FakeRunner::new());
    let (b, w) = opened(&mut h, &root, meta("idle"), &[]);
    keys(&mut h, "idraft");
    linked_session(&root, "idle");
    fixtures::append(root.path(), ID, &[fixtures::message("u", "user", "go")]);
    h.advance(SLOW);
    check_linked_turn(&h, b, w, 0);
    assert_status_colors(&mut h, "[~63k][94%][⣿]", false);
    linked_session(&root, "running");
    fixtures::append(
        root.path(),
        ID,
        &[fixtures::message("a", "assistant", "reply")],
    );
    h.advance(SLOW);
    let status = |h: &mut Harness, running: bool| {
        let screen = h.screen();
        assert_eq!(screen.matches("[~63k][94%]").count(), 1, "{screen}");
        let row = screen.lines().find(|l| l.starts_with('.')).unwrap();
        assert_eq!(row.ends_with("[⣿]"), !running, "{screen}");
        let y = assert_status_colors(h, row, running);
        assert_status_separator_colors(h, y, running);
        row.to_owned()
    };
    let first = status(&mut h, true);
    h.advance(indicator::TICK);
    assert_ne!(first, status(&mut h, true));
    h.advance(FAST);
    status(&mut h, true);
    linked_session(&root, "idle");
    h.advance(FAST);
    status(&mut h, false);
    check_linked_turn(&h, b, w, 0);
}

fn hovered(root: &TempRoot, entries: &[&str]) -> (Harness, BufferId, WindowId) {
    hover_relative(root, entries, false)
}

fn hover_relative(
    root: &TempRoot,
    entries: &[&str],
    parent: bool,
) -> (Harness, BufferId, WindowId) {
    let mut h = harness(root, &FakeRunner::new());
    let mut child = Meta::new("alpha");
    child.label = None;
    child.working_dir = Some("/tmp/orchids".into());
    child.status = "running".into();
    child.marginal_input = 42000;
    child.write(root.path());
    for (i, content) in entries.iter().enumerate() {
        let message = fixtures::message(&i.to_string(), "assistant", content);
        fixtures::append(root.path(), "alpha", &[message]);
    }
    let (b, w) = opened(&mut h, root, meta("idle"), &[]);
    keys(&mut h, "idraft<Esc>");
    if parent {
        let mut m: serde_json::Value = serde_json::from_str(&meta("idle").json()).unwrap();
        m["parent"] = json!("alpha");
        std::fs::write(store::metadata_path(root.path(), ID), m.to_string()).unwrap();
    } else {
        linked_session(root, "idle");
    }
    h.advance(SLOW);
    let at = text(&h, b)
        .find(if parent { "\n^" } else { "\n." })
        .unwrap()
        + 1;
    h.text_mut(b).unwrap().set_cursor(w, at);
    keys(&mut h, "0");
    h.run_until_idle();
    (h, b, w)
}

#[test]
fn hover_reads_each_second_and_animates_locally_without_speeding_up_idle_chat() {
    let root = TempRoot::new("hover-clock");
    let (mut h, b, w) = hovered(&root, &["first"]);
    let original = text(&h, b);
    let at = cursor(&h, b, w);
    let start = h.now();
    let next = fixtures::failure("next", "new answer");
    fixtures::append(root.path(), "alpha", &[next]);
    assert!(h.screen().contains("[agnt]    [orchids"));
    for frame in 0..=10 {
        let screen = h.screen();
        let status = indicator::line(frame, false, 42000);
        assert!(screen.contains(status.trim_start()), "{frame}: {screen}");
        assert_eq!(screen.contains("[fail]"), frame == 10);
        if frame < 10 {
            h.advance(indicator::TICK);
        }
    }
    let mut child = Meta::new("alpha");
    child.status = "idle".into();
    child.marginal_input = 42000;
    child.write(root.path());
    h.advance(Duration::from_millis(999));
    assert!(
        h.screen()
            .contains(indicator::line(19, false, 42000).trim_start())
    );
    h.advance(Duration::from_millis(1));
    let stopped = h.screen();
    assert!(stopped.contains("[~42k][⣿]"));
    assert_eq!(h.next_timer(), Some(h.now() + indicator::TICK));
    h.advance(SECOND);
    assert_eq!(h.screen(), stopped);
    assert_eq!(period(&mut h), Some(SLOW));
    assert_eq!(text(&h, b), original);
    assert_eq!(cursor(&h, b, w), at);
    keys(&mut h, "l");
    assert!(!h.screen().contains("[fail]"));
    assert_eq!(h.next_timer(), Some(start + SLOW * 2));
}

#[test]
fn parent_polls_do_not_refresh_the_hovered_session() {
    let root = TempRoot::new("parent-clock");
    let (mut h, _, _) = hovered(&root, &["first"]);
    linked_session(&root, "running");
    h.advance(SLOW);
    assert_eq!(period(&mut h), Some(FAST));
    let next = fixtures::failure("next", "parent must not fetch this");
    fixtures::append(root.path(), "alpha", &[next]);
    h.advance(FAST);
    assert!(h.screen().contains("[agnt]    [orchids"));
    h.advance(FAST);
    assert!(h.screen().contains("[fail]"));
}

#[test]
fn archived_parent_dismisses_hover_and_cannot_restart_it() {
    let root = TempRoot::new("hover-archive");
    let (mut h, _, _) = hovered(&root, &["active child"]);
    assert!(h.screen().contains("[agnt]    [orchids"));
    std::fs::rename(
        store::session_dir(root.path(), ID),
        root.path().join("archived"),
    )
    .unwrap();
    h.advance(SLOW);
    let screen = h.screen();
    assert!(screen.contains("stopped following it"), "{screen}");
    assert!(!screen.contains("[agnt]    [orchids"));
    assert_eq!(h.next_timer(), None);
    keys(&mut h, "l0");
    h.advance(SECOND);
    assert!(!h.screen().contains("[agnt]    [orchids"));
    assert_eq!(h.next_timer(), None);
}

#[test]
fn hover_follows_focus_between_splits_of_the_same_chat() {
    let root = TempRoot::new("hover-split");
    let (mut h, b, w) = hovered(&root, &["active child"]);
    let start = h.now();
    let other = h.split_window(w, Side::Below).unwrap();
    h.focus(w);
    h.text_mut(b).unwrap().set_cursor(other, 0);
    assert!(h.screen().contains("[agnt]    [orchids"));
    h.focus(other);
    h.advance(indicator::TICK);
    assert!(!h.screen().contains("[agnt]    [orchids"));
    assert_eq!(h.next_timer(), Some(start + SLOW));
}

#[test]
fn stopped_hover_tracks_split_focus_without_redrawing_or_reading_early() {
    let root = TempRoot::new("stopped-split");
    let (mut h, b, w) = hovered(&root, &["first child"]);
    let mut alpha = Meta::new("alpha");
    alpha.label = Some("first child".into());
    alpha.write(root.path());
    let mut bravo = Meta::new("bravo");
    bravo.label = Some("second child".into());
    bravo.write(root.path());
    let message = fixtures::message("b", "assistant", "second child");
    fixtures::append(root.path(), "bravo", &[message]);
    let mut m: serde_json::Value = serde_json::from_str(&meta("idle").json()).unwrap();
    m["children"] = json!({"alpha": {"status": "idle"}, "bravo": {"status": "idle"}});
    std::fs::write(store::metadata_path(root.path(), ID), m.to_string()).unwrap();
    h.advance(SLOW);
    let start = h.now();
    let other = h.split_window(w, Side::Below).unwrap();
    h.focus(w);
    let target = text(&h, b).find("\n..").unwrap() + 2;
    h.text_mut(b).unwrap().set_cursor(other, target);
    assert!(h.screen().contains("first child"));
    h.focus(other);
    h.advance(indicator::TICK);
    assert!(h.screen().contains("[agnt]    [second child"));
    assert!(!h.screen().contains("first child"));
    let hint = |h: &Harness| {
        h.text(b)
            .unwrap()
            .decorations()
            .find_map(|(id, d)| matches!(d.deco, Deco::Virtual(_)).then_some(id))
            .unwrap()
    };
    let before = hint(&h);
    let message = fixtures::failure("c", "new result");
    fixtures::append(root.path(), "bravo", &[message]);
    h.advance(Duration::from_millis(999));
    assert_eq!(hint(&h), before);
    assert!(h.screen().contains("[agnt]    [second child"));
    h.advance(Duration::from_millis(1));
    assert!(h.screen().contains("[fail]    [second child"));
    h.text_mut(b).unwrap().set_cursor(w, 0);
    h.focus(w);
    h.advance(indicator::TICK);
    assert!(!h.screen().contains("[fail]    [second child"));
    assert_eq!(h.next_timer(), Some(start + SLOW));
}

#[test]
fn switching_splits_loads_the_new_target_on_the_next_frame() {
    let root = TempRoot::new("hover-retarget");
    let (mut h, b, w) = hovered(&root, &["active child"]);
    Meta::new("bravo").write(root.path());
    let message = fixtures::message("b", "assistant", "other child");
    fixtures::append(root.path(), "bravo", &[message]);
    let mut m: serde_json::Value = serde_json::from_str(&meta("idle").json()).unwrap();
    m["children"] = json!({"alpha": {"status": "running"}, "bravo": {"status": "idle"}});
    std::fs::write(store::metadata_path(root.path(), ID), m.to_string()).unwrap();
    h.advance(SLOW);
    let original = text(&h, b);
    let other = h.split_window(w, Side::Below).unwrap();
    h.focus(w);
    let target = original.find("\n: .").unwrap() + 3;
    h.text_mut(b).unwrap().set_cursor(other, target);
    assert!(h.screen().contains("[agnt]    [orchids"));
    h.focus(other);
    h.advance(indicator::TICK);
    assert!(h.screen().contains("[agnt]    [default-die"));
    assert!(!h.screen().contains("[agnt]    [orchids"));
    assert_eq!(h.next_timer(), Some(h.now() + indicator::TICK));
    assert_eq!(text(&h, b), original);
}

#[test]
fn hover_clock_stops_on_focus_loss_and_close() {
    let root = TempRoot::new("hover-close");
    let (mut h, b, w) = hovered(&root, &["hover text"]);
    let start = h.now();
    let other = h.split_window(w, Side::Below).unwrap();
    h.focus(other);
    h.open_text("elsewhere", "").unwrap();
    h.advance(indicator::TICK);
    assert!(!h.screen().contains("[agnt]    [orchids"));
    assert_eq!(h.next_timer(), Some(start + SLOW));
    h.focus(w);
    keys(&mut h, "0");
    assert!(h.screen().contains("[agnt]    [orchids"));
    assert_eq!(h.next_timer(), Some(h.now() + indicator::TICK));
    keys(&mut h, "l");
    assert_eq!(h.next_timer(), Some(start + SLOW));
    keys(&mut h, "0");
    assert_eq!(h.next_timer(), Some(h.now() + indicator::TICK));
    assert!(h.kill(b));
    h.run_until_idle();
    assert_eq!(h.next_timer(), None);
}

#[test]
fn hover_shows_only_latest_stub_and_live_child_status() {
    let root = TempRoot::new("recent-links");
    let (mut h, b, _) = hovered(
        &root,
        &["stale", "first update", "second update", "third update"],
    );
    let latest = fixtures::tool_call("latest", "c", "bash", json!({"cmd": "third update"}));
    fixtures::append(root.path(), "alpha", &[latest]);
    h.advance(SECOND);
    let screen = h.screen();
    let row = screen.lines().find(|s| s.contains("[bash]")).unwrap();
    assert!(row.starts_with("[bash]    [orchids"), "{row}");
    assert!(!screen.contains("third update"));
    assert!(row.contains("]    [~42k]["), "{row}");
    assert_eq!(parse::width(row), 80);
    assert!(!screen.contains("first update") && !screen.contains("second update"));
    assert!(!screen.contains("11:16:46"));
    assert!(!screen.contains("stale"));
    assert!(!screen.contains("[~42k][⣿]"));
    let first = assert_white_hover(&mut h, "[bash]    [orchids");
    h.advance(SLOW);
    h.run_until_idle();
    let running = assert_white_hover(&mut h, "[bash]    [orchids");
    assert_ne!(first, running);
    assert!(running.contains("[~42k][") && !running.ends_with("[⣿]"));
    let mut child = Meta::new("alpha");
    child.label = Some("Inspect the 界面 layout".into());
    child.marginal_input = 18000;
    child.write(root.path());
    h.advance(SLOW);
    h.run_until_idle();
    let stopped = assert_white_hover(&mut h, "[bash]");
    assert_eq!(
        stopped,
        format!("[bash]    [Inspect the 界面 layout{:32}]    [~18k][⣿]", "")
    );
    keys(&mut h, "l");
    assert!(!h.screen().contains("Inspect the 界面 layout"));
    assert_eq!(input(&h, b), "draft");
}

fn stop_hovered_child(root: &TempRoot, h: &mut Harness) {
    let mut child = Meta::new("alpha");
    child.label = None;
    child.working_dir = Some("/tmp/orchids".into());
    child.marginal_input = 42000;
    child.write(root.path());
    h.advance(SLOW);
    h.run_until_idle();
}

#[test]
fn hover_without_entries_is_all_white_running_and_stopped() {
    let root = TempRoot::new("hover-empty");
    let (mut h, _, _) = hovered(&root, &[]);
    let suffix = |h: &mut Harness| {
        let row = assert_white_hover(h, "[orchids");
        let (label, status) = row.split_once("[~42k]").unwrap();
        assert_eq!(label, format!("[{:<65}]    ", "orchids"));
        status.to_owned()
    };
    let running = suffix(&mut h);
    assert!(running.starts_with('[') && running.ends_with(']'));
    assert_ne!(running, "[⣿]");
    stop_hovered_child(&root, &mut h);
    assert_eq!(suffix(&mut h), "[⣿]");
}

#[test]
fn hover_uses_session_label_and_latest_tool_or_child() {
    let root = TempRoot::new("hover-tool");
    let (mut h, b, _) = hover_relative(&root, &["old"], true);
    let original = text(&h, b);
    let mut child = Meta::new("alpha");
    child.label = Some("session label excess".into());
    child.status = "idle".into();
    child.marginal_input = 4000;
    child.write(root.path());
    let cmd = "remainder of the latest stub line up until the available width";
    fixtures::append(
        root.path(),
        "alpha",
        &[
            fixtures::tool_call("t", "c", "bash", json!({"cmd": cmd})),
            fixtures::tool_result("r", "c", json!("ok")),
        ],
    );
    h.advance(SLOW);
    h.run_until_idle();
    let screen = h.screen();
    let row = screen.lines().find(|l| l.contains("[bash]")).unwrap();
    assert_eq!(parse::width(row), 80, "{row}");
    assert_eq!(
        row,
        format!("[session label]    [bash][{}]    [~4k][⣿]", &cmd[..41])
    );
    child.label = Some("hello".into());
    child.write(root.path());
    h.advance(SLOW);
    h.run_until_idle();
    assert!(h.screen().contains("[hello        ]    [bash]"));
    child.label = Some("界界界界界界界".into());
    child.write(root.path());
    fixtures::append(root.path(), "alpha", &[child_notice("n", "child update")]);
    h.advance(SLOW);
    h.run_until_idle();
    let screen = h.screen();
    assert!(
        screen.contains("[界界界界界界 ]    [chld][child update"),
        "{screen}"
    );
    assert!(!screen.contains("subagent"));
    assert_eq!(text(&h, b), original);
}

#[test]
fn hover_stop_and_failure_stubs_are_white_but_transcript_stubs_are_red() {
    let root = TempRoot::new("hover-errors");
    let (mut h, _, _) = hovered(&root, &["old"]);
    for (event, tag) in [
        (fixtures::termination("a", "cancelled by user"), "[stop]"),
        (fixtures::termination("d", "interrupted by user"), "[stop]"),
        (fixtures::termination("b", "token cap reached"), "[fail]"),
        (fixtures::failure("c", "connection refused"), "[fail]"),
    ] {
        fixtures::append(root.path(), "alpha", &[event]);
        h.advance(SLOW);
        h.run_until_idle();
        let row = assert_white_hover(&mut h, tag);
        assert!(row.contains("    [~42k][") && !row.ends_with("[⣿]"));
    }
    stop_hovered_child(&root, &mut h);
    assert!(assert_white_hover(&mut h, "[fail]").ends_with("[~42k][⣿]"));
    assert!(keys(&mut h, "<CR>").is_empty());
    h.run_until_idle();
    let error = h.face_style("error").unwrap().fg.unwrap();
    let scene = h.scene();
    for tag in ["[stop]", "[fail]"] {
        let row = (0..scene.rows)
            .find(|&row| scene.row_text(row).starts_with(tag))
            .expect("red stub in the transcript");
        assert_eq!(scene.row(row)[0].fg, error);
    }
}

#[test]
fn hover_keeps_status_aligned_across_tab_refresh_and_resize() {
    let root = TempRoot::new("hover-tabs");
    let (mut h, b, _) = hover_relative(&root, &["old"], true);
    let original = text(&h, b);
    let refresh = |h: &mut Harness, id: &str, cmd: &str| {
        let call = fixtures::tool_call(id, id, "bash", json!({"cmd": cmd}));
        fixtures::append(root.path(), "alpha", &[call]);
        h.advance(SLOW);
        h.run_until_idle();
    };
    let row = |h: &mut Harness| {
        let screen = h.screen();
        let line = screen.lines().find(|s| s.contains("[bash]")).unwrap();
        let (prefix, _) = line.split_once("[~42k][").unwrap();
        (parse::width(line), prefix.to_owned())
    };
    refresh(&mut h, "a", "echo hello");
    let wide = row(&mut h);
    assert_eq!(wide.0, 80);
    refresh(&mut h, "b", "echo\thello");
    assert_eq!(row(&mut h), wide);
    h.set_window_size(44, 40);
    let narrow = row(&mut h);
    assert_eq!(narrow.0, 44);
    assert!(narrow.1.contains("[bash][echo]"));
    refresh(&mut h, "c", "echo hello");
    assert_eq!(row(&mut h), narrow);
    assert_eq!(text(&h, b), original);
}

#[test]
fn hover_refresh_uses_transcript_tool_labels_and_path_suffixes() {
    let root = TempRoot::new("hover-calls");
    let (mut h, b, _) = hover_relative(&root, &["old"], true);
    let original = text(&h, b);
    let path = format!("/project/{}/src/file.rs", "directory/".repeat(10));
    let cases = [
        ("fs_read", json!({"paths": ["a", "b"]}), "[read][2 files"),
        (
            "fs_edit",
            json!({"path": "src/file.rs"}),
            "[edit][src/file.rs",
        ),
        ("custom", json!({}), "[tool][custom"),
        ("fs_read", json!({"path": path}), "[read][…"),
        ("fs_edit", json!({"path": path}), "[edit][…"),
    ];
    for (i, (tool, args, expected)) in cases.into_iter().enumerate() {
        let id = format!("call-{i}");
        let call = fixtures::tool_call(&id, &id, tool, args);
        fixtures::append(root.path(), "alpha", &[call]);
        h.advance(SLOW);
        h.run_until_idle();
        let screen = h.screen();
        let row = screen
            .lines()
            .find(|s| s.starts_with("[orchids      ]"))
            .unwrap();
        assert!(row.contains(expected), "{row}");
        assert_eq!(parse::width(row), 80);
        if expected.ends_with('…') {
            assert!(row.contains("/src/file.rs]    [~42k]"), "{row}");
        }
    }
    h.set_window_size(40, 40);
    let screen = h.screen();
    let row = screen.lines().find(|s| s.contains("[edit]")).unwrap();
    assert_eq!(parse::width(row), 40);
    assert!(row.contains("[edit][….rs]    [~42k]"), "{row}");
    assert_eq!(text(&h, b), original);
}

#[test]
fn resizing_cached_hover_does_not_move_parent_rows() {
    let root = TempRoot::new("resize-links");
    let (mut h, b, w) = hovered(&root, &["not the title"]);
    let original = text(&h, b);
    let at = cursor(&h, b, w);
    let mut child = Meta::new("alpha");
    child.label = Some("long entry with many words to fill the entire preview row".into());
    child.status = "running".into();
    child.marginal_input = 42000;
    child.write(root.path());
    h.advance(SECOND);
    assert!(h.screen().contains("long entry"));
    h.set_window_size(34, 40);
    let small = h.screen();
    let hint = small.lines().find(|s| s.contains("long")).unwrap();
    assert_eq!(parse::width(hint), 34, "{small}");
    assert!(hint.contains("[agnt]    [long entr]    [~42k]["), "{small}");
    assert_eq!(cursor(&h, b, w), at);
    assert_eq!(text(&h, b), original);
    keys(&mut h, "l");
    let plain = h.screen();
    for marker in ["[94%]", "draft"] {
        let row = |s: &str| s.lines().position(|l| l.contains(marker)).unwrap();
        assert_eq!(row(&small), row(&plain), "{small}\n{plain}");
    }
    assert!(!plain.contains("long"));
    keys(&mut h, "h");
    h.set_window_size(80, 40);
    assert!(h.screen().contains("long entry with many words"));
    keys(&mut h, "<CR>");
    assert_ne!(h.focused_buffer(), Some(b));
}

#[test]
fn hover_follows_the_child_across_status_groups() {
    let root = TempRoot::new("relations");
    let mut h = harness(&root, &FakeRunner::new());
    for id in ["parent", "alpha", "bravo", "delta"] {
        Meta::new(id).write(root.path());
        let message = fixtures::message("m", "assistant", &format!("preview of {id}"));
        fixtures::append(root.path(), id, &[message]);
    }
    let write = |status: &str, child: &str| {
        let mut m: serde_json::Value = serde_json::from_str(&meta(status).json()).unwrap();
        m["parent"] = json!("parent");
        m["children"] = json!({
            "alpha": {"status": child},
            "bravo": {"status": "running"},
            "delta": {"status": "idle"},
        });
        std::fs::write(store::metadata_path(root.path(), ID), m.to_string()).unwrap();
    };
    meta("running").write(root.path());
    fixtures::append(root.path(), ID, &[]);
    write("running", "running");
    chat::open(&mut h, ID).unwrap();
    let b = h.focused_buffer().unwrap();
    let w = h.focused().unwrap();
    let original = text(&h, b);
    let at = original.find("^ :: .").unwrap();
    h.text_mut(b).unwrap().set_cursor(w, at);
    assert!(keys(&mut h, "0").is_empty());
    h.run_until_idle();
    assert!(assert_white_hover(&mut h, "preview of parent").ends_with("[~63k][⣿]"));
    let status = |h: &mut Harness, prefix: &str, running: bool| {
        let screen = h.screen();
        let row = screen
            .lines()
            .find(|line| line.starts_with(prefix))
            .unwrap();
        assert_status_colors(h, row, running);
    };
    status(&mut h, "^ :: .", true);
    assert_eq!(text(&h, b), original);
    keys(&mut h, "l");
    assert!(!h.screen().contains("preview of"));
    keys(&mut h, "l");
    h.run_until_idle();
    assert!(h.screen().contains("[agnt]    [default-die"));
    assert_eq!(text(&h, b), original);
    write("running", "idle");
    h.advance(FAST);
    h.run_until_idle();
    status(&mut h, "^ : ..", true);
    write("idle", "idle");
    h.advance(FAST);
    h.run_until_idle();
    status(&mut h, "^ : ..", false);
    let screen = text(&h, b);
    assert_eq!(cursor(&h, b, w), screen.find("^ : ..").unwrap() + 4);
    assert!(h.screen().contains("[agnt]    [default-die"));
    assert!(!screen.contains("preview of"));
    assert!(keys(&mut h, "<CR>").is_empty());
    assert_ne!(h.focused_buffer(), Some(b));
    assert!(text(&h, h.focused_buffer().unwrap()).contains("preview of alpha"));
    assert!(h.take_errors().is_empty());
}

#[test]
fn tools_update_in_place_across_polls_until_a_message() {
    let root = TempRoot::new("tools");
    let fake = FakeRunner::new();
    let mut h = harness(&root, &fake);
    let call = fixtures::tool_call("e1", "c1", "bash", json!({"cmd": "ls"}));
    let (b, w) = opened(&mut h, &root, meta("running"), &[call]);
    let result = fixtures::tool_result("e2", "c1", json!("ok")).replace("01:16:46", "01:16:50");
    fixtures::append(root.path(), ID, &[result]);
    h.advance(FAST);
    let screen = rows(&mut h).join("\n");
    assert!(
        screen.contains(" [1] ") && screen.contains("11:16:50"),
        "{screen}"
    );
    assert!(!screen.contains("[rslt]"));
    for label in ["[tool]", "[bash]"] {
        let at = text(&h, b).find(label).unwrap();
        h.text_mut(b).unwrap().set_cursor(w, at);
        keys(&mut h, "<Tab>");
    }
    let calls = json!({"type":"tool_call", "calls": [
        {"call_id":"c2", "name":"bash", "input":{"cmd":"pwd"}},
        {"call_id":"c3", "name":"bash", "input":{"cmd":"date"}}
    ]});
    fixtures::append(
        root.path(),
        ID,
        &[
            fixtures::line("e3", "2026-07-22T01:16:55Z", 90000, calls),
            fixtures::message("e4", "assistant", "done"),
            fixtures::tool_call("e5", "c4", "bash", json!({"cmd":"ls"})),
        ],
    );
    h.advance(FAST);
    let screen = rows(&mut h).join("\n");
    assert_eq!(screen.matches("[tool]").count(), 2, "{screen}");
    let stub = screen.lines().find(|line| line.contains("[tool]")).unwrap();
    assert!(
        stub.contains(" [3] ") && stub.contains("[ 90k] [11:16:55]"),
        "{stub}"
    );
    for s in ["Tool: bash", "  [bash]  [date", " [1] "] {
        assert!(screen.contains(s), "{screen}");
    }
    assert!(screen.find("[agnt]").unwrap() > screen.find("[date").unwrap());
}

#[test]
fn what_you_type_stays_put_while_a_turns_events_stream_in() {
    let root = TempRoot::new("typing");
    let fake = FakeRunner::new();
    sends(&fake, &root);
    let mut h = harness(&root, &fake);
    let events = [
        fixtures::message("e1", "user", "hello there"),
        fixtures::message("e2", "assistant", "Hi!"),
    ];
    let (b, w) = opened(&mut h, &root, meta("idle"), &events);
    // Another window on the chat, reading the transcript.
    let other = h.split_window(w, Side::Below).unwrap();
    let reading = text(&h, b).find("[user]").unwrap();
    h.text_mut(b).unwrap().set_cursor(other, reading);
    h.focus(w);
    assert!(keys(&mut h, "ifirst<CR>").is_empty());
    assert_eq!(input(&h, b), "");
    assert!(keys(&mut h, "hel").is_empty());
    fixtures::append(
        root.path(),
        ID,
        &[
            fixtures::message("e3", "user", "first"),
            fixtures::message("e4", "assistant", "streamed reply"),
            fixtures::tool_result("e5", "c1", json!("─".repeat(60))),
        ],
    );
    assert!(h.advance(FAST).is_empty());
    assert!(keys(&mut h, "lo").is_empty());
    assert_eq!(input(&h, b), "hello");
    assert_eq!(
        cursor(&h, b, w),
        text(&h, b).len(),
        "still after what you typed"
    );
    assert_eq!(h.state_of(b), State::Insert);
    assert_eq!(
        cursor(&h, b, other),
        reading,
        "the other window keeps its place"
    );
    // Your own message isn't shown again when orchid has it; the turn's events go under it.
    let t = text(&h, b);
    assert_eq!(t.matches("[user]    [first ").count(), 1);
    let at = |s: &str| t.find(s).unwrap();
    assert!(at("[user]    [first ") < at("[agnt]    [streamed reply"));
    assert!(at("[agnt]    [streamed reply") < at("[rslt]"));
    let current = t.rfind("[~").unwrap();
    assert!(at("[rslt]") < current);
    assert!(current < at("\n\nhello"));
    // Esc leaves insert state, `.` is what you typed, and undo takes back only that.
    assert!(keys(&mut h, "<Esc>").is_empty());
    assert_eq!(h.state_of(b), State::Normal);
    assert_eq!(h.register('.').map(|r| r.text.as_str()), Some("hello"));
    let before = text(&h, b);
    assert!(keys(&mut h, "u").is_empty());
    assert_eq!(input(&h, b), "");
    assert_eq!(text(&h, b), before.trim_end_matches("hello"));
}

// ------------------------------------------------------------------ sending

#[test]
fn ret_in_insert_sends_the_trimmed_input_after_two_dashes() {
    let root = TempRoot::new("send");
    let fake = FakeRunner::new();
    sends(&fake, &root);
    let mut h = harness(&root, &fake);
    let (b, w) = opened(&mut h, &root, meta("idle"), &[]);
    assert!(keys(&mut h, "i  -x first line<S-CR>second  <CR>").is_empty());
    let root_arg = root.path().display().to_string();
    assert_eq!(
        fake.argvs(),
        [vec![
            "--config".to_string(),
            root_arg,
            "send".into(),
            "--id".into(),
            ID.into(),
            "--".into(),
            "-x first line\nsecond".into(),
        ]]
    );
    // Your stub, with the session's marginal input and the time now; then the indicator.
    let shown = rows(&mut h);
    let stub = shown.iter().find(|r| r.starts_with("[user]")).unwrap();
    assert!(
        stub.starts_with("[user]    [-x first line second "),
        "{stub}"
    );
    assert_eq!(parse::width(stub), 80);
    let time = &stub[stub.len() - 10..];
    assert!(stub[..70].ends_with("    [ 63k] "), "{stub}");
    let digits = time.bytes().filter(u8::is_ascii_digit).count();
    assert!(
        time.starts_with('[') && time.ends_with(']') && digits == 6,
        "{time}"
    );
    assert_eq!(
        indicator_row(&mut h).unwrap(),
        indicator::line(0, false, fixtures::MARGINAL).trim_end()
    );
    assert_eq!(input(&h, b), "");
    assert_eq!(cursor(&h, b, w), text(&h, b).len());
    assert_eq!(h.state_of(b), State::Insert);
    // Its detail is all of it.
    let t = text(&h, b);
    assert!(t.contains("]\n-x first line\nsecond\n"), "{t}");
    // An empty input sends nothing (B3), and nor do spaces, which stay.
    keys(&mut h, "<CR>   <CR>");
    assert_eq!(fake.calls().len(), 1);
    assert_eq!(input(&h, b), "   ");
    // RET before the input is a newline; in normal state it's die-vim's.
    keys(&mut h, "<Esc>ggA<CR>");
    assert!(text(&h, b).starts_with("Workspace: /tmp/die\n\nAgent: "));
    keys(&mut h, "<Esc><CR>");
    assert_eq!(fake.calls().len(), 1);
    assert!(h.take_errors().is_empty());
}

#[test]
fn your_stub_takes_orchids_estimate_before_a_provider_said() {
    let root = TempRoot::new("estimate");
    let fake = FakeRunner::new();
    sends(&fake, &root);
    let mut h = harness(&root, &fake);
    let mut m = meta("idle");
    (m.marginal_input, m.token_estimate) = (0, 42_000);
    opened(&mut h, &root, m, &[]);
    keys(&mut h, "ihi<CR>");
    let shown = rows(&mut h);
    let stub = shown.iter().find(|r| r.starts_with("[user]")).unwrap();
    assert!(stub.contains("    [ 42k] ["), "{stub}");
}

#[test]
fn a_failed_send_says_so_above_the_input() {
    let root = TempRoot::new("failed");
    let fake = FakeRunner::new();
    fake.reply("send", Reply::error("Connection refused"));
    let mut h = harness(&root, &fake);
    let (b, _) = opened(&mut h, &root, meta("idle"), &[]);
    keys(&mut h, "ioops<CR>");
    h.run_until_idle();
    let t = text(&h, b);
    let rule = chat::rule();
    let said = format!("\n\n{rule}\n[SYSTEM] Send failed:\nConnection refused\n{rule}\n\n");
    assert_eq!(t.matches("[SYSTEM]").count(), 1, "{t}");
    assert!(t.ends_with(&said), "{t:?}");
    assert!(
        !t.contains("command_failed"),
        "orchid's message, not its error (A5)"
    );
    assert!(indicator_row(&mut h).is_none());
    let at = t.find("[SYSTEM]").unwrap();
    let warning = h
        .text(b)
        .unwrap()
        .decorations_at(at)
        .any(|(_, d)| matches!(d.deco, Deco::Face("warning")));
    assert!(warning);
    // What you type next is the input, under it.
    keys(&mut h, "next");
    assert!(text(&h, b).ends_with(&format!("{rule}\n\nnext")));
    assert!(log_lines(&mut h).contains(&"Send failed: Connection refused".to_string()));
}

// ------------------------------------------------------------------ the indicator

#[test]
fn subscription_quota_follows_the_turn() {
    let root = TempRoot::new("quota");
    let mut h = harness(&root, &FakeRunner::new());
    opened(&mut h, &root, meta("running"), &[]);
    for (status, percent) in [("running", 97), ("idle", 0)] {
        let mut m: serde_json::Value = serde_json::from_str(&meta(status).json()).unwrap();
        m["subscription"] = json!({"windows": [{"remaining_percent": percent}]});
        std::fs::write(store::metadata_path(root.path(), ID), m.to_string()).unwrap();
        h.advance(FAST + indicator::TICK);
        let row = indicator_row(&mut h).unwrap();
        assert_eq!(parse::width(&row), 80);
        let prefix = format!("[~63k][{percent}%][");
        assert!(row.trim_start().starts_with(&prefix), "{row}");
    }
}

#[test]
fn the_indicator_ticks_while_a_turn_runs_and_finishes_on_each_of_orchids_ends() {
    for end in ["idle", "failed", "cancelled", "terminated"] {
        let root = TempRoot::new(&format!("ends-{end}"));
        let fake = FakeRunner::new();
        sends(&fake, &root);
        let mut h = harness(&root, &fake);
        opened(&mut h, &root, meta("idle"), &[]);
        assert_eq!(period(&mut h), Some(SLOW));
        keys(&mut h, "igo<CR>");
        assert_eq!(period(&mut h), Some(FAST));
        for (frame, dot) in [(0, '⢹'), (1, '⣸'), (2, '⣴')] {
            if frame > 0 {
                h.advance(indicator::TICK);
            }
            let row = indicator_row(&mut h).unwrap();
            assert_eq!(row.trim_start(), format!("[~63k][{dot}]"));
            let y = assert_status_colors(&mut h, row.trim_start(), true);
            assert_status_separator_colors(&mut h, y, true);
        }
        h.advance(SECOND);
        let running = h.with_ext(|o: &mut Orchid, _| o.session(ID).map(|s| s.status));
        assert_eq!(
            running.unwrap(),
            Some(Status::Running),
            "the registry heard"
        );
        let mut m = meta(end);
        m.marginal_input = 76_000;
        m.write(root.path());
        assert!(h.advance(FAST).is_empty());
        let finished = format!("{}[~76k][⣿]", " ".repeat(71));
        assert_eq!(indicator_row(&mut h), Some(finished.clone()), "{end}");
        assert_status_colors(&mut h, finished.trim_start(), false);
        // It stops ticking, and the poll slows.
        h.advance(3 * SECOND);
        assert_eq!(indicator_row(&mut h), Some(finished), "{end}");
        assert_eq!(period(&mut h), Some(SLOW), "{end}");
        let now = h.with_ext(|o: &mut Orchid, _| o.session(ID).map(|s| s.status.as_str()));
        assert_eq!(now.unwrap(), Some(end));
    }
}

#[test]
fn a_new_turn_dims_the_previous_status_even_before_it_was_seen_stopping() {
    let root = TempRoot::new("status-rollover");
    let mut h = harness(&root, &FakeRunner::new());
    let (b, _) = opened(&mut h, &root, meta("running"), &[]);
    keys(&mut h, "idraft");
    let y = assert_status_colors(&mut h, "[~63k][⢹]", true);
    assert_status_separator_colors(&mut h, y, true);

    let mut m = meta("running");
    m.marginal_input = 84_000;
    m.write(root.path());
    fixtures::append(root.path(), ID, &[fixtures::message("u", "user", "next")]);
    h.advance(FAST);

    let screen = h.screen();
    let previous = screen.lines().find(|row| row.contains("[~63k]")).unwrap();
    let current = screen.lines().find(|row| row.contains("[~84k]")).unwrap();
    assert_status_colors(&mut h, previous, false);
    let y = assert_status_colors(&mut h, current, true);
    assert_status_separator_colors(&mut h, y, true);
    assert_eq!(input(&h, b), "draft");

    m.status = "idle".into();
    m.write(root.path());
    h.advance(FAST);
    let y = assert_status_colors(&mut h, "[~84k][⣿]", false);
    assert_status_separator_colors(&mut h, y, false);
    assert_eq!(input(&h, b), "draft");
}

#[test]
fn a_turn_over_before_it_was_seen_running_finishes_too() {
    let root = TempRoot::new("quick");
    let fake = FakeRunner::new();
    let at = root.path().to_path_buf();
    fake.on("send", move |_: &Call| {
        // An echo turn, done by the time anything looks.
        meta("idle").write(&at);
        let reply = fixtures::message("e2", "assistant", "echo: go");
        fixtures::append(&at, ID, &[fixtures::message("e1", "user", "go"), reply]);
        Reply::ok(&json!({"id": ID, "status": "running", "pid": 1}).to_string())
    });
    let mut h = harness(&root, &fake);
    let (b, _) = opened(&mut h, &root, meta("idle"), &[]);
    keys(&mut h, "igo<CR>");
    h.advance(FAST);
    let row = indicator_row(&mut h).unwrap();
    assert!(row.ends_with("[⣿]"), "{row}");
    let t = text(&h, b);
    assert!(t.find("[agnt]    [echo: go").unwrap() < t.find("[⣿]").unwrap());
}

#[test]
fn a_status_that_doesnt_read_never_finishes_it() {
    let root = TempRoot::new("unreadable");
    let fake = FakeRunner::new();
    sends(&fake, &root);
    let mut h = harness(&root, &fake);
    opened(&mut h, &root, meta("idle"), &[]);
    keys(&mut h, "igo<CR>");
    std::fs::write(store::metadata_path(root.path(), ID), "{ half a file").unwrap();
    h.advance(2 * SECOND);
    let row = indicator_row(&mut h).unwrap();
    assert!(row.ends_with("[⣇]"), "{row}");
    let trouble: Vec<String> = log_lines(&mut h)
        .into_iter()
        .filter(|l| l.contains("metadata.json"))
        .collect();
    assert_eq!(trouble.len(), 1, "logged once, not each tick: {trouble:?}");
}

#[test]
fn a_session_running_when_it_opens_streams_above_its_indicator() {
    let root = TempRoot::new("running");
    let fake = FakeRunner::new();
    let mut h = harness(&root, &fake);
    let events = [message_ago("e1", "user", "go on", Duration::from_secs(5))];
    let (b, _) = opened(&mut h, &root, meta("running"), &events);
    assert_eq!(period(&mut h), Some(FAST));
    let shown = rows(&mut h);
    let at = shown.iter().position(|r| r.starts_with("[user]")).unwrap();
    assert_eq!(shown.iter().filter(|r| r.contains("[~")).count(), 1);
    assert!(shown[at + 2].ends_with("[⢹]"));
    let y = assert_status_colors(&mut h, "[~63k][⢹]", true);
    assert_status_separator_colors(&mut h, y, true);
    assert_eq!(shown[at + 3], chat::separator(Some("die")));
    fixtures::append(
        root.path(),
        ID,
        &[fixtures::message("e2", "assistant", "late reply")],
    );
    h.advance(FAST);
    let t = text(&h, b);
    let restored = t.find("[user]").unwrap();
    let reply = t.find("[agnt]    [late reply").unwrap();
    assert!(restored < reply && reply < t.find("[~").unwrap(), "{t}");
    assert_eq!(input(&h, b), "", "not in your input (B2)");
    meta("idle").write(root.path());
    h.advance(FAST);
    assert!(indicator_row(&mut h).unwrap().ends_with("[⣿]"));
}

// ------------------------------------------------------------------ following events.jsonl

#[test]
fn nothing_between_the_restore_and_the_follow_is_lost_or_shown_twice() {
    use std::io::Write;
    let root = TempRoot::new("seam");
    let fake = FakeRunner::new();
    let mut h = harness(&root, &fake);
    let events = [
        fixtures::message("e1", "user", "one"),
        fixtures::message("e2", "assistant", "two"),
    ];
    meta("idle").write(root.path());
    fixtures::append(root.path(), ID, &events);
    // orchid is halfway through writing a line.
    let line = fixtures::message("e3", "assistant", "three");
    let (first, rest) = line.split_at(line.len() / 2);
    let path = store::events_path(root.path(), ID);
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    f.write_all(first.as_bytes()).unwrap();
    chat::open(&mut h, ID).unwrap();
    let b = h.focused_buffer().unwrap();
    assert!(!text(&h, b).contains("[three"));
    writeln!(f, "{rest}").unwrap();
    h.advance(SLOW);
    assert_eq!(text(&h, b).matches("[agnt]    [three").count(), 1);
    // A line with an id it showed already isn't shown again.
    fixtures::append(
        root.path(),
        ID,
        &[
            events[1].clone(),
            fixtures::message("e4", "assistant", "four"),
        ],
    );
    h.advance(SLOW);
    let t = text(&h, b);
    assert_eq!(t.matches("[agnt]    [two").count(), 1);
    assert_eq!(t.matches("[agnt]    [four").count(), 1);
}

#[test]
fn an_archived_session_says_so_once_and_isnt_followed() {
    let root = TempRoot::new("archived");
    let fake = FakeRunner::new();
    let mut h = harness(&root, &fake);
    let (b, _) = opened(
        &mut h,
        &root,
        meta("idle"),
        &[fixtures::message("e1", "user", "x")],
    );
    std::fs::remove_dir_all(store::session_dir(root.path(), ID)).unwrap();
    h.advance(SLOW);
    h.advance(3 * SLOW);
    let t = text(&h, b);
    let said = format!(
        "[SYSTEM] Session {ID} is gone (archived or deleted), so this chat stopped following it"
    );
    assert_eq!(t.matches(&said).count(), 1, "{t}");
    assert_eq!(period(&mut h), None, "nothing left to poll");
    let archived: Vec<String> = log_lines(&mut h)
        .into_iter()
        .filter(|l| l.contains("archived"))
        .collect();
    assert_eq!(archived.len(), 1);
    let known = h
        .with_ext(|o: &mut Orchid, _| o.session(ID).is_some())
        .unwrap();
    assert!(!known);
}

#[test]
fn a_selection_stays_on_its_text_as_a_turn_goes_in_ticks_and_finishes() {
    let root = TempRoot::new("selection");
    let fake = FakeRunner::new();
    let mut h = harness(&root, &fake);
    let (b, w) = opened(
        &mut h,
        &root,
        meta("idle"),
        &[fixtures::message("e1", "user", "x")],
    );
    keys(&mut h, "Gihello world<Esc>0vllll");
    assert_eq!(h.state_of(b), State::Visual);
    let sel = |h: &Harness| h.text(b).unwrap().selection(w).unwrap();
    let selected = |h: &Harness| {
        let s = sel(h);
        let t = text(h, b);
        t[s.anchor.min(s.head)..=s.anchor.max(s.head)].to_string()
    };
    assert_eq!(selected(&h), "hello");
    // A turn from elsewhere goes in above the input: the selection stays on what it selected.
    meta("running").write(root.path());
    let sent = message_ago("e2", "user", "from emacs", Duration::ZERO);
    fixtures::append(root.path(), ID, &[sent]);
    h.advance(SLOW);
    assert!(indicator_row(&mut h).is_some());
    assert_eq!(selected(&h), "hello");
    assert_eq!(h.state_of(b), State::Visual);
    keys(&mut h, "d");
    assert_eq!(input(&h, b), " world\n", "the operator took the selection");
    // A line selection from the turn's stub down to the indicator keeps its shape and ends as
    // the line ticks.
    let t = text(&h, b);
    let stub = t.find("[user]    [from emacs").unwrap();
    let line = t.find("[~").unwrap();
    h.text_mut(b).unwrap().set_cursor(w, stub);
    keys(&mut h, "V");
    let on_line = die_core::Selection {
        head: line + 3,
        ..sel(&h)
    };
    h.text_mut(b).unwrap().set_selection(w, on_line);
    let before = sel(&h);
    assert_eq!(before.shape, die_core::Shape::Line);
    h.advance(2 * SECOND);
    assert!(indicator_row(&mut h).unwrap().ends_with("[⣇]"));
    assert_eq!(sel(&h), before, "both ends, the shape and the goal kept");
    assert_eq!(h.state_of(b), State::Visual);
    // The finish stretches a selection in the transcript to the end, as Emacs's
    // `(goto-char (point-max))` stretched the region.
    meta("idle").write(root.path());
    h.advance(FAST);
    assert!(indicator_row(&mut h).unwrap().ends_with("[⣿]"));
    let end = sel(&h);
    assert_eq!(h.state_of(b), State::Visual);
    assert_eq!((end.anchor, end.shape), (before.anchor, before.shape));
    let t = h.text(b).unwrap();
    assert_eq!(t.line_of(end.head), t.line_of(t.len()));
}

#[test]
fn a_gone_chat_sends_nothing_and_a_session_left_as_its_lock_is_gone() {
    let root = TempRoot::new("gone-send");
    let fake = FakeRunner::new();
    sends(&fake, &root);
    let mut h = harness(&root, &fake);
    let (b, _) = opened(
        &mut h,
        &root,
        meta("idle"),
        &[fixtures::message("e1", "user", "x")],
    );
    std::fs::remove_dir_all(store::session_dir(root.path(), ID)).unwrap();
    h.advance(SLOW);
    assert!(text(&h, b).contains("is gone"));
    let refused = keys(&mut h, "Gihello<CR>");
    assert_eq!(
        refused,
        [format!(
            "Session {ID} is gone (archived or deleted); nothing was sent"
        )]
    );
    assert!(
        fake.calls().is_empty(),
        "orchid isn't asked: {:?}",
        fake.argvs()
    );
    assert!(
        !store::session_dir(root.path(), ID).exists(),
        "so its lock doesn't make the directory again"
    );
    assert!(!text(&h, b).contains("[user]    [hello"));
    // A running session whose directory is left holding only orchid's lock, as a send or its
    // worker leaves it after a delete: gone, said once, and the log isn't filled.
    let root = TempRoot::new("gone-flock");
    let fake = FakeRunner::new();
    let mut h = harness(&root, &fake);
    let (b, _) = opened(
        &mut h,
        &root,
        meta("running"),
        &[fixtures::message("e1", "user", "x")],
    );
    let dir = store::session_dir(root.path(), ID);
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(".flock"), "").unwrap();
    for _ in 0..20 {
        h.advance(FAST);
    }
    let t = text(&h, b);
    assert_eq!(t.matches("is gone (archived or deleted)").count(), 1, "{t}");
    assert_eq!(period(&mut h), None, "nothing left to poll");
    let about: Vec<String> = log_lines(&mut h)
        .into_iter()
        .filter(|l| l.starts_with(ID))
        .collect();
    assert_eq!(about.len(), 1, "{about:?}");
}

#[test]
fn trouble_reading_each_file_is_logged_once() {
    let root = TempRoot::new("trouble");
    let fake = FakeRunner::new();
    let mut h = harness(&root, &fake);
    opened(
        &mut h,
        &root,
        meta("running"),
        &[fixtures::message("e1", "user", "x")],
    );
    // Neither file reads: metadata.json isn't JSON, and events.jsonl is a directory.
    std::fs::write(store::metadata_path(root.path(), ID), "{").unwrap();
    let events = store::events_path(root.path(), ID);
    std::fs::remove_file(&events).unwrap();
    std::fs::create_dir(&events).unwrap();
    for _ in 0..10 {
        h.advance(FAST);
    }
    let about: Vec<String> = log_lines(&mut h)
        .into_iter()
        .filter(|l| l.starts_with(ID))
        .collect();
    assert_eq!(about.len(), 2, "{about:?}");
    assert!(about[0].contains("metadata.json") && about[1].contains("events.jsonl"));
}

#[test]
fn log_show_shows_the_events_a_chat_has_read_and_keeps_them_coming() {
    let root = TempRoot::new("log-show");
    let fake = FakeRunner::new();
    let mut h = harness(&root, &fake);
    let notes = h.focused_buffer().unwrap();
    let events = [
        fixtures::message("e1", "user", "hello"),
        fixtures::message("e2", "assistant", "Hi!"),
    ];
    let (chat, _) = opened(&mut h, &root, meta("idle"), &events);
    h.show(notes, die_core::ShowIn::Current).unwrap();
    // Not followed: Emacs's error.
    let args = |id: &str| die_core::Args {
        text: Some(id.into()),
        ..die_core::Args::default()
    };
    let err = h.run("orchid-log-show", &args("nope")).unwrap_err();
    assert_eq!(err.to_string(), "Not monitoring session nope");
    // Asked for, as Emacs's `Session ID: `.
    h.run("orchid-log-show", &die_core::Args::default())
        .unwrap();
    assert!(h.screen().contains("Session ID:"));
    h.type_keys(&format!("{ID}<CR>")).unwrap();
    h.run_until_idle();
    let name = chat::events_buffer(ID);
    assert_eq!(name, format!(" *orchid-log:{ID}*"));
    let log = h.find_buffer(&name).expect("the events' buffer");
    assert_eq!(text(&h, log), format!("{}\n", events.join("\n")));
    assert_eq!(h.window_list().len(), 2, "display-buffer's: beside");
    assert_eq!(h.focused_buffer(), Some(notes), "the focus stays");
    assert!(h.text(log).unwrap().settings().read_only);
    // What the chat reads next goes in too.
    let more = fixtures::message("e3", "assistant", "More.");
    fixtures::append(root.path(), ID, std::slice::from_ref(&more));
    h.advance(SLOW);
    assert_eq!(text(&h, log), format!("{}\n{more}\n", events.join("\n")));
    // Killing the chat stops it, as Emacs's monitor stopped.
    h.kill(chat);
    h.run_until_idle();
    assert_eq!(h.find_buffer(&name), None);
}

#[test]
fn a_tab_in_your_input_is_part_of_what_dot_puts_in_again() {
    let root = TempRoot::new("tab-dot");
    let fake = FakeRunner::new();
    let mut h = harness(&root, &fake);
    let (b, _) = opened(
        &mut h,
        &root,
        meta("idle"),
        &[fixtures::message("e1", "user", "x")],
    );
    let sep = chat::separator(Some("die"));
    let ends = |h: &Harness, what: &str| text(h, b).ends_with(&format!("{sep}\n{what}"));
    keys(&mut h, "Gia<Tab>b<Esc>");
    assert!(ends(&h, "a\tb\n"), "{:?}", text(&h, b));
    assert_eq!(h.register('.').map(|r| r.text.as_str()), Some("a\tb"));
    // `i`'s again, before the last character.
    keys(&mut h, "$.");
    assert!(ends(&h, "a\ta\tbb\n"), "{:?}", text(&h, b));
    keys(&mut h, "u");
    assert!(ends(&h, "a\tb\n"), "one undo takes back what `.` put in");
}

#[test]
fn a_turn_sent_from_elsewhere_shows_as_one_of_yours() {
    let root = TempRoot::new("elsewhere");
    let fake = FakeRunner::new();
    let mut h = harness(&root, &fake);
    let (b, w) = opened(
        &mut h,
        &root,
        meta("idle"),
        &[fixtures::message("e1", "user", "x")],
    );
    keys(&mut h, "idraft");
    // Emacs sends.
    meta("running").write(root.path());
    let sent = message_ago("e2", "user", "from emacs", Duration::ZERO);
    fixtures::append(root.path(), ID, &[sent]);
    h.advance(SLOW);
    let shown = rows(&mut h);
    let at = shown
        .iter()
        .position(|r| r.starts_with("[user]    [from emacs"))
        .unwrap();
    // As a send of yours lays it out: the stub, where its events go, then the indicator.
    assert_eq!(shown[at + 1], "");
    assert!(shown[at + 2].contains("[~63k]["));
    assert_eq!(shown[at + 3], chat::separator(Some("die")));
    assert_eq!(input(&h, b), "draft");
    assert_eq!(
        cursor(&h, b, w),
        text(&h, b).len(),
        "your cursor stays in your input"
    );
    assert_eq!(period(&mut h), Some(FAST));
    fixtures::append(
        root.path(),
        ID,
        &[fixtures::message("e3", "assistant", "seen here")],
    );
    h.advance(FAST);
    let t = text(&h, b);
    assert!(t.find("[agnt]    [seen here").unwrap() < t.rfind("[~").unwrap());
    meta("idle").write(root.path());
    h.advance(FAST);
    assert!(indicator_row(&mut h).unwrap().ends_with("[⣿]"));
    assert_eq!(
        cursor(&h, b, w),
        text(&h, b).len(),
        "a finish leaves your input alone"
    );
    keys(&mut h, "ed");
    assert_eq!(input(&h, b), "drafted");
}

// ------------------------------------------------------------------ a new session

/// What a create waits on: whether to make the session, or give up.
const WAIT: u8 = 0;
const MAKE: u8 = 1;
const GIVE_UP: u8 = 2;

/// orchid's part in a create, once `go` says `MAKE`: the session, made in `dir`.
fn creates(fake: &FakeRunner, root: &TempRoot, go: &Arc<AtomicU8>, id: &str, dir: &str) {
    let (root, go, id, dir) = (
        root.path().to_path_buf(),
        go.clone(),
        id.to_string(),
        dir.to_string(),
    );
    fake.on("create", move |_: &Call| {
        while go.load(Ordering::SeqCst) == WAIT {
            std::thread::sleep(Duration::from_millis(1));
        }
        if go.load(Ordering::SeqCst) == GIVE_UP {
            return Reply::error("given up");
        }
        let mut m = Meta::new(&id);
        (m.working_dir, m.agent_name, m.label) = (Some(dir.clone()), Some("Default".into()), None);
        m.write(&root);
        fixtures::append(&root, &id, &[]);
        Reply::ok(&json!({"id": id, "status": "idle", "agent": "Default"}).to_string())
    });
    fake.reply("set", Reply::ok(r#"{"updated":true}"#));
}

#[test]
fn a_new_sessions_chat_takes_what_you_type_while_orchid_makes_it() {
    let root = TempRoot::new("new");
    let fake = FakeRunner::new();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let dir = work.display().to_string();
    let go = Arc::new(AtomicU8::new(WAIT));
    let new_id = "77777777-1111-2222-3333-4444444ab12c";
    creates(&fake, &root, &go, new_id, &dir);
    let mut h = harness(&root, &fake);
    chat::new_session(&mut h, "Default", &work).unwrap();
    let pending = h.focused_buffer().unwrap();
    assert_eq!(
        h.buffer_name(pending),
        Some("*orchid-chat-default-work-new*")
    );
    assert_eq!(
        text(&h, pending),
        format!("{}\n\n", chat::rule()),
        "no header yet"
    );
    keys_now(&mut h, "idraft<CR>");
    assert_eq!(h.state_of(pending), State::Insert);
    assert!(text(&h, pending).ends_with("\n\ndraft"));
    let refused = h.take_errors();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(
        refused[0].contains("still making this session"),
        "RET waits: {refused:?}"
    );
    go.store(MAKE, Ordering::SeqCst);
    h.run_until_idle();
    assert!(h.take_errors().is_empty());
    assert!(!h.is_live(pending));
    let b = h.focused_buffer().unwrap();
    assert_eq!(h.buffer_name(b), Some("*orchid-chat-default-work-ab12c*"));
    let t = text(&h, b);
    assert!(
        t.starts_with(&format!("Workspace: {dir}\nAgent: Default\n")),
        "{t}"
    );
    assert!(t.ends_with("\n\ndraft"), "{t:?}");
    assert_eq!(h.state_of(b), State::Insert, "typing goes on");
    keys(&mut h, "ed");
    assert!(text(&h, b).ends_with("\n\ndrafted"));
    let argvs: Vec<Vec<String>> = fake.argvs().into_iter().map(|a| a[2..].to_vec()).collect();
    assert_eq!(
        argvs,
        [
            vec!["create", "--agent", "Default", "--working-dir", &dir],
            vec!["set", new_id, "--label", "default-work"],
        ]
    );
    assert_eq!(fake.calls()[0].cwd.as_deref(), Some(work.as_path()));
    let tracked = h
        .with_ext(|o: &mut Orchid, ctx| o.chat_buffer(ctx, new_id))
        .unwrap();
    assert_eq!(tracked, Some(b));
}

#[test]
fn a_create_that_fails_says_so_in_the_pending_chat() {
    let root = TempRoot::new("new-fails");
    let fake = FakeRunner::new();
    fake.reply("create", Reply::error("agent nowhere has no connection"));
    let mut h = harness(&root, &fake);
    chat::new_session(&mut h, "nowhere", root.path()).unwrap();
    h.run_until_idle();
    let b = h.focused_buffer().unwrap();
    let t = text(&h, b);
    assert!(
        t.contains("[SYSTEM] Failed to create session:\nagent nowhere has no connection\n"),
        "{t}"
    );
    let tracked = h
        .with_ext(|o: &mut Orchid, _| o.tracked(b).is_some())
        .unwrap();
    assert!(!tracked, "nothing to bring back after a restart");
}

// ------------------------------------------------------------------ a restart

#[test]
fn a_restart_brings_the_chat_back_working_in_its_window() {
    let root = TempRoot::new("restart");
    let fake = FakeRunner::new();
    let mut h = harness(&root, &fake);
    let events = [
        fixtures::message("e1", "user", "hello there"),
        fixtures::message("e2", "assistant", "Hi!"),
    ];
    let (b, _) = opened(&mut h, &root, meta("idle"), &events);
    keys(&mut h, "iunsent words<Esc>");
    let before = text(&h, b);
    let session = h.session_json();
    drop(h);
    let fake = FakeRunner::new();
    sends(&fake, &root);
    let mut h = harness(&root, &fake);
    h.restore_session(&session).unwrap();
    h.run_until_idle();
    assert!(h.take_errors().is_empty(), "{:?}", h.messages);
    let b = h.find_buffer(NAME).unwrap();
    let w = h.focused().unwrap();
    assert_eq!(h.window_buffer(w), Some(b));
    assert_eq!(text(&h, b), before, "rebuilt as it was");
    assert_eq!(input(&h, b), "unsent words");
    let into = cursor(&h, b, w) - (text(&h, b).len() - "unsent words".len());
    assert_eq!(
        into,
        "unsent word".len(),
        "the cursor where it was in the input"
    );
    // A chat again: its sections, its follow, its send.
    let t = text(&h, b);
    h.text_mut(b)
        .unwrap()
        .set_cursor(w, t.find("[user]").unwrap());
    keys(&mut h, "<Tab>");
    assert!(rows(&mut h).contains(&"hello there".to_string()));
    assert_eq!(period(&mut h), Some(SLOW));
    fixtures::append(
        root.path(),
        ID,
        &[fixtures::message("e3", "assistant", "after")],
    );
    h.advance(SLOW);
    assert!(text(&h, b).contains("[agnt]    [after"));
    keys(&mut h, "G$a<CR>");
    assert_eq!(fake.argvs().pop().unwrap().last().unwrap(), "unsent words");
    let again = h.session_json();
    assert!(again.contains(r#""kind": "chat""#), "kept again");
}

#[test]
fn a_restart_brings_a_pending_chat_back_and_makes_its_session() {
    let root = TempRoot::new("restart-new");
    let fake = FakeRunner::new();
    let go = Arc::new(AtomicU8::new(WAIT));
    let new_id = "77777777-1111-2222-3333-4444444cd34e";
    creates(
        &fake,
        &root,
        &go,
        new_id,
        &root.path().display().to_string(),
    );
    let mut h = harness(&root, &fake);
    chat::new_session(&mut h, "Default", root.path()).unwrap();
    keys_now(&mut h, "ihalf<Esc>");
    let session = h.session_json();
    go.store(GIVE_UP, Ordering::SeqCst);
    drop(h);
    let fake = FakeRunner::new();
    let make = Arc::new(AtomicU8::new(MAKE));
    creates(
        &fake,
        &root,
        &make,
        new_id,
        &root.path().display().to_string(),
    );
    let mut h = harness(&root, &fake);
    h.restore_session(&session).unwrap();
    h.run_until_idle();
    assert!(h.take_errors().is_empty(), "{:?}", h.messages);
    let b = h
        .with_ext(|o: &mut Orchid, ctx| o.chat_buffer(ctx, new_id))
        .unwrap()
        .unwrap();
    assert!(text(&h, b).ends_with("\n\nhalf"), "{:?}", text(&h, b));
    assert_eq!(h.window_buffer(h.focused().unwrap()), Some(b));
    assert_eq!(fake.argvs()[0][2], "create");
}

#[test]
fn a_restart_on_a_session_thats_gone_says_so_and_keeps_your_input() {
    let root = TempRoot::new("restart-gone");
    let fake = FakeRunner::new();
    let mut h = harness(&root, &fake);
    opened(&mut h, &root, meta("idle"), &[]);
    keys(&mut h, "ikeep this<Esc>");
    let session = h.session_json();
    drop(h);
    std::fs::remove_dir_all(store::session_dir(root.path(), ID)).unwrap();
    let mut h = harness(&root, &fake);
    h.restore_session(&session).unwrap();
    h.run_until_idle();
    let b = h.find_buffer(NAME).unwrap();
    let t = text(&h, b);
    assert!(
        t.contains(&format!(
            "[SYSTEM] Session {ID} is gone (archived or deleted)"
        )),
        "{t}"
    );
    assert!(t.ends_with("\n\nkeep this"), "{t:?}");
    assert_eq!(period(&mut h), None, "not followed");
    let kept = h
        .with_ext(|o: &mut Orchid, _| o.tracked(b).map(|t| t.0))
        .unwrap();
    assert_eq!(kept, Some(Kind::Chat));
}

// ------------------------------------------------------------------ the poll

#[test]
fn no_chat_no_timer_and_a_killed_chat_stops_its_poll() {
    let root = TempRoot::new("pace");
    let fake = FakeRunner::new();
    sends(&fake, &root);
    let mut h = harness(&root, &fake);
    assert_eq!(h.next_timer(), None);
    let (b, _) = opened(&mut h, &root, meta("idle"), &[]);
    assert_eq!(period(&mut h), Some(SLOW));
    keys(&mut h, "igo<CR>");
    assert_eq!(period(&mut h), Some(FAST));
    assert!(h.kill(b));
    h.run_until_idle();
    assert_eq!(period(&mut h), None);
    assert_eq!(h.next_timer(), None, "nor the indicator's");
}
