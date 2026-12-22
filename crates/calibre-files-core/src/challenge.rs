// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_protocol::Challenge;

/// Never logged.
pub(crate) fn challenge() -> Option<Challenge> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).ok()?;
    Challenge::new(
        &bytes
            .iter()
            .fold(String::new(), |hex, byte| hex + &format!("{byte:02x}")),
    )
}

#[cfg(test)]
mod tests {
    use super::challenge;

    #[test]
    fn challenges_differ() {
        assert_ne!(challenge(), challenge());
        assert!(challenge().is_some());
    }
}
