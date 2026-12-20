//! Bundled Zedora runtime (zrt) C source and header.
//!
//! The `zedora` compiler emits LLVM IR that calls these runtime functions;
//! `zedora build` compiles `zrt.c` with the system C compiler and links it
//! into the produced executable.

/// C source of the runtime, compiled into every native binary.
pub const ZRT_C: &str = include_str!("../../../runtime/zrt.c");

/// C header describing the runtime ABI.
pub const ZRT_H: &str = include_str!("../../../runtime/zrt.h");

/// Value tags — must match `enum` in zrt.h and the LLVM emitter.
pub mod tags {
    pub const VOID: i32 = 0;
    pub const BOOL: i32 = 1;
    pub const CHAR: i32 = 2;
    pub const INT: i32 = 3;
    pub const I8: i32 = 4;
    pub const I16: i32 = 5;
    pub const I32: i32 = 6;
    pub const I64: i32 = 7;
    pub const I128: i32 = 8;
    pub const U8: i32 = 9;
    pub const U16: i32 = 10;
    pub const U32: i32 = 11;
    pub const U64: i32 = 12;
    pub const U128: i32 = 13;
    pub const FLOAT: i32 = 14;
    pub const DOUBLE: i32 = 15;
    pub const STR: i32 = 16;
    pub const ARRAY: i32 = 17;
    pub const STRUCT: i32 = 18;
    pub const ENUM_: i32 = 19;
    pub const TUPLE: i32 = 20;
    pub const FUNC: i32 = 21;
    pub const NULL: i32 = 22;
    pub const RANGE: i32 = 23;
}
