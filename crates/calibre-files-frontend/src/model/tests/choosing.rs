// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::AttemptFailure::{Handshake, ReaderLeft};
use calibre_files_core::HandshakeFailure::{PasswordMismatch, Protocol};
use calibre_files_core::StartFailure::{Bind, Entropy, Helper};
use calibre_files_core::{
    AttemptFailure, BookFile, Departure, DiscoveryStatus, EventKind, InputProblem, InvalidInputs,
    IoKind, ListFault, Mark, MarkBooks, ProblemKind, ReportReason, SendChosen, SendChosenError,
    SessionReport, StartFailure, StartSendError, Version,
};
use calibre_files_protocol::SessionError;
use rstest::rstest;

use super::{READER, SESSION, books, cancel, connected, ended, event, listening, text};
use crate::boundary::{
    Action, Answer, Begin, CoreRequest, Ending, Input, Output, Question, Timer, Unstarted,
};
use crate::model::Model;
use crate::notice::Notice;
use crate::pick::{Entry, Listing, PickAction, PickInput, Place};
use crate::view::{Confirming, Halted, Reader, ReadersList, Run};

pub(super) const HOBBIT: &str = "/books/Hobbit - Tolkien.epub";
pub(super) const DUNE: &str = "/books/Dune - Herbert.epub";
pub(super) const ENTER: Input = action(PickAction::Enter);
const QUIT: Input = action(PickAction::Quit);
pub(super) const STOP: Input = Input::Action(Action::Stop);
const TICK: Input = action(PickAction::Tick);
const DOWN: Input = action(PickAction::Forward(1));
const UP: Input = action(PickAction::Up);
const OPEN: Input = action(PickAction::Open);
const TAKEN: StartFailure = StartFailure::PortInUse { port: 9090 };
const STOPPING: Output = Output::Notice(Notice::Stopping);
pub(super) const NOTHING_CHOSEN: Output = Output::Ended(Ending::Stopped { books: 0 });

const fn action(action: PickAction) -> Input {
    Input::Pick(PickInput::Action(action))
}

pub(super) fn place() -> Place {
    Place::Folder("/books".into())
}

fn read(place: Place, paths: &[&str]) -> Input {
    Input::Pick(PickInput::Read {
        place,
        result: Ok(Listing {
            entries: paths
                .iter()
                .map(|&path| Entry::Book {
                    file: BookFile(path.into()),
                    bytes: 1,
                    modified: None,
                })
                .chain([Entry::Folder("/books/Novels".into())])
                .collect(),
            left_out: 0,
            days: None,
        }),
    })
}

pub(super) fn stepped(model: Model, inputs: impl IntoIterator<Item = Input>) -> Model {
    inputs
        .into_iter()
        .fold(model, |model, input| model.step(input).0)
}

pub(super) fn after(inputs: impl IntoIterator<Item = Input>) -> Model {
    stepped(
        Model::choosing(place()).0,
        [event(listening(DiscoveryStatus::Off)), opened()]
            .into_iter()
            .chain(inputs),
    )
}

pub(super) fn opened() -> Input {
    read(place(), &[HOBBIT, DUNE])
}

pub(super) fn caused(model: &Model, input: Input) -> Vec<Output> {
    model
        .clone()
        .step(input)
        .1
        .into_iter()
        .filter(|output| !matches!(output, Output::Observed(_)))
        .collect()
}

pub(super) fn asked() -> Input {
    event(EventKind::ConfirmationRequested { remaining: None })
}

pub(super) fn answer(answer: Answer) -> Input {
    Input::Action(Action::Answer(answer))
}

fn gone(why: Departure) -> Input {
    event(EventKind::ReaderGone { from: READER, why })
}

pub(super) fn left() -> Input {
    gone(Departure::Left(SessionError::PeerClosed { awaiting: None }))
}

fn list_read() -> [Input; 2] {
    [event(connected()), event(EventKind::ListRead)]
}

pub(super) fn marked(paths: &[&str]) -> Input {
    event(EventKind::BooksMarked {
        marks: paths
            .iter()
            .map(|&path| Mark {
                file: BookFile(path.into()),
                version: Version::Same,
            })
            .collect(),
    })
}

pub(super) fn marks(model: &Model) -> Vec<&str> {
    let choosing = model.view().choosing.as_ref().unwrap();
    choosing.marks.iter().map(|mark| &*mark.file.0).collect()
}

pub(super) fn marking(paths: &[&str]) -> Output {
    Output::Request(CoreRequest::Mark(MarkBooks {
        session: SESSION,
        books: paths.iter().map(|&path| BookFile(path.into())).collect(),
    }))
}

fn without_books(reason: ReportReason) -> Input {
    ended(&SessionReport {
        session: SESSION,
        reason,
        device: None,
        books: Box::new([]),
        attempts: 10,
    })
}

pub(super) fn let_go() -> Input {
    without_books(ReportReason::Cancelled)
}

pub(super) fn chosen() -> [Input; 5] {
    [DOWN, TICK, DOWN, TICK, ENTER]
}

fn in_order() -> Box<[BookFile]> {
    Box::new([BookFile(DUNE.into()), BookFile(HOBBIT.into())])
}

fn sending() -> Vec<Output> {
    vec![Output::Begin(Begin::Sending(in_order()))]
}

#[test]
fn choosing_reads_the_folder_and_listens() {
    assert_eq!(
        Model::choosing(place()).1,
        [Output::Read(place()), Output::Begin(Begin::Listening)]
    );
}

#[test]
fn the_books_in_the_list_are_marked_once_the_readers_list_is_read() {
    let model = after([event(connected())]);
    assert_eq!(
        caused(&model, event(EventKind::ListRead)),
        [marking(&[DUNE, HOBBIT])]
    );
    let read_first = after(list_read()).step(marked(&[DUNE])).0;
    assert_eq!(marks(&read_first), [DUNE]);
    let (reading, outputs) = read_first.step(UP);
    assert_eq!(outputs, [Output::Read(Place::Folder("/".into()))]);
    assert_eq!(marks(&reading), [DUNE]);
    let next = read(Place::Folder("/".into()), &["/Emma.epub"]);
    assert_eq!(caused(&reading, next.clone()), [marking(&["/Emma.epub"])]);
    let elsewhere = reading.step(next).0;
    assert_eq!(marks(&elsewhere), [""; 0]);
    assert_eq!(
        marks(&elsewhere.step(marked(&[DUNE, "/Emma.epub"])).0),
        ["/Emma.epub"]
    );
}

#[test]
fn a_folder_that_is_read_without_a_readers_list_marks_nothing() {
    let model = after([event(connected()), UP]);
    assert_eq!(
        caused(&model, read(Place::Folder("/".into()), &["/Emma.epub"])),
        []
    );
}

#[test]
fn a_reader_that_is_gone_is_forgotten_and_the_next_is_asked_about() {
    let question = Question::Send {
        books: None,
        device: text("Kobo Libra"),
        from: READER,
    };
    let accepted = after([
        event(connected()),
        asked(),
        answer(Answer::Yes),
        event(EventKind::ListRead),
        marked(&[DUNE]),
        DOWN,
        TICK,
    ]);
    let model = accepted.step(left()).0;
    assert!(matches!(model.view().reader, Reader::Gone { .. }));
    assert_eq!(model.view().confirmation, Confirming::NotAsked);
    let choosing = model.view().choosing.as_ref().unwrap();
    assert_eq!(choosing.list, ReadersList::NotRead);
    assert!(choosing.marks.is_empty());
    assert_eq!(*choosing.picking.ticked, [BookFile(DUNE.into())]);
    let back = model.step(event(connected())).0;
    assert_eq!(caused(&back, asked()), [Output::Ask(question)]);
}

#[test]
fn a_reader_that_leaves_takes_its_question_away() {
    let model = after([event(connected()), asked()]);
    assert!(model.view().asking().is_some());
    let model = model.step(left()).0;
    assert_eq!(model.view().asking(), None);
    assert_eq!(caused(&model, answer(Answer::Yes)), []);
}

#[test]
fn under_a_question_the_list_only_quits() {
    let model = after([event(connected()), asked()]);
    for input in [ENTER, TICK, DOWN, UP, OPEN] {
        assert_eq!(model.clone().step(input), (model.clone(), Vec::new()));
    }
    assert_eq!(caused(&model, QUIT), [cancel(CoreRequest::Cancel)]);
    assert_eq!(model.step(QUIT).0.view().asking(), None);
}

#[test]
fn the_chosen_books_are_checked_and_then_go_over_the_session_that_is_there() {
    let model = after(chosen().into_iter().take(4));
    assert_eq!(
        caused(&model, ENTER),
        [
            Output::Check(in_order()),
            Output::Start(Timer::FirewallHint)
        ]
    );
    let checking = model.step(ENTER).0;
    assert_eq!(checking.view().choosing, None);
    assert_eq!(checking.view().books.len(), 2);
    assert_eq!(
        caused(&checking, Input::Checked),
        [Output::Request(CoreRequest::Send(SendChosen {
            session: SESSION,
            books: in_order(),
        }))]
    );
}

#[test]
fn books_checked_before_the_session_is_heard_of_go_over_it_once_it_is() {
    let ready = stepped(Model::choosing(place()).0.step(opened()).0, chosen()).step(Input::Checked);
    assert_eq!(ready.1, []);
    let created = event(EventKind::SessionCreated { books: 0 });
    assert!(matches!(
        *caused(&ready.0, created.clone()),
        [Output::Request(CoreRequest::Send(_))]
    ));
    let stopped = ready.0.step(STOP).0;
    assert_eq!(caused(&stopped, created), [cancel(CoreRequest::Cancel)]);
}

#[rstest]
#[case::not_started(not_started(TAKEN), Halted::NotStarted(TAKEN))]
#[case::gave_up(ReportReason::AttemptsExhausted, Halted::GaveUp { attempts: 10 })]
#[case::listener(
    ReportReason::Listener(IoKind::Other),
    Halted::ListenerFailed(IoKind::Other)
)]
fn a_list_whose_session_ended_starts_another(#[case] reason: ReportReason, #[case] why: Halted) {
    let model = after([failed(ReaderLeft), without_books(reason)]);
    assert!(matches!(model.view().reader, Reader::Failed { .. }));
    assert_eq!(model.view().choosing.as_ref().unwrap().halted, Some(why));
    assert_eq!(model.view().run, Run::Underway);
    assert_eq!(caused(&stepped(model, chosen()), Input::Checked), sending());
}

#[rstest]
#[case::while_they_are_checked(false)]
#[case::on_their_way_to_it(true)]
fn books_chosen_for_a_session_that_just_ended_start_another(#[case] checked: bool) {
    let over = without_books(ReportReason::AttemptsExhausted);
    let checking = after(chosen());
    let outputs = if checked {
        let sent = checking.step(Input::Checked).0;
        let refused = Input::Unstarted(Unstarted::NotTaken(SendChosenError::UnknownSession));
        assert_eq!(caused(&sent, refused), []);
        caused(&sent, over)
    } else {
        assert_eq!(caused(&checking, over.clone()), []);
        caused(&checking.step(over).0, Input::Checked)
    };
    assert_eq!(outputs, sending());
}

#[test]
fn quitting_without_a_reader_ends_at_once() {
    let model = after([]);
    for input in [QUIT, STOP] {
        assert_eq!(
            caused(&model, input),
            [cancel(CoreRequest::Cancel), NOTHING_CHOSEN]
        );
    }
}

#[test]
fn quitting_lets_a_reader_go_first_and_again_ends_at_once() {
    let quitting = after(list_read()).step(QUIT);
    assert_eq!(quitting.1, [cancel(CoreRequest::Cancel)]);
    let quitting = quitting.0;
    assert_eq!(quitting.view().run, Run::Stopped);
    assert_eq!(quitting.clone().step(ENTER).1, []);
    assert_eq!(caused(&quitting, asked()), []);
    assert_eq!(caused(&quitting, let_go()), [NOTHING_CHOSEN]);
    assert_eq!(
        caused(&quitting, QUIT),
        [cancel(CoreRequest::Abort), NOTHING_CHOSEN]
    );
}

#[test]
fn a_stop_after_enter_lets_the_reader_go_and_says_what_was_not_sent() {
    let stopping = after(list_read().into_iter().chain(chosen())).step(STOP);
    assert_eq!(stopping.1, [STOPPING, cancel(CoreRequest::Cancel)]);
    assert_eq!(caused(&stopping.0, Input::Checked), []);
    let too_late = Input::Unstarted(Unstarted::Invalid(invalid()));
    assert_eq!(caused(&stopping.0, too_late), []);
    assert_eq!(
        caused(&stopping.0, let_go()).last(),
        Some(&Output::Ended(Ending::Stopped { books: 2 }))
    );
}

fn invalid() -> InvalidInputs {
    InvalidInputs {
        problems: Box::new([InputProblem {
            book: BookFile(DUNE.into()),
            kind: ProblemKind::NotFound,
        }]),
    }
}

#[rstest]
#[case::gone_from_the_folder(
    Unstarted::Invalid(invalid()),
    Notice::Problem(InputProblem { book: BookFile(DUNE.into()), kind: ProblemKind::NotFound }),
    Ending::Invalid(invalid())
)]
#[case::too_many(
    Unstarted::NotTaken(SendChosenError::TooManyBooks { most: 1 }),
    Notice::NotStarted(StartSendError::TooManyBooks { most: 1 }),
    Ending::Refused(StartSendError::TooManyBooks { most: 1 })
)]
fn books_that_cant_be_sent_leave_the_reader_there(
    #[case] why: Unstarted,
    #[case] notice: Notice,
    #[case] ending: Ending,
) {
    let (result, outputs) =
        after(list_read().into_iter().chain(chosen())).step(Input::Unstarted(why));
    assert_eq!(outputs, [Output::Notice(notice), Output::SendOver(ending)]);
    assert!(matches!(result.view().reader, Reader::Connected { .. }));
    assert_eq!(caused(&result, Input::Action(Action::Back)), []);
}

const fn not_started(failure: StartFailure) -> ReportReason {
    ReportReason::NotStarted(failure)
}

fn line(inputs: impl IntoIterator<Item = Input>) -> String {
    after(inputs).view().reader_line().unwrap()
}

fn failed(reason: AttemptFailure) -> Input {
    event(EventKind::AttemptEnded {
        from: READER,
        reason,
    })
}

#[rstest]
#[case::nobody(vec![], "No reader yet: 192.0.2.10 port 9090")]
#[case::reading(vec![event(connected())], "Kobo Libra: reading its list…")]
#[case::asking(vec![event(connected()), asked()], "Kobo Libra is connected.")]
#[case::connected(list_read().to_vec(), "Kobo Libra is connected.")]
#[case::declined(vec![event(connected()), asked(), answer(Answer::No)], "Kobo Libra: disconnecting…")]
#[case::disconnecting(
    vec![event(connected()), QUIT],
    "Kobo Libra: disconnecting… q again quits at once."
)]
fn the_line_about_the_reader(#[case] inputs: Vec<Input>, #[case] says: &str) {
    assert_eq!(line(inputs), says);
}

#[rstest]
#[case::left(vec![event(connected()), left()], "The reader left")]
#[case::left_early(vec![failed(ReaderLeft)], "The reader left")]
#[case::turned_away(vec![event(connected()), gone(Departure::TurnedAway)], "Turned away")]
#[case::wrong_password(vec![failed(Handshake(PasswordMismatch))], "Wrong password from 192.0.2.42")]
#[case::couldnt_connect(
    vec![failed(Handshake(Protocol(SessionError::StreamFailed)))],
    "192.0.2.42 couldn't connect"
)]
fn without_a_reader_the_line_says_why_and_where(#[case] inputs: Vec<Input>, #[case] why: &str) {
    assert_eq!(
        line(inputs),
        format!("{why}: waiting at 192.0.2.10 port 9090.")
    );
}

#[rstest]
#[case(not_started(TAKEN), "port 9090 is in use")]
#[case(not_started(Bind { port: 80, kind: IoKind::Other }), "can't listen on 80 (Other)")]
#[case(not_started(Entropy), "the OS has no randomness")]
#[case(not_started(Helper { kind: IoKind::Other }), "no thread can be started (Other)")]
#[case(ReportReason::AttemptsExhausted, "10 attempts failed")]
#[case(ReportReason::Listener(IoKind::Other), "listening failed (Other)")]
fn why_there_are_no_marks_and_how_to_go_on(#[case] reason: ReportReason, #[case] why: &str) {
    let halted = without_books(reason);
    assert_eq!(line([halted.clone()]), format!("No marks: {why}."));
    assert_eq!(
        line([halted, DOWN]),
        format!("No marks: {why}. Enter tries again.")
    );
}

#[rstest]
#[case(ListFault::TooLong, "too long")]
#[case(ListFault::Broken, "broken")]
#[case(ListFault::Late, "late")]
fn an_unread_list_is_why_there_are_no_marks(#[case] fault: ListFault, #[case] why: &str) {
    assert_eq!(
        line([event(connected()), event(EventKind::ListUnread { fault })]),
        format!("No marks: the reader's list is {why}.")
    );
}

#[test]
fn the_line_has_no_address_that_isnt_known() {
    let line = |model: Model| model.view().reader_line();
    let choosing = Model::choosing(place()).0;
    assert_eq!(line(choosing.clone()).as_deref(), Some("No reader yet."));
    let nowhere = event(EventKind::Listening {
        port: 9090,
        addresses: Box::new([]),
        discovery: DiscoveryStatus::Off,
    });
    assert_eq!(
        line(choosing.step(nowhere).0).as_deref(),
        Some("No reader yet: port 9090")
    );
    assert_eq!(line(Model::new(books())), None);
}
