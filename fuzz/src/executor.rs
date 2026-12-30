// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::net::Ipv4Addr;

use calibre_files_core::{
    AddBooks, AnswerReplacement, Cancel, ConfirmDevice, ExtendTimeout, Ipv4Net, Listen, MarkBooks,
    Prefix, SendChosen, Source, SourcePolicy, StartSend, ValidateInputs, classify,
};

/// # Panics
///
/// Unless `local` admits exactly the local sources, listed networks only add to them, and nothing
/// else is admitted.
pub fn sources(input: &[u8]) {
    let Some((address, rest)) = input.split_first_chunk::<4>() else {
        return;
    };
    let address = Ipv4Addr::from(*address);
    let local = rest.first().is_some_and(|byte| byte & 1 == 1);
    let also: Box<[Ipv4Net]> = rest
        .get(1..)
        .unwrap_or_default()
        .as_chunks::<5>()
        .0
        .iter()
        .filter_map(|net| {
            let (octets, prefix) = net.split_first_chunk::<4>()?;
            Some(Ipv4Net {
                address: Ipv4Addr::from(*octets),
                prefix: Prefix::new(prefix.first()? % 33)?,
            })
        })
        .collect();
    let listed = also.iter().any(|net| net.contains(address));
    let policy = SourcePolicy { local, also };
    let local_only = SourcePolicy {
        local,
        also: Box::new([]),
    };
    assert_eq!(policy.allows(address), local_only.allows(address) || listed);
    assert_eq!(
        local_only.allows(address),
        local && classify(address) != Source::Other
    );
    assert!(
        !SourcePolicy {
            local: false,
            also: Box::new([])
        }
        .allows(address)
    );
}

/// # Panics
///
/// When a decoded request doesn't survive its own round trip.
pub fn requests(input: &[u8]) {
    drop(serde_json::from_slice::<StartSend>(input));
    drop(serde_json::from_slice::<ConfirmDevice>(input));
    drop(serde_json::from_slice::<AnswerReplacement>(input));
    drop(serde_json::from_slice::<Cancel>(input));
    drop(serde_json::from_slice::<ExtendTimeout>(input));
    drop(serde_json::from_slice::<Listen>(input));
    drop(serde_json::from_slice::<SendChosen>(input));
    drop(serde_json::from_slice::<AddBooks>(input));
    drop(serde_json::from_slice::<MarkBooks>(input));
    if let Ok(validate) = serde_json::from_slice::<ValidateInputs>(input) {
        let again: ValidateInputs = serde_json::from_slice(
            &serde_json::to_vec(&validate).expect("a decoded request encodes"),
        )
        .expect("an encoded request decodes");
        assert_eq!(again, validate);
    }
    if let Ok(policy) = serde_json::from_slice::<SourcePolicy>(input) {
        let again: SourcePolicy =
            serde_json::from_slice(&serde_json::to_vec(&policy).expect("a decoded policy encodes"))
                .expect("an encoded policy decodes");
        assert_eq!(again, policy);
    }
}
