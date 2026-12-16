//! Interrupt-shared static byte buffer backed by `UnsafeCell<MaybeUninit<[u8; N]>>`.
//!
//! Allows single-core STM32 thread mode and priority-0 `TIM1_CC` ISRs to share static
//! `NOLOAD` SRAM/CCMRAM buffers via volatile byte accesses without creating overlapping
//! `&mut [u8]` references.

use core::cell::UnsafeCell;
use core::marker::PhantomData;
use core::mem::MaybeUninit;

use crate::memory_map::SRAM1_DAT_SIZE;

/// Interrupt-shared, `#[repr(transparent)]` static byte buffer.
#[repr(transparent)]
pub struct SharedBuffer<const N: usize>(UnsafeCell<MaybeUninit<[u8; N]>>);

// SAFETY: Concurrent access between single-core thread mode and ISRs is synchronized
// explicitly via volatile byte accesses, atomic Mailbox handshakes, or masked IRQs.
unsafe impl<const N: usize> Sync for SharedBuffer<N> {}

/// Canonical 64 KB `DAT_BUFFER` type (`SRAM1_DAT_SIZE == 65_536`).
pub type DatBuffer = SharedBuffer<SRAM1_DAT_SIZE>;

/// Bounded read-only volatile view over the first `len` bytes of a [`SharedBuffer`].
#[derive(Clone, Copy)]
pub struct SharedPrefix<'a> {
    ptr: *const u8,
    len: usize,
    _lifetime: PhantomData<&'a ()>,
}

impl<const N: usize> SharedBuffer<N> {
    /// Zero-initialized `const` constructor for deterministic host tests.
    pub const fn zeroed() -> Self {
        Self(UnsafeCell::new(MaybeUninit::new([0u8; N])))
    }

    /// Uninitialized `const` constructor for `NOLOAD` linker statics (0 bytes in Flash).
    ///
    /// # Safety
    /// Caller must ensure either that the static resides in hardware RAM where every byte
    /// holds a valid bit pattern (e.g. STM32 `NOLOAD` SRAM/CCMRAM), or that every byte is
    /// written before it is read.
    pub const unsafe fn uninit() -> Self {
        Self(UnsafeCell::new(MaybeUninit::uninit()))
    }

    #[inline(always)]
    pub const fn len(&self) -> usize {
        N
    }

    #[inline(always)]
    pub const fn is_empty(&self) -> bool {
        N == 0
    }

    /// Raw read pointer for hardware DMA, Flash programming, or linker retention.
    #[inline(always)]
    pub fn as_ptr(&self) -> *const u8 {
        self.0.get() as *const u8
    }

    /// Raw write pointer for hardware DMA or linker retention.
    #[inline(always)]
    pub fn as_mut_ptr(&self) -> *mut u8 {
        self.0.get() as *mut u8
    }

    /// Bounds-checked volatile byte read (panics if `index >= N`).
    #[inline]
    pub fn read_at(&self, index: usize) -> u8 {
        assert!(index < N);
        // SAFETY: `index < N` verified above; volatile avoids aliasing UB with ISRs.
        unsafe { core::ptr::read_volatile(self.as_ptr().add(index)) }
    }

    /// Bounds-checked volatile byte write (panics if `index >= N`).
    #[inline]
    pub fn write_at(&self, index: usize, value: u8) {
        assert!(index < N);
        // SAFETY: `index < N` verified above; volatile avoids aliasing UB with ISRs.
        unsafe { core::ptr::write_volatile(self.as_mut_ptr().add(index), value) }
    }

    /// Volatile block read from `offset..offset + dst.len()` (panics if out of range).
    pub fn read_slice(&self, offset: usize, dst: &mut [u8]) {
        assert!(offset.checked_add(dst.len()).is_some_and(|end| end <= N));
        let base = self.as_ptr();
        for (i, slot) in dst.iter_mut().enumerate() {
            // SAFETY: Range checked above; volatile avoids aliasing UB with ISRs.
            *slot = unsafe { core::ptr::read_volatile(base.add(offset + i)) };
        }
    }

    /// Volatile block write into `offset..offset + src.len()` (panics if out of range).
    pub fn write_slice(&self, offset: usize, src: &[u8]) {
        assert!(offset.checked_add(src.len()).is_some_and(|end| end <= N));
        let base = self.as_mut_ptr();
        for (i, &b) in src.iter().enumerate() {
            // SAFETY: Range checked above; volatile avoids aliasing UB with ISRs.
            unsafe { core::ptr::write_volatile(base.add(offset + i), b) };
        }
    }

    /// Returns a bounded read-only volatile view of `0..len` (panics if `len > N`).
    #[inline]
    pub fn prefix(&self, len: usize) -> SharedPrefix<'_> {
        assert!(len <= N);
        SharedPrefix {
            ptr: self.as_ptr(),
            len,
            _lifetime: PhantomData,
        }
    }
}

impl SharedBuffer<SRAM1_DAT_SIZE> {
    /// Safe, branchless volatile read for `TIM1_CC` `on_read_fast`.
    ///
    /// Every `u16` (`0..=65_535`) is strictly `< SRAM1_DAT_SIZE` (`65_536`), so LLVM lowers
    /// this to a single `ldrb` with zero runtime bounds check.
    #[inline(always)]
    pub fn read_u16(&self, index: u16) -> u8 {
        // SAFETY: `index as usize <= 65_535 < 65_536 == SRAM1_DAT_SIZE`.
        unsafe { core::ptr::read_volatile(self.as_ptr().add(index as usize)) }
    }

    /// Safe, branchless volatile write for `TIM1_CC` `on_write`.
    ///
    /// Every `u16` (`0..=65_535`) is strictly `< SRAM1_DAT_SIZE` (`65_536`), so LLVM lowers
    /// this to a single `strb` with zero runtime bounds check.
    #[inline(always)]
    pub fn write_u16(&self, index: u16, value: u8) {
        // SAFETY: `index as usize <= 65_535 < 65_536 == SRAM1_DAT_SIZE`.
        unsafe { core::ptr::write_volatile(self.as_mut_ptr().add(index as usize), value) }
    }
}

/// Unified byte destination for `FatVolume::read_file`.
pub trait ByteSink {
    fn capacity(&self) -> usize;
    fn write_chunk(&mut self, offset: usize, src: &[u8]);
}

impl ByteSink for &mut [u8] {
    #[inline(always)]
    fn capacity(&self) -> usize {
        self.len()
    }

    #[inline(always)]
    fn write_chunk(&mut self, offset: usize, src: &[u8]) {
        self[offset..offset + src.len()].copy_from_slice(src);
    }
}

impl<const N: usize> ByteSink for &mut [u8; N] {
    #[inline(always)]
    fn capacity(&self) -> usize {
        N
    }

    #[inline(always)]
    fn write_chunk(&mut self, offset: usize, src: &[u8]) {
        self[offset..offset + src.len()].copy_from_slice(src);
    }
}

impl<const N: usize> ByteSink for &SharedBuffer<N> {
    #[inline(always)]
    fn capacity(&self) -> usize {
        N
    }

    #[inline(always)]
    fn write_chunk(&mut self, offset: usize, src: &[u8]) {
        self.write_slice(offset, src);
    }
}

/// Unified byte source for `upd::validate_upd`.
pub trait ByteSource {
    fn byte_len(&self) -> usize;
    fn read_chunk(&self, offset: usize, dst: &mut [u8]);
}

impl ByteSource for &[u8] {
    #[inline(always)]
    fn byte_len(&self) -> usize {
        self.len()
    }

    #[inline(always)]
    fn read_chunk(&self, offset: usize, dst: &mut [u8]) {
        dst.copy_from_slice(&self[offset..offset + dst.len()]);
    }
}

impl<const N: usize> ByteSource for &[u8; N] {
    #[inline(always)]
    fn byte_len(&self) -> usize {
        N
    }

    #[inline(always)]
    fn read_chunk(&self, offset: usize, dst: &mut [u8]) {
        dst.copy_from_slice(&self[offset..offset + dst.len()]);
    }
}

impl<const N: usize> ByteSource for &SharedBuffer<N> {
    #[inline(always)]
    fn byte_len(&self) -> usize {
        N
    }

    #[inline(always)]
    fn read_chunk(&self, offset: usize, dst: &mut [u8]) {
        self.read_slice(offset, dst);
    }
}

impl ByteSource for SharedPrefix<'_> {
    #[inline(always)]
    fn byte_len(&self) -> usize {
        self.len
    }

    #[inline(always)]
    fn read_chunk(&self, offset: usize, dst: &mut [u8]) {
        assert!(offset.checked_add(dst.len()).is_some_and(|end| end <= self.len));
        for (i, slot) in dst.iter_mut().enumerate() {
            // SAFETY: Range checked against `self.len <= N` above.
            *slot = unsafe { core::ptr::read_volatile(self.ptr.add(offset + i)) };
        }
    }
}

#[cfg(test)]
impl ByteSource for &std::vec::Vec<u8> {
    fn byte_len(&self) -> usize {
        self.len()
    }

    fn read_chunk(&self, offset: usize, dst: &mut [u8]) {
        dst.copy_from_slice(&self[offset..offset + dst.len()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::boxed::Box;

    #[test]
    fn shared_buffer_slice_and_u16_roundtrip() {
        let dat = Box::new(DatBuffer::zeroed());
        dat.write_u16(0, 0x12);
        dat.write_u16(u16::MAX, 0xEF);
        assert_eq!(dat.read_u16(0), 0x12);
        assert_eq!(dat.read_u16(u16::MAX), 0xEF);

        dat.write_slice(100, b"YieAr");
        let mut out = [0u8; 5];
        dat.read_slice(100, &mut out);
        assert_eq!(&out, b"YieAr");

        let pref = dat.prefix(105);
        let mut out2 = [0u8; 5];
        pref.read_chunk(100, &mut out2);
        assert_eq!(&out2, b"YieAr");
    }
}
