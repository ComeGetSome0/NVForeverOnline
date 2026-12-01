//! `nvf_coop::net::fuzz::packet` under libFuzzer (../Cargo.toml).
#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| nvf_coop::net::fuzz::packet(data));
