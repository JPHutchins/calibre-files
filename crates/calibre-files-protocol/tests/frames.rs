// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! However the peer's bytes are split into reads, the frame decoder gives the same frames and errors.

use std::collections::BTreeSet;

use calibre_files_protocol::{Fed, Frame, FrameDecoder, FrameError};
use proptest::prelude::*;

fn decoded_whole(input: &[u8]) -> Vec<Result<Frame, FrameError>> {
    FrameDecoder::default().feed(input).frames.into_vec()
}

fn decoded_in_reads(input: &[u8], cuts: &[usize]) -> Vec<Result<Frame, FrameError>> {
    cuts.iter()
        .filter_map(|cut| cut.checked_rem(input.len().saturating_add(1)))
        .chain([0, input.len()])
        .collect::<BTreeSet<usize>>()
        .into_iter()
        .collect::<Vec<usize>>()
        .windows(2)
        .filter_map(|window| match window {
            &[start, end] => input.get(start..end),
            _ => None,
        })
        .fold(
            (FrameDecoder::default(), Vec::new()),
            |(decoder, frames), read| {
                let Fed {
                    decoder,
                    frames: more,
                } = decoder.feed(read);
                (decoder, frames.into_iter().chain(more).collect())
            },
        )
        .1
}

fn framed(bodies: &[Vec<u8>]) -> Vec<u8> {
    bodies
        .iter()
        .flat_map(|body| {
            let json: Vec<u8> = b"[".iter().chain(body).chain(b"]").copied().collect();
            json.len().to_string().into_bytes().into_iter().chain(json)
        })
        .collect()
}

proptest! {
    #[test]
    fn any_split_of_valid_frames_decodes_the_same(
        bodies in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..300), 0..6),
        cuts in prop::collection::vec(any::<usize>(), 0..12),
    ) {
        let input = framed(&bodies);
        let whole = decoded_whole(&input);
        prop_assert_eq!(whole.len(), bodies.len());
        prop_assert_eq!(decoded_in_reads(&input, &cuts), whole);
    }

    #[test]
    fn any_split_of_arbitrary_bytes_decodes_the_same(
        input in prop::collection::vec(any::<u8>(), 0..400),
        cuts in prop::collection::vec(any::<usize>(), 0..12),
    ) {
        prop_assert_eq!(decoded_in_reads(&input, &cuts), decoded_whole(&input));
    }

    #[test]
    fn byte_at_a_time_decodes_the_same(input in prop::collection::vec(any::<u8>(), 0..400)) {
        let every_byte: Vec<usize> = (0..input.len()).collect();
        prop_assert_eq!(decoded_in_reads(&input, &every_byte), decoded_whole(&input));
    }
}
