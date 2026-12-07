// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Opaque handles (ABI-01). A handle the caller sees is a pointer-sized **id**, never an address: the object lives in
//! a [`HandleTable`] behind an `Arc`, and every call looks the id up. So a freed, foreign or forged handle is a normal
//! `SME_ERR_INVALID_HANDLE` in every build (not undefined behaviour), a call in flight keeps its object alive while
//! another thread frees the handle, and ids are never reused (no ABA). Cost: one mutex and one hash lookup per call;
//! a hot function may move to a cheaper table with a benchmark (code-style.md, "Benchmarks before cleverness").
//!
//! Every handle type copies this pattern: an opaque marker type for the pointer in signatures (`SmeContext`), a
//! private data type, one static table.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// The next id for any handle type; starts at 1 so no handle is null. Shared by all tables, so an id of one type is
/// never valid in another. A 64-bit counter does not wrap in practice (centuries at one handle per nanosecond).
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Live objects of one handle type by id.
pub(crate) struct HandleTable<T> {
    live: Mutex<Option<HashMap<usize, Arc<T>>>>,
}

impl<T> HandleTable<T> {
    /// An empty table (usable in a `static`).
    pub(crate) const fn new() -> Self {
        Self { live: Mutex::new(None) }
    }

    /// Stores `value` and returns its new id; `None` when the id no longer fits a pointer (after 2^32 creations on a
    /// 32-bit target). `make` gets the id, so an object can know its own id.
    pub(crate) fn insert(&self, make: impl FnOnce(usize) -> T) -> Option<usize> {
        let id = usize::try_from(NEXT_ID.fetch_add(1, Ordering::Relaxed)).ok()?;
        let value = Arc::new(make(id));
        self.lock().get_or_insert_with(HashMap::new).insert(id, value);
        Some(id)
    }

    /// The object for `id`, or `None` for an id that was never issued by this table or was already removed.
    pub(crate) fn get(&self, id: usize) -> Option<Arc<T>> {
        self.lock().as_ref()?.get(&id).cloned()
    }

    /// Removes `id`; `false` when it was not live (double free, foreign handle). The object is dropped when the last
    /// call still using it returns.
    pub(crate) fn remove(&self, id: usize) -> bool {
        self.lock().as_mut().is_some_and(|live| live.remove(&id).is_some())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<HashMap<usize, Arc<T>>>> {
        // A panic while the lock was held cannot leave the map half-updated (each operation is one map call), so a
        // poisoned lock is still consistent.
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The handle pointer the caller sees for `id`. It carries no provenance and is never dereferenced.
pub(crate) fn to_pointer<M>(id: usize) -> *mut M {
    std::ptr::without_provenance_mut(id)
}

/// The id inside a handle pointer the caller passed back.
pub(crate) fn from_pointer<M>(handle: *const M) -> usize {
    handle.addr()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_get_remove_round_trips() {
        let table = HandleTable::<u32>::new();
        let id = table.insert(|_| 7).expect("fresh id space");
        assert_eq!(table.get(id).as_deref(), Some(&7));
        assert!(table.remove(id));
        assert!(table.get(id).is_none());
        assert!(
            !table.remove(id),
            "a second remove is a double free and must be refused"
        );
    }

    #[test]
    fn ids_are_not_reused() {
        let table = HandleTable::<()>::new();
        let first = table.insert(|_| ()).expect("fresh id space");
        assert!(table.remove(first));
        let second = table.insert(|_| ()).expect("fresh id space");
        assert_ne!(first, second);
    }

    #[test]
    fn id_of_another_table_is_unknown() {
        let a = HandleTable::<()>::new();
        let b = HandleTable::<()>::new();
        let id = a.insert(|_| ()).expect("fresh id space");
        assert!(b.get(id).is_none());
        assert!(!b.remove(id));
    }

    #[test]
    fn object_outlives_remove_while_in_use() {
        let table = HandleTable::<String>::new();
        let id = table.insert(|_| "kept".to_owned()).expect("fresh id space");
        let in_use = table.get(id).expect("live");
        assert!(table.remove(id));
        assert_eq!(*in_use, "kept");
    }
}
