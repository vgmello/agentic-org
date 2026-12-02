//! Organization levels are ordinal gates. Each published level fixes the codec versions it
//! accepts. Time/membership come from adapters.
use org_sync_proto::Codec;

pub const ACTIVE_MS: u64 = 30 * 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    min: u32,
    max: u32,
}

impl Range {
    pub fn new(min: u32, max: u32) -> Option<Self> {
        (min > 0 && min <= max).then_some(Self { min, max })
    }
    pub const fn min(self) -> u32 {
        self.min
    }
    pub const fn max(self) -> u32 {
        self.max
    }
    fn supports(self, level: u32) -> bool {
        self.min <= level && level <= self.max
    }
}

#[derive(Clone, Copy, Debug)]
struct CodecSupport {
    id: &'static str,
    versions: Range,
}

#[derive(Clone, Copy, Debug)]
pub struct ProtocolProfile {
    codecs: &'static [CodecSupport],
}
impl ProtocolProfile {
    pub fn codec_range(&self, id: &str) -> Option<Range> {
        self.codecs
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.versions)
    }
}
const V1: Range = Range { min: 1, max: 1 };
const LEVEL_ONE: ProtocolProfile = ProtocolProfile {
    codecs: &[
        CodecSupport {
            id: "org.native.changes",
            versions: V1,
        },
        CodecSupport {
            id: "org.native.snapshot",
            versions: V1,
        },
        #[cfg(any(test, feature = "testkit"))]
        CodecSupport {
            id: "conformance",
            versions: V1,
        },
    ],
};

/// Only released levels are selectable by a production binary. Level two is an injected
/// test codec/policy fixture; it intentionally keeps every codec at version one.
pub fn protocol_profile(level: u32) -> Option<&'static ProtocolProfile> {
    match level {
        1 => Some(&LEVEL_ONE),
        #[cfg(any(test, feature = "testkit"))]
        2 => Some(&LEVEL_ONE),
        _ => None,
    }
}

pub fn codec_supported(level: u32, codec: &Codec) -> bool {
    protocol_profile(level)
        .and_then(|profile| profile.codec_range(codec.id()))
        .is_some_and(|range| range.supports(codec.version()))
}

#[derive(Clone, Copy, Debug)]
pub struct OfficeSupport {
    pub range: Range,
    pub last_seen_ms: u64,
}

/// The adapter must supply the complete current registry, including HQ. A future timestamp
/// remains active; a backward clock cannot accidentally drop a blocking office.
pub fn may_raise(
    current: u32,
    target: u32,
    hq: Range,
    now_ms: u64,
    offices: &[OfficeSupport],
) -> bool {
    protocol_profile(current).is_some()
        && protocol_profile(target).is_some()
        && target > current
        && hq.supports(target)
        && !offices.is_empty()
        && offices.iter().all(|office| {
            now_ms.saturating_sub(office.last_seen_ms) > ACTIVE_MS || office.range.supports(target)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixture_level_does_not_turn_ordinal_two_into_codec_version_two() {
        assert!(codec_supported(2, &Codec::new("conformance", 1).unwrap()));
        assert!(!codec_supported(2, &Codec::new("conformance", 2).unwrap()));
        assert!(!codec_supported(1, &Codec::new("foreign", 1).unwrap()));
        assert!(!codec_supported(
            99,
            &Codec::new("org.native.changes", 1).unwrap()
        ));
    }

    #[test]
    fn invalid_ranges_are_refused() {
        assert!(Range::new(0, 1).is_none());
        assert!(Range::new(2, 1).is_none());
    }
    #[test]
    fn all_active_offices_gate_a_raise_and_an_old_returning_office_must_update() {
        let now = ACTIVE_MS + 100;
        let new = OfficeSupport {
            range: Range::new(1, 2).unwrap(),
            last_seen_ms: now,
        };
        let mut old = OfficeSupport {
            range: Range::new(1, 1).unwrap(),
            last_seen_ms: 100,
        };
        assert!(!may_raise(1, 2, new.range, now, &[new, old]));
        old.last_seen_ms = 99;
        assert!(may_raise(1, 2, new.range, now, &[new, old]));
        old.last_seen_ms = now + 1;
        assert!(!may_raise(1, 2, new.range, now, &[new, old]));
        assert!(!may_raise(1, 1, new.range, now, &[new]));
        assert!(!may_raise(1, 2, new.range, now, &[]));
        assert!(!may_raise(0, 2, new.range, now, &[new]));
        assert!(!may_raise(1, 2, old.range, now, &[new]));
    }
}
