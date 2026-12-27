//! Minimalist native Win32 child UI panel (520 x 276 px, 6 visible sliders, bilingual 中文 / English,
//! Microsoft YaHei UI) for Equalizer APO 1.4.2 VST2 host.
//! Params 4 (IsoAdpt, 60% default) and 7 (Ceiling, -1.0 dBTP default) stay exposed via the 8-param
//! VST2 ABI & DSP while hidden from the frontend UI. Frontend Bass slider caps at 200% (backend supports 300%).
//! Zero external crates: pure extern "system" FFI to built-in Windows OS DLLs
//! (kernel32.dll, user32.dll, gdi32.dll, comctl32.dll).

use core::ffi::c_void;
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use crate::dsp::{
    clamp01, decode_bass, decode_box_f0, decode_ceiling_db, decode_cutoff, decode_mode,
    decode_protect_db, StageMode, PARAM_BASS, PARAM_BOX_F0, PARAM_CEILING, PARAM_CUTOFF,
    PARAM_ISO_ADPT, PARAM_MODE, PARAM_PROTECT, PARAM_WARMTH,
};
use crate::PluginShared;

pub const UI_WIDTH: i16 = 520;
pub const UI_HEIGHT: i16 = 276;
pub const UI_NUM_SLIDERS: usize = 6; // Visible rows: Mode, Cutoff, Bass, Warmth, BoxF0, Protect (IsoAdpt & Ceiling hidden)
pub const UI_BASS_MAX_NORM: f32 = 2.0 / 3.0; // Frontend Bass cap = 200% (backend VST2 normalized range stays 0..300%)

/// Maps each visual row (0..6) to its underlying VST2 parameter index (0..7).
pub const UI_PARAM_MAP: [usize; UI_NUM_SLIDERS] = [
    PARAM_MODE,
    PARAM_CUTOFF,
    PARAM_BASS,
    PARAM_WARMTH,
    PARAM_BOX_F0,
    PARAM_PROTECT,
];

// Control IDs keyed by underlying VST2 param index (stable for GetDlgItem / WM_HSCROLL)
pub const ID_LANG_TOGGLE: i32 = 150;
pub const ID_SLIDER_BASE: i32 = 200; // 200, 201, 202, 203, 205, 206 (204 & 207 omitted!)
pub const ID_VALUE_BASE: i32 = 300; // 300, 301, 302, 303, 305, 306
pub const ID_LABEL_BASE: i32 = 400; // 400, 401, 402, 403, 405, 406
pub const ID_TITLE: i32 = 500;
pub const ID_FOOTER: i32 = 501;

const PANEL_CLASS_NAME: &str = "LaptopVBassVst2PanelClass";

// Persistent UI language across panel close/reopen (false = Chinese default, true = English)
static UI_LANG_EN: AtomicBool = AtomicBool::new(false);
static ACTIVE_EDITORS: AtomicUsize = AtomicUsize::new(0);

// Bilingual UI strings (VST2 effGetParamName ASCII keys remain 100% unchanged in dsp.rs!)
const UI_TITLE_ZH: &str = "LaptopVBass 0.2.4-alpha — 笔记本虚拟低音";
const UI_TITLE_EN: &str = "LaptopVBass 0.2.4-alpha — Virtual Bass";

const UI_LANG_BTN_WHEN_ZH: &str = "English";
const UI_LANG_BTN_WHEN_EN: &str = "中文";

const UI_FOOTER_ZH: &str = "拖动滑块自动同步到 Equalizer APO";
const UI_FOOTER_EN: &str = "Sliders sync automatically to Equalizer APO";

const PARAM_LABELS_ZH: [&str; UI_NUM_SLIDERS] = [
    "运行模式",
    "低切 / 分频点",
    "虚拟低音量",
    "低音音色倾斜",
    "音箱谐振点",
    "振幅保护阈值",
];

const PARAM_LABELS_EN: [&str; UI_NUM_SLIDERS] = [
    "Mode",
    "Cutoff / Split",
    "Virtual Bass",
    "Bass Tilt",
    "Box Resonance",
    "Excursion Prot",
];

#[inline]
pub fn is_english_ui() -> bool {
    UI_LANG_EN.load(Ordering::Relaxed)
}

#[inline]
pub fn is_row_enabled_for_mode(mode: StageMode, param_idx: usize) -> bool {
    match mode {
        StageMode::AllInOne => true,
        StageMode::PreEq => param_idx <= 4,
        StageMode::PostEq => param_idx == PARAM_MODE || param_idx >= 5,
    }
}

/// Format live bilingual value readout for each parameter (keyed by VST2 param_idx, mode-aware).
pub fn format_param_ui(param_idx: usize, val: f32, mode: StageMode, english: bool) -> String {
    if !is_row_enabled_for_mode(mode, param_idx) {
        return match (mode, english) {
            (StageMode::PreEq, false) => "后级生效".to_string(),
            (StageMode::PreEq, true) => "Post-EQ only".to_string(),
            (StageMode::PostEq, false) => "前级生效".to_string(),
            (StageMode::PostEq, true) => "Pre-EQ only".to_string(),
            (StageMode::AllInOne, _) => String::new(),
        };
    }
    let p = clamp01(val);
    match param_idx {
        PARAM_MODE => match (decode_mode(p), english) {
            (StageMode::AllInOne, false) => "前级+后级".to_string(),
            (StageMode::AllInOne, true) => "Pre + Post".to_string(),
            (StageMode::PreEq, false) => "前级 (Pre-EQ)".to_string(),
            (StageMode::PreEq, true) => "Pre-EQ".to_string(),
            (StageMode::PostEq, false) => "后级 (Post-EQ)".to_string(),
            (StageMode::PostEq, true) => "Post-EQ".to_string(),
        },
        PARAM_CUTOFF => {
            let fc = decode_cutoff(p);
            let is_2b = fc >= 111.99;
            match (is_2b, english) {
                (true, false) => format!("{:.0} Hz (双带)", fc),
                (false, false) => format!("{:.0} Hz (单带)", fc),
                (true, true) => format!("{:.0} Hz (2-Band)", fc),
                (false, true) => format!("{:.0} Hz (1-Band)", fc),
            }
        }
        PARAM_BASS => format!("{:.0} %", decode_bass(p) * 100.0),
        PARAM_ISO_ADPT => format!("{:.0} %", p * 100.0),
        PARAM_WARMTH => {
            let pct = (p * 100.0).round() as i32;
            let tag = if english {
                if pct < 40 {
                    "Warm"
                } else if pct > 60 {
                    "Punchy"
                } else {
                    "Balanced"
                }
            } else if pct < 40 {
                "厚暖"
            } else if pct > 60 {
                "拳感"
            } else {
                "均衡"
            };
            format!("{} % ({})", pct, tag)
        }
        PARAM_BOX_F0 => format!("{:.0} Hz", decode_box_f0(p)),
        PARAM_PROTECT => format!("{:.1} dBFS", decode_protect_db(p)),
        PARAM_CEILING => format!("{:.2} dBTP", decode_ceiling_db(p)),
        _ => String::new(),
    }
}

// Win32 basic types
pub type HWND = *mut c_void;
type HINSTANCE = *mut c_void;
type HMENU = *mut c_void;
type HFONT = *mut c_void;
type HBRUSH = *mut c_void;
type HCURSOR = *mut c_void;
type HICON = *mut c_void;
type HDC = *mut c_void;
type HGDIOBJ = *mut c_void;
type WPARAM = usize;
type LPARAM = isize;
type LRESULT = isize;
type BOOL = i32;
type DWORD = u32;
type UINT = u32;
type ATOM = u16;

type WndProc = unsafe extern "system" fn(HWND, UINT, WPARAM, LPARAM) -> LRESULT;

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

#[repr(C)]
struct CREATESTRUCTW {
    lp_create_params: *mut c_void,
    h_instance: HINSTANCE,
    h_menu: HMENU,
    hwnd_parent: HWND,
    cy: i32,
    cx: i32,
    y: i32,
    x: i32,
    style: i32,
    lpsz_name: *const u16,
    lpsz_class: *const u16,
    dw_ex_style: DWORD,
}

#[repr(C)]
struct INITCOMMONCONTROLSEX {
    dw_size: DWORD,
    dw_icc: DWORD,
}

// Win32 constants
const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: DWORD = 0x0000_0004;
const GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT: DWORD = 0x0000_0002;
const ERROR_CLASS_ALREADY_EXISTS: DWORD = 1410;
const ICC_BAR_CLASSES: DWORD = 0x0000_0004;

const CS_HREDRAW: UINT = 0x0002;
const CS_VREDRAW: UINT = 0x0001;

const WS_CHILD: DWORD = 0x4000_0000;
const WS_VISIBLE: DWORD = 0x1000_0000;
const WS_CLIPCHILDREN: DWORD = 0x0200_0000;
const WS_TABSTOP: DWORD = 0x0001_0000;

const BS_PUSHBUTTON: DWORD = 0x0000_0000;
const BN_CLICKED: u16 = 0;

const SS_LEFT: DWORD = 0x0000_0000;
const SS_RIGHT: DWORD = 0x0000_0002;
const SS_ETCHEDHORZ: DWORD = 0x0000_0010;
const SS_CENTERIMAGE: DWORD = 0x0000_0200;

const TBS_AUTOTICKS: DWORD = 0x0001;
const TBS_HORZ: DWORD = 0x0000;
const TBS_NOTICKS: DWORD = 0x0010;

const WM_NCCREATE: UINT = 0x0081;
const WM_NCDESTROY: UINT = 0x0082;
const WM_SETFONT: UINT = 0x0030;
const WM_COMMAND: UINT = 0x0111;
const WM_HSCROLL: UINT = 0x0114;
const WM_CTLCOLORSTATIC: UINT = 0x0138;

const WM_USER: UINT = 0x0400;
const TBM_GETPOS: UINT = WM_USER;
const TBM_SETPOS: UINT = WM_USER + 5;
const TBM_SETRANGE: UINT = WM_USER + 6;
const TBM_SETTICFREQ: UINT = WM_USER + 20;

const GWLP_USERDATA: i32 = -21;
const COLOR_BTNFACE: i32 = 15;
const COLOR_WINDOWTEXT: i32 = 8;
const COLOR_GRAYTEXT: i32 = 17;
const TRANSPARENT: i32 = 1;
const IDC_ARROW: usize = 32512;

const FW_NORMAL: i32 = 400;
const FW_SEMIBOLD: i32 = 600;
const DEFAULT_CHARSET: DWORD = 1;
const OUT_DEFAULT_PRECIS: DWORD = 0;
const CLIP_DEFAULT_PRECIS: DWORD = 0;
const CLEARTYPE_QUALITY: DWORD = 5;
const DEFAULT_PITCH: DWORD = 0;

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleExW(
        dw_flags: DWORD,
        lp_module_name: *const c_void,
        ph_module: *mut HINSTANCE,
    ) -> BOOL;
    fn GetLastError() -> DWORD;
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassExW(lpwcx: *const WNDCLASSEXW) -> ATOM;
    fn UnregisterClassW(lp_class_name: *const u16, h_instance: HINSTANCE) -> BOOL;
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
    fn EnableWindow(hwnd: HWND, b_enable: BOOL) -> BOOL;
    fn InvalidateRect(hwnd: HWND, lp_rect: *const c_void, b_erase: BOOL) -> BOOL;
    fn DefWindowProcW(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
    fn GetWindowLongPtrW(hwnd: HWND, n_index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: HWND, n_index: i32, dw_new_long: isize) -> isize;
    fn SendMessageW(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
    fn SetWindowTextW(hwnd: HWND, lp_string: *const u16) -> BOOL;
    fn GetDlgCtrlID(hwnd: HWND) -> i32;
    fn GetSysColorBrush(n_index: i32) -> HBRUSH;
    fn GetSysColor(n_index: i32) -> DWORD;
    fn LoadCursorW(h_instance: HINSTANCE, lp_cursor_name: *const u16) -> HCURSOR;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateFontW(
        c_height: i32,
        c_width: i32,
        c_escapement: i32,
        c_orientation: i32,
        c_weight: i32,
        b_italic: DWORD,
        b_underline: DWORD,
        b_strike_out: DWORD,
        i_char_set: DWORD,
        i_out_precision: DWORD,
        i_clip_precision: DWORD,
        i_quality: DWORD,
        i_pitch_and_family: DWORD,
        psz_face_name: *const u16,
    ) -> HFONT;
    fn DeleteObject(ho: HGDIOBJ) -> BOOL;
    fn SetBkMode(hdc: HDC, mode: i32) -> i32;
    fn SetTextColor(hdc: HDC, color: DWORD) -> DWORD;
}

#[link(name = "comctl32")]
extern "system" {
    fn InitCommonControlsEx(picce: *const INITCOMMONCONTROLSEX) -> BOOL;
}

fn to_wide(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}

#[inline]
fn make_lparam(lo: u16, hi: u16) -> LPARAM {
    ((lo as usize) | ((hi as usize) << 16)) as LPARAM
}

struct EditorState {
    shared: Arc<PluginShared>,
    panel_hwnd: HWND,
    title_hwnd: HWND,
    lang_btn_hwnd: HWND,
    labels: [HWND; UI_NUM_SLIDERS],
    sliders: [HWND; UI_NUM_SLIDERS],
    value_labels: [HWND; UI_NUM_SLIDERS],
    footer_hwnd: HWND,
    in_sync: bool,
}

impl EditorState {
    #[inline]
    fn current_mode(&self) -> StageMode {
        decode_mode(self.shared.get_param(PARAM_MODE))
    }

    unsafe fn apply_language_texts(&self) {
        let en = is_english_ui();
        let mode = self.current_mode();
        if !self.title_hwnd.is_null() {
            let t = to_wide(if en { UI_TITLE_EN } else { UI_TITLE_ZH });
            SetWindowTextW(self.title_hwnd, t.as_ptr());
        }
        if !self.lang_btn_hwnd.is_null() {
            let b = to_wide(if en { UI_LANG_BTN_WHEN_EN } else { UI_LANG_BTN_WHEN_ZH });
            SetWindowTextW(self.lang_btn_hwnd, b.as_ptr());
        }
        if !self.footer_hwnd.is_null() {
            let f = to_wide(if en { UI_FOOTER_EN } else { UI_FOOTER_ZH });
            SetWindowTextW(self.footer_hwnd, f.as_ptr());
        }
        let lbls = if en { &PARAM_LABELS_EN } else { &PARAM_LABELS_ZH };
        for row in 0..UI_NUM_SLIDERS {
            let pidx = UI_PARAM_MAP[row];
            if !self.labels[row].is_null() {
                let s = to_wide(lbls[row]);
                SetWindowTextW(self.labels[row], s.as_ptr());
            }
            let val = self.shared.get_param(pidx);
            self.update_value_label(row, val, mode, en);
        }
        if !self.panel_hwnd.is_null() {
            // Erase background so transparent STATIC labels repaint cleanly with zero text ghosting
            InvalidateRect(self.panel_hwnd, null(), 1);
        }
    }

    unsafe fn apply_mode_enable_state(&self) {
        let mode = self.current_mode();
        let en = is_english_ui();
        for row in 0..UI_NUM_SLIDERS {
            let pidx = UI_PARAM_MAP[row];
            let enabled = is_row_enabled_for_mode(mode, pidx);
            let slider = self.sliders[row];
            if !slider.is_null() {
                EnableWindow(slider, if enabled { 1 } else { 0 });
            }
            let val = self.shared.get_param(pidx);
            self.update_value_label(row, val, mode, en);
        }
        if !self.panel_hwnd.is_null() {
            InvalidateRect(self.panel_hwnd, null(), 1);
        }
    }

    unsafe fn sync_all_controls(&mut self) {
        self.in_sync = true;
        let mode = self.current_mode();
        let en = is_english_ui();
        for row in 0..UI_NUM_SLIDERS {
            let pidx = UI_PARAM_MAP[row];
            let val = self.shared.get_param(pidx);
            let slider = self.sliders[row];
            if !slider.is_null() {
                let pos: isize = if pidx == PARAM_MODE {
                    match decode_mode(val) {
                        StageMode::AllInOne => 0,
                        StageMode::PreEq => 1,
                        StageMode::PostEq => 2,
                    }
                } else if pidx == PARAM_BASS {
                    // Frontend-only 200% ceiling (host/config values > 200% pin cleanly to right edge while backend stays intact)
                    ((clamp01(val) / UI_BASS_MAX_NORM).clamp(0.0, 1.0) * 1000.0).round() as isize
                } else {
                    (clamp01(val) * 1000.0).round() as isize
                };
                SendMessageW(slider, TBM_SETPOS, 1, pos);
                EnableWindow(slider, if is_row_enabled_for_mode(mode, pidx) { 1 } else { 0 });
            }
            self.update_value_label(row, val, mode, en);
        }
        if !self.panel_hwnd.is_null() {
            InvalidateRect(self.panel_hwnd, null(), 1);
        }
        self.in_sync = false;
    }

    unsafe fn update_value_label(&self, row: usize, val: f32, mode: StageMode, english: bool) {
        if row < UI_NUM_SLIDERS && !self.value_labels[row].is_null() {
            let pidx = UI_PARAM_MAP[row];
            let text = to_wide(&format_param_ui(pidx, val, mode, english));
            SetWindowTextW(self.value_labels[row], text.as_ptr());
        }
    }
}

unsafe extern "system" fn panel_wnd_proc(
    hwnd: HWND,
    msg: UINT,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = lparam as *const CREATESTRUCTW;
        if !cs.is_null() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lp_create_params as isize);
        }
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EditorState;

    match msg {
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CTLCOLORSTATIC => {
            let hdc = wparam as HDC;
            let ctrl = lparam as HWND;
            SetBkMode(hdc, TRANSPARENT);
            let mut is_muted = false;
            if !state_ptr.is_null() {
                let state = &*state_ptr;
                if ctrl == state.footer_hwnd {
                    is_muted = true;
                } else {
                    let mode = state.current_mode();
                    for row in 0..UI_NUM_SLIDERS {
                        let pidx = UI_PARAM_MAP[row];
                        if !is_row_enabled_for_mode(mode, pidx)
                            && (ctrl == state.labels[row] || ctrl == state.value_labels[row])
                        {
                            is_muted = true;
                            break;
                        }
                    }
                }
            }
            let color = GetSysColor(if is_muted {
                COLOR_GRAYTEXT
            } else {
                COLOR_WINDOWTEXT
            });
            SetTextColor(hdc, color);
            GetSysColorBrush(COLOR_BTNFACE) as LRESULT
        }
        WM_HSCROLL => {
            if !state_ptr.is_null() {
                let state = &mut *state_ptr;
                if !state.in_sync {
                    let slider = lparam as HWND;
                    if !slider.is_null() {
                        let id = GetDlgCtrlID(slider);
                        if let Some(row) = UI_PARAM_MAP
                            .iter()
                            .position(|&pidx| id == ID_SLIDER_BASE + (pidx as i32))
                        {
                            let pidx = UI_PARAM_MAP[row];
                            let cur_mode = state.current_mode();
                            if is_row_enabled_for_mode(cur_mode, pidx) {
                                let pos = SendMessageW(slider, TBM_GETPOS, 0, 0);
                                let norm = if pidx == PARAM_MODE {
                                    match pos {
                                        0 => 0.0_f32,
                                        1 => 0.5_f32,
                                        _ => 1.0_f32,
                                    }
                                } else if pidx == PARAM_BASS {
                                    // Frontend-only 200% cap: trackbar [0..1000] maps to [0.0..2/3]
                                    ((pos.clamp(0, 1000) as f32) / 1000.0) * UI_BASS_MAX_NORM
                                } else {
                                    (pos.clamp(0, 1000) as f32) / 1000.0
                                };
                                state.shared.set_param_from_ui(pidx, norm);
                                if pidx == PARAM_MODE {
                                    state.apply_mode_enable_state();
                                } else {
                                    state.update_value_label(row, norm, cur_mode, is_english_ui());
                                    if !state.value_labels[row].is_null() {
                                        InvalidateRect(state.value_labels[row], null(), 1);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            0
        }
        WM_COMMAND => {
            if !state_ptr.is_null() {
                let state = &*state_ptr;
                let ctrl_id = (wparam & 0xFFFF) as i32;
                let notif = ((wparam >> 16) & 0xFFFF) as u16;
                if notif == BN_CLICKED && ctrl_id == ID_LANG_TOGGLE {
                    let next_en = !UI_LANG_EN.load(Ordering::Relaxed);
                    UI_LANG_EN.store(next_en, Ordering::Relaxed);
                    state.apply_language_texts();
                    return 0;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub struct Win32Editor {
    hwnd: HWND,
    state: Option<Box<EditorState>>,
    font_title: HFONT,
    font_body: HFONT,
    font_btn: HFONT,
    font_small: HFONT,
}

impl Win32Editor {
    pub fn new() -> Self {
        Self {
            hwnd: null_mut(),
            state: None,
            font_title: null_mut(),
            font_body: null_mut(),
            font_btn: null_mut(),
            font_small: null_mut(),
        }
    }

    unsafe fn dll_hinstance() -> HINSTANCE {
        let mut hinst: HINSTANCE = null_mut();
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            panel_wnd_proc as *const c_void,
            &mut hinst,
        );
        hinst
    }

    unsafe fn make_yahei_font(height: i32, weight: i32) -> HFONT {
        let face = to_wide("Microsoft YaHei UI");
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            DEFAULT_PITCH,
            face.as_ptr(),
        )
    }

    pub unsafe fn open(&mut self, parent: HWND, shared: Arc<PluginShared>) -> bool {
        // Close any previously open editor cleanly before creating a new one
        self.close();
        if parent.is_null() {
            return false;
        }

        let icc = INITCOMMONCONTROLSEX {
            dw_size: core::mem::size_of::<INITCOMMONCONTROLSEX>() as DWORD,
            dw_icc: ICC_BAR_CLASSES,
        };
        InitCommonControlsEx(&icc);

        let hinst = Self::dll_hinstance();
        let class_name = to_wide(PANEL_CLASS_NAME);

        let wc = WNDCLASSEXW {
            cb_size: core::mem::size_of::<WNDCLASSEXW>() as UINT,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfn_wnd_proc: Some(panel_wnd_proc),
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: null_mut(),
            h_cursor: LoadCursorW(null_mut(), IDC_ARROW as *const u16),
            hbr_background: GetSysColorBrush(COLOR_BTNFACE),
            lpsz_menu_name: null(),
            lpsz_class_name: class_name.as_ptr(),
            h_icon_sm: null_mut(),
        };
        let atom = RegisterClassExW(&wc);
        if atom == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return false;
        }

        let mut state = Box::new(EditorState {
            shared: Arc::clone(&shared),
            panel_hwnd: null_mut(),
            title_hwnd: null_mut(),
            lang_btn_hwnd: null_mut(),
            labels: [null_mut(); UI_NUM_SLIDERS],
            sliders: [null_mut(); UI_NUM_SLIDERS],
            value_labels: [null_mut(); UI_NUM_SLIDERS],
            footer_hwnd: null_mut(),
            in_sync: true,
        });
        let state_raw: *mut EditorState = &mut *state;

        let en = is_english_ui();
        let panel_hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            to_wide(if en { UI_TITLE_EN } else { UI_TITLE_ZH }).as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN,
            0,
            0,
            UI_WIDTH as i32,
            UI_HEIGHT as i32,
            parent,
            null_mut(),
            hinst,
            state_raw as *mut c_void,
        );
        if panel_hwnd.is_null() {
            if ACTIVE_EDITORS.load(Ordering::Acquire) == 0 {
                UnregisterClassW(class_name.as_ptr(), hinst);
            }
            return false;
        }
        state.panel_hwnd = panel_hwnd;
        ACTIVE_EDITORS.fetch_add(1, Ordering::AcqRel);

        let font_title = Self::make_yahei_font(-16, FW_SEMIBOLD);
        let font_body = Self::make_yahei_font(-15, FW_NORMAL);
        let font_btn = Self::make_yahei_font(-13, FW_NORMAL);
        let font_small = Self::make_yahei_font(-12, FW_NORMAL);

        let cls_static = to_wide("STATIC");
        let cls_button = to_wide("BUTTON");
        let cls_trackbar = to_wide("msctls_trackbar32");

        // Header title (left) + single Language Toggle button (top-right)
        let title_hwnd = CreateWindowExW(
            0,
            cls_static.as_ptr(),
            to_wide(if en { UI_TITLE_EN } else { UI_TITLE_ZH }).as_ptr(),
            WS_CHILD | WS_VISIBLE | SS_LEFT | SS_CENTERIMAGE,
            14,
            10,
            414,
            26,
            panel_hwnd,
            ID_TITLE as usize as HMENU,
            hinst,
            null_mut(),
        );
        if !title_hwnd.is_null() && !font_title.is_null() {
            SendMessageW(title_hwnd, WM_SETFONT, font_title as WPARAM, 1);
        }
        state.title_hwnd = title_hwnd;

        let lang_btn = CreateWindowExW(
            0,
            cls_button.as_ptr(),
            to_wide(if en { UI_LANG_BTN_WHEN_EN } else { UI_LANG_BTN_WHEN_ZH }).as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
            434,
            10,
            72,
            26,
            panel_hwnd,
            ID_LANG_TOGGLE as usize as HMENU,
            hinst,
            null_mut(),
        );
        if !lang_btn.is_null() && !font_btn.is_null() {
            SendMessageW(lang_btn, WM_SETFONT, font_btn as WPARAM, 1);
        }
        state.lang_btn_hwnd = lang_btn;

        // Subtle horizontal divider
        CreateWindowExW(
            0,
            cls_static.as_ptr(),
            to_wide("").as_ptr(),
            WS_CHILD | WS_VISIBLE | SS_ETCHEDHORZ,
            14,
            44,
            492,
            2,
            panel_hwnd,
            null_mut(),
            hinst,
            null_mut(),
        );

        // 6 Visible Parameter Rows (PARAM_ISO_ADPT = 4 and PARAM_CEILING = 7 kept in VST2 ABI, hidden from UI)
        let init_lbls = if en { &PARAM_LABELS_EN } else { &PARAM_LABELS_ZH };
        for row in 0..UI_NUM_SLIDERS {
            let pidx = UI_PARAM_MAP[row];
            let row_y = 54 + (row as i32) * 32;

            let lbl = CreateWindowExW(
                0,
                cls_static.as_ptr(),
                to_wide(init_lbls[row]).as_ptr(),
                WS_CHILD | WS_VISIBLE | SS_LEFT | SS_CENTERIMAGE,
                14,
                row_y,
                118,
                26,
                panel_hwnd,
                (ID_LABEL_BASE + pidx as i32) as usize as HMENU,
                hinst,
                null_mut(),
            );
            if !lbl.is_null() && !font_body.is_null() {
                SendMessageW(lbl, WM_SETFONT, font_body as WPARAM, 1);
            }
            state.labels[row] = lbl;

            let tb_style = if pidx == PARAM_MODE {
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | TBS_HORZ | TBS_AUTOTICKS
            } else {
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | TBS_HORZ | TBS_NOTICKS
            };
            let tb = CreateWindowExW(
                0,
                cls_trackbar.as_ptr(),
                to_wide("").as_ptr(),
                tb_style,
                136,
                row_y,
                232,
                26,
                panel_hwnd,
                (ID_SLIDER_BASE + pidx as i32) as usize as HMENU,
                hinst,
                null_mut(),
            );
            if !tb.is_null() {
                if pidx == PARAM_MODE {
                    SendMessageW(tb, TBM_SETRANGE, 0, make_lparam(0, 2));
                    SendMessageW(tb, TBM_SETTICFREQ, 1, 0);
                } else {
                    SendMessageW(tb, TBM_SETRANGE, 0, make_lparam(0, 1000));
                }
            }
            state.sliders[row] = tb;

            let val_lbl = CreateWindowExW(
                0,
                cls_static.as_ptr(),
                to_wide("").as_ptr(),
                WS_CHILD | WS_VISIBLE | SS_RIGHT | SS_CENTERIMAGE,
                372,
                row_y,
                134,
                26,
                panel_hwnd,
                (ID_VALUE_BASE + pidx as i32) as usize as HMENU,
                hinst,
                null_mut(),
            );
            if !val_lbl.is_null() && !font_body.is_null() {
                SendMessageW(val_lbl, WM_SETFONT, font_body as WPARAM, 1);
            }
            state.value_labels[row] = val_lbl;
        }

        // Compact footer hint (y = 248..268 inside 276 px height)
        let footer = CreateWindowExW(
            0,
            cls_static.as_ptr(),
            to_wide(if en { UI_FOOTER_EN } else { UI_FOOTER_ZH }).as_ptr(),
            WS_CHILD | WS_VISIBLE | SS_LEFT | SS_CENTERIMAGE,
            14,
            248,
            492,
            20,
            panel_hwnd,
            ID_FOOTER as usize as HMENU,
            hinst,
            null_mut(),
        );
        if !footer.is_null() && !font_small.is_null() {
            SendMessageW(footer, WM_SETFONT, font_small as WPARAM, 1);
        }
        state.footer_hwnd = footer;

        state.sync_all_controls();
        shared.clear_ui_dirty();

        self.hwnd = panel_hwnd;
        self.state = Some(state);
        self.font_title = font_title;
        self.font_body = font_body;
        self.font_btn = font_btn;
        self.font_small = font_small;
        true
    }

    pub unsafe fn idle(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        if let Some(state) = self.state.as_mut() {
            if state.shared.take_ui_dirty() {
                state.sync_all_controls();
            }
        }
    }

    pub unsafe fn close(&mut self) {
        // Destroy child window FIRST so panel_wnd_proc can no longer touch EditorState
        if !self.hwnd.is_null() {
            DestroyWindow(self.hwnd);
            self.hwnd = null_mut();
            let prev = ACTIVE_EDITORS.fetch_sub(1, Ordering::AcqRel);
            if prev == 1 {
                let class_name = to_wide(PANEL_CLASS_NAME);
                UnregisterClassW(class_name.as_ptr(), Self::dll_hinstance());
            }
        }
        self.state = None;
        if !self.font_title.is_null() {
            DeleteObject(self.font_title);
            self.font_title = null_mut();
        }
        if !self.font_body.is_null() {
            DeleteObject(self.font_body);
            self.font_body = null_mut();
        }
        if !self.font_btn.is_null() {
            DeleteObject(self.font_btn);
            self.font_btn = null_mut();
        }
        if !self.font_small.is_null() {
            DeleteObject(self.font_small);
            self.font_small = null_mut();
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }
}

impl Drop for Win32Editor {
    fn drop(&mut self) {
        unsafe {
            self.close();
        }
    }
}
