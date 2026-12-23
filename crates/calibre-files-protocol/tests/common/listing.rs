// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_protocol::{Fate, Input, LeftOut, ListFault, Millis, OnReader, Opcode, Output};

use super::calibre::AnyRequest;
use super::driver::{FREE_SPACE, OK, Run, sent};

pub const OURS: &str = r#""07070707-0707-0707-0707-070707070707""#;
pub const THEIRS: &str = r#""00000000-0000-0000-0000-000000000001""#;
pub const DIFFERENT: Fate = Fate::LeftOut {
    why: LeftOut::DifferentOnReader,
};

pub fn unread(fault: ListFault) -> Fate {
    Fate::LeftOut {
        why: LeftOut::ListUnread(fault),
    }
}

pub fn next_timer(run: &Run) -> Option<Millis> {
    run.outputs()
        .filter_map(|output| match output {
            Output::Timer(at) => Some(*at),
            _ => None,
        })
        .last()
}

pub fn opcodes(outputs: &[Output]) -> Vec<Opcode> {
    sent(outputs).iter().map(AnyRequest::opcode).collect()
}

pub fn fates(run: &Run) -> Vec<Fate> {
    run.end()
        .unwrap()
        .outcomes
        .iter()
        .map(|outcome| outcome.fate.clone())
        .collect()
}

pub fn count(count: u64) -> String {
    format!(r#"[0,{{"willStream":true,"willScan":true,"count":{count}}}]"#)
}

pub fn listed(lpath: &str, uuid: &str) -> String {
    format!(r#"[0,{{"priKey":1,"uuid":{uuid},"lpath":"{lpath}","last_modified":null}}]"#)
}

pub fn on_reader(run: &Run) -> Option<&OnReader> {
    run.outputs().find_map(|output| match output {
        Output::OnReader(on_reader) => Some(on_reader),
        _ => None,
    })
}

pub fn through_the_books(run: Run, books: usize) -> Run {
    (0..books)
        .fold(run, |run, _| {
            run.reply(50, OK).handle(50, Input::BookStreamed)
        })
        .reply(60, FREE_SPACE)
        .reply(70, OK)
}
