//! LaptopVBass 0.1.0-alpha Win64 VST 2.4 Plugin (Equalizer APO 1.4.2 native host compatible).
//! Zero external crates, static CRT (+crt-static), lock-free atomic parameter bridge, RT-safe f64 DSP.

pub mod dsp;
pub mod vst2_abi;
pub mod win32_ui;

use core::ffi::{c_char, c_void};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU32, Ordering};
use std::sync::Arc;

use dsp::{
    clamp01, decode_mode, default_params_norm, format_param_display, DspEngine, StageMode,
    NUM_PARAMS, NUM_PROGRAMS, PARAM_LABELS, PARAM_MODE, PARAM_NAMES, PRESETS,
};
use vst2_abi::*;
use win32_ui::{Win32Editor, HWND, UI_HEIGHT, UI_WIDTH};

/// Deterministic initialDelay formula matching DspEngine::initial_delay_samples() for any sample rate & mode.
pub fn compute_initial_delay_samples(sample_rate: f64, mode: StageMode) -> i32 {
    let fs = if sample_rate.is_finite() {
        sample_rate.clamp(32000.0, 192000.0)
    } else {
        48000.0
    };
    let d_dry = ((0.004 * fs).round() as usize).min(2047);
    let l_exc = (2 * ((0.001 * fs).round() as usize)).clamp(4, 508);
    let w_tot_tp = (((0.00190 * fs).round() as usize) | 1).clamp(9, 499);
    let d_tp = 5 + w_tot_tp;
    match mode {
        StageMode::AllInOne => (d_dry + l_exc + d_tp) as i32,
        StageMode::PreEq => d_dry as i32,
        StageMode::PostEq => (l_exc + d_tp) as i32,
    }
}

/// Lock-free atomic state shared between Host/UI thread and Audio thread.
pub struct PluginShared {
    params: [AtomicU32; NUM_PARAMS],
    current_program: AtomicI32,
    params_dirty: AtomicBool,
    snap_immediate: AtomicBool,
    audio_started: AtomicBool,
    ui_dirty: AtomicBool,
    bypass: AtomicBool,
    sample_rate_f32: AtomicU32,
    effect_ptr: AtomicPtr<AEffect>,
    audio_master: Option<AudioMasterCallback>,
}

impl PluginShared {
    fn new(audio_master: Option<AudioMasterCallback>) -> Self {
        let defs = default_params_norm();
        Self {
            params: [
                AtomicU32::new(defs[0].to_bits()),
                AtomicU32::new(defs[1].to_bits()),
                AtomicU32::new(defs[2].to_bits()),
                AtomicU32::new(defs[3].to_bits()),
                AtomicU32::new(defs[4].to_bits()),
                AtomicU32::new(defs[5].to_bits()),
                AtomicU32::new(defs[6].to_bits()),
                AtomicU32::new(defs[7].to_bits()),
            ],
            current_program: AtomicI32::new(0),
            params_dirty: AtomicBool::new(true),
            snap_immediate: AtomicBool::new(true),
            audio_started: AtomicBool::new(false),
            ui_dirty: AtomicBool::new(false),
            bypass: AtomicBool::new(false),
            sample_rate_f32: AtomicU32::new(48000.0_f32.to_bits()),
            effect_ptr: AtomicPtr::new(null_mut()),
            audio_master,
        }
    }

    #[inline]
    pub fn get_param(&self, idx: usize) -> f32 {
        if idx < NUM_PARAMS {
            f32::from_bits(self.params[idx].load(Ordering::Relaxed))
        } else {
            0.0
        }
    }

    #[inline]
    fn snapshot_params(&self) -> [f32; NUM_PARAMS] {
        let mut out = [0.0_f32; NUM_PARAMS];
        let mut i = 0;
        while i < NUM_PARAMS {
            out[i] = f32::from_bits(self.params[i].load(Ordering::Relaxed));
            i += 1;
        }
        out
    }

    fn update_effect_delay_field(&self) {
        let eff = self.effect_ptr.load(Ordering::Acquire);
        if !eff.is_null() {
            let fs = f32::from_bits(self.sample_rate_f32.load(Ordering::Relaxed)) as f64;
            let mode = decode_mode(self.get_param(PARAM_MODE));
            let delay = compute_initial_delay_samples(fs, mode);
            unsafe {
                (*eff).initial_delay = delay;
            }
        }
    }

    /// Called by VST2 Host (`setParameter`). Never calls back `audioMasterAutomate` to avoid host feedback loops.
    pub fn set_param_from_host(&self, idx: usize, val: f32) {
        if idx >= NUM_PARAMS {
            return;
        }
        let c = clamp01(val);
        let prev = f32::from_bits(self.params[idx].swap(c.to_bits(), Ordering::Relaxed));
        if !self.audio_started.load(Ordering::Relaxed) {
            self.snap_immediate.store(true, Ordering::Release);
        }
        self.params_dirty.store(true, Ordering::Release);
        self.ui_dirty.store(true, Ordering::Release);
        if idx == PARAM_MODE && decode_mode(prev) != decode_mode(c) {
            self.update_effect_delay_field();
        }
    }

    /// Called by Win32 UI slider interaction. Notifies host via `audioMasterAutomate` (+ `audioMasterIOChanged` if Mode changed).
    pub fn set_param_from_ui(&self, idx: usize, val: f32) {
        if idx >= NUM_PARAMS {
            return;
        }
        let c = clamp01(val);
        let prev = f32::from_bits(self.params[idx].swap(c.to_bits(), Ordering::Relaxed));
        if !self.audio_started.load(Ordering::Relaxed) {
            self.snap_immediate.store(true, Ordering::Release);
        }
        self.params_dirty.store(true, Ordering::Release);

        let mode_changed = idx == PARAM_MODE && decode_mode(prev) != decode_mode(c);
        if mode_changed {
            self.update_effect_delay_field();
        }

        let eff = self.effect_ptr.load(Ordering::Acquire);
        if let Some(cb) = self.audio_master {
            if !eff.is_null() {
                unsafe {
                    cb(eff, AUDIO_MASTER_AUTOMATE, idx as i32, 0, null_mut(), c);
                    if mode_changed {
                        cb(eff, AUDIO_MASTER_IO_CHANGED, 0, 0, null_mut(), 0.0);
                    }
                }
            }
        }
    }

    /// Called by Host (`effSetProgram`). Preserves Mode (param 0) so split Pre-EQ / Post-EQ EqAPO chains never break.
    pub fn apply_preset_from_host(&self, prog: usize) {
        if prog >= NUM_PROGRAMS {
            return;
        }
        self.current_program.store(prog as i32, Ordering::Relaxed);
        let p = PRESETS[prog].params_1_to_7;
        for i in 0..7 {
            self.params[i + 1].store(clamp01(p[i]).to_bits(), Ordering::Relaxed);
        }
        if !self.audio_started.load(Ordering::Relaxed) {
            self.snap_immediate.store(true, Ordering::Release);
        }
        self.params_dirty.store(true, Ordering::Release);
        self.ui_dirty.store(true, Ordering::Release);
    }

    pub fn take_ui_dirty(&self) -> bool {
        self.ui_dirty.swap(false, Ordering::AcqRel)
    }

    pub fn clear_ui_dirty(&self) {
        self.ui_dirty.store(false, Ordering::Release);
    }
}

struct PluginInstance {
    shared: Arc<PluginShared>,
    dsp: Box<DspEngine>,
    editor: Win32Editor,
    editor_rect: ERect,
    block_size: i32,
}

impl PluginInstance {
    fn new(audio_master: Option<AudioMasterCallback>) -> Self {
        let shared = Arc::new(PluginShared::new(audio_master));
        let mut dsp = DspEngine::new_boxed(48000.0);
        let snap = shared.snapshot_params();
        dsp.set_params_immediate(&snap);
        Self {
            shared,
            dsp,
            editor: Win32Editor::new(),
            editor_rect: ERect {
                top: 0,
                left: 0,
                bottom: UI_HEIGHT,
                right: UI_WIDTH,
            },
            block_size: 480,
        }
    }

    #[inline]
    fn sync_dsp_from_atomics(&mut self) {
        let bypass = self.shared.bypass.load(Ordering::Relaxed);
        self.dsp.set_bypass(bypass);

        if self.shared.params_dirty.swap(false, Ordering::AcqRel) {
            let snap = self.shared.snapshot_params();
            let snap_imm = self.shared.snap_immediate.swap(false, Ordering::AcqRel);
            // Note: (*effect).initial_delay is updated strictly on the host/UI thread
            // (in set_param_from_host, set_param_from_ui, effSetSampleRate, effMainsChanged).
            if snap_imm {
                self.dsp.set_params_immediate(&snap);
            } else {
                self.dsp.set_params_smoothed(&snap);
            }
        }
    }
}

#[inline]
unsafe fn get_instance<'a>(effect: *mut AEffect) -> Option<&'a mut PluginInstance> {
    if effect.is_null() {
        return None;
    }
    let obj = (*effect).object as *mut PluginInstance;
    if obj.is_null() {
        None
    } else {
        Some(&mut *obj)
    }
}

unsafe extern "C" fn vst_dispatcher(
    effect: *mut AEffect,
    opcode: i32,
    index: i32,
    value: isize,
    ptr: *mut c_void,
    opt: f32,
) -> isize {
    let Some(inst) = get_instance(effect) else {
        return 0;
    };

    match opcode {
        EFF_OPEN => 0,
        EFF_CLOSE => {
            // Close editor first, then drop PluginInstance and AEffect cleanly
            inst.editor.close();
            let obj_ptr = (*effect).object as *mut PluginInstance;
            (*effect).object = null_mut();
            if !obj_ptr.is_null() {
                drop(Box::from_raw(obj_ptr));
            }
            drop(Box::from_raw(effect));
            0
        }
        EFF_SET_PROGRAM => {
            if value >= 0 && (value as usize) < NUM_PROGRAMS {
                inst.shared.apply_preset_from_host(value as usize);
            }
            0
        }
        EFF_GET_PROGRAM => inst.shared.current_program.load(Ordering::Relaxed) as isize,
        EFF_SET_PROGRAM_NAME => 0,
        EFF_GET_PROGRAM_NAME => {
            let p = (inst.shared.current_program.load(Ordering::Relaxed) as usize)
                .min(NUM_PROGRAMS - 1);
            write_c_str(ptr, 24, PRESETS[p].name);
            0
        }
        EFF_GET_PROGRAM_NAME_INDEXED => {
            if index >= 0 && (index as usize) < NUM_PROGRAMS {
                write_c_str(ptr, 24, PRESETS[index as usize].name);
                1
            } else {
                0
            }
        }
        EFF_GET_PARAM_LABEL => {
            if index >= 0 && (index as usize) < NUM_PARAMS {
                write_c_str(ptr, 8, PARAM_LABELS[index as usize]);
            }
            0
        }
        EFF_GET_PARAM_DISPLAY => {
            if index >= 0 && (index as usize) < NUM_PARAMS {
                let val = inst.shared.get_param(index as usize);
                let disp = format_param_display(index as usize, val);
                write_c_str(ptr, 8, &disp);
            }
            0
        }
        EFF_GET_PARAM_NAME => {
            if index >= 0 && (index as usize) < NUM_PARAMS {
                write_c_str(ptr, 8, PARAM_NAMES[index as usize]);
            }
            0
        }
        EFF_SET_SAMPLE_RATE => {
            let fs = if opt.is_finite() {
                (opt as f64).clamp(32000.0, 192000.0)
            } else {
                48000.0
            };
            inst.shared
                .sample_rate_f32
                .store((fs as f32).to_bits(), Ordering::Relaxed);
            inst.dsp.set_sample_rate(fs);
            let snap = inst.shared.snapshot_params();
            inst.dsp.set_params_immediate(&snap);
            inst.shared.params_dirty.store(false, Ordering::Release);
            inst.shared.snap_immediate.store(false, Ordering::Release);
            (*effect).initial_delay = inst.dsp.initial_delay_samples();
            0
        }
        EFF_SET_BLOCK_SIZE => {
            inst.block_size = (value as i32).max(1);
            0
        }
        EFF_MAINS_CHANGED => {
            if value != 0 {
                // Resume: snap current params cleanly & reset DSP state (zero clicks/stale transients)
                let snap = inst.shared.snapshot_params();
                inst.dsp.set_params_immediate(&snap);
                inst.dsp.reset();
                inst.shared.params_dirty.store(false, Ordering::Release);
                inst.shared.snap_immediate.store(false, Ordering::Release);
                inst.shared.audio_started.store(false, Ordering::Release);
                (*effect).initial_delay = inst.dsp.initial_delay_samples();
            } else {
                // Suspend
                inst.shared.audio_started.store(false, Ordering::Release);
            }
            0
        }
        EFF_EDIT_GET_RECT => {
            if !ptr.is_null() {
                *(ptr as *mut *mut ERect) = &mut inst.editor_rect as *mut ERect;
                1
            } else {
                0
            }
        }
        EFF_EDIT_OPEN => {
            if inst.editor.open(ptr as HWND, Arc::clone(&inst.shared)) {
                1
            } else {
                0
            }
        }
        EFF_EDIT_CLOSE => {
            inst.editor.close();
            0
        }
        EFF_EDIT_IDLE => {
            inst.editor.idle();
            0
        }
        EFF_CAN_BE_AUTOMATED => {
            if index >= 0 && (index as usize) < NUM_PARAMS {
                1
            } else {
                0
            }
        }
        EFF_GET_PLUG_CATEGORY => PLUG_CATEG_EFFECT,
        EFF_SET_BYPASS => {
            inst.shared.bypass.store(value != 0, Ordering::Release);
            1
        }
        EFF_GET_EFFECT_NAME => {
            write_c_str(ptr, 32, "LaptopVBass");
            1
        }
        EFF_GET_VENDOR_STRING => {
            write_c_str(ptr, 64, "LaptopVBass");
            1
        }
        EFF_GET_PRODUCT_STRING => {
            write_c_str(ptr, 64, "LaptopVBass 0.1.0-alpha");
            1
        }
        EFF_GET_VENDOR_VERSION => PLUGIN_VERSION as isize,
        EFF_CAN_DO => {
            let s = read_c_str(ptr as *const c_char, 64);
            match s {
                "bypass" | "2in2out" => 1,
                _ => 0,
            }
        }
        EFF_GET_TAIL_SIZE => inst.dsp.initial_delay_samples() as isize,
        EFF_GET_VST_VERSION => 2400,
        EFF_START_PROCESS => 0,
        EFF_STOP_PROCESS => 0,
        _ => 0,
    }
}

unsafe extern "C" fn vst_set_parameter(effect: *mut AEffect, index: i32, value: f32) {
    if let Some(inst) = get_instance(effect) {
        if index >= 0 && (index as usize) < NUM_PARAMS {
            inst.shared.set_param_from_host(index as usize, value);
        }
    }
}

unsafe extern "C" fn vst_get_parameter(effect: *mut AEffect, index: i32) -> f32 {
    if let Some(inst) = get_instance(effect) {
        if index >= 0 && (index as usize) < NUM_PARAMS {
            return inst.shared.get_param(index as usize);
        }
    }
    0.0
}

unsafe extern "C" fn vst_process_replacing(
    effect: *mut AEffect,
    inputs: *const *const f32,
    outputs: *mut *mut f32,
    sample_frames: i32,
) {
    if sample_frames <= 0 {
        return;
    }
    let Some(inst) = get_instance(effect) else {
        return;
    };
    inst.sync_dsp_from_atomics();
    inst.shared.audio_started.store(true, Ordering::Relaxed);
    let num_in = (*effect).num_inputs.max(0) as usize;
    let num_out = (*effect).num_outputs.max(0) as usize;
    inst.dsp
        .process_block_f32(inputs, outputs, num_in, num_out, sample_frames as usize);
}

unsafe extern "C" fn vst_process_accumulating(
    effect: *mut AEffect,
    inputs: *const *const f32,
    outputs: *mut *mut f32,
    sample_frames: i32,
) {
    // Legacy accumulating process fallback (delegates cleanly via stack scratch in chunks of 64)
    if sample_frames <= 0 || inputs.is_null() || outputs.is_null() {
        return;
    }
    let Some(inst) = get_instance(effect) else {
        return;
    };
    inst.sync_dsp_from_atomics();
    inst.shared.audio_started.store(true, Ordering::Relaxed);
    let n = sample_frames as usize;
    let num_in = (*effect).num_inputs.max(0) as usize;
    let num_out = (*effect).num_outputs.max(0) as usize;
    if num_out < 2 {
        return;
    }
    let in0 = if num_in >= 1 { *inputs.add(0) } else { null_mut() };
    let in1 = if num_in >= 2 { *inputs.add(1) } else { in0 };
    let out0 = *outputs.add(0);
    let out1 = *outputs.add(1);
    if out0.is_null() || out1.is_null() {
        return;
    }
    let mut tmp0 = [0.0_f32; 64];
    let mut tmp1 = [0.0_f32; 64];
    let mut offset = 0;
    while offset < n {
        let chunk = (n - offset).min(64);
        let in_ptrs = [
            if !in0.is_null() { in0.add(offset) } else { null_mut() },
            if !in1.is_null() { in1.add(offset) } else { null_mut() },
        ];
        let mut out_ptrs = [tmp0.as_mut_ptr(), tmp1.as_mut_ptr()];
        inst.dsp
            .process_block_f32(in_ptrs.as_ptr(), out_ptrs.as_mut_ptr(), 2, 2, chunk);
        let mut i = 0;
        while i < chunk {
            *out0.add(offset + i) += tmp0[i];
            *out1.add(offset + i) += tmp1[i];
            i += 1;
        }
        offset += chunk;
    }
}

/// Primary VST 2.4 C entry point (legacy `main` is aliased to `VSTPluginMain` via build.rs on cdylib).
#[no_mangle]
pub unsafe extern "C" fn VSTPluginMain(audio_master: Option<AudioMasterCallback>) -> *mut AEffect {
    // Polite VST 2.4 host version query (tolerant of minimal hosts that return 0)
    if let Some(cb) = audio_master {
        let _ = cb(null_mut(), AUDIO_MASTER_VERSION, 0, 0, null_mut(), 0.0);
    }

    let inst = Box::new(PluginInstance::new(audio_master));
    let initial_delay = inst.dsp.initial_delay_samples();
    let shared_ref = Arc::clone(&inst.shared);
    let inst_ptr = Box::into_raw(inst);

    let effect = Box::new(AEffect {
        magic: VST_MAGIC,
        dispatcher: vst_dispatcher,
        process: vst_process_accumulating,
        set_parameter: vst_set_parameter,
        get_parameter: vst_get_parameter,
        num_programs: NUM_PROGRAMS as i32,
        num_params: NUM_PARAMS as i32,
        num_inputs: 2,
        num_outputs: 2,
        flags: EFF_FLAGS_HAS_EDITOR | EFF_FLAGS_CAN_REPLACING,
        resvd1: 0,
        resvd2: 0,
        initial_delay,
        real_qualities: 0,
        off_qualities: 0,
        io_ratio: 1.0,
        object: inst_ptr as *mut c_void,
        user: null_mut(),
        unique_id: PLUGIN_UNIQUE_ID,
        version: PLUGIN_VERSION,
        process_replacing: vst_process_replacing,
        process_double_replacing: None,
        future: [0u8; 56],
    });

    let effect_ptr = Box::into_raw(effect);
    shared_ref.effect_ptr.store(effect_ptr, Ordering::Release);
    effect_ptr
}
