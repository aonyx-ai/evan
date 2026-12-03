//! The build script that makes Cargo watch the directory of migrations
//!
//! The crate embeds the files in `migrations` when it compiles. Cargo does not
//! know that the code depends on this directory, so a new or changed file
//! there would not start a new build. The instruction below tells Cargo to
//! build the crate again when the directory changes.

#![allow(
    clippy::print_stdout,
    reason = "Cargo reads the instructions of a build script from its standard output."
)]

/// Prints the instruction that makes Cargo watch the directory of migrations
fn main() {
    println!("cargo::rerun-if-changed=migrations");
}
