#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    krabb_runtime::fuzzing::migration(data);
});
