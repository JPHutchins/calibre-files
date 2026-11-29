// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The process's exit status: one code per way a run can end.

use std::process::ExitCode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// Every book delivered, or a command other than `send` succeeded.
    Success,
    Partial,
    /// A usage error, a bad setting, or nothing that could be sent.
    Usage,
    /// No reader connected in time, or every connection attempt failed.
    NoDevice,
    /// Declined at the confirmation, or cancelled.
    Stopped,
    Aborted,
    /// The network or the listener failed.
    Network,
}

impl Exit {
    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::Partial => 1,
            Self::Usage => 2,
            Self::NoDevice => 3,
            Self::Stopped => 4,
            Self::Aborted => 5,
            Self::Network => 6,
        }
    }
}

impl From<Exit> for ExitCode {
    fn from(exit: Exit) -> Self {
        Self::from(exit.code())
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::Exit;

    #[rstest]
    #[case(Exit::Success, 0)]
    #[case(Exit::Partial, 1)]
    #[case(Exit::Usage, 2)]
    #[case(Exit::NoDevice, 3)]
    #[case(Exit::Stopped, 4)]
    #[case(Exit::Aborted, 5)]
    #[case(Exit::Network, 6)]
    fn each_ending_has_its_own_code(#[case] exit: Exit, #[case] code: u8) {
        assert_eq!(exit.code(), code);
    }
}
