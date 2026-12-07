//! `nvf_net::net::fuzz::item` under libFuzzer (../Cargo.toml).
#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| nvf_net::net::fuzz::item(data));
