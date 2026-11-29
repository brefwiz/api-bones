// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The step a command belongs to, for the census to name.
//!
//! A command sent from inside [`scope`] belongs to the step it names; any
//! other command belongs to the step [`set`] last named, which is how a
//! `before` hook of the runner names the step of every task the step spawns.

use std::future::Future;
use std::sync::{Mutex, PoisonError};

/// The name of a command that belongs to no step.
pub const UNKNOWN: &str = "(outside a step)";

tokio::task_local! {
    static SCOPED: String;
}

static LAST: Mutex<String> = Mutex::new(String::new());

/// Names `step` as the step of every command sent without a [`scope`].
pub fn set(step: &str) {
    step.clone_into(&mut LAST.lock().unwrap_or_else(PoisonError::into_inner));
}

/// `future`, with every command it sends belonging to `step`.
pub async fn scope<F: Future>(step: &str, future: F) -> F::Output {
    SCOPED.scope(step.to_owned(), future).await
}

/// The step the command being sent belongs to.
#[must_use]
pub fn current() -> String {
    if let Ok(step) = SCOPED.try_with(Clone::clone) {
        return step;
    }
    let last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if last.is_empty() {
        UNKNOWN.to_owned()
    } else {
        last.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_scope_names_the_step_and_the_last_set_name_covers_the_rest() {
        set("");
        assert_eq!(current(), UNKNOWN);
        set("Given a widget");
        assert_eq!(current(), "Given a widget");
        let inside = scope("When the caller gets it", async { current() }).await;
        assert_eq!(inside, "When the caller gets it");
        assert_eq!(current(), "Given a widget");
        set("");
    }
}
