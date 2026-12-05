#![cfg(not(feature = "testkit"))]
use org_sync::versions::{codec_supported, protocol_profile};
use org_sync_proto::Codec;

#[test]
fn production_has_only_level_one_and_its_exact_codec_versions() {
    assert!(protocol_profile(1).is_some());
    assert!(protocol_profile(2).is_none());
    for id in ["org.native.changes", "org.native.snapshot"] {
        assert!(codec_supported(1, &Codec::new(id, 1).unwrap()), "{id}");
        assert!(!codec_supported(1, &Codec::new(id, 2).unwrap()), "{id}");
        assert!(!codec_supported(2, &Codec::new(id, 1).unwrap()), "{id}");
    }
    assert!(!codec_supported(1, &Codec::new("conformance", 1).unwrap()));
}
