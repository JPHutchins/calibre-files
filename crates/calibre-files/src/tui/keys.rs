// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::cell::OnceCell;
use core::time::Duration;
use std::io;
use std::thread;

use async_channel::{Receiver, Sender};
use calibre_files_frontend::{Action, Answer};
use futures_lite::{Stream, StreamExt, stream};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::terminal;

use crate::send::confirm::{Asker, Press};

/// Within the 15 bytes Linux keeps of a thread's name.
pub const KEYS_THREAD: &str = "tui-keys";
/// How soon the thread notices that nobody listens any more.
const PATIENCE: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Struck {
    Key(KeyCode, KeyModifiers),
    /// What is on the screen no longer fits it.
    Resized,
    /// No key can come any more.
    Gone,
}

/// Needs the terminal in raw mode, as [`super::Tui`] puts it. One thread reads the keys for every
/// screen that hears them in turn: a second would take keys meant for the first.
#[derive(Default)]
pub struct Keys(OnceCell<Receiver<Struck>>);

impl Keys {
    /// A key that one stream wasn't polled for is there for the next.
    pub fn struck(&self) -> impl Stream<Item = Struck> {
        use super::hangup::hung_up;

        self.0
            .get_or_init(|| read(core::iter::repeat_with(next), || terminal::size().ok()))
            .clone()
            .chain(stream::once(Struck::Gone))
            .or(stream::once_future(hung_up()).map(|()| Struck::Gone))
    }
}

/// An answer is a press like any other.
impl Asker for Keys {
    fn answer(&self) -> impl Future<Output = Answer> {
        core::future::pending()
    }

    fn presses(&self) -> impl Stream<Item = Press> {
        self.struck()
            .filter_map(pressed)
            .inspect(|press| tracing::debug!(?press, "a key or a resize"))
    }
}

fn read(
    reads: impl Iterator<Item = io::Result<Option<Event>>> + Send + 'static,
    size: impl Fn() -> Option<(u16, u16)> + Send + 'static,
) -> Receiver<Struck> {
    let (sender, receiver) = async_channel::unbounded();
    drop(
        thread::Builder::new()
            .name(KEYS_THREAD.to_owned())
            .spawn(move || listen(&sender, reads, size))
            .inspect_err(|error| tracing::error!(%error, "the keys can't be read")),
    );
    receiver
}

fn listen(
    heard: &Sender<Struck>,
    reads: impl Iterator<Item = io::Result<Option<Event>>>,
    size: impl Fn() -> Option<(u16, u16)>,
) {
    strikes(reads.take_while(|_| !heard.is_closed()), size)
        .try_for_each(|struck| heard.try_send(struck))
        .ok();
}

/// Windows reports a resize only to a program that asks its console to, which crossterm doesn't, so
/// `size` is also compared whenever no key came.
fn strikes(
    reads: impl Iterator<Item = io::Result<Option<Event>>>,
    size: impl Fn() -> Option<(u16, u16)>,
) -> impl Iterator<Item = Struck> {
    reads
        .map_while(|read| {
            read.inspect_err(|error| tracing::error!(%error, "the keys can't be read any more"))
                .ok()
        })
        .scan(size(), move |last, event| {
            Some(match event {
                Some(event) => struck(&event),
                None => (core::mem::replace(last, size()) != *last).then_some(Struck::Resized),
            })
        })
        .flatten()
}

fn next() -> io::Result<Option<Event>> {
    event::poll(PATIENCE)?.then(event::read).transpose()
}

/// Windows also reports each key's release, and a held key as more presses.
fn struck(event: &Event) -> Option<Struck> {
    match event {
        Event::Key(KeyEvent {
            code,
            modifiers,
            kind: KeyEventKind::Press,
            ..
        }) => Some(Struck::Key(*code, *modifiers)),
        Event::Resize(_, _) => Some(Struck::Resized),
        Event::Key(_)
        | Event::FocusGained
        | Event::FocusLost
        | Event::Mouse(_)
        | Event::Paste(_) => None,
    }
}

/// Raw mode makes Ctrl+C a key, so the end of the keys is a stop.
///
/// ```
/// # use calibre_files::send::confirm::Press;
/// # use calibre_files::tui::keys::{Struck, pressed};
/// # use calibre_files_frontend::{Action, Answer};
/// # use ratatui::crossterm::event::{KeyCode, KeyModifiers};
/// let key = |code: KeyCode| pressed(Struck::Key(code, KeyModifiers::NONE));
/// assert_eq!(key(KeyCode::Char('y')), Some(Press::Action(Action::Answer(Answer::Yes))));
/// assert_eq!(key(KeyCode::Char('n')), Some(Press::Action(Action::Answer(Answer::No))));
/// assert_eq!(key(KeyCode::Enter), Some(Press::Dismiss));
/// assert_eq!(key(KeyCode::Char('q')), Some(Press::Action(Action::Stop)));
/// assert_eq!(key(KeyCode::Char('x')), None);
/// assert_eq!(pressed(Struck::Resized), Some(Press::Redraw));
/// assert_eq!(pressed(Struck::Gone), Some(Press::Action(Action::Stop)));
/// ```
#[must_use]
pub fn pressed(struck: Struck) -> Option<Press> {
    match struck {
        Struck::Key(code, modifiers) => key(code, modifiers),
        Struck::Resized => Some(Press::Redraw),
        Struck::Gone => Some(Press::Action(Action::Stop)),
    }
}

fn key(code: KeyCode, modifiers: KeyModifiers) -> Option<Press> {
    let plain = modifiers.difference(KeyModifiers::SHIFT).is_empty();
    match code {
        KeyCode::Char('c' | 'C') if modifiers.contains(KeyModifiers::CONTROL) => {
            Some(Press::Action(Action::Stop))
        }
        KeyCode::Char('q' | 'Q') if plain => Some(Press::Action(Action::Stop)),
        KeyCode::Char('y' | 'Y') if plain => Some(Press::Action(Action::Answer(Answer::Yes))),
        KeyCode::Char('n' | 'N') if plain => Some(Press::Action(Action::Answer(Answer::No))),
        KeyCode::Esc | KeyCode::Enter if plain => Some(Press::Dismiss),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use core::cell::{Cell, RefCell};
    use std::io;

    use calibre_files_frontend::{Action, Answer};
    use futures_lite::{StreamExt, future};
    use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
    use rstest::rstest;

    use super::{Keys, Struck, listen, pressed, read, strikes, struck};
    use crate::send::confirm::{Asker, Press};

    const YES: Option<Press> = Some(Press::Action(Action::Answer(Answer::Yes)));
    const NO: Option<Press> = Some(Press::Action(Action::Answer(Answer::No)));
    const DISMISS: Option<Press> = Some(Press::Dismiss);
    const STOP: Option<Press> = Some(Press::Action(Action::Stop));

    #[rstest]
    #[case(KeyCode::Char('y'), KeyModifiers::NONE, YES)]
    #[case(KeyCode::Char('Y'), KeyModifiers::SHIFT, YES)]
    #[case(KeyCode::Char('n'), KeyModifiers::NONE, NO)]
    #[case(KeyCode::Char('N'), KeyModifiers::SHIFT, NO)]
    #[case(KeyCode::Esc, KeyModifiers::NONE, DISMISS)]
    #[case(KeyCode::Enter, KeyModifiers::NONE, DISMISS)]
    #[case(KeyCode::Char('q'), KeyModifiers::NONE, STOP)]
    #[case(KeyCode::Char('Q'), KeyModifiers::SHIFT, STOP)]
    #[case(KeyCode::Char('c'), KeyModifiers::CONTROL, STOP)]
    #[case(KeyCode::Char('c'), KeyModifiers::NONE, None)]
    #[case(KeyCode::Char('y'), KeyModifiers::CONTROL, None)]
    #[case(KeyCode::Char('y'), KeyModifiers::ALT, None)]
    #[case(KeyCode::Char('z'), KeyModifiers::CONTROL, None)]
    #[case(KeyCode::Char(' '), KeyModifiers::NONE, None)]
    #[case(KeyCode::Up, KeyModifiers::NONE, None)]
    fn each_key_does_one_thing(
        #[case] code: KeyCode,
        #[case] modifiers: KeyModifiers,
        #[case] press: Option<Press>,
    ) {
        let of_kind = |kind| {
            struck(&Event::Key(KeyEvent::new_with_kind(code, modifiers, kind))).and_then(pressed)
        };
        assert_eq!(of_kind(KeyEventKind::Press), press);
        assert_eq!(of_kind(KeyEventKind::Release), None);
        assert_eq!(of_kind(KeyEventKind::Repeat), None);
    }

    fn key(code: KeyCode) -> Event {
        Event::Key(code.into())
    }

    fn heard(reads: impl Iterator<Item = io::Result<Option<Event>>> + Send + 'static) -> Keys {
        Keys(read(reads, || Some((80, 24))).into())
    }

    #[test]
    fn a_read_error_is_a_stop_and_no_later_key_is_heard() {
        let keys = heard(
            [
                Ok(Some(key(KeyCode::Char('y')))),
                Err(io::Error::other("gone")),
                Ok(Some(key(KeyCode::Char('n')))),
            ]
            .into_iter(),
        );
        assert_eq!(
            future::block_on(keys.presses().take(2).collect::<Vec<_>>()),
            [YES, STOP].map(Option::unwrap)
        );
    }

    #[test]
    fn every_key_is_heard_once_when_a_second_screen_takes_over() {
        let keys = heard(
            "abyn"
                .chars()
                .map(|typed| Ok(Some(key(KeyCode::Char(typed))))),
        );
        assert_eq!(
            future::block_on(keys.struck().take(2).collect::<Vec<_>>()),
            ['a', 'b'].map(|typed| Struck::Key(KeyCode::Char(typed), KeyModifiers::NONE))
        );
        assert_eq!(
            future::block_on(keys.presses().take(3).collect::<Vec<_>>()),
            [YES, NO, STOP].map(Option::unwrap)
        );
    }

    #[test]
    fn nothing_more_is_read_once_nobody_listens() {
        let (sender, receiver) = async_channel::unbounded();
        drop(receiver);
        let read = Cell::new(0);
        let reads = (1..=9).map(|count| {
            read.set(count);
            Ok(None)
        });
        listen(&sender, reads, || Some((80, 24)));
        assert_eq!(read.get(), 1);
    }

    #[test]
    fn a_size_that_changed_while_no_key_came_is_a_redraw() {
        let sizes = RefCell::new([(80, 24), (80, 24), (50, 12), (50, 12)].into_iter());
        let reads = [
            None,
            Some(key(KeyCode::Char('y'))),
            None,
            None,
            Some(key(KeyCode::Char('n'))),
        ]
        .map(Ok);
        assert_eq!(
            strikes(reads.into_iter(), || sizes.borrow_mut().next()).collect::<Vec<_>>(),
            [
                Struck::Key(KeyCode::Char('y'), KeyModifiers::NONE),
                Struck::Resized,
                Struck::Key(KeyCode::Char('n'), KeyModifiers::NONE),
            ]
        );
    }
}
