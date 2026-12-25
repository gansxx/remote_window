//! Pure-Win32 clipboard access plus UTF-8 chunking, reassembly, and SHA-256 anti-echo sync state.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const MAX_CLIPBOARD_BYTES: usize = 64 * 1024;
pub const CLIPBOARD_CHUNK_BYTES: usize = 960;

/// Computes SHA-256 digest of a UTF-8 string for echo suppression.
pub fn clipboard_hash(text: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hasher.finalize().into()
}

/// Splits UTF-8 text (clamped to `MAX_CLIPBOARD_BYTES` on a valid char boundary) into `CLIPBOARD_CHUNK_BYTES` chunks.
pub fn split_clipboard_chunks(text: &str) -> Vec<(u16, u16, Vec<u8>)> {
    let bytes = text.as_bytes();
    let clamped_len = if bytes.len() <= MAX_CLIPBOARD_BYTES {
        bytes.len()
    } else {
        let mut idx = MAX_CLIPBOARD_BYTES;
        while idx > 0 && !text.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
    };
    let slice = &bytes[..clamped_len];
    if slice.is_empty() {
        return vec![(0, 1, Vec::new())];
    }
    let chunks: Vec<&[u8]> = slice.chunks(CLIPBOARD_CHUNK_BYTES).collect();
    let total = chunks.len().min(u16::MAX as usize) as u16;
    chunks
        .into_iter()
        .take(total as usize)
        .enumerate()
        .map(|(i, c)| (i as u16, total, c.to_vec()))
        .collect()
}

/// Tracks sequence number and last synced SHA-256 hash to prevent bidirectional clipboard echo loops.
pub struct ClipboardSyncState {
    last_seq: u32,
    last_synced_hash: Option<[u8; 32]>,
    next_transfer_id: u32,
    pub sync_count: u64,
}

impl Default for ClipboardSyncState {
    fn default() -> Self {
        Self::new()
    }
}

impl ClipboardSyncState {
    pub fn new() -> Self {
        Self {
            last_seq: get_clipboard_sequence_number(),
            last_synced_hash: None,
            next_transfer_id: 1,
            sync_count: 0,
        }
    }

    pub fn next_transfer_id(&mut self) -> u32 {
        let id = self.next_transfer_id;
        self.next_transfer_id = self.next_transfer_id.wrapping_add(1).max(1);
        id
    }

    /// Checks whether the local OS clipboard changed since last poll and differs from `last_synced_hash`.
    /// Returns `Some(text)` if it should be pushed to the remote peer.
    pub fn poll_local_change(&mut self) -> Option<String> {
        let seq = get_clipboard_sequence_number();
        if seq == self.last_seq {
            return None;
        }
        self.last_seq = seq;
        let text = read_clipboard_text()?;
        if text.is_empty() {
            return None;
        }
        let hash = clipboard_hash(&text);
        if self.last_synced_hash == Some(hash) {
            return None;
        }
        self.last_synced_hash = Some(hash);
        self.sync_count += 1;
        Some(text)
    }

    /// Records a local text explicitly sent by the app (suppresses duplicate echo).
    pub fn mark_sent(&mut self, text: &str) {
        self.last_synced_hash = Some(clipboard_hash(text));
        self.last_seq = get_clipboard_sequence_number();
        self.sync_count += 1;
    }

    /// Applies text received from the remote peer, updating anti-echo hash before writing OS clipboard.
    pub fn apply_remote(&mut self, text: &str) -> bool {
        let hash = clipboard_hash(text);
        if self.last_synced_hash == Some(hash) {
            return false;
        }
        self.last_synced_hash = Some(hash);
        let ok = write_clipboard_text(text);
        self.last_seq = get_clipboard_sequence_number();
        if ok {
            self.sync_count += 1;
        }
        ok
    }
}

/// Reassembles multi-chunk clipboard transfers arriving via `ControlCmd::ClipboardChunk`.
pub struct ClipboardReassembler {
    active_transfer_id: Option<u32>,
    total_chunks: u16,
    chunks: BTreeMap<u16, Vec<u8>>,
}

impl Default for ClipboardReassembler {
    fn default() -> Self {
        Self::new()
    }
}

impl ClipboardReassembler {
    pub fn new() -> Self {
        Self {
            active_transfer_id: None,
            total_chunks: 0,
            chunks: BTreeMap::new(),
        }
    }

    /// Inserts a chunk and returns the complete UTF-8 string once all chunks arrive.
    pub fn push_chunk(
        &mut self,
        transfer_id: u32,
        chunk_idx: u16,
        total_chunks: u16,
        data: Vec<u8>,
    ) -> Option<String> {
        if total_chunks == 0 || chunk_idx >= total_chunks {
            return None;
        }
        if self.active_transfer_id != Some(transfer_id) || self.total_chunks != total_chunks {
            self.active_transfer_id = Some(transfer_id);
            self.total_chunks = total_chunks;
            self.chunks.clear();
        }
        self.chunks.insert(chunk_idx, data);
        if self.chunks.len() == total_chunks as usize {
            let mut full = Vec::new();
            for idx in 0..total_chunks {
                if let Some(part) = self.chunks.get(&idx) {
                    full.extend_from_slice(part);
                }
            }
            self.active_transfer_id = None;
            self.total_chunks = 0;
            self.chunks.clear();
            return String::from_utf8(full).ok();
        }
        None
    }
}

#[cfg(windows)]
pub fn get_clipboard_sequence_number() -> u32 {
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

#[cfg(not(windows))]
pub fn get_clipboard_sequence_number() -> u32 {
    0
}

#[cfg(windows)]
pub fn read_clipboard_text() -> Option<String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;

    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() {
            return None;
        }
        if OpenClipboard(HWND::default()).is_err() {
            return None;
        }
        struct ClipGuard;
        impl Drop for ClipGuard {
            fn drop(&mut self) {
                unsafe {
                    let _ = CloseClipboard();
                }
            }
        }
        let _guard = ClipGuard;

        let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
        let hglobal = windows::Win32::Foundation::HGLOBAL(handle.0);
        let size_bytes = GlobalSize(hglobal);
        if size_bytes < 2 {
            return None;
        }
        let ptr = GlobalLock(hglobal) as *const u16;
        if ptr.is_null() {
            return None;
        }
        let max_u16 = (size_bytes / 2).min((MAX_CLIPBOARD_BYTES * 2) + 1);
        let slice = std::slice::from_raw_parts(ptr, max_u16);
        let nul_pos = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        let text = String::from_utf16_lossy(&slice[..nul_pos]);
        let _ = GlobalUnlock(hglobal);
        Some(text)
    }
}

#[cfg(not(windows))]
pub fn read_clipboard_text() -> Option<String> {
    None
}

#[cfg(windows)]
pub fn write_clipboard_text(text: &str) -> bool {
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };

    const CF_UNICODETEXT: u32 = 13;
    let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = utf16.len() * 2;

    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return false;
        }
        struct ClipGuard;
        impl Drop for ClipGuard {
            fn drop(&mut self) {
                unsafe {
                    let _ = CloseClipboard();
                }
            }
        }
        let _guard = ClipGuard;

        if EmptyClipboard().is_err() {
            return false;
        }
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
            return false;
        };
        let dst = GlobalLock(hmem) as *mut u16;
        if dst.is_null() {
            let _ = GlobalFree(hmem);
            return false;
        }
        std::ptr::copy_nonoverlapping(utf16.as_ptr(), dst, utf16.len());
        let _ = GlobalUnlock(hmem);

        if SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)).is_err() {
            let _ = GlobalFree(hmem);
            return false;
        }
        true
    }
}

#[cfg(not(windows))]
pub fn write_clipboard_text(_text: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_chunk_split_and_reassemble_unicode() {
        let sample = "Hello 远程桌面 🚀 ".repeat(180);
        let chunks = split_clipboard_chunks(&sample);
        assert!(chunks.len() > 2, "expected multi-chunk clipboard payload");
        let mut r = ClipboardReassembler::new();
        let mut out = None;
        for (idx, total, data) in chunks.into_iter().rev() {
            if let Some(s) = r.push_chunk(42, idx, total, data) {
                out = Some(s);
            }
        }
        assert_eq!(out.as_deref(), Some(sample.as_str()));
    }

    #[test]
    fn clipboard_hash_detects_identical_text() {
        let h1 = clipboard_hash("abc");
        let h2 = clipboard_hash("abc");
        let h3 = clipboard_hash("def");
        assert_eq!(h1, h2);
        assert_ne!(h1, h3);
    }
}
