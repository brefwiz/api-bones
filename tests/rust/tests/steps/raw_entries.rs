// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! What a step needs to make its call through the SDK core's raw entries: the
//! encoded `bones.sdk.v1.CallEnvelope`, and the switch between the lanes.

use std::sync::atomic::Ordering;

/// Whether this pass of a feature goes through the raw entries.
pub(super) fn through_raw() -> bool {
    crate::world::THROUGH_RAW_ENTRIES.load(Ordering::SeqCst)
}

/// An encoded `CallEnvelope` of the side-effect-free `service/method`.
pub(super) fn read_envelope(service: &str, method: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for (tag, name) in [(0x0a, service), (0x12, method)] {
        out.push(tag);
        out.push(u8::try_from(name.len()).expect("a short name"));
        out.extend(name.bytes());
    }
    // `IDEMPOTENCY_NO_SIDE_EFFECTS`.
    out.extend([0x18, 1]);
    out
}
