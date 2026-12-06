// SPDX-License-Identifier: MIT
//! Stateful objects a Layer 2 export returns or accepts.
//!
//! The Rust core holds every object as an `Arc<T>`; a host holds a handle to
//! it. On wasm the handle is 16 bytes, `(owner u64, slot u32, generation u32)`
//! little-endian, into a thread-local table of this module instance: a freed
//! slot bumps its generation, so a stale handle never reaches a newer object,
//! and a handle of another module instance carries another `owner`.

use std::any::Any;
use std::cell::RefCell;
use std::sync::Arc;

use crate::error::Error;

/// The type of a `#[client(object)]` struct.
pub trait ObjectType: 'static {
    /// The type name, as the wrappers spell the class.
    const NAME: &'static str;
}

/// The length of a handle in bytes.
pub const HANDLE_LEN: usize = 16;

struct Slot {
    generation: u32,
    /// An `Arc<T>` behind `dyn Any`: `Arc<dyn Any>` cannot be downcast
    /// without `Send + Sync`, which a wasm object holding the JS host lacks.
    value: Option<Box<dyn Any>>,
}

/// The objects one module instance holds for its hosts.
pub struct Table {
    owner: u64,
    slots: Vec<Slot>,
    vacant: Vec<u32>,
}

fn handle_of(owner: u64, slot: u32, generation: u32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HANDLE_LEN);
    bytes.extend_from_slice(&owner.to_le_bytes());
    bytes.extend_from_slice(&slot.to_le_bytes());
    bytes.extend_from_slice(&generation.to_le_bytes());
    bytes
}

impl Table {
    /// An empty table whose handles carry `owner`.
    #[must_use]
    pub fn new(owner: u64) -> Self {
        Self {
            owner,
            slots: Vec::new(),
            vacant: Vec::new(),
        }
    }

    /// Keeps `object` and returns its handle.
    ///
    /// # Panics
    ///
    /// Never in practice: it needs more than `u32::MAX` live objects.
    pub fn put<T: Any>(&mut self, object: Arc<T>) -> Vec<u8> {
        let value: Box<dyn Any> = Box::new(object);
        if let Some(slot) = self.vacant.pop() {
            let entry = &mut self.slots[slot as usize];
            entry.value = Some(value);
            return handle_of(self.owner, slot, entry.generation);
        }
        let slot = u32::try_from(self.slots.len()).expect("fewer than 2^32 live objects");
        self.slots.push(Slot {
            generation: 0,
            value: Some(value),
        });
        handle_of(self.owner, slot, 0)
    }

    /// The slot a handle names, once its owner is this table's.
    fn locate(&self, handle: &[u8]) -> Result<(usize, u32), Error> {
        let bytes: &[u8; HANDLE_LEN] = handle.try_into().map_err(|_| Error::handle_released())?;
        let owner = u64::from_le_bytes(bytes[..8].try_into().expect("8 bytes"));
        let slot = u32::from_le_bytes(bytes[8..12].try_into().expect("4 bytes"));
        let generation = u32::from_le_bytes(bytes[12..].try_into().expect("4 bytes"));
        if owner != self.owner {
            return Err(Error::handle_foreign());
        }
        Ok((slot as usize, generation))
    }

    /// The object behind `handle`.
    ///
    /// # Errors
    ///
    /// `HANDLE_FOREIGN` for a handle of another module instance;
    /// `HANDLE_RELEASED` for a freed, never issued, malformed or mistyped one.
    pub fn get<T: Any>(&self, handle: &[u8]) -> Result<Arc<T>, Error> {
        let (slot, generation) = self.locate(handle)?;
        self.slots
            .get(slot)
            .filter(|entry| entry.generation == generation)
            .and_then(|entry| entry.value.as_ref())
            .and_then(|value| value.downcast_ref::<Arc<T>>())
            .cloned()
            .ok_or_else(Error::handle_released)
    }

    /// Frees `handle`; freeing a freed handle is a no-op.
    ///
    /// # Errors
    ///
    /// `HANDLE_FOREIGN` for a handle of another module instance;
    /// `HANDLE_RELEASED` for a malformed one.
    ///
    /// # Panics
    ///
    /// Never in practice: it needs more than `u32::MAX` live objects.
    pub fn free(&mut self, handle: &[u8]) -> Result<(), Error> {
        let (slot, generation) = self.locate(handle)?;
        if let Some(entry) = self.slots.get_mut(slot)
            && entry.generation == generation
            && entry.value.take().is_some()
        {
            entry.generation = entry.generation.wrapping_add(1);
            self.vacant
                .push(u32::try_from(slot).expect("a slot was issued as u32"));
        }
        Ok(())
    }

    /// How many objects are alive in the table.
    #[must_use]
    pub fn live(&self) -> usize {
        self.slots.len() - self.vacant.len()
    }
}

thread_local! {
    static TABLE: RefCell<Option<Table>> = const { RefCell::new(None) };
}

/// Runs `body` on this thread's table, drawing its owner from the host's
/// secure random source the first time.
fn with_table<R>(body: impl FnOnce(&mut Table) -> R) -> Result<R, Error> {
    TABLE.with(|cell| {
        let mut table = cell.borrow_mut();
        if table.is_none() {
            let mut owner = [0u8; 8];
            api_bones_rt::fill_random(&mut owner).map_err(|e| Error::internal(e.to_string()))?;
            *table = Some(Table::new(u64::from_le_bytes(owner)));
        }
        Ok(body(table.as_mut().expect("just set")))
    })
}

/// Keeps `object` in this module instance's table; returns its handle.
///
/// # Errors
///
/// An internal error when the host has no secure random source.
pub fn put<T: Any>(object: Arc<T>) -> Result<Vec<u8>, Error> {
    with_table(|table| table.put(object))
}

/// The object behind `handle`; see [`Table::get`].
///
/// # Errors
///
/// As [`Table::get`].
pub fn get<T: Any>(handle: &[u8]) -> Result<Arc<T>, Error> {
    with_table(|table| table.get::<T>(handle))?
}

/// The object of type `T` behind `handle`, for a `__testkit_` export of a test
/// module; see [`Table::get`].
///
/// # Errors
///
/// As [`Table::get`].
#[cfg(feature = "testkit")]
pub fn testkit_object<T: Any>(handle: &[u8]) -> Result<Arc<T>, Error> {
    get(handle)
}

/// Frees `handle`; see [`Table::free`].
///
/// # Errors
///
/// As [`Table::free`].
pub fn free(handle: &[u8]) -> Result<(), Error> {
    with_table(|table| table.free(handle))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct Widget(u32);

    #[test]
    fn a_handle_reaches_its_object_until_it_is_freed() {
        let mut table = Table::new(7);
        let handle = table.put(Arc::new(Widget(3)));
        assert_eq!(handle.len(), HANDLE_LEN);
        assert_eq!(table.get::<Widget>(&handle).expect("alive").0, 3);
        table.free(&handle).expect("free");
        table.free(&handle).expect("free again is a no-op");
        assert_eq!(
            table.get::<Widget>(&handle).expect_err("freed").code,
            crate::HANDLE_RELEASED
        );
        assert_eq!(table.live(), 0);
    }

    #[test]
    fn a_stale_handle_never_reaches_the_object_that_reuses_its_slot() {
        let mut table = Table::new(7);
        let old = table.put(Arc::new(Widget(1)));
        table.free(&old).expect("free");
        let new = table.put(Arc::new(Widget(2)));
        assert_eq!(table.get::<Widget>(&new).expect("alive").0, 2);
        assert_eq!(
            table.get::<Widget>(&old).expect_err("stale").code,
            crate::HANDLE_RELEASED
        );
        table.free(&old).expect("a stale free is a no-op");
        assert_eq!(table.get::<Widget>(&new).expect("still alive").0, 2);
    }

    #[test]
    fn another_owner_malformed_and_mistyped_handles_are_refused() {
        let mut table = Table::new(7);
        let mut other = Table::new(8);
        let foreign = other.put(Arc::new(Widget(1)));
        assert_eq!(
            table.get::<Widget>(&foreign).expect_err("foreign").code,
            crate::HANDLE_FOREIGN
        );
        assert_eq!(
            table.free(&foreign).expect_err("foreign").code,
            crate::HANDLE_FOREIGN
        );
        assert_eq!(
            table.get::<Widget>(&[1, 2, 3]).expect_err("short").code,
            crate::HANDLE_RELEASED
        );
        let handle = table.put(Arc::new(Widget(1)));
        assert_eq!(
            table.get::<String>(&handle).expect_err("mistyped").code,
            crate::HANDLE_RELEASED
        );
        let never = handle_of(7, 99, 0);
        assert_eq!(
            table.get::<Widget>(&never).expect_err("never issued").code,
            crate::HANDLE_RELEASED
        );
    }

    #[cfg(feature = "testkit")]
    #[test]
    fn the_testkit_resolver_reaches_a_live_object_and_refuses_an_unknown_one() {
        let handle = put(Arc::new(Widget(6))).expect("put");
        assert_eq!(crate::object::<Widget>(&handle).expect("alive").0, 6);
        free(&handle).expect("free");
        assert_eq!(
            crate::object::<Widget>(&handle).expect_err("freed").code,
            crate::HANDLE_RELEASED
        );
    }

    #[test]
    fn the_thread_table_puts_gets_and_frees() {
        let handle = put(Arc::new(Widget(5))).expect("put");
        assert_eq!(get::<Widget>(&handle).expect("alive").0, 5);
        free(&handle).expect("free");
        assert!(get::<Widget>(&handle).is_err());
    }
}
