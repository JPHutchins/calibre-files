// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

/// Where a peer's address puts it, as far as the source filter cares.
///
/// ```
/// use core::net::Ipv4Addr;
/// use calibre_files_core::{Source, classify};
///
/// assert_eq!(classify(Ipv4Addr::new(192, 168, 1, 20)), Source::Private);
/// assert_eq!(classify(Ipv4Addr::new(169, 254, 3, 4)), Source::LinkLocal);
/// assert_eq!(classify(Ipv4Addr::LOCALHOST), Source::Loopback);
/// assert_eq!(classify(Ipv4Addr::new(8, 8, 8, 8)), Source::Other);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum Source {
    Loopback,
    /// RFC 1918.
    Private,
    LinkLocal,
    Other,
}

#[must_use]
pub fn classify(address: Ipv4Addr) -> Source {
    match address {
        _ if address.is_loopback() => Source::Loopback,
        _ if address.is_private() => Source::Private,
        _ if address.is_link_local() => Source::LinkLocal,
        _ => Source::Other,
    }
}

/// Which peers may be answered and accepted: by default every local source, plus any listed
/// network. Turning `local` off only ever restricts.
///
/// ```
/// use core::net::Ipv4Addr;
/// use calibre_files_core::SourcePolicy;
///
/// assert!(SourcePolicy::default().allows(Ipv4Addr::new(10, 0, 0, 7)));
/// assert!(!SourcePolicy::default().allows(Ipv4Addr::new(100, 64, 0, 1)));
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcePolicy {
    pub local: bool,
    pub also: Box<[Ipv4Net]>,
}

/// An IPv4 network: the addresses that share `address`'s first `prefix` bits.
///
/// ```
/// use core::net::Ipv4Addr;
/// use calibre_files_core::{Ipv4Net, Prefix};
///
/// let net = Ipv4Net { address: Ipv4Addr::new(203, 0, 113, 0), prefix: Prefix::new(24).unwrap() };
/// assert!(net.contains(Ipv4Addr::new(203, 0, 113, 255)));
/// assert!(!net.contains(Ipv4Addr::new(203, 0, 114, 0)));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ipv4Net {
    pub address: Ipv4Addr,
    pub prefix: Prefix,
}

/// A prefix length, 0 to 32.
///
/// ```
/// use calibre_files_core::Prefix;
///
/// assert!(Prefix::new(32).is_some());
/// assert!(Prefix::new(33).is_none());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct Prefix(u8);

impl Default for SourcePolicy {
    fn default() -> Self {
        Self {
            local: true,
            also: Box::new([]),
        }
    }
}

impl SourcePolicy {
    #[must_use]
    pub fn allows(&self, address: Ipv4Addr) -> bool {
        (self.local && classify(address) != Source::Other)
            || self.also.iter().any(|net| net.contains(address))
    }
}

impl Ipv4Net {
    #[must_use]
    pub fn contains(&self, address: Ipv4Addr) -> bool {
        let mask = u32::MAX
            .checked_shl(u32::from(Prefix::MAX.saturating_sub(self.prefix.0)))
            .unwrap_or(0);
        u32::from(address) & mask == u32::from(self.address) & mask
    }
}

impl Prefix {
    const MAX: u8 = 32;

    #[must_use]
    pub fn new(bits: u8) -> Option<Self> {
        (bits <= Self::MAX).then_some(Self(bits))
    }
}

impl TryFrom<u8> for Prefix {
    type Error = PrefixTooLong;

    fn try_from(bits: u8) -> Result<Self, Self::Error> {
        Self::new(bits).ok_or(PrefixTooLong(bits))
    }
}

impl From<Prefix> for u8 {
    fn from(prefix: Prefix) -> Self {
        prefix.0
    }
}

/// A prefix length past 32.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrefixTooLong(pub u8);

impl core::fmt::Display for PrefixTooLong {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(formatter, "prefix length {bits} is past 32", bits = self.0)
    }
}

#[cfg(test)]
mod tests {
    use core::net::Ipv4Addr;

    use rstest::rstest;

    use super::{Ipv4Net, Prefix, Source, SourcePolicy, classify};

    #[rstest]
    #[case([0, 0, 0, 0], Source::Other)]
    #[case([9, 255, 255, 255], Source::Other)]
    #[case([10, 0, 0, 0], Source::Private)]
    #[case([10, 255, 255, 255], Source::Private)]
    #[case([11, 0, 0, 0], Source::Other)]
    #[case([100, 64, 0, 1], Source::Other)]
    #[case([126, 255, 255, 255], Source::Other)]
    #[case([127, 0, 0, 0], Source::Loopback)]
    #[case([127, 0, 0, 1], Source::Loopback)]
    #[case([127, 255, 255, 255], Source::Loopback)]
    #[case([128, 0, 0, 0], Source::Other)]
    #[case([169, 253, 255, 255], Source::Other)]
    #[case([169, 254, 0, 0], Source::LinkLocal)]
    #[case([169, 254, 255, 255], Source::LinkLocal)]
    #[case([169, 255, 0, 0], Source::Other)]
    #[case([172, 15, 255, 255], Source::Other)]
    #[case([172, 16, 0, 0], Source::Private)]
    #[case([172, 31, 255, 255], Source::Private)]
    #[case([172, 32, 0, 0], Source::Other)]
    #[case([192, 167, 255, 255], Source::Other)]
    #[case([192, 168, 0, 0], Source::Private)]
    #[case([192, 168, 255, 255], Source::Private)]
    #[case([192, 169, 0, 0], Source::Other)]
    #[case([224, 0, 0, 1], Source::Other)]
    #[case([255, 255, 255, 255], Source::Other)]
    fn every_range_is_classified_to_its_edges(#[case] octets: [u8; 4], #[case] source: Source) {
        assert_eq!(classify(Ipv4Addr::from(octets)), source);
    }

    fn net(octets: [u8; 4], bits: u8) -> Ipv4Net {
        Ipv4Net {
            address: Ipv4Addr::from(octets),
            prefix: Prefix(bits),
        }
    }

    #[rstest]
    #[case::local_by_default(SourcePolicy::default(), [192, 168, 1, 2], true)]
    #[case::loopback_by_default(SourcePolicy::default(), [127, 0, 0, 1], true)]
    #[case::link_local_by_default(SourcePolicy::default(), [169, 254, 1, 1], true)]
    #[case::public_never_by_default(SourcePolicy::default(), [8, 8, 8, 8], false)]
    #[case::local_off_drops_loopback(SourcePolicy { local: false, also: Box::new([]) }, [127, 0, 0, 1], false)]
    #[case::local_off_drops_private(SourcePolicy { local: false, also: Box::new([]) }, [10, 1, 1, 1], false)]
    #[case::listed_network_allowed(SourcePolicy { local: false, also: Box::new([net([203, 0, 113, 0], 24)]) }, [203, 0, 113, 9], true)]
    #[case::outside_the_listed_network(SourcePolicy { local: false, also: Box::new([net([203, 0, 113, 0], 24)]) }, [203, 0, 112, 9], false)]
    #[case::listed_host(SourcePolicy { local: false, also: Box::new([net([198, 51, 100, 7], 32)]) }, [198, 51, 100, 7], true)]
    #[case::listed_host_only(SourcePolicy { local: false, also: Box::new([net([198, 51, 100, 7], 32)]) }, [198, 51, 100, 8], false)]
    #[case::prefix_zero_is_everything(SourcePolicy { local: false, also: Box::new([net([1, 2, 3, 4], 0)]) }, [8, 8, 8, 8], true)]
    fn the_policy_admits_only_its_sources(
        #[case] policy: SourcePolicy,
        #[case] octets: [u8; 4],
        #[case] allowed: bool,
    ) {
        assert_eq!(policy.allows(Ipv4Addr::from(octets)), allowed);
    }

    #[rstest]
    #[case(r#"{"local":true,"also":[{"address":"10.0.0.0","prefix":8}]}"#, true)]
    #[case(r#"{"local":true,"also":[{"address":"10.0.0.0","prefix":33}]}"#, false)]
    #[case(r#"{"local":true,"also":[],"extra":1}"#, false)]
    #[case(r#"{"local":true}"#, false)]
    fn the_policy_decodes_strictly(#[case] json: &str, #[case] decodes: bool) {
        assert_eq!(serde_json::from_str::<SourcePolicy>(json).is_ok(), decodes);
    }
}
