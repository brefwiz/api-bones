// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! What an op gave back, in the language-neutral shape a golden records.
//!
//! A backend turns whatever its SDK returned into an [`Outcome`]; the
//! expectations and the golden read nothing else, so every backend and every
//! native suite is judged by the same projection.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One field violation of a refusal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Violation {
    /// The JSON Pointer to the failing field.
    pub field: String,
    /// The rule that failed; empty when it names none.
    pub rule: String,
    /// The message.
    pub message: String,
    /// The arguments of the rule's message, keyed by placeholder name.
    pub args: Value,
}

/// A refusal, as the SDK reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    /// `call`, `page` or `undecodable`.
    pub class: String,
    /// The SDK code.
    pub code: String,
    /// The platform code.
    pub platform: String,
    /// The Connect code.
    pub connect: String,
    /// The emitter that stamped the refusal; empty when none did.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub emitter: String,
    /// The page-error kind, for a page refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_kind: Option<String>,
    /// Pages delivered before the refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_pages: Option<u64>,
    /// Items delivered before the refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_items: Option<u64>,
    /// The field violations, in detail order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<Violation>,
    /// Whether a retry may succeed.
    pub retryable: bool,
    /// The wait the refusal names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
    /// The message.
    pub message: String,
    /// The refusal formatted for each locale: `{en: {text, hint}, fr: ..}`.
    pub formatted: Value,
}

/// One page of a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageOut {
    /// The items.
    pub items: Vec<Value>,
    /// Whether a next page follows.
    pub has_next: bool,
    /// Whether the revision cache replayed it.
    pub from_cache: bool,
    /// Whether it carries a revision.
    pub revision: bool,
}

/// What one op gave back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    /// Nothing to judge.
    Unit,
    /// An opened SDK, list, batch or watch.
    Opened,
    /// A spawned op that has not been joined.
    Pending,
    /// A spawned op its caller abandoned before it ended.
    Abandoned,
    /// A message: `contract.v1.Widget` and its fields by proto name.
    Value {
        /// The message name.
        message: String,
        /// The fields; 64-bit values as strings, every field present.
        fields: Value,
    },
    /// The answers of concurrent calls or the chunks of a batch.
    Values {
        /// One outcome each.
        of: Vec<Outcome>,
    },
    /// A static answer.
    Static {
        /// The answer.
        value: Value,
    },
    /// One page.
    Page {
        /// The page.
        page: PageOut,
    },
    /// The list or the watch has nothing more.
    End,
    /// A walk to its end, or out of it.
    Walk {
        /// The pages delivered, in order.
        pages: Vec<PageOut>,
        /// The items delivered, in order.
        items: Vec<Value>,
        /// Whether the list gave nothing after the walk.
        over: bool,
        /// The refusal that ended the walk.
        refusal: Option<Refusal>,
        /// How long the walk took; never recorded.
        #[serde(skip)]
        elapsed_ms: u64,
    },
    /// The ticks a watch delivered.
    Ticks {
        /// The ticks, in order.
        ticks: Vec<Value>,
        /// The refusal that ended the watch.
        refusal: Option<Refusal>,
        /// How long the watch took; never recorded.
        #[serde(skip)]
        elapsed_ms: u64,
    },
    /// The traceparent of a span, when there is one.
    Span {
        /// The `traceparent`.
        traceparent: Option<String>,
    },
    /// A refusal.
    Refused {
        /// The refusal.
        refusal: Refusal,
    },
}

impl Outcome {
    /// The refusal this outcome is or ended with.
    #[must_use]
    pub fn refusal(&self) -> Option<&Refusal> {
        match self {
            Outcome::Refused { refusal } => Some(refusal),
            Outcome::Walk { refusal, .. } | Outcome::Ticks { refusal, .. } => refusal.as_ref(),
            Outcome::Values { of } => of.iter().find_map(Outcome::refusal),
            _ => None,
        }
    }

    /// How long the outcome took, when it measures that.
    #[must_use]
    pub fn elapsed_ms(&self) -> Option<u64> {
        match self {
            Outcome::Walk { elapsed_ms, .. } | Outcome::Ticks { elapsed_ms, .. } => {
                Some(*elapsed_ms)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_walk_never_records_how_long_it_took() {
        let walk = Outcome::Walk {
            pages: vec![],
            items: vec![],
            over: true,
            refusal: None,
            elapsed_ms: 31_000,
        };
        let json = serde_json::to_value(&walk).unwrap();
        assert!(json.get("elapsed_ms").is_none());
        assert_eq!(walk.elapsed_ms(), Some(31_000));
        assert_eq!(Outcome::Unit.elapsed_ms(), None);
    }

    #[test]
    fn an_abandoned_op_records_only_its_kind() {
        let json = serde_json::to_value(Outcome::Abandoned).unwrap();
        assert_eq!(json, serde_json::json!({"kind": "abandoned"}));
        assert_eq!(Outcome::Abandoned.refusal(), None);
        assert_eq!(Outcome::Abandoned.elapsed_ms(), None);
    }

    #[test]
    fn a_refusal_is_found_inside_a_walk_and_a_list_of_answers() {
        let refusal = Refusal {
            class: "call".into(),
            code: "CANCELED".into(),
            platform: String::new(),
            connect: "canceled".into(),
            emitter: String::new(),
            page_kind: None,
            delivered_pages: None,
            delivered_items: None,
            violations: Vec::new(),
            retryable: false,
            wait_ms: None,
            message: "x".into(),
            formatted: Value::Null,
        };
        let values = Outcome::Values {
            of: vec![
                Outcome::Unit,
                Outcome::Refused {
                    refusal: refusal.clone(),
                },
            ],
        };
        assert_eq!(values.refusal(), Some(&refusal));
        assert_eq!(Outcome::Unit.refusal(), None);
    }
}
