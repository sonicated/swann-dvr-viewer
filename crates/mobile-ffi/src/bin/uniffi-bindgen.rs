//! `cargo run -p mobile-ffi --features bindgen --bin uniffi-bindgen -- generate
//! --library <libmobile_ffi.so> --language kotlin --out-dir <dir>` (the package
//! name comes from `uniffi.toml`).
fn main() {
    uniffi::uniffi_bindgen_main()
}
