// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::time::Duration;
use std::time::Instant;

use calibre_files_frontend::{Action, Output, Question};

use super::confirm::Press;

/// A press meant for a question that the end took away mustn't leave the result unread, and one from
/// before a question about the reader's books mustn't answer it. Between the list of books, a
/// question over it, a send and its result, none may take a press meant for another. An answer as soon
/// after an ignored one may be the same key, still held down.
pub const UNREAD: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Default)]
pub struct EarlyPresses {
    ignored_until: Option<Instant>,
}

impl EarlyPresses {
    #[must_use]
    pub fn ignore(self, press: Press, now: Instant) -> bool {
        match press {
            Press::Action(Action::Answer(_) | Action::Back) | Press::Enter | Press::Dismiss => {
                self.ignored_until.is_some_and(|until| now < until)
            }
            Press::Action(Action::Stop) | Press::Pick(_) | Press::Redraw | Press::Gone => false,
        }
    }

    #[must_use]
    pub fn after(self, outputs: &[Output], starts_over: bool, now: Instant) -> Self {
        if starts_over || ask_about_books(outputs) {
            Self {
                ignored_until: now.checked_add(UNREAD),
            }
        } else {
            self
        }
    }
}

fn ask_about_books(outputs: &[Output]) -> bool {
    outputs.iter().any(|output| {
        matches!(
            output,
            Output::Ask(Question::Replace { .. } | Question::SendAnyway { .. })
        )
    })
}

#[cfg(test)]
mod tests {
    use core::time::Duration;
    use std::time::Instant;

    use calibre_files_core::{DeviceText, ListFault};
    use calibre_files_frontend::{Action, Answer, Notice, Output, Question};
    use rstest::rstest;

    use super::EarlyPresses;
    use crate::send::confirm::Press;

    const YES: Press = Press::Action(Action::Answer(Answer::Yes));
    const JUST_BEFORE: Duration = Duration::from_millis(999);
    const EXACTLY: Duration = Duration::from_millis(1_000);

    fn later(from: Instant, by: Duration) -> Instant {
        from.checked_add(by).unwrap()
    }

    fn asked(question: Question, now: Instant) -> EarlyPresses {
        EarlyPresses::default().after(&[Output::Ask(question)], false, now)
    }

    fn unread_list() -> Question {
        Question::SendAnyway {
            fault: ListFault::Late,
        }
    }

    #[rstest]
    #[case::replace(Question::Replace { books: Box::new([]) })]
    #[case::send_anyway(unread_list())]
    fn an_answer_counts_from_one_second_after_the_question(
        #[case] question: Question,
        #[values(YES, Press::Action(Action::Answer(Answer::No)), Press::Dismiss)] press: Press,
    ) {
        let shown = Instant::now();
        let answers = asked(question, shown);
        assert!(answers.ignore(press, later(shown, JUST_BEFORE)));
        assert!(!answers.ignore(press, later(shown, EXACTLY)));
    }

    #[test]
    fn an_answer_counts_from_one_second_after_an_ignored_one() {
        let shown = Instant::now();
        let pressed = later(shown, JUST_BEFORE);
        let answers = asked(unread_list(), shown).after(&[], true, pressed);
        assert!(answers.ignore(YES, later(pressed, JUST_BEFORE)));
        assert!(!answers.ignore(YES, later(pressed, EXACTLY)));
    }

    #[rstest]
    #[case::no_output(&[])]
    #[case::only_a_notice(&[Output::Notice(Notice::Stopping)])]
    fn a_step_without_output_or_with_only_a_notice_changes_nothing_unless_a_press_was_ignored(
        #[case] outputs: &[Output],
    ) {
        let shown = Instant::now();
        let answers = asked(unread_list(), shown).after(outputs, false, later(shown, JUST_BEFORE));
        assert!(answers.ignore(YES, later(shown, JUST_BEFORE)));
        assert!(!answers.ignore(YES, later(shown, EXACTLY)));
    }

    #[rstest]
    fn a_stop_and_a_redraw_are_never_ignored(
        #[values(Press::Action(Action::Stop), Press::Redraw)] press: Press,
    ) {
        let shown = Instant::now();
        assert!(!asked(unread_list(), shown).ignore(press, shown));
    }

    #[test]
    fn the_confirmation_takes_an_answer_at_once() {
        let shown = Instant::now();
        let confirmation = Question::Send {
            books: Some(1),
            device: DeviceText::default(),
            from: core::net::Ipv4Addr::new(192, 0, 2, 42),
        };
        assert!(!asked(confirmation, shown).ignore(YES, shown));
    }
}
