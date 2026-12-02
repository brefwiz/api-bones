// SPDX-License-Identifier: MIT
//! The renewal of a credential a server refused: one refresh per refused
//! credential, shared by every call refused on it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use api_bones_rt::BoxFuture;
use connectrpc::ConnectError;
use futures_util::future::{FutureExt as _, Shared};

use crate::key::{Credential, CredentialAsk, CredentialGuard, CredentialSource};

/// What a call that was refused needs of its identity: whether a renewed
/// credential still speaks for the caller the call started as, and how a
/// source that cannot answer reads to that call's caller. A source that cannot
/// answer ends the call as the fixed `unavailable` refusal, never as a changed
/// identity: only a credential for a different caller is that.
pub trait RefreshGuard {
    /// Whether `credential` is still the one the call started as.
    ///
    /// # Errors
    /// The call's identity-changed refusal.
    fn check(&self, credential: &Credential) -> Result<(), ConnectError>;

    /// What the caller of the call is told when the source failed with `error`.
    fn unreadable(&self, error: ConnectError) -> ConnectError;
}

impl RefreshGuard for CredentialGuard {
    fn check(&self, credential: &Credential) -> Result<(), ConnectError> {
        self.verify(credential)
    }

    fn unreadable(&self, _: ConnectError) -> ConnectError {
        crate::item_error::unanswered()
    }
}

/// What a refresh of the credential a server refused came to.
pub enum Refreshed {
    /// The source renewed the credential, still for the same caller: send
    /// this one.
    Replay(Credential),
    /// The refresh ended without a credential to send: the source has nothing
    /// newer than the credential that was refused (`error` is `None`, and the
    /// call ends with the server's own refusal), or the refresh failed
    /// (`error`). `first` is whether this call is the first of the refresh's
    /// waiters to hear it: the one that tells the host and drops the revision
    /// cache slot, once for the whole refresh.
    Ended {
        /// Why the refresh failed; `None` when the source had nothing newer.
        error: Option<ConnectError>,
        /// Whether this waiter is the first to hear the end.
        first: bool,
    },
}

/// A refresh the waiters of one refused credential share. It lives while a
/// waiter holds it: when the last waiter is gone it is dropped and the read
/// it made is aborted.
struct Running {
    renewal: Shared<BoxFuture<'static, Result<Credential, ConnectError>>>,
    /// Set by the first waiter to hear that the refresh ended in failure.
    told: AtomicBool,
}

struct Flight {
    refused: Credential,
    running: Weak<Running>,
}

/// The refreshes in flight of one client, one per credential a server refused.
///
/// Calls refused on the same credential share one refresh instead of each
/// asking the source for its own, and a refresh that came back with the
/// refused credential is the host's one refusal, not one per call. A flight is
/// never reused once it has finished; the list holds no credential beyond the
/// flights still running.
#[derive(Clone, Default)]
pub struct RefreshFlights(Arc<Mutex<Vec<Flight>>>);

impl RefreshFlights {
    /// The running flight for `refused`. Finished and abandoned flights are
    /// dropped from the list first.
    fn running(flights: &mut Vec<Flight>, refused: &Credential) -> Option<Arc<Running>> {
        flights.retain(|flight| {
            flight
                .running
                .upgrade()
                .is_some_and(|running| running.renewal.peek().is_none())
        });
        flights
            .iter()
            .find(|flight| flight.refused == *refused)
            .and_then(|flight| flight.running.upgrade())
    }

    fn join(&self, refused: &Credential) -> Option<Arc<Running>> {
        Self::running(
            &mut self.0.lock().unwrap_or_else(PoisonError::into_inner),
            refused,
        )
    }

    /// The running flight for `refused`, or a new one started now: one
    /// `refresh: true` read of `source`.
    fn join_or_start(
        &self,
        source: &Arc<dyn CredentialSource>,
        refused: &Credential,
    ) -> Arc<Running> {
        let mut flights = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(running) = Self::running(&mut flights, refused) {
            return running;
        }
        let source = Arc::clone(source);
        let read: BoxFuture<'static, _> =
            Box::pin(async move { source.current(CredentialAsk { refresh: true }).await });
        let running = Arc::new(Running {
            renewal: read.shared(),
            told: AtomicBool::new(false),
        });
        flights.push(Flight {
            refused: refused.clone(),
            running: Arc::downgrade(&running),
        });
        running
    }

    /// Renews the credential the server refused: joins the refresh already
    /// running for it, or starts one.
    ///
    /// A call that finds no refresh running first reads the credential: when
    /// it is no longer the refused one, someone already renewed it and that
    /// is replayed without a refresh. A refresh that comes back with the
    /// refused credential reads once more before it gives up, for another
    /// refresh may have renewed it meanwhile. Each waiter checks the renewal
    /// against its own `guard`.
    ///
    /// # Errors
    /// The source's failure to read the credential as `guard` words it, or
    /// the identity-changed refusal when the renewed credential speaks for
    /// another caller than `guard`'s.
    pub async fn refresh<G: RefreshGuard + ?Sized>(
        &self,
        guard: &G,
        source: &Arc<dyn CredentialSource>,
        refused: &Credential,
    ) -> Result<Refreshed, ConnectError> {
        let joined = if let Some(joined) = self.join(refused) {
            joined
        } else {
            let current = Self::plain(guard, source).await?;
            if current != *refused {
                guard.check(&current)?;
                return Ok(Refreshed::Replay(current));
            }
            self.join_or_start(source, refused)
        };
        let renewed = joined.renewal.clone().await;
        let first = || !joined.told.swap(true, Ordering::SeqCst);
        let renewed = match renewed {
            Ok(renewed) => renewed,
            Err(error) => {
                return Ok(Refreshed::Ended {
                    error: Some(guard.unreadable(error)),
                    first: first(),
                });
            }
        };
        if renewed != *refused {
            guard.check(&renewed)?;
            return Ok(Refreshed::Replay(renewed));
        }
        let current = Self::plain(guard, source).await?;
        if current != *refused {
            guard.check(&current)?;
            return Ok(Refreshed::Replay(current));
        }
        Ok(Refreshed::Ended {
            error: None,
            first: first(),
        })
    }

    /// The credential the source holds now, with no renewal asked.
    async fn plain<G: RefreshGuard + ?Sized>(
        guard: &G,
        source: &Arc<dyn CredentialSource>,
    ) -> Result<Credential, ConnectError> {
        source
            .current(CredentialAsk::default())
            .await
            .map_err(|error| guard.unreadable(error))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::key::Identity;

    fn token(subject: &str, bearer: usize) -> Credential {
        Credential {
            identity: Identity {
                subject: subject.to_owned(),
                org: "org".to_owned(),
            },
            headers: vec![(
                "authorization".into(),
                format!("Bearer {bearer}").into_bytes(),
            )],
        }
    }

    /// A source holding `held`, which a refresh replaces with `renewed`.
    struct Renewing {
        held: Mutex<Credential>,
        renewed: Result<Credential, ConnectError>,
        refreshes: AtomicUsize,
    }

    impl Renewing {
        fn new(held: Credential, renewed: Result<Credential, ConnectError>) -> Arc<Self> {
            Arc::new(Self {
                held: Mutex::new(held),
                renewed,
                refreshes: AtomicUsize::new(0),
            })
        }

        fn source(self: &Arc<Self>) -> Arc<dyn CredentialSource> {
            Arc::clone(self) as Arc<dyn CredentialSource>
        }
    }

    impl CredentialSource for Renewing {
        fn current(&self, ask: CredentialAsk) -> crate::CredentialFuture<'_> {
            Box::pin(async move {
                if ask.refresh {
                    self.refreshes.fetch_add(1, Ordering::SeqCst);
                    let renewed = self.renewed.clone()?;
                    *self.held.lock().unwrap_or_else(PoisonError::into_inner) = renewed;
                }
                Ok(self
                    .held
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone())
            })
        }
    }

    fn guard_of(credential: &Credential) -> CredentialGuard {
        CredentialGuard::capture(credential).expect("a well-formed credential")
    }

    #[tokio::test]
    async fn a_renewed_credential_of_the_same_caller_is_replayed() {
        let lab = Renewing::new(token("a", 1), Ok(token("a", 2)));
        let guard = guard_of(&token("a", 1));
        let flights = RefreshFlights::default();
        match flights
            .refresh(&guard, &lab.source(), &token("a", 1))
            .await
            .expect("renewed")
        {
            Refreshed::Replay(credential) => assert_eq!(credential, token("a", 2)),
            Refreshed::Ended { .. } => panic!("a renewal was available"),
        }
    }

    #[tokio::test]
    async fn a_renewal_for_another_caller_is_an_identity_change() {
        let lab = Renewing::new(token("a", 1), Ok(token("b", 2)));
        let guard = guard_of(&token("a", 1));
        let refusal = RefreshFlights::default()
            .refresh(&guard, &lab.source(), &token("a", 1))
            .await
            .err()
            .expect("another caller's credential is refused");
        assert!(crate::item_error::is_identity_changed(&refusal));
    }

    #[tokio::test]
    async fn a_source_with_nothing_newer_ends_the_refresh_without_an_error() {
        let lab = Renewing::new(token("a", 1), Ok(token("a", 1)));
        let guard = guard_of(&token("a", 1));
        match RefreshFlights::default()
            .refresh(&guard, &lab.source(), &token("a", 1))
            .await
            .expect("ended")
        {
            Refreshed::Ended { error, first } => assert!(error.is_none() && first),
            Refreshed::Replay(_) => panic!("nothing newer was available"),
        }
    }

    #[tokio::test]
    async fn a_source_that_cannot_renew_fails_closed_without_its_own_words() {
        let lab = Renewing::new(
            token("a", 1),
            Err(ConnectError::internal("secret detail of the source")),
        );
        let guard = guard_of(&token("a", 1));
        match RefreshFlights::default()
            .refresh(&guard, &lab.source(), &token("a", 1))
            .await
            .expect("ended")
        {
            Refreshed::Ended {
                error: Some(error), ..
            } => {
                assert_eq!(error.code, connectrpc::ErrorCode::Unavailable);
                assert!(!crate::item_error::is_identity_changed(&error));
                assert!(!format!("{error:?}").contains("secret detail"));
            }
            _ => panic!("the renewal failed"),
        }
    }

    #[tokio::test]
    async fn calls_refused_on_one_credential_share_one_refresh() {
        let lab = Renewing::new(token("a", 1), Ok(token("a", 2)));
        let guard = guard_of(&token("a", 1));
        let flights = RefreshFlights::default();
        let (source, refused) = (lab.source(), token("a", 1));
        let outcomes = futures_util::future::join_all(
            (0..4).map(|_| flights.refresh(&guard, &source, &refused)),
        )
        .await;
        for outcome in outcomes {
            assert!(matches!(
                outcome.expect("renewed"),
                Refreshed::Replay(credential) if credential == token("a", 2)
            ));
        }
        assert_eq!(lab.refreshes.load(Ordering::SeqCst), 1);
    }
}
