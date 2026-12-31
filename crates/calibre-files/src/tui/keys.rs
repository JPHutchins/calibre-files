// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::cell::Cell;
use core::time::Duration;
use std::io;
use std::rc::Rc;
use std::thread;

use async_channel::{Receiver, Sender};
use calibre_files_core::BookFile;
use calibre_files_frontend::{Action, Answer, HandOver, PickAction};
use futures_lite::{Stream, StreamExt, stream};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::terminal;

use crate::hand_over::Door;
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

/// Needs the terminal in raw mode, as [`super::Tui`] puts it.
pub struct Keys {
    /// How many rows the list shows, for a page.
    room: Rc<Cell<usize>>,
    door: Option<Door>,
}

impl Keys {
    #[must_use]
    pub fn new(room: Rc<Cell<usize>>, door: Option<Door>) -> Self {
        Self { room, door }
    }
}

/// An answer is a press like any other.
impl Asker for Keys {
    fn answer(&self) -> impl Future<Output = Answer> {
        core::future::pending()
    }

    fn presses(&self) -> impl Stream<Item = Press> {
        use super::hangup::hung_up;

        read(core::iter::repeat_with(next), || terminal::size().ok())
            .chain(stream::once(Struck::Gone))
            .or(stream::once_future(hung_up()).map(|()| Struck::Gone))
            .filter_map(|struck| pressed(struck, self.room.get()))
            .inspect(|press| tracing::debug!(?press, "a key or a resize"))
    }

    fn handed(&self) -> impl Stream<Item = Box<[BookFile]>> {
        stream::iter(self.door.as_ref()).flat_map(Door::offers)
    }

    fn handed_over(&self, answer: HandOver) {
        if let Some(door) = &self.door {
            door.answer(answer);
        }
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

/// Raw mode makes Ctrl+C a key.
///
/// ```
/// # use calibre_files::send::confirm::Press;
/// # use calibre_files::tui::keys::{Struck, pressed};
/// # use calibre_files_frontend::{Action, Answer, PickAction};
/// # use ratatui::crossterm::event::{KeyCode, KeyModifiers};
/// let key = |code: KeyCode| pressed(Struck::Key(code, KeyModifiers::NONE), 20);
/// assert_eq!(key(KeyCode::Char('y')), Some(Press::Action(Action::Answer(Answer::Yes))));
/// assert_eq!(key(KeyCode::Char('n')), Some(Press::Action(Action::Answer(Answer::No))));
/// assert_eq!(key(KeyCode::Char('q')), Some(Press::Action(Action::Stop)));
/// assert_eq!(key(KeyCode::PageDown), Some(Press::Pick(PickAction::Forward(20))));
/// assert_eq!(key(KeyCode::Char('x')), None);
/// assert_eq!(pressed(Struck::Resized, 20), Some(Press::Redraw));
/// assert_eq!(pressed(Struck::Gone, 20), Some(Press::Gone));
/// ```
#[must_use]
pub fn pressed(struck: Struck, room: usize) -> Option<Press> {
    match struck {
        Struck::Key(code, modifiers) => key(code, modifiers, room),
        Struck::Resized => Some(Press::Redraw),
        Struck::Gone => Some(Press::Gone),
    }
}

fn key(code: KeyCode, modifiers: KeyModifiers, room: usize) -> Option<Press> {
    let plain = modifiers.difference(KeyModifiers::SHIFT).is_empty();
    match code {
        KeyCode::Char('c' | 'C') if modifiers.contains(KeyModifiers::CONTROL) => {
            Some(Press::Action(Action::Stop))
        }
        KeyCode::Char('q' | 'Q') if plain => Some(Press::Action(Action::Stop)),
        KeyCode::Char('y' | 'Y') if plain => Some(Press::Action(Action::Answer(Answer::Yes))),
        KeyCode::Char('n' | 'N') if plain => Some(Press::Action(Action::Answer(Answer::No))),
        KeyCode::Enter if plain => Some(Press::Enter),
        KeyCode::Esc if plain => Some(Press::Dismiss),
        KeyCode::Char(' ') if plain => Some(Press::Pick(PickAction::Tick)),
        KeyCode::Right if plain => Some(Press::Pick(PickAction::Open)),
        KeyCode::Left if plain => Some(Press::Pick(PickAction::Up)),
        KeyCode::Up if plain => Some(Press::Pick(PickAction::Back(1))),
        KeyCode::Down if plain => Some(Press::Pick(PickAction::Forward(1))),
        KeyCode::PageUp if plain => Some(Press::Pick(PickAction::Back(room))),
        KeyCode::PageDown if plain => Some(Press::Pick(PickAction::Forward(room))),
        KeyCode::Home if plain => Some(Press::Pick(PickAction::Back(usize::MAX))),
        KeyCode::End if plain => Some(Press::Pick(PickAction::Forward(usize::MAX))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use core::cell::{Cell, RefCell};
    use std::io;

    use calibre_files_frontend::PickAction::{Back, Forward, Open, Tick, Up};
    use calibre_files_frontend::{Action, Answer};
    use futures_lite::{StreamExt, future};
    use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
    use rstest::rstest;

    use super::{Struck, listen, pressed, read, strikes, struck};
    use crate::send::confirm::Press::{self, Pick};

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
    #[case(KeyCode::Enter, KeyModifiers::NONE, Some(Press::Enter))]
    #[case(KeyCode::Char('q'), KeyModifiers::NONE, STOP)]
    #[case(KeyCode::Char('Q'), KeyModifiers::SHIFT, STOP)]
    #[case(KeyCode::Char('c'), KeyModifiers::CONTROL, STOP)]
    #[case(KeyCode::Char('c'), KeyModifiers::NONE, None)]
    #[case(KeyCode::Char('y'), KeyModifiers::CONTROL, None)]
    #[case(KeyCode::Char('y'), KeyModifiers::ALT, None)]
    #[case(KeyCode::Char('z'), KeyModifiers::CONTROL, None)]
    #[case(KeyCode::Char(' '), KeyModifiers::NONE, Some(Pick(Tick)))]
    #[case(KeyCode::Right, KeyModifiers::NONE, Some(Pick(Open)))]
    #[case(KeyCode::Left, KeyModifiers::NONE, Some(Pick(Up)))]
    #[case(KeyCode::Up, KeyModifiers::NONE, Some(Pick(Back(1))))]
    #[case(KeyCode::Down, KeyModifiers::NONE, Some(Pick(Forward(1))))]
    #[case(KeyCode::PageUp, KeyModifiers::NONE, Some(Pick(Back(9))))]
    #[case(KeyCode::PageDown, KeyModifiers::NONE, Some(Pick(Forward(9))))]
    #[case(KeyCode::Home, KeyModifiers::NONE, Some(Pick(Back(usize::MAX))))]
    #[case(KeyCode::End, KeyModifiers::NONE, Some(Pick(Forward(usize::MAX))))]
    #[case(KeyCode::Down, KeyModifiers::CONTROL, None)]
    fn each_key_does_one_thing(
        #[case] code: KeyCode,
        #[case] modifiers: KeyModifiers,
        #[case] press: Option<Press>,
    ) {
        let of_kind = |kind| {
            struck(&Event::Key(KeyEvent::new_with_kind(code, modifiers, kind)))
                .and_then(|struck| pressed(struck, 9))
        };
        assert_eq!(of_kind(KeyEventKind::Press), press);
        assert_eq!(of_kind(KeyEventKind::Release), None);
        assert_eq!(of_kind(KeyEventKind::Repeat), None);
    }

    fn key(code: KeyCode) -> Event {
        Event::Key(code.into())
    }

    #[test]
    fn no_key_is_heard_after_a_read_error() {
        let reads = [
            Ok(Some(key(KeyCode::Char('y')))),
            Err(io::Error::other("gone")),
            Ok(Some(key(KeyCode::Char('n')))),
        ];
        assert_eq!(
            future::block_on(read(reads.into_iter(), || Some((80, 24))).collect::<Vec<_>>()),
            [Struck::Key(KeyCode::Char('y'), KeyModifiers::NONE)]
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
