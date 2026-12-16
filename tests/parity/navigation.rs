//! Exercise navigation and live preview on the real terminal loop.

use crate::machine::{Machine, Session};
use crate::pyjson::{self, Value};
use crate::screen::Screen;
use std::time::{Duration, Instant};

const WIDTH: u16 = 100;
const HEIGHT: u16 = 10;

fn machine(preview: bool) -> Machine {
    let machine = pyjson::loads(
        r#"{
        "etimes": {},
        "path": "/usr/bin:/bin",
        "previews_by_pane": {"w1:p1": "\u001b[38;5;123mFirst preview\u001b[0m", "w1:p2": "Second preview"}
    }"#,
    )
    .unwrap();
    let mut scenario = pyjson::loads(r#"{
        "socket_up": true,
        "data": {
            "workspaces": [{"workspace_id": "w1", "label": "Main"}],
            "tabs": [
                {"tab_id": "w1:t1", "workspace_id": "w1"},
                {"tab_id": "w1:t2", "workspace_id": "w1"}
            ],
            "agents": [
                {"agent": "pi", "agent_status": "blocked", "pane_id": "w1:p1", "tab_id": "w1:t1", "workspace_id": "w1", "title": "First agent"},
                {"agent": "pi", "agent_status": "working", "pane_id": "w1:p2", "tab_id": "w1:t2", "workspace_id": "w1", "title": "Second agent"}
            ]
        }
    }"#).unwrap();
    let config = format!(
        r#"{{"layout":"switcher","preview":{preview},"running_time":false,"auto_titles":false}}"#
    );
    scenario
        .as_dict_mut()
        .unwrap()
        .insert("config", Value::str(config));
    Machine::new(&machine, &scenario)
}

fn wait_for(session: &mut Session, description: &str, mut condition: impl FnMut(&[u8]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !condition(&session.output) {
        assert!(
            Instant::now() < deadline,
            "terminal did not show {description}"
        );
        assert!(
            session.pump(0.01),
            "terminal closed while waiting for {description}"
        );
    }
}

fn wait_for_selection(session: &mut Session, title: &str) {
    wait_for(session, title, |output| {
        // Decode the whole frame history so partial writes do not split escape sequences.
        let mut screen = Screen::new(WIDTH.into(), HEIGHT.into());
        screen.feed(&String::from_utf8_lossy(output));
        screen.dump().iter().any(|row| {
            row.trim_start().starts_with('▌') && row.split('│').next().unwrap().contains(title)
        })
    });
}

fn navigate(session: &mut Session) {
    session.send(b"\x0a");
    wait_for_selection(session, "Second agent");
    session.send(b"\x0b");
    wait_for_selection(session, "First agent");
}

#[test]
fn navigation_while_herdr_is_reading_preview() {
    let machine = machine(true);
    let (arrived, release) = machine.server.as_ref().unwrap().hold_reply("pane.read");
    let mut session = Session::spawn(machine.command(&[]), WIDTH, HEIGHT);

    wait_for_selection(&mut session, "First agent");
    wait_for(&mut session, "the preview request", |_| {
        arrived.try_recv().is_ok()
    });
    navigate(&mut session);
    session.send(b"\x0a");
    wait_for_selection(&mut session, "Second agent");
    release.send(()).unwrap();
    wait_for(&mut session, "the selected pane's preview", |output| {
        crate::machine::find(output, b"Second preview").is_some()
    });
    assert!(crate::machine::find(&session.output, b"First preview").is_none());
}

#[test]
fn live_preview_refreshes_without_requesting_interactive_history() {
    let machine = machine(true);
    let server = machine.server.as_ref().unwrap();
    server.with_state(|state| {
        let Some(Value::List(agents)) = state.data.as_dict_mut().unwrap().get_mut("agents") else {
            unreachable!()
        };
        for agent in agents {
            agent
                .as_dict_mut()
                .unwrap()
                .insert("agent_status", Value::str("idle"));
        }
    });
    let mut session = Session::spawn(machine.command(&[]), WIDTH, HEIGHT);
    wait_for(&mut session, "the initial preview", |output| {
        crate::machine::find(output, b"First preview").is_some()
    });
    assert!(crate::machine::find(&session.output, b"\x1b[38;5;123m").is_none());
    let (arrived, release) = server.hold_reply("pane.read");
    wait_for(&mut session, "the timed preview refresh", |_| {
        arrived.try_recv().is_ok()
    });
    // Herdr harvests alternate-screen history by scrolling only for text reads.
    // ANSI keeps recent output and unwrapping while making both requests passive.
    let expected = pyjson::loads(
        r#"["pane.read",{"format":"ansi","lines":200,"pane_id":"w1:p1","source":"recent_unwrapped"}]"#,
    ).unwrap();
    assert_eq!(server.reads(), [expected]);
    release.send(()).unwrap();
}

#[test]
fn navigation_while_herdr_is_refreshing_the_list() {
    let machine = machine(false);
    let mut session = Session::spawn(machine.command(&[]), WIDTH, HEIGHT);
    wait_for_selection(&mut session, "First agent");

    let server = machine.server.as_ref().unwrap();
    server.with_state(|state| {
        let Some(Value::List(agents)) = state.data.as_dict_mut().unwrap().get_mut("agents") else {
            unreachable!()
        };
        agents[1]
            .as_dict_mut()
            .unwrap()
            .insert("title", Value::str("Updated agent"));
    });
    let (arrived, release) = server.hold_reply("session.snapshot");
    wait_for(&mut session, "the refresh request", |_| {
        arrived.try_recv().is_ok()
    });
    navigate(&mut session);
    session.send(b"\x0a");
    wait_for_selection(&mut session, "Second agent");
    release.send(()).unwrap();
    wait_for_selection(&mut session, "Updated agent");
}

#[test]
fn a_refresh_started_before_close_cannot_restore_a_closed_tab() {
    let machine = machine(false);
    let mut session = Session::spawn(machine.command(&[]), WIDTH, HEIGHT);
    wait_for_selection(&mut session, "First agent");

    let server = machine.server.as_ref().unwrap();
    // Change another row so the held snapshot differs from the opening snapshot.
    server.with_state(|state| {
        let Some(Value::List(agents)) = state.data.as_dict_mut().unwrap().get_mut("agents") else {
            unreachable!()
        };
        agents[1]
            .as_dict_mut()
            .unwrap()
            .insert("title", Value::str("Updated agent"));
    });
    let (arrived, release) = server.hold_reply("session.snapshot");
    wait_for(&mut session, "the refresh request", |_| {
        arrived.try_recv().is_ok()
    });
    session.send(b"\x1b[3~\r");
    wait_for_selection(&mut session, "Updated agent");

    // Hold the next refresh too, so it cannot hide a later paint of the stale list.
    let (arrived, resume) = server.hold_reply("session.snapshot");
    release.send(()).unwrap();
    wait_for(&mut session, "the next refresh request", |_| {
        arrived.try_recv().is_ok()
    });
    session.drain(0.025);
    let mut screen = Screen::new(WIDTH.into(), HEIGHT.into());
    screen.feed(&String::from_utf8_lossy(&session.output));
    assert!(!screen.dump()[..usize::from(HEIGHT) - 2]
        .iter()
        .any(|row| row.contains("First agent")));
    resume.send(()).unwrap();
}
