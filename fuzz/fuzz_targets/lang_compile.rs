#![No_main]

use libfuzzer_sys::fuzz_target;
use plc_lang::{compile, parse, FileId, limits};
