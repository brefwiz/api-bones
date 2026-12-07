// SPDX-License-Identifier: MIT
//! Which transports a send of a client transport is made through.

use std::any::Any;

/// What a client transport does its I/O with.
///
/// The contract: [`sends_through`](Self::sends_through) visits every transport
/// a send of this one is made through. A transport that does its own I/O visits
/// itself; one that wraps others forwards to each of them and does not visit
/// itself. A caller reads the visited types to learn what a request can leave
/// the process through, so a transport left unvisited is a broken contract.
pub trait SendsThrough {
    /// Calls `visit` with every transport a send of this one is made through.
    fn sends_through(&self, visit: &mut dyn FnMut(&dyn Any));
}
