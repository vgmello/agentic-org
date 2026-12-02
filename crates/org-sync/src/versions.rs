//! Organization levels are ordinal gates. Each published level fixes the exact codec versions
//! it accepts; any other version is refused.
use org_sync_proto::Codec;

#[derive(Clone, Copy, Debug)]
struct CodecSupport {
    id: &'static str,
    version: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct ProtocolProfile {
    codecs: &'static [CodecSupport],
}
impl ProtocolProfile {
    fn accepts(&self, codec: &Codec) -> bool {
        self.codecs
            .iter()
            .any(|entry| entry.id == codec.id() && entry.version == codec.version())
    }
}
const LEVEL_ONE: ProtocolProfile = ProtocolProfile {
    codecs: &[
        CodecSupport {
            id: "org.native.changes",
            version: 1,
        },
        CodecSupport {
            id: "org.native.snapshot",
            version: 1,
        },
        #[cfg(any(test, feature = "testkit"))]
        CodecSupport {
            id: "conformance",
            version: 1,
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
    protocol_profile(level).is_some_and(|profile| profile.accepts(codec))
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
}
