// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! No IO happens here.

mod boundary;
mod handing;
mod line;
mod model;
mod notice;
mod pick;
mod view;

pub use boundary::{
    Action, Answer, Begin, CoreRequest, Ending, HandOver, Input, Output, Question, Timer, Unstarted,
};
pub use handing::{
    Answered, Click, MOST_HANDED, MOST_OFFER_BYTES, Offer, Untaken, Why, Written, can_be_handed,
};
pub use model::Model;
pub use notice::{EndReason, Notice, Numbered, file_name, percent, shown_path, size, tenths};
pub use pick::{
    Date, Days, Enter, Entry, KOREADER_EXTENSIONS, Listing, Modified, Month, Named, PickAction,
    PickInput, PickOutput, PickStatus, Picker, Picking, Place, day, folder_name, in_name_order,
    koreader_takes,
};
pub use view::{
    Book, BookState, Choosing, Confirming, Delivered, Halted, Listening, OnReader, Reader,
    ReadersList, Run, View,
};

/// `setup` once, `present` before the first step and after each one, `teardown` at the end.
pub trait Frontend {
    type Error;

    /// # Errors
    ///
    /// When the frontend can't start; nothing listens yet.
    fn setup(&mut self) -> Result<(), Self::Error>;

    /// # Errors
    ///
    /// When the frontend can no longer show the session.
    fn present(&mut self, outputs: &[Output], view: &View) -> Result<(), Self::Error>;

    /// # Errors
    ///
    /// When the frontend can't put back what `setup` changed.
    fn teardown(&mut self) -> Result<(), Self::Error>;
}
