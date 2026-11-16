//! Sparse line index.
//!
//! Only the byte offset of every [`STRIDE`]-th line start is stored, so a
//! file with 10 million lines costs about 1.25 MB of index. Reading a line
//! means seeking to the nearest checkpoint and scanning at most
//! `STRIDE - 1` newlines forward.

use crate::encoding::TextEncoding;

/// Lines per checkpoint (and per cache block).
pub const STRIDE: u64 = 64;

#[derive(Clone, Debug)]
pub struct LineIndex {
    enc: TextEncoding,
    /// Offset where line 0 starts (after a BOM, or after a skipped prefix).
    base: u64,
    /// `checkpoints[k]` = start offset of line `k * STRIDE`.
    checkpoints: Vec<u64>,
    /// Number of newline terminators seen.
    newlines: u64,
    /// Start offset of the line after the last newline.
    last_start: u64,
    /// Bytes scanned so far (absolute end offset).
    scanned: u64,
}

impl LineIndex {
    pub fn new(enc: TextEncoding, base: u64) -> Self {
        LineIndex { enc, base, checkpoints: vec![base], newlines: 0, last_start: base, scanned: base }
    }

    pub fn encoding(&self) -> TextEncoding {
        self.enc
    }
    pub fn base(&self) -> u64 {
        self.base
    }
    pub fn scanned(&self) -> u64 {
        self.scanned
    }
    /// Lines terminated by a newline.
    pub fn complete_lines(&self) -> u64 {
        self.newlines
    }
    /// True if bytes after the last newline form an unterminated line.
    pub fn has_partial(&self) -> bool {
        self.last_start < self.scanned
    }
    /// Lines to display (complete lines plus a trailing partial line).
    pub fn line_count(&self) -> u64 {
        self.newlines + self.has_partial() as u64
    }
    /// Approximate heap use in bytes.
    pub fn heap_bytes(&self) -> usize {
        self.checkpoints.capacity() * 8
    }

    /// Feeds bytes that start exactly at [`scanned`](Self::scanned).
    /// Only a unit-aligned prefix is consumed; returns bytes consumed.
    pub fn feed(&mut self, buf: &[u8]) -> usize {
        let unit = self.enc.unit();
        let n = buf.len() - buf.len() % unit;
        let buf = &buf[..n];
        let off = self.scanned;
        let (cps, nl, last) = (&mut self.checkpoints, &mut self.newlines, &mut self.last_start);
        self.enc.scan_newlines(buf, off, |start| {
            *nl += 1;
            *last = start;
            if *nl % STRIDE == 0 {
                cps.push(start);
            }
        });
        self.scanned += n as u64;
        n
    }

    /// Byte range of the cache block `block` (lines `block*STRIDE ..`).
    /// The end is exact for blocks followed by another checkpoint and
    /// [`scanned`](Self::scanned) for the last block.
    pub fn block_range(&self, block: u64) -> Option<(u64, u64)> {
        let start = *self.checkpoints.get(block as usize)?;
        let end = self.checkpoints.get(block as usize + 1).copied().unwrap_or(self.scanned);
        Some((start, end))
    }

    /// True if every line of `block` is complete, so its content can no
    /// longer change while the file only grows.
    pub fn block_complete(&self, block: u64) -> bool {
        (block + 1) * STRIDE <= self.newlines
    }

    pub fn block_count(&self) -> u64 {
        self.checkpoints.len() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index_of(text: &[u8], chunk: usize) -> LineIndex {
        let mut ix = LineIndex::new(TextEncoding::Utf8, 0);
        let mut pos = 0;
        while pos < text.len() {
            let end = (pos + chunk).min(text.len());
            pos += ix.feed(&text[pos..end]);
        }
        ix
    }

    #[test]
    fn counts_lines_and_partial() {
        let ix = index_of(b"a\nb\nc", 2);
        assert_eq!(ix.complete_lines(), 2);
        assert!(ix.has_partial());
        assert_eq!(ix.line_count(), 3);
        let ix = index_of(b"a\nb\n", 3);
        assert_eq!(ix.line_count(), 2);
        let ix = index_of(b"", 3);
        assert_eq!(ix.line_count(), 0);
    }

    #[test]
    fn checkpoints_every_stride() {
        let mut text = Vec::new();
        for i in 0..200 {
            text.extend_from_slice(format!("line {i}\n").as_bytes());
        }
        let ix = index_of(&text, 7);
        assert_eq!(ix.line_count(), 200);
        assert_eq!(ix.block_count(), 4); // lines 0, 64, 128, 192
        let (s, _) = ix.block_range(1).unwrap();
        assert!(text[s as usize..].starts_with(b"line 64\n"));
        assert!(ix.block_complete(2));
        assert!(!ix.block_complete(3));
    }
}
