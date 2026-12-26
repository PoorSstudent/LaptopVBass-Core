//! Clean-room MIT VST 2.4 C ABI definitions for x86_64 Windows (Equalizer APO 1.4.2 compatible).
//! Zero Steinberg SDK dependency; binary layout verified via compile-time assertions.

use core::ffi::{c_char, c_void};

pub const VST_MAGIC: i32 = 0x5673_7450; // 'VstP'
pub const PLUGIN_UNIQUE_ID: i32 = 0x4C56_4273; // 'LVBs'
pub const PLUGIN_VERSION: i32 = 202; // v0.2.2-alpha (Pure Scheme A Ultimate)

// AEffect flags (effFlagsProgramChunks = 1 << 5 is explicitly NOT set so EqAPO writes readable config.txt lines)
pub const EFF_FLAGS_HAS_EDITOR: i32 = 1 << 0;
pub const EFF_FLAGS_CAN_REPLACING: i32 = 1 << 4;
#[allow(dead_code)]
pub const EFF_FLAGS_PROGRAM_CHUNKS: i32 = 1 << 5;

// Host -> Plugin dispatcher opcodes (VST 2.4 standard)
pub const EFF_OPEN: i32 = 0;
pub const EFF_CLOSE: i32 = 1;
pub const EFF_SET_PROGRAM: i32 = 2;
pub const EFF_GET_PROGRAM: i32 = 3;
pub const EFF_SET_PROGRAM_NAME: i32 = 4;
pub const EFF_GET_PROGRAM_NAME: i32 = 5;
pub const EFF_GET_PARAM_LABEL: i32 = 6;
pub const EFF_GET_PARAM_DISPLAY: i32 = 7;
pub const EFF_GET_PARAM_NAME: i32 = 8;
pub const EFF_SET_SAMPLE_RATE: i32 = 10;
pub const EFF_SET_BLOCK_SIZE: i32 = 11;
pub const EFF_MAINS_CHANGED: i32 = 12;
pub const EFF_EDIT_GET_RECT: i32 = 13;
pub const EFF_EDIT_OPEN: i32 = 14;
pub const EFF_EDIT_CLOSE: i32 = 15;
pub const EFF_EDIT_IDLE: i32 = 19;
pub const EFF_CAN_BE_AUTOMATED: i32 = 26;
pub const EFF_GET_PROGRAM_NAME_INDEXED: i32 = 29;
pub const EFF_GET_PLUG_CATEGORY: i32 = 35;
pub const EFF_SET_BYPASS: i32 = 44;
pub const EFF_GET_EFFECT_NAME: i32 = 45;
pub const EFF_GET_VENDOR_STRING: i32 = 47;
pub const EFF_GET_PRODUCT_STRING: i32 = 48;
pub const EFF_GET_VENDOR_VERSION: i32 = 49;
pub const EFF_CAN_DO: i32 = 51;
pub const EFF_GET_TAIL_SIZE: i32 = 52;
pub const EFF_GET_VST_VERSION: i32 = 58;
pub const EFF_START_PROCESS: i32 = 71;
pub const EFF_STOP_PROCESS: i32 = 72;

// Plug category
pub const PLUG_CATEG_EFFECT: isize = 1;

// Plugin -> Host audioMaster opcodes
pub const AUDIO_MASTER_AUTOMATE: i32 = 0;
pub const AUDIO_MASTER_VERSION: i32 = 1;
pub const AUDIO_MASTER_IO_CHANGED: i32 = 13;

pub type AudioMasterCallback = unsafe extern "C" fn(
    effect: *mut AEffect,
    opcode: i32,
    index: i32,
    value: isize,
    ptr: *mut c_void,
    opt: f32,
) -> isize;

pub type DispatcherProc = unsafe extern "C" fn(
    effect: *mut AEffect,
    opcode: i32,
    index: i32,
    value: isize,
    ptr: *mut c_void,
    opt: f32,
) -> isize;

pub type ProcessProc = unsafe extern "C" fn(
    effect: *mut AEffect,
    inputs: *const *const f32,
    outputs: *mut *mut f32,
    sample_frames: i32,
);

pub type ProcessDoubleProc = unsafe extern "C" fn(
    effect: *mut AEffect,
    inputs: *const *const f64,
    outputs: *mut *mut f64,
    sample_frames: i32,
);

pub type SetParameterProc = unsafe extern "C" fn(effect: *mut AEffect, index: i32, value: f32);
pub type GetParameterProc = unsafe extern "C" fn(effect: *mut AEffect, index: i32) -> f32;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ERect {
    pub top: i16,
    pub left: i16,
    pub bottom: i16,
    pub right: i16,
}

#[repr(C)]
pub struct AEffect {
    pub magic: i32,
    pub dispatcher: DispatcherProc,
    pub process: ProcessProc,
    pub set_parameter: SetParameterProc,
    pub get_parameter: GetParameterProc,
    pub num_programs: i32,
    pub num_params: i32,
    pub num_inputs: i32,
    pub num_outputs: i32,
    pub flags: i32,
    pub resvd1: isize,
    pub resvd2: isize,
    pub initial_delay: i32,
    pub real_qualities: i32,
    pub off_qualities: i32,
    pub io_ratio: f32,
    pub object: *mut c_void,
    pub user: *mut c_void,
    pub unique_id: i32,
    pub version: i32,
    pub process_replacing: ProcessProc,
    pub process_double_replacing: Option<ProcessDoubleProc>,
    pub future: [u8; 56],
}

// Compile-time x86_64 Windows VST 2.4 binary ABI verification
const _: () = {
    assert!(core::mem::size_of::<ERect>() == 8);
    assert!(core::mem::size_of::<AEffect>() == 192);
    assert!(core::mem::offset_of!(AEffect, dispatcher) == 8);
    assert!(core::mem::offset_of!(AEffect, flags) == 56);
    assert!(core::mem::offset_of!(AEffect, initial_delay) == 80);
    assert!(core::mem::offset_of!(AEffect, object) == 96);
    assert!(core::mem::offset_of!(AEffect, process_replacing) == 120);
};

/// Safe bounded ASCII copy into a VST2 C string buffer (always NUL-terminated).
pub unsafe fn write_c_str(dst: *mut c_void, max_len: usize, s: &str) {
    if dst.is_null() || max_len == 0 {
        return;
    }
    let buf = dst as *mut u8;
    let bytes = s.as_bytes();
    let n = bytes.len().min(max_len - 1);
    let mut i = 0;
    while i < n {
        *buf.add(i) = bytes[i];
        i += 1;
    }
    *buf.add(n) = 0;
}

/// Safe read of a bounded C string from a VST2 host pointer.
pub unsafe fn read_c_str<'a>(src: *const c_char, max_len: usize) -> &'a str {
    if src.is_null() {
        return "";
    }
    let bytes = core::slice::from_raw_parts(src as *const u8, max_len);
    let mut len = 0;
    while len < bytes.len() && bytes[len] != 0 {
        len += 1;
    }
    core::str::from_utf8(&bytes[..len]).unwrap_or("")
}
