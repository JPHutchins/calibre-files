// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The pseudo-terminal is the program's controlling terminal, so nothing it asks for reaches the
//! terminal the tests run in.

use core::time::Duration;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::process::{Child, Command, ExitStatus};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use pty_process::Size;
use pty_process::blocking::{self, Pty};
use rustix::termios::{LocalModes, tcgetattr};

/// Of the line that says what the keys do beside a result, a part that is drawn in one piece.
pub const RESULT: &str = "choose";
pub const ENTER: &str = "\u{1b}[?1049h";
pub const LEAVE: &str = "\u{1b}[?1049l";
pub const SHOW: &str = "\u{1b}[?25h";
pub const HIDE: &str = "\u{1b}[?25l";

const WITHIN: Duration = Duration::from_secs(20);

pub struct Terminal {
    pty: Pty,
    child: Child,
    written: Arc<Mutex<Vec<u8>>>,
    reader: JoinHandle<()>,
    before: String,
}

#[derive(Debug)]
pub struct Ended {
    pub status: ExitStatus,
    pub written: String,
    pub settings_restored: bool,
}

pub fn hung_up_after(text: &str, keys: &str, command: Command) -> ExitStatus {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    let (pty, pts) = blocking::open().unwrap();
    pty.resize(Size::new(24, 80)).unwrap();
    let mut child = blocking::Command::from(command).spawn(pts).unwrap();
    let mut written = Vec::new();
    while !String::from_utf8_lossy(&written).contains(text) {
        let mut waiting = [PollFd::new(&pty, PollFlags::IN)];
        let ready = poll(&mut waiting, Some(&Timespec::try_from(WITHIN).unwrap())).unwrap();
        if ready == 0 {
            child.kill().unwrap();
            panic!("no {text:?}");
        }
        let mut piece = [0; 4096];
        let read = (&pty).read(&mut piece).unwrap();
        written.extend_from_slice(piece.get(..read).unwrap());
    }
    (&pty).write_all(keys.as_bytes()).unwrap();
    thread::sleep(Duration::from_millis(200));
    drop(pty);
    ended(&mut child).unwrap_or_else(|| {
        child.kill().unwrap();
        panic!("still running without its terminal")
    })
}

fn ended(child: &mut Child) -> Option<ExitStatus> {
    let deadline = Instant::now().checked_add(WITHIN).unwrap();
    core::iter::repeat_with(|| {
        thread::sleep(Duration::from_millis(10));
        child.try_wait().unwrap()
    })
    .take_while(|status| status.is_some() || Instant::now() < deadline)
    .flatten()
    .next()
}

impl Terminal {
    pub fn run(command: Command) -> Self {
        Self::run_in(command, 24, 80)
    }

    pub fn run_in(command: Command, rows: u16, columns: u16) -> Self {
        let (pty, pts) = blocking::open().unwrap();
        pty.resize(Size::new(rows, columns)).unwrap();
        let before = settings(&pty);
        let written = Arc::new(Mutex::new(Vec::new()));
        let mut output = File::from(pty.as_fd().try_clone_to_owned().unwrap());
        let child = blocking::Command::from(command).spawn(pts).unwrap();
        let sink = Arc::clone(&written);
        let reader = thread::spawn(move || {
            let mut piece = [0; 4096];
            while let Ok(read @ 1..) = output.read(&mut piece) {
                sink.lock()
                    .unwrap()
                    .extend_from_slice(piece.get(..read).unwrap());
            }
        });
        Self {
            pty,
            child,
            written,
            reader,
            before,
        }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn written(&self) -> String {
        String::from_utf8_lossy(&self.written.lock().unwrap()).into_owned()
    }

    /// Only a text drawn in one piece can be waited for: a cell that doesn't change isn't written
    /// again, not even the space between two words.
    pub fn wait_for(&self, text: &str) {
        self.wait_for_times(1, text);
    }

    pub fn wait_for_times(&self, times: usize, text: &str) {
        let deadline = Instant::now().checked_add(WITHIN).unwrap();
        while self.written().matches(text).count() < times {
            assert!(
                Instant::now() < deadline,
                "no {text:?} in {written:?}",
                written = self.written()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn press(&self, keys: &str) {
        (&self.pty).write_all(keys.as_bytes()).unwrap();
    }

    pub fn close_with(&self, keys: &str) {
        self.wait_for(RESULT);
        self.press(keys);
    }

    pub fn runs_for(&mut self, time: Duration) -> bool {
        thread::sleep(time);
        self.child.try_wait().unwrap().is_none()
    }

    pub fn resize(&self, rows: u16, columns: u16) {
        self.pty.resize(Size::new(rows, columns)).unwrap();
    }

    pub fn is_raw(&self) -> bool {
        !tcgetattr(&self.pty)
            .unwrap()
            .local_modes
            .contains(LocalModes::ICANON)
    }

    pub fn end(mut self) -> Ended {
        let status = ended(&mut self.child).unwrap_or_else(|| {
            self.child.kill().unwrap();
            panic!("still running: {written:?}", written = self.written())
        });
        self.reader.join().unwrap();
        let written = self.written.lock().unwrap();
        Ended {
            status,
            written: String::from_utf8_lossy(&written).into_owned(),
            settings_restored: settings(&self.pty) == self.before,
        }
    }
}

fn settings(pty: &Pty) -> String {
    format!("{:?}", tcgetattr(pty).unwrap())
}

impl Ended {
    pub fn after_the_screen(&self) -> &str {
        let Self { written, .. } = self;
        assert!(self.settings_restored, "{self:?}");
        assert_eq!(written.matches(ENTER).count(), 1, "{written:?}");
        assert_eq!(written.matches(LEAVE).count(), 1, "{written:?}");
        assert!(written.rfind(SHOW) > written.rfind(HIDE), "{written:?}");
        assert!(written.rfind(HIDE) < written.find(LEAVE), "{written:?}");
        written.split_once(LEAVE).unwrap().1
    }
}
