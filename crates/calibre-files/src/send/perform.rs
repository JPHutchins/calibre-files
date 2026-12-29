// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::time::Duration;

use async_channel::Sender;
use async_executor::LocalExecutor;
use calibre_files_core::{
    BookFile, Core, Event, Hooks, Observer, SendOptions, StartSend, ValidateInputs, Validated,
};
use calibre_files_frontend::{Action, CoreRequest, Input, Output, Timer, Unstarted};
use futures_lite::{Stream, StreamExt, stream};

use super::confirm::Asker;
use super::run::Heard;

pub(super) struct Session<'a, 'executor, H, A> {
    pub(super) executor: &'a LocalExecutor<'executor>,
    pub(super) core: &'executor Core<H>,
    pub(super) asker: &'executor A,
    pub(super) hint_after: Duration,
}

impl<'executor, H: Hooks, A: Asker> Session<'_, 'executor, H, A> {
    /// Beside the stops, which can't wait for a file that never opens.
    pub(super) fn check(&self, books: Box<[BookFile]>, inputs: &Sender<Heard>) {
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

    /// A refusal to start arrives as an input too.
    pub(super) fn start(
        &self,
        books: Box<[BookFile]>,
        options: SendOptions,
        observer: &'executor Observer<Event>,
        inputs: &Sender<Heard>,
    ) {
        self.forward(
            stream::unfold(observer, |observer| async move {
                observer
                    .next()
                    .await
                    .map(|event| (Heard::Input(Input::Event(event)), observer))
            }),
            inputs,
        );
        let core = self.core;
        let refusals = inputs.clone();
        self.executor
            .spawn(async move {
                if let Err(error) = core.request(StartSend { books, options }).await {
                    drop(
                        refusals
                            .send(Heard::Input(Input::Unstarted(Unstarted::Refused(error))))
                            .await,
                    );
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

    pub(super) fn perform(&self, output: &Output, inputs: &Sender<Heard>) {
        match output {
            Output::Request(CoreRequest::Confirm(confirm)) => drop(self.core.request(*confirm)),
            Output::Request(CoreRequest::Replace(answer)) => drop(self.core.request(*answer)),
            Output::Request(CoreRequest::Cancel(cancel) | CoreRequest::Abort(cancel)) => {
                drop(self.core.request(*cancel));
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
            Output::Observed(_) | Output::Notice(_) | Output::Ended(_) => {}
        }
    }
}
