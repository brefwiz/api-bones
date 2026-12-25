// SPDX-License-Identifier: MIT
//! The seam between the engine and whoever sends for it: a [`Lane`] owns a
//! call's credential and retries. [`CredentialLane`] is the lane of a
//! generated client bound to a credential source.

use std::future::{Future, ready};
use std::sync::{Arc, Mutex, PoisonError};

use api_bones::connect::{Idempotency, fetch_with_retry, retries_for};
use api_bones_rt::{BoxFuture, Instant, MaybeSend, MaybeSync};
use connectrpc::ConnectError;
use connectrpc::client::CallOptions;

use crate::item_error;
use crate::key::{
    CallHeaders, Credential, CredentialAsk, CredentialGuard, CredentialSource, Identity, QueueKey,
    header_hash, validate_credentials,
};
use crate::refresh::{RefreshFlights, Refreshed};
use crate::wire::Boxed;

/// Which RPC of a Get/BatchGet pair a send is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rpc {
    /// The single RPC.
    Single,
    /// The batch RPC.
    Batch,
}

/// What a caller contributes to the window key and the queue.
#[derive(Clone)]
pub struct Joined {
    /// The hash of every effective header.
    pub headers: [u8; 32],
    /// Who the call is made as.
    pub identity: Identity,
    /// The admission queue the call waits in.
    pub queue: QueueKey,
}

/// One attempt of a send, given what the lane sends it with.
#[cfg(not(target_arch = "wasm32"))]
pub type SendFn<'a, T, A> = Box<dyn FnMut(A) -> Boxed<Result<T, ConnectError>> + Send + 'a>;
/// One attempt of a send, given what the lane sends it with.
#[cfg(target_arch = "wasm32")]
pub type SendFn<'a, T, A> = Box<dyn FnMut(A) -> Boxed<Result<T, ConnectError>> + 'a>;

/// Sends for the engine: the one place a call's credential and retries live.
pub trait Lane: MaybeSend + MaybeSync + 'static {
    /// What one attempt is sent with.
    type Attempt: 'static;
    /// Who a window or batch is sent as, fixed by its first caller.
    type Caller: Clone + MaybeSend + MaybeSync + 'static;

    /// What `caller` contributes to the window key and the queue.
    fn joined(&self, caller: &Self::Caller) -> Joined;

    /// Checked once a slot is held, before the request is recorded.
    ///
    /// # Errors
    /// Why nothing may be sent for this caller.
    fn ready<'a>(&'a self, _: &'a Self::Caller) -> BoxFuture<'a, Result<(), ConnectError>> {
        Box::pin(ready(Ok(())))
    }

    /// `send` under this lane's credential, renewal, retries and deadline;
    /// the identity is checked again before the answer is returned.
    ///
    /// # Errors
    /// The last attempt's error, or the lane's own refusal.
    fn run<'a, T: MaybeSend + 'a>(
        &'a self,
        caller: &'a Self::Caller,
        rpc: Rpc,
        send: SendFn<'a, T, Self::Attempt>,
    ) -> BoxFuture<'a, Result<T, ConnectError>>;
}

/// The lane of a client bound to a credential source.
pub struct CredentialLane {
    pub(crate) credentials: Arc<dyn CredentialSource>,
    flights: RefreshFlights,
}

/// The caller a [`CredentialLane`] sends for: the identity captured when the
/// call started, and the call's headers.
#[derive(Clone)]
pub struct CredentialCaller {
    pub(crate) guard: CredentialGuard,
    queue: QueueKey,
    identity: Identity,
    effective: [u8; 32],
    pub(crate) headers: CallHeaders,
}

/// The credential one call sends: what the source holds, or the one it renewed
/// after the server refused the first. Remembers what the latest send carried,
/// which is what a refusal refused.
#[derive(Clone, Default)]
pub(crate) struct Lease {
    renewed: Arc<Mutex<Option<Credential>>>,
    carried: Arc<Mutex<Option<Credential>>>,
}

impl Lease {
    /// The credential for the next send: the renewed one the first time after a
    /// renewal, otherwise the source's current one checked against `guard`.
    pub(crate) async fn credential(
        &self,
        lane: &CredentialLane,
        guard: &CredentialGuard,
    ) -> Result<Credential, ConnectError> {
        let renewed = self
            .renewed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let credential = match renewed {
            Some(credential) => credential,
            None => lane.verify(guard).await?,
        };
        *self.carried.lock().unwrap_or_else(PoisonError::into_inner) = Some(credential.clone());
        Ok(credential)
    }

    fn carried(&self) -> Option<Credential> {
        self.carried
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    fn renew(&self, credential: Credential) {
        *self.renewed.lock().unwrap_or_else(PoisonError::into_inner) = Some(credential);
    }
}

impl CredentialLane {
    pub(crate) fn new(credentials: Arc<dyn CredentialSource>) -> Self {
        Self {
            credentials,
            flights: RefreshFlights::default(),
        }
    }

    /// The caller of a call starting now, under the credential the source
    /// holds.
    pub(crate) async fn open(
        &self,
        headers: &CallHeaders,
    ) -> Result<CredentialCaller, ConnectError> {
        let credential = self.read().await?;
        let guard = CredentialGuard::capture(&credential)?;
        headers.validate(&credential.headers)?;
        let mut effective = credential.headers.clone();
        effective.extend(headers.effective());
        validate_credentials(&effective)?;
        Ok(CredentialCaller {
            guard,
            queue: QueueKey::of(&credential),
            identity: credential.identity.clone(),
            effective: header_hash(&effective),
            headers: headers.clone(),
        })
    }

    /// Runs `send`; when the server refused the credential that send carried,
    /// the source is asked once to renew it, together with every other call
    /// refused on the same credential, and `send` runs once more with the
    /// renewed one.
    ///
    /// A renewal that speaks for another caller than `guard` captured, or a
    /// source that cannot answer, fails the call closed: nothing more is sent.
    /// A source with nothing newer, or a second refusal, ends the call with the
    /// server's refusal. A call is sent at most twice.
    pub(crate) async fn renewing<T, F, Fut>(
        &self,
        guard: &CredentialGuard,
        mut send: F,
    ) -> Result<T, ConnectError>
    where
        F: FnMut(Lease) -> Fut,
        Fut: Future<Output = Result<T, ConnectError>>,
    {
        let lease = Lease::default();
        let answer = send(lease.clone()).await;
        let refused = match &answer {
            Err(error) if item_error::refused_credential(&*self.credentials, error) => {
                Some(error.clone())
            }
            _ => None,
        };
        let Some(refused) = refused else {
            return answer;
        };
        // No send carried a credential: nothing renewable was refused.
        let Some(held) = lease.carried() else {
            return answer;
        };
        match self
            .flights
            .refresh(guard, &self.credentials, &held)
            .await?
        {
            Refreshed::Replay(credential) => {
                self.unpinned()?;
                lease.renew(credential);
                send(lease).await
            }
            Refreshed::Ended { error, .. } => Err(error.unwrap_or(refused)),
        }
    }

    /// Send one request of a single-call RPC under the renewing rule, then
    /// check the credential still names the caller the call was started for.
    /// `single` receives the request with the options the held credential
    /// calls for; the call is retried once on a renewed credential.
    pub(crate) async fn send_single<Req, T, S, Fut>(
        &self,
        guard: &CredentialGuard,
        headers: &CallHeaders,
        request: Req,
        single: &S,
    ) -> Result<T, ConnectError>
    where
        Req: Clone,
        S: Fn(Req, CallOptions) -> Fut,
        Fut: Future<Output = Result<T, ConnectError>>,
    {
        let response = self
            .renewing(guard, move |lease| {
                let request = request.clone();
                async move {
                    let credential = lease.credential(self, guard).await?;
                    headers.validate(&credential.headers)?;
                    single(request, headers.call_options(&credential.headers)?).await
                }
            })
            .await;
        self.verify(guard).await?;
        response
    }

    /// The current credential, when its captured identity and required headers remain valid.
    pub(crate) async fn verify(&self, guard: &CredentialGuard) -> Result<Credential, ConnectError> {
        let credential = self.read().await?;
        guard.verify(&credential)?;
        Ok(credential)
    }

    /// The credential the source holds now. A source that cannot answer ends
    /// the call as the fixed `unavailable` refusal; only a credential for a
    /// different caller reads as a changed identity, and a source that
    /// declares peers is refused.
    pub(crate) async fn read(&self) -> Result<Credential, ConnectError> {
        let credential = self
            .credentials
            .current(CredentialAsk::default())
            .await
            .map_err(|_| item_error::unanswered())?;
        self.unpinned()?;
        Ok(credential)
    }

    /// Refuses a source that declares peers, which this lane cannot verify.
    fn unpinned(&self) -> Result<(), ConnectError> {
        match self.credentials.peers() {
            Some(_) => Err(item_error::peer_set_unanchored()),
            None => Ok(()),
        }
    }
}

impl Lane for CredentialLane {
    type Attempt = CallOptions;
    type Caller = CredentialCaller;

    fn joined(&self, caller: &CredentialCaller) -> Joined {
        Joined {
            headers: caller.effective,
            identity: caller.identity.clone(),
            queue: caller.queue.clone(),
        }
    }

    fn ready<'a>(
        &'a self,
        caller: &'a CredentialCaller,
    ) -> BoxFuture<'a, Result<(), ConnectError>> {
        Box::pin(async move {
            let credential = self.verify(&caller.guard).await?;
            caller.headers.validate(&credential.headers)
        })
    }

    fn run<'a, T: MaybeSend + 'a>(
        &'a self,
        caller: &'a CredentialCaller,
        _: Rpc,
        send: SendFn<'a, T, CallOptions>,
    ) -> BoxFuture<'a, Result<T, ConnectError>> {
        Box::pin(async move {
            let send = Mutex::new(send);
            let send = &send;
            // The call's own timeout bounds every retry wait: it ends as
            // `deadline_exceeded` rather than sleeping past it.
            let deadline = caller
                .headers
                .timeout_budget()
                .and_then(|timeout| Instant::now().checked_add(timeout));
            let answer = self
                .renewing(&caller.guard, move |lease| {
                    fetch_with_retry(
                        move || {
                            let lease = lease.clone();
                            async move {
                                let credential = lease.credential(self, &caller.guard).await?;
                                let options = caller.headers.call_options(&credential.headers)?;
                                let attempt = {
                                    let mut send =
                                        send.lock().unwrap_or_else(PoisonError::into_inner);
                                    (*send)(options)
                                };
                                attempt.await
                            }
                        },
                        retries_for(Idempotency::NoSideEffects),
                        deadline,
                    )
                })
                .await;
            self.verify(&caller.guard).await?;
            answer
        })
    }
}
