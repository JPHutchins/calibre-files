// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_protocol::{Lpath, LpathError};

use crate::NamingTrace;

/// Repairs what `Lpath` refuses in calibre's path: a forbidden byte's character becomes `_`, and
/// a reserved device name gets `_` after its stem, in place of the stem's dot when that dot isn't
/// the extension's, so the path doesn't grow. Anything else is left for the caller.
pub(crate) fn harden(candidate: String) -> (Result<Lpath, LpathError>, Vec<NamingTrace>) {
    let repaired =
        (0..=candidate.len()).try_fold((candidate, Vec::new()), |(candidate, traces), _| {
            let (next, trace) = match Lpath::new(&candidate) {
                Ok(lpath) => return Err((Ok(lpath), traces)),
                Err(LpathError::ForbiddenByte { offset, byte }) => (
                    replace_char_at(&candidate, offset),
                    NamingTrace::Replaced { offset, byte },
                ),
                Err(LpathError::ReservedName { component }) => (
                    rename_reserved(&candidate, component),
                    NamingTrace::ReservedRenamed { component },
                ),
                Err(error) => return Err((Err(error), traces)),
            };
            Ok((next, traces.into_iter().chain([trace]).collect()))
        });
    match repaired {
        Err(outcome) => outcome,
        Ok((unfixed, traces)) => (Lpath::new(&unfixed), traces),
    }
}

fn replace_char_at(candidate: &str, offset: usize) -> String {
    candidate
        .char_indices()
        .map(|(index, character)| if index == offset { '_' } else { character })
        .collect()
}

fn rename_reserved(candidate: &str, component: usize) -> String {
    candidate
        .split('/')
        .enumerate()
        .map(
            |(index, name)| match (index == component, name.split_once('.')) {
                (true, Some((stem, rest))) if rest.contains('.') => format!("{stem}_{rest}"),
                (true, Some((stem, extension))) => {
                    format!("{stem}_.{extension}", stem = stem.trim_end())
                }
                (true, None) => format!("{name}_"),
                (false, _) => name.to_owned(),
            },
        )
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::harden;
    use crate::NamingTrace;

    fn hardened(
        candidate: &str,
    ) -> (
        Result<String, calibre_files_protocol::LpathError>,
        Vec<NamingTrace>,
    ) {
        let (lpath, traces) = harden(candidate.to_owned());
        (lpath.map(String::from), traces)
    }

    #[rstest]
    #[case("CON.epub", "CON_.epub")]
    #[case("com1.tar.epub", "com1_tar.epub")]
    #[case("nul .epub", "nul_.epub")]
    #[case("nul .tar.epub", "nul _tar.epub")]
    fn a_reserved_device_name_gets_an_underscore_after_its_stem(
        #[case] candidate: &str,
        #[case] renamed: &str,
    ) {
        assert_eq!(
            hardened(candidate),
            (
                Ok(renamed.to_owned()),
                vec![NamingTrace::ReservedRenamed { component: 0 }]
            )
        );
    }

    #[rstest]
    #[case("Del\u{7f}ete.epub", "Del_ete.epub", 3, 0x7f)]
    #[case("é.epub", "_.epub", 0, 0xc3)]
    #[case("a:b.epub", "a_b.epub", 1, b':')]
    fn a_forbidden_byte_becomes_an_underscore(
        #[case] candidate: &str,
        #[case] repaired: &str,
        #[case] offset: usize,
        #[case] byte: u8,
    ) {
        assert_eq!(
            hardened(candidate),
            (
                Ok(repaired.to_owned()),
                vec![NamingTrace::Replaced { offset, byte }]
            )
        );
    }

    #[test]
    fn a_valid_path_is_left_alone() {
        assert_eq!(
            hardened("Plain - Ann.epub"),
            (Ok("Plain - Ann.epub".to_owned()), vec![])
        );
    }

    #[test]
    fn renaming_a_reserved_name_never_grows_a_full_length_path() {
        let full = format!("Nul. {filler}.epub", filler = "x".repeat(173 - 10));
        assert_eq!(full.len(), 173);
        let (lpath, traces) = harden(full);
        assert_eq!(lpath.map(|lpath| lpath.as_str().len()), Ok(173));
        assert_eq!(traces, [NamingTrace::ReservedRenamed { component: 0 }]);
    }

    #[test]
    fn leaves_an_unrepairable_path_to_the_caller() {
        assert!(harden("../x.epub".to_owned()).0.is_err());
    }
}
