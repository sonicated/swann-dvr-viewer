//! Kotlin's `Surface` to an `ANativeWindow` (Android only). UniFFI cannot
//! pass a `Surface`, so the app calls this JNI function and hands the result
//! to `attach_surface`:
//!
//! ```kotlin
//! object NativeSurface {
//!     init { System.loadLibrary("mobile_ffi") }
//!     @JvmStatic external fun acquire(surface: Surface): Long
//! }
//! ```

use jni_sys::{jclass, jlong, jobject, JNIEnv};

/// A new reference to the surface's window, or 0. The reference is released
/// by the `attach_surface` that takes it.
#[no_mangle]
pub extern "system" fn Java_io_github_sonicated_swanndvrviewer_core_NativeSurface_acquire(
    env: *mut JNIEnv,
    _class: jclass,
    surface: jobject,
) -> jlong {
    if env.is_null() || surface.is_null() {
        return 0;
    }
    // SAFETY: called by the JVM with a valid environment and a live Surface.
    let window = unsafe { ndk_sys::ANativeWindow_fromSurface(env.cast(), surface.cast()) };
    window as jlong
}
