//! Internal, one-shot AppImage restart helper. No command line API.
#![forbid(unsafe_code)]
fn main() {
    if let Err(e) = verity_core::install::restart::supervise() {
        eprintln!("Verity restart failed: {e:#}");
        std::process::exit(1);
    }
}
