//! `nvf_coop::net::fuzz::parts` under libFuzzer (../Cargo.toml).
#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| nvf_coop::net::fuzz::parts(data));
