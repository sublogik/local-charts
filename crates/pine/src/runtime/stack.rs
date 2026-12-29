//! How far a script may go down the stack of the thread it runs on.
//!
//! The interpreter follows a script's nesting on the stack, and a call adds the nesting of the
//! function to that of the line that calls it. Neither the parser's limit on one line nor the limit
//! on calls within calls bounds the two together, and a stack that ends takes the whole app with it.
//! So the session measures what the running chain has left, at every expression and statement, and
//! stops the script with an error before it runs out.

/// What is kept for the work between two checks: a builtin, a request's data source, the error
/// itself. In an unoptimized build the same takes several times as much.
const RESERVE: usize = if cfg!(debug_assertions) { 256 } else { 128 } << 10;

/// The lowest address this thread's stack may reach. 0, which stops nothing, where the system does
/// not say.
pub(crate) fn floor() -> usize {
    lowest_address().map_or(0, |lowest| lowest.saturating_add(RESERVE))
}

/// How much of this thread's stack is left, where the system says.
pub(crate) fn left() -> Option<usize> {
    lowest_address().map(|lowest| here().saturating_sub(lowest))
}

/// About where the stack is now.
#[inline(always)]
pub(crate) fn here() -> usize {
    let marker = 0_u8;
    std::hint::black_box(&raw const marker).addr()
}

#[cfg(windows)]
fn lowest_address() -> Option<usize> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadStackLimits(low: *mut usize, high: *mut usize);
    }
    let (mut low, mut high) = (0, 0);
    // SAFETY: both pointers are valid for the write; the call has no other requirement.
    unsafe { GetCurrentThreadStackLimits(&raw mut low, &raw mut high) };
    (low != 0).then_some(low)
}

#[cfg(target_os = "macos")]
fn lowest_address() -> Option<usize> {
    unsafe extern "C" {
        fn pthread_self() -> *mut std::ffi::c_void;
        fn pthread_get_stackaddr_np(thread: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
        fn pthread_get_stacksize_np(thread: *mut std::ffi::c_void) -> usize;
    }
    // SAFETY: the calling thread's own handle is valid for both questions.
    let (top, size) = unsafe {
        let thread = pthread_self();
        (
            pthread_get_stackaddr_np(thread).addr(),
            pthread_get_stacksize_np(thread),
        )
    };
    top.checked_sub(size).filter(|low| *low != 0)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn lowest_address() -> Option<usize> {
    use std::ffi::{c_int, c_ulong, c_void};
    /// At least as large and as aligned as `pthread_attr_t` of every libc (glibc's largest is 64
    /// bytes).
    #[repr(C, align(16))]
    struct Attributes([u8; 128]);
    unsafe extern "C" {
        fn pthread_self() -> c_ulong;
        fn pthread_getattr_np(thread: c_ulong, attributes: *mut Attributes) -> c_int;
        fn pthread_attr_getstack(
            attributes: *const Attributes,
            low: *mut *mut c_void,
            size: *mut usize,
        ) -> c_int;
        fn pthread_attr_destroy(attributes: *mut Attributes) -> c_int;
    }
    let mut attributes = Attributes([0; 128]);
    let (mut low, mut size) = (std::ptr::null_mut(), 0);
    // SAFETY: the attributes are read only after the system filled them in, and destroyed once.
    unsafe {
        if pthread_getattr_np(pthread_self(), &raw mut attributes) != 0 {
            return None;
        }
        let told = pthread_attr_getstack(&raw const attributes, &raw mut low, &raw mut size);
        pthread_attr_destroy(&raw mut attributes);
        (told == 0 && !low.is_null()).then(|| low.addr())
    }
}

#[cfg(not(any(
    windows,
    target_os = "macos",
    target_os = "linux",
    target_os = "android"
)))]
fn lowest_address() -> Option<usize> {
    None
}
