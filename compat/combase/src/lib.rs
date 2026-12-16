//! combase.dll for Windows 7: the five functions the program's Windows libraries can ask it for.
//! Three exist in Windows 7 under ole32.dll and are passed through; the two that only Windows 8+
//! has answer "not implemented" (E_NOTIMPL), which those libraries already handle.
#![allow(non_snake_case, clippy::missing_safety_doc)]
use std::ffi::c_void;

const E_NOTIMPL: i32 = 0x8000_4001_u32 as i32;

#[link(name = "ole32")]
unsafe extern "system" {
    #[link_name = "CoTaskMemAlloc"]
    fn ole32_alloc(cb: usize) -> *mut c_void;
    #[link_name = "CoTaskMemFree"]
    fn ole32_free(pv: *const c_void);
    #[link_name = "CoCreateFreeThreadedMarshaler"]
    fn ole32_marshaler(outer: *mut c_void, marshal: *mut *mut c_void) -> i32;
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn CoTaskMemAlloc(cb: usize) -> *mut c_void {
    unsafe { ole32_alloc(cb) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn CoTaskMemFree(pv: *const c_void) {
    unsafe { ole32_free(pv) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn CoCreateFreeThreadedMarshaler(outer: *mut c_void, marshal: *mut *mut c_void) -> i32 {
    unsafe { ole32_marshaler(outer, marshal) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn CoIncrementMTAUsage(cookie: *mut *mut c_void) -> i32 {
    if !cookie.is_null() {
        unsafe { *cookie = std::ptr::null_mut() };
    }
    E_NOTIMPL
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn RoGetAgileReference(_options: u32, _riid: *const c_void, _punk: *mut c_void, out: *mut *mut c_void) -> i32 {
    if !out.is_null() {
        unsafe { *out = std::ptr::null_mut() };
    }
    E_NOTIMPL
}
