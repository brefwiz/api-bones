// SPDX-License-Identifier: MIT
//! The per-call context a host passes with a call.

use std::fmt;

use api_bones::baggage;
use api_bones_sdk::CallCtx;

/// What a host says about one call: the trace fields it continues, the baggage
/// it carries and, for a list, the pages it reads ahead.
///
/// The record belongs to the call, never to the client: two calls of one
/// client carry their own trace fields. Every async export, list, batch and
/// stream accepts one; `FfiCallCtx::default()` is a call that starts a new
/// trace, carries no baggage and leaves the prefetch to the Layer 2 method.
/// `Debug` names the baggage keys a call would send and shows no value.
#[derive(Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiCallCtx {
    /// The caller's W3C `traceparent`; none starts a new trace.
    #[uniffi(default = None)]
    pub traceparent: Option<String>,
    /// The caller's W3C `tracestate`.
    #[uniffi(default = None)]
    pub tracestate: Option<String>,
    /// The caller's W3C `baggage` text; parsed and bounded by the core.
    #[uniffi(default = None)]
    pub baggage: Option<String>,
    /// The pages a list fetches ahead of its consumer: 0 reads none, any
    /// larger value reads one ahead; none leaves the Layer 2 method's choice.
    /// Read by a list only.
    #[uniffi(default = None)]
    pub prefetch: Option<u8>,
}

/// The key names of the `baggage` members a call carrying this text sends, in
/// header order: a member the core drops, for its grammar or for either limit,
/// is not named. Host printers of a trace show these and nothing else.
#[uniffi::export]
#[must_use]
pub fn ffi_baggage_keys(baggage: Option<String>) -> Vec<String> {
    let bounded = baggage.and_then(|text| baggage::bound_text(&text));
    bounded
        .as_deref()
        .into_iter()
        .flat_map(baggage::keys)
        .map(str::to_owned)
        .collect()
}

impl fmt::Debug for FfiCallCtx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keys = ffi_baggage_keys(self.baggage.clone());
        f.debug_struct("FfiCallCtx")
            .field("traceparent", &self.traceparent)
            .field("tracestate", &self.tracestate)
            .field("baggage", &keys)
            .field("prefetch", &self.prefetch)
            .finish()
    }
}

impl FfiCallCtx {
    /// The core's context for a call; the prefetch only matters to a `list`.
    #[must_use]
    pub fn call_ctx(self, list: bool) -> CallCtx {
        CallCtx {
            traceparent: self.traceparent,
            tracestate: self.tracestate,
            baggage: self.baggage,
            prefetch: if list { self.prefetch } else { None },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chosen() -> FfiCallCtx {
        FfiCallCtx {
            traceparent: Some("00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".to_owned()),
            tracestate: Some("k=v".to_owned()),
            baggage: Some("user=alice;ttl=secret,bad key=2,tier=gold".to_owned()),
            prefetch: Some(0),
        }
    }

    #[test]
    fn the_default_starts_a_new_trace_and_leaves_the_reads_alone() {
        assert_eq!(FfiCallCtx::default().call_ctx(true), CallCtx::default());
        assert_eq!(FfiCallCtx::default().call_ctx(false), CallCtx::default());
    }

    #[test]
    fn a_list_carries_the_trace_fields_and_the_reads_it_chose() {
        let ctx = chosen().call_ctx(true);
        assert_eq!(ctx.traceparent, chosen().traceparent);
        assert_eq!(ctx.tracestate, chosen().tracestate);
        assert_eq!(ctx.baggage, chosen().baggage);
        assert_eq!(ctx.prefetch, Some(0));
    }

    #[test]
    fn any_other_call_carries_the_trace_fields_alone() {
        let ctx = chosen().call_ctx(false);
        assert_eq!(ctx.traceparent, chosen().traceparent);
        assert_eq!(ctx.tracestate, chosen().tracestate);
        assert_eq!(ctx.baggage, chosen().baggage);
        assert_eq!(ctx.prefetch, None);
    }

    #[test]
    fn debug_names_the_baggage_keys_alone() {
        let printed = format!("{:?}", chosen());
        assert!(
            printed.contains(r#"baggage: ["user", "tier"]"#),
            "{printed}"
        );
        for hidden in ["alice", "ttl", "secret", "bad key", "gold"] {
            assert!(!printed.contains(hidden), "{hidden}: {printed}");
        }
    }

    #[test]
    fn the_65th_member_is_not_named() {
        let members: Vec<String> = (1..=65).map(|n| format!("k{n}=v")).collect();
        let keys = ffi_baggage_keys(Some(members.join(",")));
        let kept: Vec<String> = (1..=64).map(|n| format!("k{n}")).collect();
        assert_eq!(keys, kept);
    }

    #[test]
    fn a_member_over_the_byte_limit_is_not_named() {
        let text = format!("a={},dropped={},c=1", "v".repeat(8000), "v".repeat(300));
        assert_eq!(ffi_baggage_keys(Some(text)), ["a", "c"]);
        assert_eq!(ffi_baggage_keys(None), [] as [String; 0]);
    }
}
