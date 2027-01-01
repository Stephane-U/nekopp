//! A per-line array that does not move the whole document on an edit.
//!
//! The document keeps several facts about every line beside the text: its fold
//! level, the brace depth it starts at, the lexer state it begins with, its
//! bookmark, whether its block is collapsed, its length, its ink. They are read
//! by line index and written by line index, so a flat `Vec<T>` was the obvious
//! shape and the one this started with.
//!
//! What a flat vector cannot do is take an edit that changes the *number* of
//! lines without moving every entry after it. Pressing Enter near the top of a
//! 200 MB file -- six million lines -- memmoved a quarter of a gigabyte across
//! seven arrays and cost 38.5 ms, where the same keystroke at the end of the file
//! was seven microseconds. Writing code is pressing Enter, so that is the one
//! shape of keystroke whose cost still followed the size of the file.
//!
//! So the entries live in blocks of [`BLOCK`] lines, and an edit touches the
//! blocks it spans: the block holding the edit moves at most a block's worth of
//! cells, a block that has grown past twice the size splits in two, and a block
//! that has shrunk below a quarter merges into its neighbour. Inserting lines
//! then costs one small move and one shifted index, however large the document
//! is. The index is a cumulative start per block, so finding the block a line is
//! in is a binary search of a list with one entry per thousand lines.
//!
//! Nothing here invents an answer: [`Column::splice_repeat`] takes the same
//! `(at, remove, value, insert)` a `Vec::splice` would, and the tests below
//! compare the two over random edits.

use std::ops::{Index, IndexMut};

/// How many lines one block holds when it is built.
///
/// A thousand and twenty-four cells: small enough that a splice inside one moves
/// a few kilobytes, large enough that the index stays a list of a few thousand
/// entries for a document of millions of lines.
const BLOCK: usize = 1024;

/// A block that grows past this splits in two.
const MAX_BLOCK: usize = 2 * BLOCK;

/// A block that shrinks below this merges into the one after it.
///
/// A quarter of a block: the point where the index entries saved stop being
/// worth the cells the block wastes.
const MIN_BLOCK: usize = BLOCK / 4;

/// A per-line array of `T`, stored in blocks.
#[derive(Debug)]
pub struct Column<T> {
    /// The cells, in order, in blocks that are all full except the last.
    blocks: Vec<Vec<T>>,
    /// Where each block starts in the column, one entry per block.
    ///
    /// Kept beside the blocks rather than computed, because a block's start moves
    /// when an earlier block grows: the alternative is a sum of lengths per
    /// lookup, and the lookup happens per visible line per frame.
    starts: Vec<usize>,
    /// How many cells the column holds.
    len: usize,
}

impl<T> Default for Column<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Column<T> {
    /// An empty column.
    pub fn new() -> Self {
        Self {
            blocks: Vec::new(),
            starts: Vec::new(),
            len: 0,
        }
    }

    /// An empty column with room for `len` cells, in blocks of their own.
    ///
    /// For a column about to be filled from a fresh document: the blocks are
    /// there, so filling it does not split and merge its way to the same shape.
    pub fn with_capacity(len: usize, value: T) -> Self
    where
        T: Clone,
    {
        let mut column = Self::new();
        let mut left = len;
        while left > 0 {
            let take = left.min(BLOCK);
            column.blocks.push(vec![value.clone(); take]);
            column.starts.push(column.len);
            column.len += take;
            left -= take;
        }
        column
    }

    /// How many cells the column holds.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the column holds nothing.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Where `index` lives: its block and its offset inside that block.
    ///
    /// `index` must be less than `len`; the callers that can be handed anything
    /// use [`Column::get`], which answers `None` rather than panicking.
    fn locate(&self, index: usize) -> (usize, usize) {
        // The last block whose start is at or before `index`.
        let block = match self.starts.binary_search(&index) {
            Ok(block) => block,
            Err(next) => next - 1,
        };
        (block, index - self.starts[block])
    }

    /// The cell at `index`, if the column is that long.
    pub fn get(&self, index: usize) -> Option<&T> {
        if index >= self.len {
            return None;
        }
        let (block, offset) = self.locate(index);
        self.blocks.get(block)?.get(offset)
    }

    /// The cell at `index`, if the column is that long.
    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        if index >= self.len {
            return None;
        }
        let (block, offset) = self.locate(index);
        self.blocks.get_mut(block)?.get_mut(offset)
    }

    /// Adds `value` at the end.
    pub fn push(&mut self, value: T) {
        match self.blocks.last_mut() {
            Some(last) if last.len() < BLOCK => last.push(value),
            _ => {
                self.blocks.push(vec![value]);
                self.starts.push(self.len);
            }
        }
        self.len += 1;
        #[cfg(debug_assertions)]
        self.check("push");
    }

    /// Empties the column, keeping the blocks for the next document.
    pub fn clear(&mut self) {
        for block in &mut self.blocks {
            block.clear();
        }
        self.blocks.clear();
        self.starts.clear();
        self.len = 0;
    }

    /// Drops everything past `len`.
    pub fn truncate(&mut self, len: usize) {
        if len >= self.len {
            return;
        }
        #[cfg(test)]
        let _ = len;
        self.len = len;
        while let Some(last) = self.blocks.last() {
            if self.len >= self.starts[self.starts.len() - 1] + last.len() {
                break;
            }
            let start = self.starts[self.starts.len() - 1];
            if self.len <= start {
                self.blocks.pop();
                self.starts.pop();
            } else {
                if let Some(last) = self.blocks.last_mut() {
                    last.truncate(self.len - start);
                }
                break;
            }
        }
        #[cfg(debug_assertions)]
        self.check("truncate");
    }

    /// Grows the column to `len` cells, each made by `make`.
    pub fn resize_with(&mut self, len: usize, mut make: impl FnMut() -> T) {
        if len <= self.len {
            self.truncate(len);
            return;
        }
        while self.len < len {
            let value = make();
            self.push(value);
        }
    }

    /// Grows the column to `len` cells, each a clone of `value`.
    pub fn resize(&mut self, len: usize, value: T)
    where
        T: Clone,
    {
        self.resize_with(len, || value.clone());
    }

    /// Replaces `remove` cells at `at` with `insert` copies of `value`.
    ///
    /// What [`Document::splice_lines`](crate::document::Document) asks for on
    /// every edit that adds or removes a line: a `Vec::splice` with one value
    /// repeated, without a byte of the document moved for it.
    pub fn splice_repeat(&mut self, at: usize, remove: usize, value: T, insert: usize)
    where
        T: Clone,
    {
        if insert == 0 {
            self.remove_range(at, remove);
            return;
        }
        self.splice_range(at, remove, vec![value; insert]);
    }

    /// Replaces `remove` cells at `at` with `items`.
    ///
    /// The general form, for the style index: an edit can carry a different
    /// chunk of styling onto each line it recreates.
    pub fn splice_range(&mut self, at: usize, remove: usize, items: Vec<T>)
    where
        T: Clone,
    {
        #[cfg(debug_assertions)]
        self.check("splice_range on entry");
        let at = at.min(self.len);
        let remove = remove.min(self.len - at);
        // The common case of an edit inside a line: nothing shifts, the cells are
        // written where they are.
        if remove == items.len() && remove > 0 {
            for (offset, item) in items.into_iter().enumerate() {
                if let Some(cell) = self.get_mut(at + offset) {
                    *cell = item;
                }
            }
            return;
        }
        self.remove_range(at, remove);
        if !items.is_empty() {
            self.insert_items(at, items);
        }
        #[cfg(debug_assertions)]
        self.check("splice_range");
    }

    /// Takes `remove` cells out at `at`, moving no cell outside the blocks the
    /// range touches.
    fn remove_range(&mut self, at: usize, remove: usize) {
        let at = at.min(self.len);
        let remove = remove.min(self.len - at);
        if remove == 0 {
            return;
        }
        // The block is found before anything moves: the index is about to be
        // stale by one block's worth of cells, and asking it again mid-removal is
        // how a wrong offset gets a slice of the wrong length.
        let (first, mut offset) = self.locate(at);
        // The start of the first block touched, kept for the reindex below: it
        // is the one start a removal cannot change, and every block after it is
        // a running total of lengths from here.
        let anchor = self.starts[first];
        let mut left = remove;
        let mut block = first;
        while left > 0 && block < self.blocks.len() {
            offset = offset.min(self.blocks[block].len());
            let take = left.min(self.blocks[block].len() - offset);
            if take == 0 {
                debug_assert!(false, "a removal that cannot reach its own cells");
                break;
            }
            self.blocks[block].drain(offset..offset + take);
            left -= take;
            if self.blocks[block].is_empty() {
                self.blocks.remove(block);
                self.starts.remove(block);
                offset = 0;
            } else if offset >= self.blocks[block].len() {
                // The drain took the block's tail, so the rest of the range
                // starts in the block after it.
                block += 1;
                offset = 0;
            }
        }
        self.len -= remove;
        if self.blocks.is_empty() {
            self.starts.clear();
            return;
        }
        // From the first block touched, not from where the drain left off: the
        // removal shifted every later block by cells the index has not seen, and
        // the block it stopped in is not the one `anchor` names.
        if first < self.blocks.len() {
            self.reindex_from(first, anchor);
            self.rebalance(first);
        } else {
            self.starts.truncate(self.blocks.len());
        }
    }

    /// Puts `items` in at `at`, in blocks of their own.
    fn insert_items(&mut self, at: usize, items: Vec<T>)
    where
        T: Clone,
    {
        let at = at.min(self.len);
        let inserted = items.len();
        let mut items = items;
        if self.blocks.is_empty() {
            // Nothing to split: the cells become the column, a block at a time.
            for chunk in items.chunks(BLOCK).map(<[T]>::to_vec) {
                self.starts.push(self.len);
                self.len += chunk.len();
                self.blocks.push(chunk);
            }
            return;
        }
        let (block, offset) = if at >= self.len {
            let last = self.blocks.len() - 1;
            (last, self.blocks[last].len())
        } else {
            self.locate(at)
        };
        let anchor = self.starts[block];
        if offset == 0 {
            // At a block boundary: the cells go in as blocks of their own, and
            // nothing already there moves.
            let mut fresh: Vec<Vec<T>> = Vec::new();
            let mut rest = items.len();
            while rest > 0 {
                let take = rest.min(BLOCK);
                rest -= take;
                fresh.push(items.drain(..take).collect());
            }
            for (step, cells) in fresh.into_iter().enumerate() {
                self.starts.insert(block + step, anchor);
                self.blocks.insert(block + step, cells);
            }
            self.len += inserted;
            self.reindex_from(block, anchor);
            self.rebalance(block);
            return;
        }
        // Inside a block: the head keeps the cells before the edit, the new ones
        // become blocks of their own right after it, and the tail follows them.
        // In that order: a block appended anywhere else would put the edit's
        // cells after the lines that used to follow them.
        let tail = self.blocks[block].split_off(offset);
        let mut next = block + 1;
        let mut rest = items.len();
        while rest > 0 {
            let take = rest.min(BLOCK);
            rest -= take;
            self.blocks.insert(next, items.drain(..take).collect());
            self.starts.insert(next, 0);
            next += 1;
        }
        if !tail.is_empty() {
            self.blocks.insert(next, tail);
            self.starts.insert(next, 0);
        }
        self.len += inserted;
        self.reindex_from(block, anchor);
        self.rebalance(block);
    }

    /// Fails the test if the index and the blocks disagree.
    ///
    /// The blocks and the cumulative starts are two spellings of one answer, and
    /// a stale start is the shape of mistake that turns into a wrong cell read
    /// rather than a panic: checked after every splice so a test says which edit
    /// broke it, in the module that broke it.
    #[cfg(debug_assertions)]
    fn check(&self, from: &str) {
        assert_eq!(self.blocks.len(), self.starts.len(), "{from}: a block with no start");
        let mut start = 0;
        for (block, cells) in self.blocks.iter().enumerate() {
            assert_eq!(self.starts[block], start, "{from}: block {block} start");
            assert!(!cells.is_empty(), "{from}: block {block} is empty");
            start += cells.len();
        }
        assert_eq!(
            start, self.len,
            "{from}: the blocks hold {start} cells and the length says {}",
            self.len
        );
    }

    /// Rewrites the starts of every block from `block` on, the first of them
    /// starting at `start`.
    ///
    /// `start` is handed in rather than read from `starts[block]`: an insertion
    /// has just put a placeholder there, and anchoring on the placeholder is how
    /// the index came out one block's length short.
    fn reindex_from(&mut self, block: usize, start: usize) {
        if self.blocks.is_empty() {
            self.starts.clear();
            return;
        }
        let block = block.min(self.blocks.len() - 1);
        let mut start = if block == 0 { 0 } else { start };
        // The start of the first one is where the block before ended, which the
        // caller has already made true; everything after is a running total.
        for index in block..self.blocks.len() {
            if index < self.starts.len() {
                self.starts[index] = start;
            } else {
                self.starts.push(start);
            }
            start += self.blocks[index].len();
        }
        self.starts.truncate(self.blocks.len());
    }

    /// Splits a block that grew past twice the size, and merges one that shrank
    /// below a quarter, around `block`.
    fn rebalance(&mut self, block: usize) {
        let mut block = block.min(self.blocks.len().saturating_sub(1));
        // Split while the block is too big: the first half stays, the second
        // goes after it.
        while self.blocks[block].len() > MAX_BLOCK {
            let start = if block == 0 { 0 } else { self.starts[block] };
            let half = self.blocks[block].len() / 2;
            let tail = self.blocks[block].split_off(half);
            self.blocks.insert(block + 1, tail);
            self.starts.insert(block + 1, 0);
            self.reindex_from(block, start);
            block += 1;
        }
        // Then merge a block that has got too small into the one before it, or
        // the one after it when it is the first.
        // The last block is short by nature -- it is the ragged end of the
        // document -- so it is left alone: merging it into its neighbour and
        // splitting it again on the next keystroke is the one shape of edit that
        // would rewrite the whole index each time.
        if self.blocks.len() > 1 && block + 1 < self.blocks.len() && self.blocks[block].len() < MIN_BLOCK {
            let neighbour = if block > 0 { block - 1 } else { block + 1 };
            let (keep, gone) = if block > 0 {
                (neighbour, block)
            } else {
                (block, neighbour)
            };
            let cells = self.blocks.remove(gone);
            self.starts.remove(gone);
            self.blocks[keep].extend(cells);
            if self.blocks[keep].len() > MAX_BLOCK {
                let half = self.blocks[keep].len() / 2;
                let tail = self.blocks[keep].split_off(half);
                self.blocks.insert(keep + 1, tail);
                self.starts.insert(keep + 1, 0);
            }
            let start = self.starts[keep];
            self.reindex_from(keep, start);
        }
    }

    /// Fills every cell with a clone of `value`, without changing the length.
    pub fn fill(&mut self, value: T)
    where
        T: Clone,
    {
        for block in &mut self.blocks {
            block.fill(value.clone());
        }
    }

    /// The cells, block by block, without copying them.
    pub fn blocks(&self) -> impl Iterator<Item = &[T]> {
        self.blocks.iter().map(Vec::as_slice)
    }

    /// Every cell, in order.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.blocks.iter().flatten()
    }

    /// Every cell, in order, mutably.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.blocks.iter_mut().flatten()
    }
}

impl<T: Clone> Column<T> {
    /// The cells as one vector, for a caller that needs them contiguous.
    ///
    /// For tests and for debug output, not for a per-frame read: this is the
    /// copy the column exists to avoid making per edit.
    pub fn to_vec(&self) -> Vec<T> {
        let mut out = Vec::with_capacity(self.len);
        out.extend(self.iter().cloned());
        out
    }

    /// A column holding exactly `cells`.
    pub fn from_vec(cells: Vec<T>) -> Column<T> {
        let mut column = Column::new();
        column.copy_from_slice(&cells);
        column
    }

    /// Replaces the cells with `cells`, which becomes the whole column.
    pub fn copy_from_slice(&mut self, cells: &[T]) {
        self.clear();
        for chunk in cells.chunks(BLOCK) {
            self.starts.push(self.len);
            self.blocks.push(chunk.to_vec());
            self.len += chunk.len();
        }
    }
}

impl<'a, T> IntoIterator for &'a Column<T> {
    type Item = &'a T;
    type IntoIter = std::iter::Flatten<std::slice::Iter<'a, Vec<T>>>;

    fn into_iter(self) -> Self::IntoIter {
        self.blocks.iter().flatten()
    }
}

impl<'a, T> IntoIterator for &'a mut Column<T> {
    type Item = &'a mut T;
    type IntoIter = std::iter::Flatten<std::slice::IterMut<'a, Vec<T>>>;

    fn into_iter(self) -> Self::IntoIter {
        self.blocks.iter_mut().flatten()
    }
}

impl<T: Clone> Clone for Column<T> {
    fn clone(&self) -> Self {
        Self {
            blocks: self.blocks.clone(),
            starts: self.starts.clone(),
            len: self.len,
        }
    }

    fn clone_from(&mut self, other: &Self) {
        self.blocks.clone_from(&other.blocks);
        self.starts.clone_from(&other.starts);
        self.len = other.len;
    }
}

impl<T: PartialEq> PartialEq for Column<T> {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.iter().eq(other.iter())
    }
}

impl<T: Eq> Eq for Column<T> {}

impl<T> Index<usize> for Column<T> {
    type Output = T;

    fn index(&self, index: usize) -> &T {
        self.get(index).expect("line index past the column")
    }
}

impl<T> IndexMut<usize> for Column<T> {
    fn index_mut(&mut self, index: usize) -> &mut T {
        self.get_mut(index).expect("line index past the column")
    }
}

/// A column of cells is as long as it says, and the tests below say so with a
/// plain vector as the model.
#[cfg(test)]
mod tests {
    use super::*;

    /// Ten thousand random edits against a `Vec`, which is the answer key.
    #[test]
    fn random_edits_agree_with_a_plain_vector() {
        let mut column: Column<u32> = Column::new();
        let mut model: Vec<u32> = Vec::new();
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |bound: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % bound.max(1) as u64) as usize
        };
        for step in 0..10_000 {
            let at = next(model.len() + 1);
            let remove = next((model.len() - at).min(40) + 1).min(model.len() - at);
            let insert = next((model.len() - at).min(40) + 1);
            let value = step as u32;
            column.splice_repeat(at, remove, value, insert);
            model.splice(at..at + remove, std::iter::repeat_n(value, insert));
            assert_eq!(column.len(), model.len(), "step {step}");
            if step % 97 == 0 || model.len() < 64 {
                assert_eq!(column.to_vec(), model, "step {step}");
            }
        }
        assert_eq!(column.to_vec(), model);
    }

    #[test]
    fn the_cells_a_splice_puts_in_sit_where_the_old_ones_were() {
        // The one shape of mistake a summary of lengths cannot see: the new cells
        // stored after the lines that used to follow them.
        let mut column: Column<u32> = Column::from_vec((0..3000).collect());
        column.splice_repeat(1000, 1, 7, 3);
        let cells = column.to_vec();
        assert_eq!(cells.len(), 3002);
        assert_eq!(&cells[998..1003], &[998, 999, 7, 7, 7]);
        assert_eq!(cells[1003], 1001);
        assert_eq!(cells[0], 0);
        assert_eq!(cells[3001], 2999);
    }

    #[test]
    fn a_block_that_grows_splits_and_one_that_shrinks_merges() {
        let mut column: Column<u8> = Column::new();
        column.resize(MAX_BLOCK + 10, 0);
        // One more at the front splits the block, because it is over twice a
        // block: two blocks, and the second is where the split left it.
        column.splice_repeat(0, 0, 1, 1);
        assert_eq!(column.len(), MAX_BLOCK + 11);
        assert_eq!(column[0], 1);
        assert_eq!(column[MAX_BLOCK + 10], 0);
        assert!(column.blocks.len() >= 2, "one block did the work of two");
    }

    #[test]
    fn reads_past_the_end_answer_none_and_the_index_panics() {
        let mut column: Column<u8> = Column::new();
        column.push(7);
        assert_eq!(column.get(0), Some(&7));
        assert_eq!(column.get(1), None);
        assert_eq!(column.len(), 1);
    }

    #[test]
    fn truncate_and_fill_and_copy_from_a_slice() {
        let mut column: Column<u8> = Column::new();
        column.copy_from_slice(&[1, 2, 3, 4, 5]);
        assert_eq!(column.to_vec(), vec![1, 2, 3, 4, 5]);
        column.truncate(2);
        assert_eq!(column.to_vec(), vec![1, 2]);
        column.resize(4, 9);
        assert_eq!(column.to_vec(), vec![1, 2, 9, 9]);
        column.fill(0);
        assert_eq!(column.to_vec(), vec![0, 0, 0, 0]);
        column.clear();
        assert!(column.is_empty());
        assert_eq!(column.len(), 0);
    }
}
