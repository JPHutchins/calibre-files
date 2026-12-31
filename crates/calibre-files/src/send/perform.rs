// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::time::Duration;

use async_channel::Sender;
use async_executor::LocalExecutor;
use calibre_files_core::{BookFile, Core, Hooks, SendOptions};
use calibre_files_frontend::{Begin, CoreRequest, Input, Output, Unstarted};
use futures_lite::{Stream, StreamExt};

use super::confirm::Asker;
use super::run::Heard;
use crate::folders::Read;

pub(super) struct Session<'a, 'executor, H, A> {
    pub(super) executor: &'a LocalExecutor<'executor>,
    pub(super) core: &'executor Core<H>,
    pub(super) asker: &'executor A,
    pub(super) options: SendOptions,
    pub(super) read: Read,
    pub(super) hint_after: Duration,
}

impl<'executor, H: Hooks, A: Asker> Session<'_, 'executor, H, A> {
    pub(super) fn perform(&self, output: &Output, inputs: &Sender<Heard>) {
        use calibre_files_frontend::{Action, Timer};

        match output {
            Output::Request(CoreRequest::Confirm(confirm)) => drop(self.core.request(*confirm)),
            Output::Request(CoreRequest::Replace(answer)) => drop(self.core.request(*answer)),
            Output::Request(CoreRequest::Cancel(cancel) | CoreRequest::Abort(cancel)) => {
                drop(self.core.request(*cancel));
            }
            Output::Request(CoreRequest::Send(chosen)) => {
                self.refusable(
                    self.core.request(chosen.clone()),
                    |error| Input::Unstarted(Unstarted::NotTaken(error)),
                    inputs,
                );
            }
            Output::Request(CoreRequest::Add(books)) => {
                self.refusable(self.core.request(books.clone()), Input::NotAdded, inputs);
            }
            Output::Request(CoreRequest::Mark(books)) => drop(self.core.request(books.clone())),
            Output::Check(books) => self.check(books.clone(), inputs),
            Output::Begin(begin) => self.begin(begin.clone(), inputs),
            Output::Read(place) => {
                let answers = inputs.clone();
                crate::folders::read_beside(self.read, place.clone(), move |answer| {
                    drop(answers.try_send(Heard::Input(Input::Pick(answer))));
                });
            }
            Output::Start(timer @ Timer::FirewallHint) => {
                let due = inputs.clone();
                let (timer, after) = (*timer, self.hint_after);
                self.executor
                    .spawn(async move {
                        async_io::Timer::after(after).await;
                        drop(due.send(Heard::Input(Input::Due(timer))).await);
                    })
                    .detach();
            }
            Output::Ask(_) => {
                let asker = self.asker;
                let answers = inputs.clone();
                self.executor
                    .spawn(async move {
                        let answer = asker.answer().await;
                        drop(
                            answers
                                .send(Heard::Input(Input::Action(Action::Answer(answer))))
                                .await,
                        );
                    })
                    .detach();
            }
            Output::HandedOver(answer) => self.asker.handed_over(*answer),
            Output::Observed(_) | Output::Notice(_) | Output::SendOver(_) | Output::Ended(_) => {}
        }
    }

    /// Beside the stops, which can't wait for a file that never opens.
    fn check(&self, books: Box<[BookFile]>, inputs: &Sender<Heard>) {
        use calibre_files_core::{ValidateInputs, Validated};

        let core = self.core;
        let checked = inputs.clone();
        self.executor
            .spawn(async move {
                let input = match core.request(ValidateInputs { books }).await {
                    Ok(Validated) => Input::Checked,
                    Err(invalid) => Input::Unstarted(Unstarted::Invalid(invalid)),
                };
                drop(checked.send(Heard::Input(input)).await);
            })
            .detach();
    }

    fn begin(&self, begin: Begin, inputs: &Sender<Heard>) {
        let (core, options) = (self.core, self.options.clone());
        match begin {
            Begin::Listening => self
                .executor
                .spawn(async move {
                    drop(
                        core.request(calibre_files_core::Listen { options })
                            .await
                            .inspect_err(|error| {
                                tracing::info!(?error, "nothing listens for the list of books");
                            }),
                    );
                })
                .detach(),
            Begin::Sending(books) => self.refusable(
                core.request(calibre_files_core::StartSend { books, options }),
                |error| Input::Unstarted(Unstarted::Refused(error)),
                inputs,
            ),
        }
    }

    fn refusable<T, E: 'executor>(
        &self,
        pending: impl Future<Output = Result<T, E>> + 'executor,
        refused: fn(E) -> Input,
        inputs: &Sender<Heard>,
    ) {
        let refusals = inputs.clone();
        self.executor
            .spawn(async move {
                if let Err(error) = pending.await {
                    drop(refusals.send(Heard::Input(refused(error))).await);
                }
            })
            .detach();
    }

    pub(super) fn forward(
        &self,
        stream: impl Stream<Item = Heard> + 'executor,
        inputs: &Sender<Heard>,
    ) {
        let inputs = inputs.clone();
        self.executor
            .spawn(async move {
                stream.for_each(|input| drop(inputs.try_send(input))).await;
            })
            .detach();
    }
}
