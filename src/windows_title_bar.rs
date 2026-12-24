//! See `app::test_support::windows_smoke`. A plain program rather than a test
//! harness, because a window belongs to the process's first thread.
#![allow(
    dead_code,
    unused_imports,
    reason = "The check shares production modules without running their unit tests."
)]

include!("lib.rs");

fn main() {
    #[cfg(target_os = "windows")]
    app::test_support::windows_smoke::run();
    #[cfg(not(target_os = "windows"))]
    println!("windows title bar: nothing to check on this system");
}
