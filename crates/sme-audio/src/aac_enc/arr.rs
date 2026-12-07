// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! Fixed-size arrays whose indexing never panics (the pattern of `ac3::encoder`'s `Arr`): an index past the end
//! reads or writes a spare element, a range past the end gives an empty slice. The encoder's loops stay in bounds by
//! construction (band counts come from FFmpeg's tables); this keeps a slip from turning into a panic.

use std::ops::{Index, IndexMut, Range, RangeFrom, RangeTo};

/// `N` values of `T` plus a spare.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Arr<T: Copy, const N: usize> {
    items: [T; N],
    spare: T,
}

impl<T: Copy, const N: usize> Arr<T, N> {
    /// All elements set to `value`.
    pub(crate) fn new(value: T) -> Self {
        Self {
            items: [value; N],
            spare: value,
        }
    }

    /// The elements as a slice.
    pub(crate) fn as_slice(&self) -> &[T] {
        &self.items
    }

    /// The elements as a mutable slice.
    pub(crate) fn as_mut_slice(&mut self) -> &mut [T] {
        &mut self.items
    }

    /// Iterates over the elements.
    pub(crate) fn iter(&self) -> std::slice::Iter<'_, T> {
        self.items.iter()
    }

    /// Iterates mutably over the elements.
    pub(crate) fn iter_mut(&mut self) -> std::slice::IterMut<'_, T> {
        self.items.iter_mut()
    }

    /// Sets every element to `value`.
    pub(crate) fn fill(&mut self, value: T) {
        self.items.fill(value);
    }
}

impl<T: Copy + Default, const N: usize> Default for Arr<T, N> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: Copy + Default, const N: usize> From<[T; N]> for Arr<T, N> {
    fn from(items: [T; N]) -> Self {
        Self {
            items,
            spare: T::default(),
        }
    }
}

impl<T: Copy, const N: usize> Index<usize> for Arr<T, N> {
    type Output = T;

    fn index(&self, i: usize) -> &T {
        self.items.get(i).unwrap_or(&self.spare)
    }
}

impl<T: Copy, const N: usize> IndexMut<usize> for Arr<T, N> {
    fn index_mut(&mut self, i: usize) -> &mut T {
        let Self { items, spare } = self;
        items.get_mut(i).unwrap_or(spare)
    }
}

impl<T: Copy, const N: usize> Index<Range<usize>> for Arr<T, N> {
    type Output = [T];

    fn index(&self, r: Range<usize>) -> &[T] {
        self.items.get(r).unwrap_or(&[])
    }
}

impl<T: Copy, const N: usize> IndexMut<Range<usize>> for Arr<T, N> {
    fn index_mut(&mut self, r: Range<usize>) -> &mut [T] {
        self.items.get_mut(r).unwrap_or(&mut [])
    }
}

impl<T: Copy, const N: usize> Index<RangeFrom<usize>> for Arr<T, N> {
    type Output = [T];

    fn index(&self, r: RangeFrom<usize>) -> &[T] {
        self.items.get(r).unwrap_or(&[])
    }
}

impl<T: Copy, const N: usize> IndexMut<RangeFrom<usize>> for Arr<T, N> {
    fn index_mut(&mut self, r: RangeFrom<usize>) -> &mut [T] {
        self.items.get_mut(r).unwrap_or(&mut [])
    }
}

impl<T: Copy, const N: usize> Index<RangeTo<usize>> for Arr<T, N> {
    type Output = [T];

    fn index(&self, r: RangeTo<usize>) -> &[T] {
        self.items.get(r).unwrap_or(&[])
    }
}

impl<T: Copy, const N: usize> IndexMut<RangeTo<usize>> for Arr<T, N> {
    fn index_mut(&mut self, r: RangeTo<usize>) -> &mut [T] {
        self.items.get_mut(r).unwrap_or(&mut [])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_of_range_uses_the_spare_and_empty_slices() {
        let mut a: Arr<i32, 4> = Arr::new(0);
        a[2] = 5;
        a[9] = 7;
        assert_eq!(a.as_slice(), &[0, 0, 5, 0]);
        assert!(a[3..9].is_empty());
        assert_eq!(&a[1..3], &[0, 5]);
        assert!(a[5..].is_empty());
    }
}
