// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

pub mod screen;

use std::io;

use async_channel::Sender;
use calibre_files_core::BookFile;
use calibre_files_frontend::{Frontend, Listing, PickAction, PickInput, PickOutput, Picker, Place};
use futures_lite::Stream;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};

use super::Tui;
use super::keys::Struck;
use super::terminal::Device;
use crate::console::sink::Sink;
use crate::send::run::Failed;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picked {
    /// The terminal is still open, for the send.
    Books(Box<[BookFile]>),
    Nothing,
}

type Read = fn(&Place) -> io::Result<Listing>;

enum Heard {
    Struck(Struck),
    Interrupted,
    Read(PickInput),
}

/// `struck` is asked for once the terminal is open.
///
/// # Errors
///
/// When the terminal can't be used. It is closed by then.
pub(super) fn pick<D: Device, S: Sink, K: Stream<Item = Struck>>(
    tui: &mut Tui<'_, D, S>,
    struck: impl FnOnce() -> K,
    start: Place,
    read: Read,
) -> Result<Picked, Failed<io::Error>> {
    use async_signal::{Signal, Signals};

    let interrupts = Signals::new([Signal::Int])
        .inspect_err(|error| tracing::warn!(%error, "an interrupt will end the process at once"))
        .ok();
    tui.setup().map_err(Failed::Starting)?;
    let (picker, first) = Picker::open(start);
    let ended = show(tui, &picker)
        .map_err(Failed::Starting)
        .and_then(|room| {
            async_io::block_on(picking(
                tui,
                struck(),
                interrupts,
                (picker, room),
                first,
                read,
            ))
            .map_err(Failed::Showing)
        });
    match &ended {
        Ok(Picked::Books(books)) => tracing::info!(books = books.len(), "chosen"),
        Ok(Picked::Nothing) | Err(_) => {
            tracing::info!("nothing was chosen");
            drop(tui.teardown());
        }
    }
    ended
}

async fn picking<D: Device, S: Sink>(
    tui: &mut Tui<'_, D, S>,
    struck: impl Stream<Item = Struck>,
    interrupts: Option<async_signal::Signals>,
    opened: (Picker, usize),
    first: PickOutput,
    read: Read,
) -> io::Result<Picked> {
    use futures_lite::{StreamExt, stream};

    let (answers, answered) = async_channel::unbounded();
    let heard = struck
        .map(Heard::Struck)
        .or(stream::iter(interrupts).flat_map(|signals| signals.map(|_| Heard::Interrupted)))
        .or(answered.map(Heard::Read));
    let carry_out = |output| match output {
        PickOutput::Read(place) => {
            read_beside(read, place, &answers);
            None
        }
        PickOutput::Chosen(books) => Some(Picked::Books(books)),
        PickOutput::Quit => Some(Picked::Nothing),
    };
    if let Some(picked) = carry_out(first) {
        return Ok(picked);
    }
    core::pin::pin!(heard)
        .map(Ok)
        .try_fold(opened, |(picker, room), heard| {
            let (picker, output) = match heard {
                Heard::Read(input) => {
                    if is_late(&picker, &input) {
                        tracing::debug!("a late answer is dropped");
                    }
                    picker.step(input)
                }
                Heard::Interrupted => picker.step(PickInput::Action(PickAction::Quit)),
                Heard::Struck(Struck::Key(code, modifiers)) => {
                    match action(code, modifiers, room) {
                        Some(action) => {
                            tracing::debug!(?action, "a key in the picker");
                            picker.step(PickInput::Action(action))
                        }
                        None => (picker, None),
                    }
                }
                Heard::Struck(Struck::Resized) => (picker, None),
                Heard::Struck(Struck::Gone) => {
                    return Err(Err(io::Error::other("the keys can't be read any more")));
                }
            };
            if let Some(picked) = output.and_then(carry_out) {
                return Err(Ok(picked));
            }
            show(tui, &picker).map(|room| (picker, room)).map_err(Err)
        })
        .await
        .map_or_else(core::convert::identity, |_| Ok(Picked::Nothing))
}

fn show<D: Device, S: Sink>(tui: &mut Tui<'_, D, S>, picker: &Picker) -> io::Result<usize> {
    tui.show(|frame, palette| screen::draw(frame, picker.view(), palette))
        .inspect_err(|error| tracing::error!(%error, "the picker can't be shown"))
}

fn is_late(picker: &Picker, input: &PickInput) -> bool {
    matches!(input, PickInput::Read { place, .. } if !picker.view().is_reading(place))
}

/// On a thread of its own, which is left behind if the folder never answers: such a read can't be
/// interrupted, and the keys mustn't wait for it.
fn read_beside(read: Read, place: Place, answers: &Sender<PickInput>) {
    use std::thread;

    use calibre_files_core::IoKind;

    let answer = |place, result: io::Result<Listing>| PickInput::Read {
        place,
        result: result.map_err(|error| {
            tracing::warn!(%error, "a folder can't be read");
            IoKind::from(error.kind())
        }),
    };
    let answered = answers.clone();
    let reading = place.clone();
    if let Err(error) = thread::Builder::new()
        .name("read-folder".to_owned())
        .spawn(move || {
            let result = read(&reading);
            drop(answered.try_send(answer(reading, result)));
        })
    {
        drop(answers.try_send(answer(place, Err(error))));
    }
}

fn action(code: KeyCode, modifiers: KeyModifiers, room: usize) -> Option<PickAction> {
    let plain = modifiers.difference(KeyModifiers::SHIFT).is_empty();
    match code {
        KeyCode::Char('c' | 'C') if modifiers.contains(KeyModifiers::CONTROL) => {
            Some(PickAction::Quit)
        }
        KeyCode::Char('q' | 'Q') if plain => Some(PickAction::Quit),
        KeyCode::Char(' ') if plain => Some(PickAction::Tick),
        KeyCode::Enter if plain => Some(PickAction::Enter),
        KeyCode::Right if plain => Some(PickAction::Open),
        KeyCode::Left if plain => Some(PickAction::Up),
        KeyCode::Up if plain => Some(PickAction::Back(1)),
        KeyCode::Down if plain => Some(PickAction::Forward(1)),
        KeyCode::PageUp if plain => Some(PickAction::Back(room)),
        KeyCode::PageDown if plain => Some(PickAction::Forward(room)),
        KeyCode::Home if plain => Some(PickAction::Back(usize::MAX)),
        KeyCode::End if plain => Some(PickAction::Forward(usize::MAX)),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
