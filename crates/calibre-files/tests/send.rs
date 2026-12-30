// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use core::time::Duration;

use calibre_files_protocol::REPLY_DEADLINE;
use calibre_files_test_support::{Ending, ReaderScript};
use common::{Child, mirror, sent_to_reader};

#[test]
fn one_book_with_yes_is_delivered() {
    let (child, received) = sent_to_reader(
        &["--yes"],
        &["Hobbit - Tolkien.txt"],
        &ReaderScript::default(),
    );
    assert_eq!(child.code, Some(0), "{child:?}");
    assert_eq!(received.books.len(), 1);
    assert_eq!(received.ending, Ending::Ejected);
    assert_eq!(
        child.stdout.last().map(String::as_str),
        Some("Delivered 1 of 1 book(s).")
    );
    assert!(child.stderr.is_empty(), "{child:?}");
}

#[test]
fn two_books_with_yes_are_delivered_in_order() {
    let (child, received) = sent_to_reader(
        &["--yes"],
        &["Hobbit - Tolkien.txt", "Dune - Herbert.txt"],
        &ReaderScript::default(),
    );
    assert_eq!(child.code, Some(0), "{child:?}");
    assert_eq!(
        received
            .books
            .iter()
            .map(|book| &*book.metadata.title)
            .collect::<Vec<_>>(),
        ["Hobbit", "Dune"]
    );
    assert_eq!(
        child.stdout.last().map(String::as_str),
        Some("Delivered 2 of 2 book(s).")
    );
}

#[test]
fn a_reader_that_leaves_during_a_book_is_named_as_the_reason() {
    use calibre_files_test_support::session;

    const MORE_THAN_THE_SOCKET_BUFFERS_HOLD: u64 = 32 * 1024 * 1024;

    let folder = tempfile::tempdir().unwrap();
    std::fs::File::create(folder.path().join("Hobbit - Tolkien.txt"))
        .unwrap()
        .set_len(MORE_THAN_THE_SOCKET_BUFFERS_HOLD)
        .unwrap();
    let port = common::unused_port();
    let child = common::command(folder.path(), None)
        .args(["send", "--yes", "--no-discovery"])
        .args(["--port", &port.to_string(), "Hobbit - Tolkien.txt"])
        .spawn()
        .unwrap();
    async_io::block_on(async {
        session(
            common::connect_once_listening(port).await,
            &ReaderScript {
                stalls_on_book: Some(Duration::from_millis(100)),
                ..ReaderScript::default()
            },
        )
        .await
    })
    .unwrap();
    let child: Child = child.wait_with_output().unwrap().into();
    assert_eq!(child.code, Some(6), "{child:?}");
    assert!(
        child.stdout.ends_with(&[
            "1/1, Hobbit - Tolkien.txt may be incomplete on the reader.".to_owned(),
            "The connection failed: the reader closed the connection.".to_owned(),
            "Delivered 0 of 1 book(s).".to_owned(),
        ]),
        "{child:?}"
    );
    assert_eq!(
        child.stderr,
        [
            "calibre-files: The reader may still be waiting for the rest of Hobbit - Tolkien.txt: \
             disconnect it in KOReader. Sending it again the same way replaces the partial file."
        ]
    );
}

#[test]
fn a_script_leaves_the_readers_different_version_and_sends_the_rest() {
    let (child, received) = sent_to_reader(
        &["--yes"],
        &["Hobbit - Tolkien.txt", "Dune - Herbert.txt"],
        &common::with_another_version("Hobbit - Tolkien.txt"),
    );
    assert_eq!(child.code, Some(1), "{child:?}");
    assert_eq!(
        received
            .books
            .iter()
            .map(|book| &*book.metadata.title)
            .collect::<Vec<_>>(),
        ["Dune"]
    );
    assert!(child.stderr.is_empty(), "{child:?}");
    assert!(
        child.stdout.contains(
            &"Skipped 1/2, Hobbit - Tolkien.txt: the reader has a different version. \
              --replace sends it anyway."
                .to_owned()
        ),
        "{child:?}"
    );
}

#[rstest::rstest]
#[case::asking(&["--yes"])]
#[case::replacing(&["--yes", "--replace"])]
fn of_two_books_with_one_name_the_first_is_sent(#[case] flags: &[&str]) {
    let (child, received) = sent_to_reader(
        flags,
        &["Dune - Herbert.txt", "DUNE - herbert.txt"],
        &ReaderScript::default(),
    );
    assert_eq!(child.code, Some(1), "{child:?}");
    assert_eq!(
        received
            .books
            .iter()
            .map(|book| &*book.metadata.lpath)
            .collect::<Vec<_>>(),
        ["Dune - Herbert.txt"]
    );
    let told = |start: &str| {
        child
            .stdout
            .iter()
            .position(|line| line.starts_with(start))
            .unwrap_or_else(|| panic!("{start:?} isn't in {child:?}"))
    };
    assert!(
        told("Skipped 2/2, DUNE - herbert.txt: it would get the same name on the reader as 1/2.")
            < told("Listening on port"),
        "{child:?}"
    );
}

#[rstest::rstest]
#[case::by_flag(&["--yes", "--replace"], "version = 1\n")]
#[case::by_config(&["--yes"], "version = 1\nreplace = true\n")]
fn a_script_that_replaces_sends_every_book_without_asking_for_the_list(
    #[case] flags: &[&str],
    #[case] config: &str,
) {
    use calibre_files_test_support::Heard;

    let (child, received) = common::sent_with_config(
        flags,
        config,
        &common::with_another_version("Hobbit - Tolkien.txt"),
    );
    assert_eq!(child.code, Some(0), "{child:?}");
    assert_eq!(received.books.len(), 1);
    assert!(!received.heard.contains(&Heard::BookCount), "{received:?}");
}

#[test]
fn without_a_terminal_or_yes_it_refuses_before_listening() {
    let child = Child::run(&["send", "--port", "9", "Hobbit - Tolkien.txt"], None);
    assert_eq!(child.code, Some(2), "{child:?}");
    assert!(child.stdout.is_empty(), "nothing listened: {child:?}");
    assert_eq!(
        child.stderr,
        ["calibre-files: confirmation required: pass --yes or set a password"]
    );
}

#[test]
fn json_lines_are_the_typed_events_then_one_summary() {
    let (child, _) = sent_to_reader(
        &["--yes", "--format", "json", "--timestamps"],
        &["Hobbit - Tolkien.txt"],
        &ReaderScript::default(),
    );
    assert_eq!(child.code, Some(0), "{child:?}");
    let lines: Vec<mirror::Line> = child
        .stdout
        .iter()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}")))
        .collect();
    let (summary, events) = lines.split_last().unwrap();
    assert!(
        events
            .iter()
            .all(|line| line.event.is_some() && line.summary.is_none() && line.at.is_some())
    );
    assert!(matches!(
        events
            .first()
            .and_then(|line| line.event.as_ref())
            .map(|event| &event.kind),
        Some(mirror::Kind::SessionCreated { books: 1 })
    ));
    assert!(matches!(
        events
            .get(1)
            .and_then(|line| line.event.as_ref())
            .map(|event| &event.kind),
        Some(mirror::Kind::Listening { .. })
    ));
    assert!(events.iter().flat_map(|line| &line.event).any(|event| matches!(
        &event.kind,
        mirror::Kind::BooksCompared { same, different } if same.is_empty() && different.is_empty()
    )));
    assert!(matches!(
        events.last().and_then(|line| line.event.as_ref()).map(|event| &event.kind),
        Some(mirror::Kind::SessionEnded { report }) if matches!(report.reason, mirror::Reason::Completed)
    ));
    assert_eq!(
        summary.summary.as_ref().map(|summary| summary.exit),
        Some(0)
    );
}

#[test]
fn json_lines_of_a_whole_send_byte_for_byte() {
    let (child, _) = sent_to_reader(
        &["--yes", "--format", "json"],
        &["Hobbit - Tolkien.txt"],
        &ReaderScript {
            version: "v1".into(),
            ..ReaderScript::default()
        },
    );
    let identity = r#"{"name":"KOReader (Linux)","app_version":"v1","device_version":"v1"}"#;
    let report = format!(
        r#"{{"session":1,"reason":"Completed","device":{{"from":"127.0.0.1","identity":{identity}}},"books":[{{"book":"Hobbit - Tolkien.txt","lpath":"Hobbit - Tolkien.txt","outcome":{{"Sent":"Delivered"}}}}],"attempts":0}}"#
    );
    let connected =
        format!(r#"{{"DeviceConnected":{{"from":"127.0.0.1","identity":{identity}}}}}"#);
    let ended = format!(r#"{{"SessionEnded":{{"report":{report}}}}}"#);
    let events = [
        r#"{"SessionCreated":{"books":1}}"#,
        &connected,
        r#"{"BooksCompared":{"same":[],"different":[]}}"#,
        r#"{"BookStarted":{"index":0,"lpath":"Hobbit - Tolkien.txt","length":34}}"#,
        r#"{"BookFinished":{"index":0,"outcome":{"Sent":"Delivered"}}}"#,
        &ended,
    ]
    .map(|kind| format!(r#"{{"event":{{"session":1,"kind":{kind}}}}}"#));
    let (own_addresses, lines): (Vec<_>, Vec<_>) = child.stdout.into_iter().partition(|line| {
        line.starts_with(r#"{"event":{"session":1,"kind":{"Listening":{"port":"#)
    });
    assert_eq!(own_addresses.len(), 1);
    assert_eq!(
        lines,
        [
            events.as_slice(),
            &[format!(r#"{{"summary":{{"exit":0,"report":{report}}}}}"#)]
        ]
        .concat()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn an_interrupt_while_a_book_is_read_ends_the_send_before_it_listens() {
    use std::io::{BufRead, BufReader};
    use std::time::Instant;

    use rustix::process::{Pid, Signal, kill_process};

    let folder = tempfile::tempdir().unwrap();
    common::write_endless(&folder.path().join("Long - Ann.txt"));
    let mut child = common::command(folder.path(), None)
        .args(["send", "--yes", "--no-discovery", "--format", "json"])
        .args(["--port", &common::unused_port().to_string()])
        .arg("Long - Ann.txt")
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let first = lines.next().unwrap().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let stopped = Instant::now();
    kill_process(
        Pid::from_raw(i32::try_from(child.id()).unwrap()).unwrap(),
        Signal::INT,
    )
    .unwrap();
    let ended = core::iter::repeat_with(|| {
        std::thread::sleep(Duration::from_millis(10));
        child.try_wait().unwrap()
    })
    .take_while(|_| stopped.elapsed() < Duration::from_secs(20))
    .find_map(core::convert::identity);
    if ended.is_none() {
        child.kill().unwrap();
        child.wait().unwrap();
        panic!("still reading");
    }
    assert_eq!(ended.and_then(|status| status.code()), Some(4));
    let lines: Vec<mirror::Line> = core::iter::once(first)
        .chain(lines.map(Result::unwrap))
        .map(|line| serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}: {line}")))
        .collect();
    assert!(
        matches!(
            lines.as_slice(),
            [
                mirror::Line { event: Some(mirror::Event { kind: mirror::Kind::SessionCreated { books: 1 }, .. }), .. },
                mirror::Line { event: Some(mirror::Event { kind: mirror::Kind::SessionEnded { report }, .. }), .. },
                mirror::Line { summary: Some(mirror::Summary { exit: 4, report: Some(_), .. }), .. },
            ] if matches!(report.reason, mirror::Reason::Cancelled)
        ),
        "{lines:?}"
    );
}

#[test]
fn an_unknown_config_key_is_a_warning_and_the_send_goes_ahead() {
    let (child, received) = common::sent_with_config(
        &["--yes"],
        "version = 1\nconfrim = false\n",
        &ReaderScript::default(),
    );
    assert_eq!(child.code, Some(0), "{child:?}");
    assert_eq!(received.books.len(), 1);
    assert!(
        child.stderr.iter().any(|line| line.ends_with(
            "unknown config key 'confrim' (a typo, or written by a newer calibre-files?)"
        )),
        "{child:?}"
    );
}

#[test]
fn a_file_taken_for_a_flag_is_a_usage_error_with_its_controls_escaped() {
    let child = Child::run(&["send", "--\u{1b}[31mAnn.txt"], None);
    assert_eq!(child.code, Some(2), "{child:?}");
    assert!(child.stdout.is_empty(), "{child:?}");
    assert_eq!(
        child.stderr.first().map(String::as_str),
        Some(r"error: unexpected argument '--\u{1b}[31mAnn.txt' found")
    );
}

#[cfg(target_os = "linux")]
#[rstest::rstest]
#[case::send(&["send", "missing.txt", "--yes", "--no-discovery"])]
#[case::config_show(&["config", "show"])]
fn an_unknown_config_key_is_warned_about_with_a_clean_path(#[case] args: &[&str]) {
    let folder = tempfile::tempdir().unwrap();
    let settings = folder.path().join("set\u{1b}]0;tings");
    std::fs::create_dir_all(settings.join("calibre-files")).unwrap();
    std::fs::write(
        settings.join("calibre-files/config.toml"),
        "version = 1\nconfrim = false\n",
    )
    .unwrap();
    let child: Child = common::command(folder.path(), None)
        .env("XDG_CONFIG_HOME", &settings)
        .args(args)
        .output()
        .unwrap()
        .into();
    assert_eq!(
        child.stderr.first(),
        Some(&format!(
            "calibre-files: {folder}/set/calibre-files/config.toml: unknown config key 'confrim' \
             (a typo, or written by a newer calibre-files?)",
            folder = folder.path().display()
        )),
        "{child:?}"
    );
}

#[test]
fn every_book_delivered_but_the_eject_unanswered_is_a_warning_and_exit_0() {
    let (child, received) = sent_to_reader(
        &["--yes"],
        &["Hobbit - Tolkien.txt"],
        &ReaderScript {
            holds_eject: Some(
                Duration::from_millis(REPLY_DEADLINE.0)
                    .checked_add(Duration::from_secs(1))
                    .unwrap(),
            ),
            ..ReaderScript::default()
        },
    );
    assert_eq!(child.code, Some(0), "{child:?}");
    assert_eq!(received.books.len(), 1);
    assert_eq!(
        child.stderr,
        [
            "calibre-files: warning: the reader stopped responding after receiving every book; all of them are on the reader"
        ]
    );
}

#[test]
fn a_held_port_is_the_sessions_first_and_last_events_and_one_summary_with_exit_6() {
    let held = std::net::TcpListener::bind((core::net::Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    let port = held.local_addr().unwrap().port().to_string();
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("Hobbit - Tolkien.txt"), "text\n").unwrap();
    let child: Child = common::command(folder.path(), None)
        .args([
            "send",
            "--yes",
            "--no-discovery",
            "--format",
            "json",
            "--port",
            &port,
        ])
        .arg("Hobbit - Tolkien.txt")
        .output()
        .unwrap()
        .into();
    assert_eq!(child.code, Some(6), "{child:?}");
    let lines: Vec<mirror::Line> = child
        .stdout
        .iter()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}")))
        .collect();
    assert!(
        matches!(
            lines.as_slice(),
            [
                mirror::Line { event: Some(mirror::Event { kind: mirror::Kind::SessionCreated { books: 1 }, .. }), summary: None, .. },
                mirror::Line { event: Some(mirror::Event { kind: mirror::Kind::SessionEnded { report }, .. }), summary: None, .. },
                mirror::Line { event: None, summary: Some(mirror::Summary { exit: 6, report: None, error: Some(_), invalid: None, stopped: None }), .. },
            ] if matches!(report.reason, mirror::Reason::NotStarted(_))
        ),
        "{child:?}"
    );
    assert!(child.stderr.is_empty(), "{child:?}");
}

#[test]
fn a_mirror_refuses_an_unknown_field_inside_an_enum_variant() {
    let book_started = |extra: &str| {
        format!(r#"{{"BookStarted":{{"index":0,"lpath":"a.txt","length":1{extra}}}}}"#)
    };
    assert!(serde_json::from_str::<mirror::Kind>(&book_started("")).is_ok());
    assert!(serde_json::from_str::<mirror::Kind>(&book_started(r#","added":true"#)).is_err());
    assert!(
        serde_json::from_str::<mirror::Outcome>(
            r#"{"Sent":{"Refused":{"message":"m","added":1}}}"#
        )
        .is_err()
    );
}

#[test]
fn log_file_appends_the_diagnostic_log_and_stdout_stays_the_console() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("calibre-files.log");
    std::fs::write(&log, "an earlier run\n").unwrap();
    let (child, received) = common::sent_in(
        folder.path(),
        &["--yes", "--log", "debug", "--log-file", "calibre-files.log"],
        &["Hobbit - Tolkien.txt"],
        None,
        &ReaderScript::default(),
    );
    assert_eq!(child.code, Some(0), "{child:?}");
    assert_eq!(received.books.len(), 1);
    let logged = std::fs::read_to_string(&log).unwrap();
    assert!(logged.starts_with("an earlier run\n"), "{logged}");
    assert!(
        logged.lines().skip(1).any(|line| line.contains("DEBUG")),
        "{logged}"
    );
    assert!(child.stderr.is_empty(), "{child:?}");
    assert!(
        child
            .stdout
            .iter()
            .all(|line| !line.contains("DEBUG") && !line.contains("calibre_files::")),
        "{child:?}"
    );
    assert_eq!(
        child.stdout.last().map(String::as_str),
        Some("Delivered 1 of 1 book(s).")
    );
}
