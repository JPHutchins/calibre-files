// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The session every frontend shares: a pure fold from what happened to what to show, ask and
//! request, and the trait each frontend implements to present it. No IO happens here.

mod boundary;
mod model;
mod notice;
mod view;

pub use boundary::{
    Action, Answer, CoreRequest, Ending, Input, Output, Question, Timer, Unstarted,
};
pub use model::Model;
pub use notice::{EndReason, Notice, Numbered, file_name, percent, size, tenths};
pub use view::{Book, BookState, Confirming, Delivered, Listening, Reader, View};

/// A way to show a session: `setup` once, `present` after every step, `teardown` at the end.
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
