//! Сырые привязки к FFmpeg. `binding.rs` сгенерирован bindgen (см. LICENSE-bindings).
#![allow(non_snake_case, non_camel_case_types, non_upper_case_globals, improper_ctypes)]
#![allow(unnecessary_transmutes, unsafe_op_in_unsafe_fn, unpredictable_function_pointer_comparisons, suspicious_runtime_symbol_definitions, clippy::all)]

include!("binding.rs");

const fn tag(a: u8, b: u8, c: u8, d: u8) -> i32 {
    -((a as i32) | ((b as i32) << 8) | ((c as i32) << 16) | ((d as i32) << 24))
}
pub const AVERROR_EOF: i32 = tag(b'E', b'O', b'F', b' ');
pub const AVERROR_INVALIDDATA: i32 = tag(b'I', b'N', b'D', b'A');
pub const AVERROR_EAGAIN: i32 = -11;
pub const NOPTS: i64 = i64::MIN;
