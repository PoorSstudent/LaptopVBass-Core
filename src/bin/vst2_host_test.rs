//! End-to-end Win64 VST2 Host Verification Harness (zero external crates).
//! Dynamically loads dist\LaptopVBass.dll via Win32 LoadLibraryW + GetProcAddress,
//! verifies BOTH VSTPluginMain and main exports, exercises full Equalizer APO 1.4.2 lifecycle,
//! opens native Win32 child UI inside a hidden parent HWND, simulates preset/slider interaction,
//! runs processReplacing (audio, in-place, 0-frame, NaN/Inf torture, bypass, split-chain equivalence),
//! and unloads cleanly.

use core::f64::consts::PI;
use core::ffi::{c_char, c_void};
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::path::PathBuf;

use laptop_vbass::dsp::{
    decode_bass, decode_cutoff, PARAM_BASS, PARAM_CUTOFF, PARAM_ISO_ADPT, PARAM_MODE, PRESETS,
};
use laptop_vbass::vst2_abi::*;

type HMODULE = *mut c_void;
type HWND = *mut c_void;
type HINSTANCE = *mut c_void;
type HMENU = *mut c_void;
type HICON = *mut c_void;
type HCURSOR = *mut c_void;
type HBRUSH = *mut c_void;
type BOOL = i32;
type DWORD = u32;
type UINT = u32;
type ATOM = u16;
type WPARAM = usize;
type LPARAM = isize;
type LRESULT = isize;

type WndProc = unsafe extern "system" fn(HWND, UINT, WPARAM, LPARAM) -> LRESULT;
type VstEntryFn = unsafe extern "C" fn(Option<AudioMasterCallback>) -> *mut AEffect;

#[repr(C)]
struct WNDCLASSEXW {
    cb_size: UINT,
    style: UINT,
    lpfn_wnd_proc: Option<WndProc>,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: HINSTANCE,
    h_icon: HICON,
    h_cursor: HCURSOR,
    hbr_background: HBRUSH,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
    h_icon_sm: HICON,
}

const WS_OVERLAPPEDWINDOW: DWORD = 0x00CF_0000;
const WM_COMMAND: UINT = 0x0111;
const WM_HSCROLL: UINT = 0x0114;
const WM_USER: UINT = 0x0400;
const TBM_SETPOS: UINT = WM_USER + 5;
const GW_CHILD: UINT = 5;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(lp_lib_file_name: *const u16) -> HMODULE;
    fn GetProcAddress(h_module: HMODULE, lp_proc_name: *const c_char) -> *mut c_void;
    fn FreeLibrary(h_lib_module: HMODULE) -> BOOL;
    fn GetModuleHandleW(lp_module_name: *const u16) -> HINSTANCE;
    fn GetLastError() -> DWORD;
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassExW(lpwcx: *const WNDCLASSEXW) -> ATOM;
    fn CreateWindowExW(
        dw_ex_style: DWORD,
        lp_class_name: *const u16,
        lp_window_name: *const u16,
        dw_style: DWORD,
        x: i32,
        y: i32,
        n_width: i32,
        n_height: i32,
        hwnd_parent: HWND,
        h_menu: HMENU,
        h_instance: HINSTANCE,
        lp_param: *mut c_void,
    ) -> HWND;
    fn DestroyWindow(hwnd: HWND) -> BOOL;
    fn DefWindowProcW(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
    fn GetWindow(hwnd: HWND, u_cmd: UINT) -> HWND;
    fn GetDlgItem(h_dlg: HWND, n_id_dlg_item: i32) -> HWND;
    fn GetWindowTextW(hwnd: HWND, lp_string: *mut u16, n_max_count: i32) -> i32;
    fn SendMessageW(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
    fn IsWindow(hwnd: HWND) -> BOOL;
    fn IsWindowEnabled(hwnd: HWND) -> BOOL;
}

unsafe fn read_hwnd_text(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 128];
    let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if n <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..(n as usize)])
}

fn to_wide(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}

static AUTOMATE_COUNT: AtomicUsize = AtomicUsize::new(0);
static LAST_AUTO_IDX: AtomicI32 = AtomicI32::new(-1);
static LAST_AUTO_VAL: AtomicU32 = AtomicU32::new(0);
static IO_CHANGED_COUNT: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn mock_audio_master(
    _effect: *mut AEffect,
    opcode: i32,
    index: i32,
    _value: isize,
    _ptr: *mut c_void,
    opt: f32,
) -> isize {
    match opcode {
        AUDIO_MASTER_VERSION => 2400,
        AUDIO_MASTER_AUTOMATE => {
            AUTOMATE_COUNT.fetch_add(1, Ordering::Relaxed);
            LAST_AUTO_IDX.store(index, Ordering::Relaxed);
            LAST_AUTO_VAL.store(opt.to_bits(), Ordering::Relaxed);
            1
        }
        AUDIO_MASTER_IO_CHANGED => {
            IO_CHANGED_COUNT.fetch_add(1, Ordering::Relaxed);
            1
        }
        _ => 0,
    }
}

unsafe extern "system" fn dummy_parent_proc(
    hwnd: HWND,
    msg: UINT,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn query_c_str(effect: *mut AEffect, opcode: i32, index: i32) -> String {
    let mut buf = [0u8; 64];
    ((*effect).dispatcher)(effect, opcode, index, 0, buf.as_mut_ptr() as *mut c_void, 0.0);
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..len]).to_string()
}

fn check(name: &str, ok: bool, detail: &str, failures: &mut usize) {
    if ok {
        println!("[PASS] {:<52} | {}", name, detail);
    } else {
        println!("[FAIL] {:<52} | {}", name, detail);
        *failures += 1;
    }
}

fn main() {
    println!("==========================================================================");
    println!(" LaptopVBass.dll - End-to-End Win64 VST2 Host Verification Harness");
    println!("==========================================================================");

    let dll_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"dist\LaptopVBass.dll"));
    println!("Target DLL: {}", dll_path.display());

    let mut failures = 0usize;

    unsafe {
        let wide_path = to_wide(&dll_path.to_string_lossy());
        let hmod = LoadLibraryW(wide_path.as_ptr());
        if hmod.is_null() {
            println!("[FAIL] LoadLibraryW failed (GetLastError={})", GetLastError());
            std::process::exit(1);
        }
        check("1. LoadLibraryW(LaptopVBass.dll)", true, "loaded cleanly", &mut failures);

        let p_vst_main = GetProcAddress(hmod, b"VSTPluginMain\0".as_ptr() as *const c_char);
        let p_legacy_main = GetProcAddress(hmod, b"main\0".as_ptr() as *const c_char);
        check(
            "2. Exports VSTPluginMain & legacy main",
            !p_vst_main.is_null() && !p_legacy_main.is_null(),
            &format!("VSTPluginMain={:p}, main={:p}", p_vst_main, p_legacy_main),
            &mut failures,
        );
        if p_vst_main.is_null() || p_legacy_main.is_null() {
            FreeLibrary(hmod);
            std::process::exit(1);
        }

        let entry_vst: VstEntryFn = core::mem::transmute(p_vst_main);
        let entry_legacy: VstEntryFn = core::mem::transmute(p_legacy_main);

        // Quick sanity instantiation via legacy `main` export
        let eff_legacy = entry_legacy(Some(mock_audio_master));
        let legacy_ok = !eff_legacy.is_null() && (*eff_legacy).magic == VST_MAGIC;
        if !eff_legacy.is_null() {
            ((*eff_legacy).dispatcher)(eff_legacy, EFF_CLOSE, 0, 0, null_mut(), 0.0);
        }
        check("3. Legacy `main` entry instantiation + effClose", legacy_ok, "magic='VstP'", &mut failures);

        // Full lifecycle via primary `VSTPluginMain`
        let eff = entry_vst(Some(mock_audio_master));
        if eff.is_null() {
            println!("[FAIL] VSTPluginMain returned NULL");
            FreeLibrary(hmod);
            std::process::exit(1);
        }
        let disp = (*eff).dispatcher;
        let set_p = (*eff).set_parameter;
        let get_p = (*eff).get_parameter;
        let proc_rep = (*eff).process_replacing;

        let flags_ok = (*eff).magic == VST_MAGIC
            && (*eff).num_programs == 4
            && (*eff).num_params == 8
            && (*eff).num_inputs == 2
            && (*eff).num_outputs == 2
            && ((*eff).flags & EFF_FLAGS_HAS_EDITOR) != 0
            && ((*eff).flags & EFF_FLAGS_CAN_REPLACING) != 0
            && ((*eff).flags & EFF_FLAGS_PROGRAM_CHUNKS) == 0;
        check(
            "4. AEffect struct & Equalizer APO flags",
            flags_ok,
            &format!(
                "progs={}, params={}, io={}x{}, flags=0x{:X} (chunks=0)",
                (*eff).num_programs,
                (*eff).num_params,
                (*eff).num_inputs,
                (*eff).num_outputs,
                (*eff).flags
            ),
            &mut failures,
        );

        disp(eff, EFF_OPEN, 0, 0, null_mut(), 0.0);
        let vst_ver = disp(eff, EFF_GET_VST_VERSION, 0, 0, null_mut(), 0.0);
        let vendor_ver = disp(eff, EFF_GET_VENDOR_VERSION, 0, 0, null_mut(), 0.0);
        let eff_name = query_c_str(eff, EFF_GET_EFFECT_NAME, 0);
        let vendor = query_c_str(eff, EFF_GET_VENDOR_STRING, 0);
        let product = query_c_str(eff, EFF_GET_PRODUCT_STRING, 0);
        let categ = disp(eff, EFF_GET_PLUG_CATEGORY, 0, 0, null_mut(), 0.0);
        let can_bypass = disp(eff, EFF_CAN_DO, 0, 0, b"bypass\0".as_ptr() as *mut c_void, 0.0);
        let can_2x2 = disp(eff, EFF_CAN_DO, 0, 0, b"2in2out\0".as_ptr() as *mut c_void, 0.0);
        check(
            "5. Metadata & capabilities (VST 2.4 / 0.2.4-alpha)",
            vst_ver == 2400
                && vendor_ver == 204
                && eff_name == "LaptopVBass"
                && !vendor.is_empty()
                && !product.is_empty()
                && categ == PLUG_CATEG_EFFECT
                && can_bypass == 1
                && can_2x2 == 1,
            &format!(
                "vst={}, vendor_ver={}, name='{}', product='{}', bypass={}, 2in2out={}",
                vst_ver, vendor_ver, eff_name, product, can_bypass, can_2x2
            ),
            &mut failures,
        );

        // Verify all 8 parameter names <= 7 chars, display/label/automation
        let mut params_meta_ok = true;
        let mut p_summary = Vec::new();
        for i in 0..8 {
            let name = query_c_str(eff, EFF_GET_PARAM_NAME, i);
            let d = query_c_str(eff, EFF_GET_PARAM_DISPLAY, i);
            let lbl = query_c_str(eff, EFF_GET_PARAM_LABEL, i);
            let auto = disp(eff, EFF_CAN_BE_AUTOMATED, i, 0, null_mut(), 0.0);
            if name.is_empty() || name.len() > 7 || d.len() > 7 || auto != 1 {
                params_meta_ok = false;
            }
            p_summary.push(format!("{}={}{}", name, d, lbl));
        }
        check(
            "6. Parameter metadata (8 params, <=7 char names)",
            params_meta_ok,
            &p_summary.join(", "),
            &mut failures,
        );

        // Sample rate, block size, resume & initialDelay
        disp(eff, EFF_SET_SAMPLE_RATE, 0, 0, null_mut(), 48000.0);
        disp(eff, EFF_SET_BLOCK_SIZE, 0, 480, null_mut(), 0.0);
        disp(eff, EFF_MAINS_CHANGED, 0, 1, null_mut(), 0.0);
        disp(eff, EFF_START_PROCESS, 0, 0, null_mut(), 0.0);
        let d_all = (*eff).initial_delay;
        set_p(eff, PARAM_MODE as i32, 0.5); // Pre-EQ
        let d_pre = (*eff).initial_delay;
        set_p(eff, PARAM_MODE as i32, 1.0); // Post-EQ
        let d_post = (*eff).initial_delay;
        check(
            "7. initialDelay sync across Mode changes @ 48 kHz",
            d_all == 528 && d_pre == 336 && d_post == 192,
            &format!("All={}, PreEQ={}, PostEQ={}", d_all, d_pre, d_post),
            &mut failures,
        );

        // Preset switching preserves Mode!
        set_p(eff, PARAM_MODE as i32, 0.5); // Pre-EQ
        let mut preset_ok = true;
        for prog in 0..4 {
            disp(eff, EFF_SET_PROGRAM, 0, prog as isize, null_mut(), 0.0);
            let cur_p = disp(eff, EFF_GET_PROGRAM, 0, 0, null_mut(), 0.0);
            let pname = query_c_str(eff, EFF_GET_PROGRAM_NAME, 0);
            let mode_v = get_p(eff, PARAM_MODE as i32);
            let fc_v = get_p(eff, PARAM_CUTOFF as i32);
            if cur_p != prog as isize
                || pname.is_empty()
                || (mode_v - 0.5).abs() > 1e-4
                || (fc_v - PRESETS[prog].params_1_to_7[0]).abs() > 1e-4
            {
                preset_ok = false;
            }
        }
        set_p(eff, PARAM_MODE as i32, 0.0);
        disp(eff, EFF_SET_PROGRAM, 0, 0, null_mut(), 0.0);
        check(
            "8. Preset switching (0..3) preserves Mode",
            preset_ok,
            "all 4 presets matched & Mode preserved",
            &mut failures,
        );

        // Hidden Win32 Parent Window Editor Test (effEditGetRect / Open / Automate / Idle / Close)
        {
            let hinst = GetModuleHandleW(null());
            let cls_name = to_wide("LaptopVBassHostHiddenParent");
            let wc = WNDCLASSEXW {
                cb_size: core::mem::size_of::<WNDCLASSEXW>() as UINT,
                style: 0,
                lpfn_wnd_proc: Some(dummy_parent_proc),
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance: hinst,
                h_icon: null_mut(),
                h_cursor: null_mut(),
                hbr_background: null_mut(),
                lpsz_menu_name: null(),
                lpsz_class_name: cls_name.as_ptr(),
                h_icon_sm: null_mut(),
            };
            RegisterClassExW(&wc);
            let parent = CreateWindowExW(
                0,
                cls_name.as_ptr(),
                to_wide("HiddenHost").as_ptr(),
                WS_OVERLAPPEDWINDOW, // Intentionally NOT WS_VISIBLE
                0,
                0,
                560,
                440,
                null_mut(),
                null_mut(),
                hinst,
                null_mut(),
            );
            let mut rect_ptr: *mut ERect = null_mut();
            let got_rect = disp(
                eff,
                EFF_EDIT_GET_RECT,
                0,
                0,
                (&mut rect_ptr as *mut *mut ERect) as *mut c_void,
                0.0,
            );
            let rect_ok = got_rect == 1
                && !rect_ptr.is_null()
                && (*rect_ptr).right == 520
                && (*rect_ptr).bottom == 276;

            let open_ok = !parent.is_null() && disp(eff, EFF_EDIT_OPEN, 0, 0, parent, 0.0) == 1;
            let child_panel = if open_ok { GetWindow(parent, GW_CHILD) } else { null_mut() };

            // Verify compact 520x276 UI: 6 visible rows (IsoAdpt row 4 & Ceiling row 7 hidden),
            // defaults Cutoff=120Hz, Mode=前级+后级, Bass=100%, frontend Bass slider capped at 200% (backend 300% intact!),
            // bilingual ZH<->EN toggle & mode-aware disabling
            let mut zh_ui_ok = false;
            let mut lang_toggle_ok = false;
            let mut ui_event_ok = false;
            let mut hidden_params_ok = false;
            let mut bass_cap_ok = false;
            let mut sample_readouts = String::new();
            let vis_pidxs: [i32; 6] = [0, 1, 2, 3, 5, 6];
            AUTOMATE_COUNT.store(0, Ordering::Relaxed);
            IO_CHANGED_COUNT.store(0, Ordering::Relaxed);
            if !child_panel.is_null() {
                let no_presets_ok = (100..104).all(|id| GetDlgItem(child_panel, id).is_null());
                let no_iso_row_ok = GetDlgItem(child_panel, 204).is_null()
                    && GetDlgItem(child_panel, 304).is_null()
                    && GetDlgItem(child_panel, 404).is_null();
                let no_ceiling_row_ok = GetDlgItem(child_panel, 207).is_null()
                    && GetDlgItem(child_panel, 307).is_null()
                    && GetDlgItem(child_panel, 407).is_null();
                let lang_btn = GetDlgItem(child_panel, 150);
                let title_zh = read_hwnd_text(GetDlgItem(child_panel, 500));
                let footer_zh = read_hwnd_text(GetDlgItem(child_panel, 501));
                let btn_zh = read_hwnd_text(lang_btn);
                let mut rows_zh_ok = true;
                for &pidx in &vis_pidxs {
                    let lbl = read_hwnd_text(GetDlgItem(child_panel, 400 + pidx));
                    let val = read_hwnd_text(GetDlgItem(child_panel, 300 + pidx));
                    let tb = GetDlgItem(child_panel, 200 + pidx);
                    if tb.is_null()
                        || lbl.is_empty()
                        || val.is_empty()
                        || !lbl.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
                    {
                        rows_zh_ok = false;
                    }
                }
                let init_mode_txt = read_hwnd_text(GetDlgItem(child_panel, 300));
                let init_fc_txt = read_hwnd_text(GetDlgItem(child_panel, 301));
                let init_bass_txt = read_hwnd_text(GetDlgItem(child_panel, 302));
                let init_warm_txt = read_hwnd_text(GetDlgItem(child_panel, 303));
                zh_ui_ok = no_presets_ok
                    && no_iso_row_ok
                    && no_ceiling_row_ok
                    && !lang_btn.is_null()
                    && btn_zh == "English"
                    && title_zh == "LaptopVBass 0.2.4-alpha — 笔记本虚拟低音"
                    && footer_zh == "拖动滑块自动同步到 Equalizer APO"
                    && rows_zh_ok
                    && init_mode_txt == "前级+后级"
                    && init_fc_txt == "120 Hz (双带)"
                    && init_bass_txt == "100 %"
                    && init_warm_txt.contains("均衡");

                // Host mutating hidden params 4 (IsoAdpt) and 7 (Ceiling) while editor is open must stay 100% safe
                let orig_iso = get_p(eff, PARAM_ISO_ADPT as i32);
                let orig_ceil = get_p(eff, 7);
                set_p(eff, PARAM_ISO_ADPT as i32, 0.85);
                set_p(eff, 7, 0.50);
                disp(eff, EFF_EDIT_IDLE, 0, 0, null_mut(), 0.0);
                let p4_readback = get_p(eff, PARAM_ISO_ADPT as i32);
                let p7_readback = get_p(eff, 7);
                set_p(eff, PARAM_ISO_ADPT as i32, orig_iso);
                set_p(eff, 7, orig_ceil);
                disp(eff, EFF_EDIT_IDLE, 0, 0, null_mut(), 0.0);
                hidden_params_ok = no_iso_row_ok
                    && no_ceiling_row_ok
                    && (p4_readback - 0.85).abs() < 1e-4
                    && (p7_readback - 0.50).abs() < 1e-4
                    && (get_p(eff, PARAM_ISO_ADPT as i32) - orig_iso).abs() < 1e-4
                    && (get_p(eff, 7) - orig_ceil).abs() < 1e-4;

                // Verify frontend Bass slider caps at 200% (pos=1000 -> 200%) while backend still supports 300%!
                let tb_bass = GetDlgItem(child_panel, 202);
                SendMessageW(tb_bass, TBM_SETPOS, 1, 1000);
                SendMessageW(child_panel, WM_HSCROLL, 0, tb_bass as LPARAM);
                let bass_ui_max_pct = decode_bass(get_p(eff, PARAM_BASS as i32)) * 100.0;
                let bass_ui_max_txt = read_hwnd_text(GetDlgItem(child_panel, 302));
                // Host setting 300% directly still works in backend & displays "300 %"
                set_p(eff, PARAM_BASS as i32, 1.0);
                disp(eff, EFF_EDIT_IDLE, 0, 0, null_mut(), 0.0);
                let bass_host_300_pct = decode_bass(get_p(eff, PARAM_BASS as i32)) * 100.0;
                let bass_host_300_txt = read_hwnd_text(GetDlgItem(child_panel, 302));
                bass_cap_ok = (bass_ui_max_pct - 200.0).abs() < 0.5
                    && bass_ui_max_txt == "200 %"
                    && (bass_host_300_pct - 300.0).abs() < 0.5
                    && bass_host_300_txt == "300 %";

                let tb_mode = GetDlgItem(child_panel, 200);
                if !lang_btn.is_null() && !tb_mode.is_null() {
                    // Verify All-in-One: all 6 visible sliders enabled
                    let all_en_ok = vis_pidxs
                        .iter()
                        .all(|&pidx| IsWindowEnabled(GetDlgItem(child_panel, 200 + pidx)) != 0);

                    // Switch to Pre-EQ (pos=1): visible 0..=3 enabled, 5..=6 disabled + "后级生效"
                    SendMessageW(tb_mode, TBM_SETPOS, 1, 1);
                    SendMessageW(child_panel, WM_HSCROLL, 0, tb_mode as LPARAM);
                    let mode_txt_zh = read_hwnd_text(GetDlgItem(child_panel, 300));
                    let io_cnt = IO_CHANGED_COUNT.load(Ordering::Relaxed);
                    let pre_en_zh_ok = [0, 1, 2, 3]
                        .iter()
                        .all(|&pidx| IsWindowEnabled(GetDlgItem(child_panel, 200 + pidx)) != 0)
                        && [5, 6].iter().all(|&pidx| {
                            IsWindowEnabled(GetDlgItem(child_panel, 200 + pidx)) == 0
                                && read_hwnd_text(GetDlgItem(child_panel, 300 + pidx)) == "后级生效"
                        });

                    // Host sets Cutoff=180 Hz (2-Band), Bass=300%, Warmth=25% (厚暖 / Warm) & calls effEditIdle
                    set_p(eff, PARAM_CUTOFF as i32, (180.0 - 80.0) / 140.0);
                    set_p(eff, PARAM_BASS as i32, 1.0);
                    set_p(eff, 3, 0.25);
                    disp(eff, EFF_EDIT_IDLE, 0, 0, null_mut(), 0.0);
                    let bass_disp = query_c_str(eff, EFF_GET_PARAM_DISPLAY, PARAM_BASS as i32);
                    let bass_ui_txt = read_hwnd_text(GetDlgItem(child_panel, 302));
                    let fc_zh_after = read_hwnd_text(GetDlgItem(child_panel, 301));
                    let warm_zh_after = read_hwnd_text(GetDlgItem(child_panel, 303));

                    // Toggle language ZH -> EN (must NOT fire audioMasterAutomate or alter params!)
                    let auto_before_toggle = AUTOMATE_COUNT.load(Ordering::Relaxed);
                    let fc_before_toggle = get_p(eff, PARAM_CUTOFF as i32);
                    SendMessageW(child_panel, WM_COMMAND, 150, lang_btn as LPARAM);
                    let auto_after_toggle = AUTOMATE_COUNT.load(Ordering::Relaxed);

                    let title_en = read_hwnd_text(GetDlgItem(child_panel, 500));
                    let footer_en = read_hwnd_text(GetDlgItem(child_panel, 501));
                    let btn_en = read_hwnd_text(lang_btn);
                    let lbl0_en = read_hwnd_text(GetDlgItem(child_panel, 400));
                    let lbl6_en = read_hwnd_text(GetDlgItem(child_panel, 406));
                    let mode_en = read_hwnd_text(GetDlgItem(child_panel, 300));
                    let fc_en = read_hwnd_text(GetDlgItem(child_panel, 301));
                    let warm_en = read_hwnd_text(GetDlgItem(child_panel, 303));
                    let pre_dis_en_ok = [5, 6]
                        .iter()
                        .all(|&pidx| read_hwnd_text(GetDlgItem(child_panel, 300 + pidx)) == "Post-EQ only");

                    // Switch to Post-EQ (pos=2) while in English: 0,5,6 enabled, 1,2,3 disabled + "Pre-EQ only"
                    SendMessageW(tb_mode, TBM_SETPOS, 1, 2);
                    SendMessageW(child_panel, WM_HSCROLL, 0, tb_mode as LPARAM);
                    let post_en_ok = IsWindowEnabled(GetDlgItem(child_panel, 200)) != 0
                        && [5, 6]
                            .iter()
                            .all(|&pidx| IsWindowEnabled(GetDlgItem(child_panel, 200 + pidx)) != 0)
                        && [1, 2, 3].iter().all(|&pidx| {
                            IsWindowEnabled(GetDlgItem(child_panel, 200 + pidx)) == 0
                                && read_hwnd_text(GetDlgItem(child_panel, 300 + pidx)) == "Pre-EQ only"
                        });

                    // Toggle language EN -> ZH while in Post-EQ: disabled 1,2,3 switch to "前级生效"
                    SendMessageW(child_panel, WM_COMMAND, 150, lang_btn as LPARAM);
                    let back_zh_ok = read_hwnd_text(GetDlgItem(child_panel, 500)) == title_zh
                        && read_hwnd_text(lang_btn) == "English"
                        && read_hwnd_text(GetDlgItem(child_panel, 501)) == footer_zh
                        && [1, 2, 3]
                            .iter()
                            .all(|&pidx| read_hwnd_text(GetDlgItem(child_panel, 300 + pidx)) == "前级生效");

                    // Switch back to All-in-One (pos=0): all 6 visible sliders re-enabled
                    SendMessageW(tb_mode, TBM_SETPOS, 1, 0);
                    SendMessageW(child_panel, WM_HSCROLL, 0, tb_mode as LPARAM);
                    let reen_ok = vis_pidxs
                        .iter()
                        .all(|&pidx| IsWindowEnabled(GetDlgItem(child_panel, 200 + pidx)) != 0);

                    lang_toggle_ok = auto_before_toggle == auto_after_toggle
                        && (get_p(eff, PARAM_CUTOFF as i32) - fc_before_toggle).abs() < 1e-6
                        && title_en == "LaptopVBass 0.2.4-alpha — Virtual Bass"
                        && footer_en == "Sliders sync automatically to Equalizer APO"
                        && btn_en == "中文"
                        && lbl0_en == "Mode"
                        && lbl6_en == "Excursion Prot"
                        && mode_en == "Pre-EQ"
                        && fc_en == "180 Hz (2-Band)"
                        && warm_en == "25 % (Warm)"
                        && pre_dis_en_ok
                        && back_zh_ok;

                    sample_readouts = format!(
                        "rows=6(p4/p7_hidden={}, ui_cap200={}) ZH:[{}|{}|{}] EN:[{}|{}|{}] Bass={}({}) en={}/{}/{}/{}",
                        hidden_params_ok,
                        bass_cap_ok,
                        mode_txt_zh,
                        fc_zh_after,
                        warm_zh_after,
                        mode_en,
                        fc_en,
                        warm_en,
                        bass_disp,
                        bass_ui_txt,
                        all_en_ok,
                        pre_en_zh_ok,
                        post_en_ok,
                        reen_ok
                    );
                    ui_event_ok = (decode_cutoff(get_p(eff, PARAM_CUTOFF as i32)) - 180.0).abs() < 0.5
                        && fc_zh_after == "180 Hz (双带)"
                        && mode_txt_zh == "前级 (Pre-EQ)"
                        && warm_zh_after == "25 % (厚暖)"
                        && bass_disp == "300"
                        && bass_ui_txt == "300 %"
                        && all_en_ok
                        && pre_en_zh_ok
                        && post_en_ok
                        && reen_ok
                        && io_cnt >= 1
                        && (*eff).initial_delay == 528;
                }
            }

            disp(eff, EFF_EDIT_CLOSE, 0, 0, null_mut(), 0.0);
            let destroyed_ok = child_panel.is_null() || IsWindow(child_panel) == 0;

            // Verify language choice persists across effEditClose -> effEditOpen (and restore Chinese default)
            let mut persist_ok = false;
            if disp(eff, EFF_EDIT_OPEN, 0, 0, parent, 0.0) == 1 {
                let p2 = GetWindow(parent, GW_CHILD);
                let btn2 = GetDlgItem(p2, 150);
                SendMessageW(p2, WM_COMMAND, 150, btn2 as LPARAM); // ZH -> EN
                disp(eff, EFF_EDIT_CLOSE, 0, 0, null_mut(), 0.0);
                if disp(eff, EFF_EDIT_OPEN, 0, 0, parent, 0.0) == 1 {
                    let p3 = GetWindow(parent, GW_CHILD);
                    let btn3 = GetDlgItem(p3, 150);
                    persist_ok = read_hwnd_text(GetDlgItem(p3, 500))
                        == "LaptopVBass 0.2.4-alpha — Virtual Bass"
                        && read_hwnd_text(btn3) == "中文";
                    // Toggle back to Chinese default cleanly before closing
                    SendMessageW(p3, WM_COMMAND, 150, btn3 as LPARAM);
                    disp(eff, EFF_EDIT_CLOSE, 0, 0, null_mut(), 0.0);
                }
            }
            if !parent.is_null() {
                DestroyWindow(parent);
            }
            check(
                "9. Win32 Bilingual UI (520x276, 6 rows, 200% UI cap)",
                rect_ok
                    && open_ok
                    && zh_ui_ok
                    && hidden_params_ok
                    && bass_cap_ok
                    && lang_toggle_ok
                    && ui_event_ok
                    && destroyed_ok
                    && persist_ok,
                &format!(
                    "rect=520x276:{}, zh={}, cap200={}, toggle={}, persist={}, events={}, destroyed={}, {}",
                    rect_ok, zh_ui_ok, bass_cap_ok, lang_toggle_ok, persist_ok, ui_event_ok, destroyed_ok, sample_readouts
                ),
                &mut failures,
            );
        }

        // Restore default Compact All-in-One & resume cleanly for audio processing tests
        set_p(eff, PARAM_MODE as i32, 0.0);
        disp(eff, EFF_SET_PROGRAM, 0, 0, null_mut(), 0.0);
        disp(eff, EFF_MAINS_CHANGED, 0, 1, null_mut(), 0.0);

        let fs = 48000.0;
        let n = 48000usize;
        let mut src_l = vec![0.0_f32; n];
        let mut src_r = vec![0.0_f32; n];
        for i in 0..n {
            let t = (i as f64) / fs;
            let kick = (-((t % 0.25) * 20.0)).exp() * (2.0 * PI * 55.0 * t).sin() * 0.85;
            let bass = 0.45 * (2.0 * PI * 72.0 * t).sin();
            let vox = 0.25 * (2.0 * PI * 1200.0 * t).sin();
            src_l[i] = (kick + bass + vox) as f32;
            src_r[i] = (kick + bass - vox * 0.7) as f32;
        }
        let mut out_l = vec![0.0_f32; n];
        let mut out_r = vec![0.0_f32; n];
        for blk in (0..n).step_by(480) {
            let in_p = [src_l.as_ptr().add(blk), src_r.as_ptr().add(blk)];
            let mut out_p = [out_l.as_mut_ptr().add(blk), out_r.as_mut_ptr().add(blk)];
            proc_rep(eff, in_p.as_ptr(), out_p.as_mut_ptr(), 480);
        }
        let peak = out_l
            .iter()
            .chain(out_r.iter())
            .fold(0.0_f32, |m, &v| m.max(v.abs()));
        let peak_db = 20.0 * (peak.max(1e-12) as f64).log10();
        let audio_ok = out_l.iter().all(|v| v.is_finite())
            && out_r.iter().all(|v| v.is_finite())
            && peak > 0.05
            && peak_db <= -0.99;
        check(
            "10. processReplacing on Kick+Bass+Vocal (480-frm)",
            audio_ok,
            &format!("peak={:.3} dBFS (ceiling -1.00 dBTP)", peak_db),
            &mut failures,
        );

        // In-place equivalence + 0-frame + NaN/Inf torture + Bypass
        disp(eff, EFF_MAINS_CHANGED, 0, 1, null_mut(), 0.0);
        let mut ip_l = src_l.clone();
        let mut ip_r = src_r.clone();
        for blk in (0..n).step_by(480) {
            let in_p = [ip_l.as_ptr().add(blk), ip_r.as_ptr().add(blk)];
            let mut out_p = [ip_l.as_mut_ptr().add(blk), ip_r.as_mut_ptr().add(blk)];
            proc_rep(eff, in_p.as_ptr(), out_p.as_mut_ptr(), 480);
        }
        let ip_diff = ip_l
            .iter()
            .zip(out_l.iter())
            .fold(0.0_f32, |m, (&a, &b)| m.max((a - b).abs()));

        // 0-frame & NaN/Inf torture
        let mut tort_l = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e12, -1e12, 1e-42, 0.25, -0.25];
        let mut tort_r = [f32::INFINITY, f32::NAN, 1e12, -1e12, 1e-42, f32::NEG_INFINITY, -0.25, 0.25];
        let tp_in = [tort_l.as_ptr(), tort_r.as_ptr()];
        let mut tp_out = [tort_l.as_mut_ptr(), tort_r.as_mut_ptr()];
        proc_rep(eff, tp_in.as_ptr(), tp_out.as_mut_ptr(), 0);
        proc_rep(eff, tp_in.as_ptr(), tp_out.as_mut_ptr(), 8);
        let tort_ok = tort_l.iter().all(|v| v.is_finite() && v.abs() <= 10.0)
            && tort_r.iter().all(|v| v.is_finite() && v.abs() <= 10.0);

        // Bypass check (bit-exact passthrough on clean audio)
        disp(eff, EFF_SET_BYPASS, 0, 1, null_mut(), 0.0);
        let mut byp_l = vec![0.0_f32; 480];
        let mut byp_r = vec![0.0_f32; 480];
        let bin_p = [src_l.as_ptr(), src_r.as_ptr()];
        let mut bout_p = [byp_l.as_mut_ptr(), byp_r.as_mut_ptr()];
        proc_rep(eff, bin_p.as_ptr(), bout_p.as_mut_ptr(), 480);
        let byp_diff = byp_l
            .iter()
            .zip(src_l[..480].iter())
            .fold(0.0_f32, |m, (&a, &b)| m.max((a - b).abs()));
        disp(eff, EFF_SET_BYPASS, 0, 0, null_mut(), 0.0);
        check(
            "11. In-place, 0-frame, NaN/Inf torture & Bypass",
            ip_diff == 0.0 && tort_ok && byp_diff == 0.0,
            &format!("inplace_diff={:.1e}, torture_ok={}, bypass_diff={:.1e}", ip_diff, tort_ok, byp_diff),
            &mut failures,
        );

        // Live 2-instance split chain equivalence (PreEQ DLL -> PostEQ DLL vs AllInOne DLL)
        let eff_pre = entry_vst(Some(mock_audio_master));
        let eff_post = entry_vst(Some(mock_audio_master));
        for &(e, mode_v) in &[(eff_pre, 0.5_f32), (eff_post, 1.0_f32)] {
            ((*e).dispatcher)(e, EFF_OPEN, 0, 0, null_mut(), 0.0);
            ((*e).set_parameter)(e, PARAM_MODE as i32, mode_v);
            ((*e).dispatcher)(e, EFF_SET_SAMPLE_RATE, 0, 0, null_mut(), 48000.0);
            ((*e).dispatcher)(e, EFF_SET_BLOCK_SIZE, 0, 480, null_mut(), 0.0);
            ((*e).dispatcher)(e, EFF_MAINS_CHANGED, 0, 1, null_mut(), 0.0);
        }
        let mut mid_l = vec![0.0_f32; n];
        let mut mid_r = vec![0.0_f32; n];
        let mut sp_l = vec![0.0_f32; n];
        let mut sp_r = vec![0.0_f32; n];
        for blk in (0..n).step_by(480) {
            let in_p = [src_l.as_ptr().add(blk), src_r.as_ptr().add(blk)];
            let mut mid_p = [mid_l.as_mut_ptr().add(blk), mid_r.as_mut_ptr().add(blk)];
            ((*eff_pre).process_replacing)(eff_pre, in_p.as_ptr(), mid_p.as_mut_ptr(), 480);
            let mid_cp = [mid_l.as_ptr().add(blk), mid_r.as_ptr().add(blk)];
            let mut out_p = [sp_l.as_mut_ptr().add(blk), sp_r.as_mut_ptr().add(blk)];
            ((*eff_post).process_replacing)(eff_post, mid_cp.as_ptr(), out_p.as_mut_ptr(), 480);
        }
        let split_diff = sp_l
            .iter()
            .zip(out_l.iter())
            .chain(sp_r.iter().zip(out_r.iter()))
            .fold(0.0_f32, |m, (&a, &b)| m.max((a - b).abs()));
        check(
            "12. Live 2-instance PreEQ->PostEQ == AllInOne",
            split_diff < 1e-5,
            &format!("max_diff={:.2e} (limit < 1e-5)", split_diff),
            &mut failures,
        );

        // Clean shutdown & FreeLibrary
        for &e in &[eff_pre, eff_post, eff] {
            ((*e).dispatcher)(e, EFF_STOP_PROCESS, 0, 0, null_mut(), 0.0);
            ((*e).dispatcher)(e, EFF_MAINS_CHANGED, 0, 0, null_mut(), 0.0);
            ((*e).dispatcher)(e, EFF_CLOSE, 0, 0, null_mut(), 0.0);
        }
        let freed = FreeLibrary(hmod) != 0;
        check("13. Clean effClose (3 instances) + FreeLibrary", freed, "unloaded cleanly", &mut failures);
    }

    println!("==========================================================================");
    if failures == 0 {
        println!(" ALL VST2 HOST TESTS PASSED (0 failures).");
    } else {
        println!(" VST2 HOST TESTS FAILED ({} failure(s)).", failures);
        std::process::exit(1);
    }
}
