// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{AttemptFailure, Departure, HandshakeFailure};

use crate::view::{Choosing, Confirming, Halted, Reader, ReadersList, Run, View};

impl View {
    /// What the list of books says about the reader; `None` once they are chosen.
    #[must_use]
    pub fn reader_line(&self) -> Option<String> {
        self.choosing.as_ref().map(|choosing| match &self.reader {
            Reader::Connected { identity, .. } => {
                self.connected(identity.name.as_str(), choosing.list)
            }
            Reader::Unheard
            | Reader::Heard { .. }
            | Reader::Gone { .. }
            | Reader::Failed { .. } => {
                without_marks(choosing).unwrap_or_else(|| self.unconnected())
            }
        })
    }

    fn connected(&self, name: &str, list: ReadersList) -> String {
        use calibre_files_core::ListFault;

        use crate::boundary::Answer;

        match (self.run, &self.confirmation, list) {
            (Run::Stopped, _, _) => {
                format!("{name}: disconnecting… q again quits at once.")
            }
            (Run::Underway | Run::Ended, Confirming::Answered(Answer::No), _) => {
                format!("{name}: disconnecting…")
            }
            (Run::Underway | Run::Ended, Confirming::Asking(_), _)
            | (Run::Underway | Run::Ended, _, ReadersList::Read) => format!("{name} is connected."),
            (Run::Underway | Run::Ended, _, ReadersList::NotRead) => {
                format!("{name}: reading its list…")
            }
            (Run::Underway | Run::Ended, _, ReadersList::Unread(fault)) => format!(
                "No marks: the reader's list is {fault}.",
                fault = match fault {
                    ListFault::TooLong => "too long",
                    ListFault::Broken => "broken",
                    ListFault::Late => "late",
                }
            ),
        }
    }

    fn unconnected(&self) -> String {
        let why = match &self.reader {
            Reader::Unheard | Reader::Heard { .. } | Reader::Connected { .. } => {
                return self.place().map_or_else(
                    || "No reader yet.".to_owned(),
                    |place| format!("No reader yet: {place}"),
                );
            }
            Reader::Gone { why, .. } => match why {
                Departure::Left(_) => "The reader left".to_owned(),
                Departure::TurnedAway => "Turned away".to_owned(),
            },
            Reader::Failed { from, reason } => match reason {
                AttemptFailure::ReaderLeft => "The reader left".to_owned(),
                AttemptFailure::Handshake(HandshakeFailure::PasswordMismatch) => {
                    format!("Wrong password from {from}")
                }
                AttemptFailure::Handshake(
                    HandshakeFailure::Refused { .. } | HandshakeFailure::Protocol(_),
                ) => format!("{from} couldn't connect"),
            },
        };
        self.place().map_or_else(
            || format!("{why}."),
            |place| format!("{why}: waiting at {place}."),
        )
    }

    fn place(&self) -> Option<String> {
        let listening = self.listening.as_ref()?;
        let at = listening
            .addresses
            .iter()
            .find(|address| address.primary)
            .or_else(|| listening.addresses.first())
            .map_or_else(String::new, |at| format!("{ip} ", ip = at.address));
        Some(format!("{at}port {port}", port = listening.port))
    }
}

fn without_marks(choosing: &Choosing) -> Option<String> {
    use calibre_files_core::StartFailure;

    choosing.halted.as_ref().map(|halted| {
        format!(
            "No marks: {why}.{hint}",
            hint = if matches!(choosing.picking.enter(), Some(crate::pick::Enter::Send(_))) {
                " Enter tries again."
            } else {
                ""
            },
            why = match halted {
                Halted::NotStarted(StartFailure::PortInUse { port }) => {
                    format!("port {port} is in use")
                }
                Halted::NotStarted(StartFailure::Bind { port, kind }) => {
                    format!("can't listen on {port} ({kind:?})")
                }
                Halted::NotStarted(StartFailure::Entropy) => "the OS has no randomness".to_owned(),
                Halted::NotStarted(StartFailure::Helper { kind }) => {
                    format!("no thread can be started ({kind:?})")
                }
                Halted::GaveUp { attempts } => format!("{attempts} attempts failed"),
                Halted::ListenerFailed(kind) => format!("listening failed ({kind:?})"),
            }
        )
    })
}
