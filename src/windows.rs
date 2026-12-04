use crate::screen::rgb888_to_rgb555;
use std::path::Path;

pub const VK_LWIN: u32 = 0x5B;
pub const VK_RWIN: u32 = 0x5C;
pub const VK_F9: u32 = 0x78;
pub const VK_PACKET_U32: u32 = 0xE7;

fn is_modifier_vk(vk_code: u32) -> bool {
    matches!(vk_code, 0x10..=0x12 | 0xA0..=0xA5 | VK_LWIN | VK_RWIN)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCaptureAction {
    PassThrough,
    SwallowOnly,
    SwallowAndForward { vk: i32, down: bool },
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct KeyCaptureMachine {
    held_keys: Vec<u32>,
}

impl KeyCaptureMachine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_active_capture(&self) -> bool {
        !self.held_keys.is_empty()
    }

    pub fn has_held_modifier(&self) -> bool {
        self.held_keys.iter().any(|&vk| is_modifier_vk(vk))
    }

    pub fn on_key_event(
        &mut self,
        vk_code: u32,
        down: bool,
        injected: bool,
        app_focused: bool,
        capture_enabled: bool,
    ) -> KeyCaptureAction {
        if injected || vk_code == 0 || vk_code > 255 || vk_code == VK_PACKET_U32 {
            return KeyCaptureAction::PassThrough;
        }
        if down {
            if !app_focused || !capture_enabled {
                return KeyCaptureAction::PassThrough;
            }
            if vk_code == VK_F9 && !self.has_held_modifier() {
                return KeyCaptureAction::PassThrough;
            }
            if self.held_keys.contains(&vk_code) {
                if is_modifier_vk(vk_code) {
                    return KeyCaptureAction::SwallowOnly;
                }
            } else {
                self.held_keys.push(vk_code);
            }
            KeyCaptureAction::SwallowAndForward {
                vk: vk_code as i32,
                down: true,
            }
        } else if let Some(pos) = self.held_keys.iter().position(|&k| k == vk_code) {
            self.held_keys.remove(pos);
            KeyCaptureAction::SwallowAndForward {
                vk: vk_code as i32,
                down: false,
            }
        } else {
            KeyCaptureAction::PassThrough
        }
    }

    pub fn release_all(&mut self) -> Vec<i32> {
        std::mem::take(&mut self.held_keys)
            .into_iter()
            .rev()
            .map(|vk| vk as i32)
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookControlCommand {
    Reinstall,
    FocusLost,
    ReleaseAll,
    SetCaptureEnabled(bool),
}

pub fn format_hook_control_command(cmd: HookControlCommand) -> &'static str {
    match cmd {
        HookControlCommand::Reinstall => "R\n",
        HookControlCommand::FocusLost => "F\n",
        HookControlCommand::ReleaseAll => "A\n",
        HookControlCommand::SetCaptureEnabled(true) => "C 1\n",
        HookControlCommand::SetCaptureEnabled(false) => "C 0\n",
    }
}

pub fn parse_hook_control_command(line: &str) -> Option<HookControlCommand> {
    match line.trim() {
        "R" => Some(HookControlCommand::Reinstall),
        "F" => Some(HookControlCommand::FocusLost),
        "A" => Some(HookControlCommand::ReleaseAll),
        "C 1" => Some(HookControlCommand::SetCaptureEnabled(true)),
        "C 0" => Some(HookControlCommand::SetCaptureEnabled(false)),
        _ => None,
    }
}

pub fn format_hook_event_line(vk: i32, down: bool, system: bool) -> String {
    format!("K {} {} {}\n", vk, u8::from(down), u8::from(system))
}

pub fn parse_hook_event_line(line: &str) -> Option<(i32, bool, bool)> {
    let mut parts = line.split_whitespace();
    if parts.next()? != "K" {
        return None;
    }
    let vk: i32 = parts.next()?.parse().ok()?;
    if !(0..=255).contains(&vk) {
        return None;
    }
    let down = match parts.next()? {
        "1" => true,
        "0" => false,
        _ => return None,
    };
    let system = match parts.next()? {
        "1" => true,
        "0" => false,
        _ => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((vk, down, system))
}

pub fn bgra_top_down_to_rgb555(
    bgra: &[u8],
    width: u32,
    height: u32,
    stride_bytes: usize,
) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("invalid zero image dimension".to_string());
    }
    let w = width as usize;
    let h = height as usize;
    let row_bytes = w
        .checked_mul(4)
        .ok_or_else(|| "image width overflow".to_string())?;
    if stride_bytes < row_bytes {
        return Err(format!(
            "stride_bytes ({stride_bytes}) is smaller than width * 4 ({row_bytes})"
        ));
    }
    let required_len = h
        .checked_mul(stride_bytes)
        .ok_or_else(|| "image buffer size overflow".to_string())?;
    if bgra.len() < required_len {
        return Err(format!(
            "source buffer too short ({} < {required_len})",
            bgra.len()
        ));
    }
    let out_bytes = w
        .checked_mul(h)
        .and_then(|px| px.checked_mul(2))
        .ok_or_else(|| "output RGB555 size overflow".to_string())?;
    let mut out = Vec::with_capacity(out_bytes);
    for y in 0..h {
        let row_start = y * stride_bytes;
        let row = &bgra[row_start..row_start + row_bytes];
        for px in row.as_chunks::<4>().0 {
            let word = rgb888_to_rgb555(px[2], px[1], px[0]);
            out.extend_from_slice(&word.to_le_bytes());
        }
    }
    Ok(out)
}

pub fn normalize_virtual_desktop_coord(
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
    vw: i32,
    vh: i32,
) -> (i32, i32) {
    let map_axis = |pos: i32, origin: i32, span: i32| -> i32 {
        if span <= 1 {
            return 0;
        }
        let max_rel = (span as i64) - 1;
        let rel = ((pos as i64) - (origin as i64)).clamp(0, max_rel);
        ((rel * 65_535 + max_rel / 2) / max_rel).clamp(0, 65_535) as i32
    };
    (map_axis(x, vx, vw), map_axis(y, vy, vh))
}

fn parse_mac_token(token: &str) -> Option<String> {
    let trimmed = token.trim().trim_matches('"').trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() != 17 {
        return None;
    }
    let sep = bytes[2];
    if sep != b'-' && sep != b':' {
        return None;
    }
    for (idx, &b) in bytes.iter().enumerate() {
        if idx % 3 == 2 {
            if b != sep {
                return None;
            }
        } else if !b.is_ascii_hexdigit() {
            return None;
        }
    }
    let hex: String = trimmed
        .chars()
        .filter(|&c| c != '-' && c != ':')
        .collect::<String>()
        .to_ascii_uppercase();
    if hex == "000000000000" || hex == "020000000000" || hex == "FFFFFFFFFFFF" {
        return None;
    }
    let first_byte = u8::from_str_radix(&hex[..2], 16).ok()?;
    if first_byte & 1 != 0 {
        return None;
    }
    Some(hex)
}

fn extract_mac_from_line(line: &str) -> Option<String> {
    for part in line.split([',', ' ', '\t', ';']) {
        let candidate = part.trim().trim_matches('"');
        if let Some(mac) = parse_mac_token(candidate) {
            return Some(mac);
        }
        if let Some((_, rhs)) = candidate.split_once(':') {
            if let Some(mac) = parse_mac_token(rhs) {
                return Some(mac);
            }
        }
    }
    None
}

pub fn parse_windows_mac_output(output: &str) -> Option<String> {
    let mut connected_fallback: Option<String> = None;
    let mut disconnected_fallback: Option<String> = None;
    for line in output.lines() {
        let Some(mac) = extract_mac_from_line(line) else {
            continue;
        };
        let lower = line.to_ascii_lowercase();
        if lower.contains("\\device\\tcpip_") {
            return Some(mac);
        }
        if !lower.contains("disconnected") {
            if connected_fallback.is_none() {
                connected_fallback = Some(mac);
            }
        } else if disconnected_fallback.is_none() {
            disconnected_fallback = Some(mac);
        }
    }
    connected_fallback.or(disconnected_fallback)
}

pub fn utf16_null_terminated(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn from_utf16_null_terminated(units: &[u16]) -> String {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

fn sanitize_cmd_value(raw: &str) -> String {
    raw.chars()
        .filter(|&c| !matches!(c, '\0' | '\r' | '\n' | '"' | '%'))
        .collect()
}

fn join_win_path(dir: &str, file: &str) -> String {
    let trimmed = dir.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        file.to_string()
    } else {
        format!("{trimmed}\\{file}")
    }
}

pub fn build_windows_update_cmd(
    pid: u32,
    staged_zip_dir: &Path,
    install_dir: &Path,
    exe_name: &str,
) -> String {
    let staged_dir = sanitize_cmd_value(&staged_zip_dir.to_string_lossy());
    let inst_dir = sanitize_cmd_value(&install_dir.to_string_lossy());
    let clean_exe: String = exe_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    let safe_exe = if clean_exe.is_empty() || clean_exe == "." || clean_exe == ".." {
        "ultradesk-rust.exe"
    } else {
        clean_exe.as_str()
    };

    let staged_exe = join_win_path(&staged_dir, safe_exe);
    let install_exe = join_win_path(&inst_dir, safe_exe);
    let staged_viewer = join_win_path(&staged_dir, "viewer.html");
    let install_viewer = join_win_path(&inst_dir, "viewer.html");
    let staged_dict = join_win_path(&staged_dir, "8bit.dat");
    let install_dict = join_win_path(&inst_dir, "8bit.dat");
    let staged_clean = staged_dir.trim_end_matches(['\\', '/']);

    [
        "@echo off".to_string(),
        "setlocal".to_string(),
        "set /a tries=0".to_string(),
        ":waitloop".to_string(),
        format!(
            "tasklist /FI \"PID eq {pid}\" /FO CSV /NH 2>nul | findstr /C:\"\\\"{pid}\\\"\" >nul 2>&1"
        ),
        "if errorlevel 1 goto copyfiles".to_string(),
        "set /a tries+=1".to_string(),
        "if %tries% geq 60 goto copyfiles".to_string(),
        "ping -n 2 127.0.0.1 >nul".to_string(),
        "goto waitloop".to_string(),
        ":copyfiles".to_string(),
        "ping -n 2 127.0.0.1 >nul".to_string(),
        "set /a copytries=0".to_string(),
        ":copyretry".to_string(),
        format!("copy /Y \"{staged_exe}\" \"{install_exe}\" >nul"),
        "if errorlevel 1 (".to_string(),
        "    set /a copytries+=1".to_string(),
        "    if %copytries% lss 5 (".to_string(),
        "        ping -n 2 127.0.0.1 >nul".to_string(),
        "        goto copyretry".to_string(),
        "    )".to_string(),
        ")".to_string(),
        format!("if exist \"{staged_viewer}\" copy /Y \"{staged_viewer}\" \"{install_viewer}\" >nul"),
        format!("if exist \"{staged_dict}\" copy /Y \"{staged_dict}\" \"{install_dict}\" >nul"),
        format!("start \"\" \"{install_exe}\""),
        format!("rmdir /S /Q \"{staged_clean}\" >nul 2>&1"),
        "del \"%~f0\" >nul 2>&1".to_string(),
    ]
    .join("\r\n")
        + "\r\n"
}

#[cfg(not(target_os = "windows"))]
pub fn init_dpi_awareness() {}

#[cfg(not(target_os = "windows"))]
pub fn attach_parent_console() {}

#[cfg(not(target_os = "windows"))]
pub struct WindowsKeyCaptureHook;

#[cfg(not(target_os = "windows"))]
impl WindowsKeyCaptureHook {
    pub fn install(_target_hwnd: isize, _session: crate::session::ControlSession) -> Option<Self> {
        None
    }

    pub fn promote_to_front(&self) {}

    pub fn on_focus_lost(&self) {}

    pub fn release_all_held(&self) {}

    pub fn set_capture_enabled(&self, _enabled: bool) {}
}

#[cfg(not(target_os = "windows"))]
pub fn run_win_key_hook_helper(_target_hwnd: isize, _parent_pid: u32) -> i32 {
    1
}

pub fn configure_no_window(cmd: &mut std::process::Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(target_os = "windows"))]
    let _ = cmd;
}

fn pack_channels_to_rgba(r: &[u8], g: &[u8], b: &[u8], a: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(r.len() * 4);
    for i in 0..r.len() {
        rgba.extend_from_slice(&[r[i], g[i], b[i], a[i]]);
    }
    rgba
}

pub fn windows_color_cursor_to_rgba(
    width: u32,
    height: u32,
    hot_x: u16,
    hot_y: u16,
    bgra_top_down: &[u8],
    mask_1bpp_top_down: Option<&[u8]>,
) -> Option<crate::cursor::RgbaCursor> {
    if !(1..=256).contains(&width) || !(1..=256).contains(&height) {
        return None;
    }
    let w = width as usize;
    let h = height as usize;
    let expected_bgra = w.checked_mul(h)?.checked_mul(4)?;
    if bgra_top_down.len() < expected_bgra {
        return None;
    }
    let hot_x = hot_x.min((w - 1) as u16);
    let hot_y = hot_y.min((h - 1) as u16);
    let px_count = w * h;
    let uses_alpha = bgra_top_down[..expected_bgra]
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[3] != 0);

    if uses_alpha {
        let mut rgba = Vec::with_capacity(expected_bgra);
        for px in bgra_top_down[..expected_bgra].as_chunks::<4>().0 {
            rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
        return Some(crate::cursor::RgbaCursor {
            width,
            height,
            hot_x,
            hot_y,
            rgba,
        });
    }

    let mask_stride = w.div_ceil(32) * 4;
    if let Some(mask) = mask_1bpp_top_down {
        if mask.len() < mask_stride * h {
            return None;
        }
    }

    let mut r_buf = vec![0u8; px_count];
    let mut g_buf = vec![0u8; px_count];
    let mut b_buf = vec![0u8; px_count];
    let mut a_buf = vec![255u8; px_count];
    let mut inverted = vec![false; px_count];

    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            let off = idx * 4;
            let b = bgra_top_down[off];
            let g = bgra_top_down[off + 1];
            let r = bgra_top_down[off + 2];
            if let Some(mask) = mask_1bpp_top_down {
                let mask_bit = (mask[y * mask_stride + x / 8] & (0x80 >> (x % 8))) != 0;
                if mask_bit {
                    if b != 0 || g != 0 || r != 0 {
                        inverted[idx] = true;
                    }
                    a_buf[idx] = 0;
                    continue;
                }
            }
            r_buf[idx] = r;
            g_buf[idx] = g;
            b_buf[idx] = b;
        }
    }

    crate::cursor::apply_inverted_outline_rgba(
        &mut r_buf, &mut g_buf, &mut b_buf, &mut a_buf, &inverted, w, h,
    );

    Some(crate::cursor::RgbaCursor {
        width,
        height,
        hot_x,
        hot_y,
        rgba: pack_channels_to_rgba(&r_buf, &g_buf, &b_buf, &a_buf),
    })
}

pub fn windows_mono_cursor_to_rgba(
    width: u32,
    height: u32,
    hot_x: u16,
    hot_y: u16,
    and_mask_top_down: &[u8],
    xor_mask_top_down: &[u8],
) -> Option<crate::cursor::RgbaCursor> {
    if !(1..=256).contains(&width) || !(1..=256).contains(&height) {
        return None;
    }
    let w = width as usize;
    let h = height as usize;
    let mask_stride = w.div_ceil(32) * 4;
    let required_mask = mask_stride.checked_mul(h)?;
    if and_mask_top_down.len() < required_mask || xor_mask_top_down.len() < required_mask {
        return None;
    }
    let hot_x = hot_x.min((w - 1) as u16);
    let hot_y = hot_y.min((h - 1) as u16);
    let px_count = w * h;

    let mut r_buf = vec![0u8; px_count];
    let mut g_buf = vec![0u8; px_count];
    let mut b_buf = vec![0u8; px_count];
    let mut a_buf = vec![0u8; px_count];
    let mut inverted = vec![false; px_count];

    for y in 0..h {
        let row_off = y * mask_stride;
        for x in 0..w {
            let byte_idx = row_off + x / 8;
            let bit = 0x80 >> (x % 8);
            let and_one = (and_mask_top_down[byte_idx] & bit) != 0;
            let xor_one = (xor_mask_top_down[byte_idx] & bit) != 0;
            let idx = y * w + x;
            match (and_one, xor_one) {
                (true, false) => {}
                (false, false) => {
                    a_buf[idx] = 255;
                }
                (false, true) => {
                    r_buf[idx] = 255;
                    g_buf[idx] = 255;
                    b_buf[idx] = 255;
                    a_buf[idx] = 255;
                }
                (true, true) => {
                    inverted[idx] = true;
                }
            }
        }
    }

    crate::cursor::apply_inverted_outline_rgba(
        &mut r_buf, &mut g_buf, &mut b_buf, &mut a_buf, &inverted, w, h,
    );

    Some(crate::cursor::RgbaCursor {
        width,
        height,
        hot_x,
        hot_y,
        rgba: pack_channels_to_rgba(&r_buf, &g_buf, &b_buf, &a_buf),
    })
}

#[cfg(target_os = "windows")]
mod win32 {
    use super::{
        bgra_top_down_to_rgb555, from_utf16_null_terminated, normalize_virtual_desktop_coord,
        utf16_null_terminated, windows_color_cursor_to_rgba, windows_mono_cursor_to_rgba,
    };
    use crate::host::{CapturedCursor, Capturer, Injector};
    use crate::input::{decode_host_input, HostInputEvent, KEY_DOWN, SYS_KEY_DOWN, VK_PACKET};
    use crate::screen::{MonitorRect, MAX_DISPLAY_HEIGHT, MAX_DISPLAY_PIXELS, MAX_DISPLAY_WIDTH};
    use std::ffi::c_void;
    use std::ptr::null_mut;

    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const STD_ERROR_HANDLE: u32 = (-12i32) as u32;

    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;
    const SM_XVIRTUALSCREEN: i32 = 76;
    const SM_YVIRTUALSCREEN: i32 = 77;
    const SM_CXVIRTUALSCREEN: i32 = 78;
    const SM_CYVIRTUALSCREEN: i32 = 79;

    const MONITORINFOF_PRIMARY: u32 = 1;

    const DIB_RGB_COLORS: u32 = 0;
    const BI_RGB: u32 = 0;
    const SRCCOPY: u32 = 0x00CC_0020;
    const CAPTUREBLT: u32 = 0x4000_0000;

    const INPUT_MOUSE: u32 = 0;
    const INPUT_KEYBOARD: u32 = 1;

    const MOUSEEVENTF_MOVE: u32 = 0x0001;
    const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
    const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
    const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
    const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
    const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
    const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
    const MOUSEEVENTF_XDOWN: u32 = 0x0080;
    const MOUSEEVENTF_XUP: u32 = 0x0100;
    const MOUSEEVENTF_WHEEL: u32 = 0x0800;
    const MOUSEEVENTF_HWHEEL: u32 = 0x1000;
    const MOUSEEVENTF_VIRTUALDESK: u32 = 0x4000;
    const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;

    const XBUTTON1: u32 = 0x0001;
    const XBUTTON2: u32 = 0x0002;

    const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const KEYEVENTF_UNICODE: u32 = 0x0004;
    const MAPVK_VK_TO_VSC: u32 = 0;

    const WH_KEYBOARD_LL: i32 = 13;
    const WM_KEYDOWN_HOOK: usize = 0x0100;
    const WM_KEYUP_HOOK: usize = 0x0101;
    const WM_SYSKEYDOWN_HOOK: usize = 0x0104;
    const WM_SYSKEYUP_HOOK: usize = 0x0105;
    const LLKHF_INJECTED: u32 = 0x0000_0010;
    const GA_ROOT: u32 = 2;
    const GA_ROOTOWNER: u32 = 3;
    const WM_QUIT_MSG: u32 = 0x0012;
    const WM_APP_REINSTALL_HOOK: u32 = 0x8001;
    const PM_NOREMOVE: u32 = 0x0000;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const INFINITE_WAIT: u32 = 0xFFFF_FFFF;
    const ULTRADESK_INJECTED_EXTRA_INFO: usize = 0x5544_534B;

    type LowLevelKeyboardProc = unsafe extern "system" fn(i32, usize, isize) -> isize;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WinPoint {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WinMsg {
        hwnd: *mut c_void,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt: WinPoint,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct KbdLlHookStruct {
        vk_code: u32,
        scan_code: u32,
        flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    type FarProc = Option<unsafe extern "system" fn() -> isize>;
    type MonitorEnumProc =
        Option<unsafe extern "system" fn(*mut c_void, *mut c_void, *mut WinRect, isize) -> i32>;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WinRect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WinMonitorInfo {
        cb_size: u32,
        rc_monitor: WinRect,
        rc_work: WinRect,
        dw_flags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WinBitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WinRgbQuad {
        rgb_blue: u8,
        rgb_green: u8,
        rgb_red: u8,
        rgb_reserved: u8,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WinBitmapInfo {
        bmi_header: WinBitmapInfoHeader,
        bmi_colors: [WinRgbQuad; 1],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WinBitmapInfoMono {
        bmi_header: WinBitmapInfoHeader,
        bmi_colors: [WinRgbQuad; 2],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WinCursorInfo {
        cb_size: u32,
        flags: u32,
        h_cursor: *mut c_void,
        pt_screen_pos: WinPoint,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WinIconInfo {
        f_icon: i32,
        x_hotspot: u32,
        y_hotspot: u32,
        hbm_mask: *mut c_void,
        hbm_color: *mut c_void,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WinBitmap {
        bm_type: i32,
        bm_width: i32,
        bm_height: i32,
        bm_width_bytes: i32,
        bm_planes: u16,
        bm_bits_pixel: u16,
        bm_bits: *mut c_void,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WinMouseInput {
        dx: i32,
        dy: i32,
        mouse_data: u32,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WinKeybdInput {
        w_vk: u16,
        w_scan: u16,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    union WinInputUnion {
        mi: WinMouseInput,
        ki: WinKeybdInput,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WinInput {
        r#type: u32,
        u: WinInputUnion,
    }

    impl WinInput {
        fn mouse(dx: i32, dy: i32, mouse_data: u32, dw_flags: u32) -> Self {
            Self {
                r#type: INPUT_MOUSE,
                u: WinInputUnion {
                    mi: WinMouseInput {
                        dx,
                        dy,
                        mouse_data,
                        dw_flags,
                        time: 0,
                        dw_extra_info: 0,
                    },
                },
            }
        }

        fn key(w_vk: u16, w_scan: u16, dw_flags: u32) -> Self {
            Self {
                r#type: INPUT_KEYBOARD,
                u: WinInputUnion {
                    ki: WinKeybdInput {
                        w_vk,
                        w_scan,
                        dw_flags,
                        time: 0,
                        dw_extra_info: ULTRADESK_INJECTED_EXTRA_INFO,
                    },
                },
            }
        }
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
        fn OpenProcess(
            dw_desired_access: u32,
            b_inherit_handle: i32,
            dw_process_id: u32,
        ) -> *mut c_void;
        fn WaitForSingleObject(h_handle: *mut c_void, dw_milliseconds: u32) -> u32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
        fn AttachConsole(dw_process_id: u32) -> i32;
        fn GetStdHandle(n_std_handle: u32) -> *mut c_void;
        fn SetStdHandle(n_std_handle: u32, h_handle: *mut c_void) -> i32;
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const std::ffi::c_char) -> FarProc;
        fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut c_void;
        fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(h_mem: *mut c_void) -> i32;
        fn GlobalFree(h_mem: *mut c_void) -> *mut c_void;
        fn GlobalSize(h_mem: *mut c_void) -> usize;
        fn PeekNamedPipe(
            h_named_pipe: *mut c_void,
            lp_buffer: *mut c_void,
            n_buffer_size: u32,
            lp_bytes_read: *mut u32,
            lp_total_bytes_avail: *mut u32,
            lp_bytes_left_this_message: *mut u32,
        ) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn SetProcessDPIAware() -> i32;
        fn OpenClipboard(hwnd_new_owner: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn EmptyClipboard() -> i32;
        fn GetClipboardData(u_format: u32) -> *mut c_void;
        fn SetClipboardData(u_format: u32, h_mem: *mut c_void) -> *mut c_void;
        fn EnumDisplayMonitors(
            hdc: *mut c_void,
            lprc_clip: *const WinRect,
            lpfn_enum: MonitorEnumProc,
            dw_data: isize,
        ) -> i32;
        fn GetMonitorInfoW(h_monitor: *mut c_void, lpmi: *mut WinMonitorInfo) -> i32;
        fn GetSystemMetrics(n_index: i32) -> i32;
        fn GetDC(hwnd: *mut c_void) -> *mut c_void;
        fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
        fn GetCursorPos(lp_point: *mut WinPoint) -> i32;
        fn GetCursorInfo(pci: *mut WinCursorInfo) -> i32;
        fn GetIconInfo(h_icon: *mut c_void, piconinfo: *mut WinIconInfo) -> i32;
        fn SendInput(c_inputs: u32, p_inputs: *const WinInput, cb_size: i32) -> u32;
        fn MapVirtualKeyW(u_code: u32, u_map_type: u32) -> u32;
        fn SetWindowsHookExW(
            id_hook: i32,
            lpfn: LowLevelKeyboardProc,
            hmod: *mut c_void,
            dw_thread_id: u32,
        ) -> *mut c_void;
        fn UnhookWindowsHookEx(hhk: *mut c_void) -> i32;
        fn CallNextHookEx(hhk: *mut c_void, n_code: i32, w_param: usize, l_param: isize) -> isize;
        fn GetForegroundWindow() -> *mut c_void;
        fn IsChild(hwnd_parent: *mut c_void, hwnd: *mut c_void) -> i32;
        fn GetAncestor(hwnd: *mut c_void, ga_flags: u32) -> *mut c_void;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn IsIconic(hwnd: *mut c_void) -> i32;
        fn PeekMessageW(
            lp_msg: *mut WinMsg,
            hwnd: *mut c_void,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
            w_remove_msg: u32,
        ) -> i32;
        fn GetMessageW(
            lp_msg: *mut WinMsg,
            hwnd: *mut c_void,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
        ) -> i32;
        fn TranslateMessage(lp_msg: *const WinMsg) -> i32;
        fn DispatchMessageW(lp_msg: *const WinMsg) -> isize;
        fn PostThreadMessageW(id_thread: u32, msg: u32, w_param: usize, l_param: isize) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
        fn DeleteDC(hdc: *mut c_void) -> i32;
        fn SelectObject(hdc: *mut c_void, h: *mut c_void) -> *mut c_void;
        fn DeleteObject(ho: *mut c_void) -> i32;
        fn BitBlt(
            hdc: *mut c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            hdc_src: *mut c_void,
            x1: i32,
            y1: i32,
            rop: u32,
        ) -> i32;
        fn CreateDIBSection(
            hdc: *mut c_void,
            pbmi: *const WinBitmapInfo,
            usage: u32,
            ppv_bits: *mut *mut c_void,
            h_section: *mut c_void,
            offset: u32,
        ) -> *mut c_void;
        fn GetObjectW(h: *mut c_void, c: i32, pv: *mut c_void) -> i32;
        fn GetDIBits(
            hdc: *mut c_void,
            hbm: *mut c_void,
            start: u32,
            c_lines: u32,
            lpv_bits: *mut c_void,
            lpbmi: *mut c_void,
            usage: u32,
        ) -> i32;
        fn GdiFlush() -> i32;
    }

    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptGenRandom(
            h_algorithm: *mut c_void,
            pb_buffer: *mut u8,
            cb_buffer: u32,
            dw_flags: u32,
        ) -> i32;
    }

    pub fn init_dpi_awareness() {
        let user32_name = utf16_null_terminated("user32.dll");
        unsafe {
            let hmod = GetModuleHandleW(user32_name.as_ptr());
            if !hmod.is_null() {
                if let Some(proc_fn) =
                    GetProcAddress(hmod, c"SetProcessDpiAwarenessContext".as_ptr())
                {
                    let set_ctx = std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        unsafe extern "system" fn(*mut c_void) -> i32,
                    >(proc_fn);
                    let per_monitor_v2 = (-4isize) as *mut c_void;
                    if set_ctx(per_monitor_v2) != 0 {
                        return;
                    }
                }
            }
            let _ = SetProcessDPIAware();
        }
    }

    pub fn attach_parent_console() {
        let invalid = (-1isize) as *mut c_void;
        let is_valid = |h: *mut c_void| !h.is_null() && h != invalid;
        unsafe {
            let saved = [
                (STD_INPUT_HANDLE, GetStdHandle(STD_INPUT_HANDLE)),
                (STD_OUTPUT_HANDLE, GetStdHandle(STD_OUTPUT_HANDLE)),
                (STD_ERROR_HANDLE, GetStdHandle(STD_ERROR_HANDLE)),
            ];
            if saved.iter().all(|&(_, h)| is_valid(h)) {
                return;
            }
            if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
                for &(id, handle) in &saved {
                    if is_valid(handle) {
                        let _ = SetStdHandle(id, handle);
                    }
                }
            }
        }
    }

    pub fn wait_pipe_readable(
        stdout: &std::process::ChildStdout,
        deadline: std::time::Instant,
    ) -> std::io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        let handle = stdout.as_raw_handle();
        loop {
            let mut avail: u32 = 0;
            let ok =
                unsafe { PeekNamedPipe(handle, null_mut(), 0, null_mut(), &mut avail, null_mut()) };
            if ok == 0 || avail > 0 {
                return Ok(());
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "timed out waiting for ffmpeg output",
                ));
            }
            let wait = deadline
                .duration_since(now)
                .min(std::time::Duration::from_millis(1));
            std::thread::sleep(wait);
        }
    }

    pub fn fill_os_random(buf: &mut [u8]) -> bool {
        if buf.is_empty() {
            return true;
        }
        for chunk in buf.chunks_mut(u32::MAX as usize) {
            let status = unsafe {
                BCryptGenRandom(
                    null_mut(),
                    chunk.as_mut_ptr(),
                    chunk.len() as u32,
                    BCRYPT_USE_SYSTEM_PREFERRED_RNG,
                )
            };
            if status != 0 {
                return false;
            }
        }
        true
    }

    struct ClipboardGuard;

    impl ClipboardGuard {
        fn open() -> Option<Self> {
            for attempt in 0..3 {
                if unsafe { OpenClipboard(null_mut()) } != 0 {
                    return Some(Self);
                }
                if attempt < 2 {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            }
            None
        }
    }

    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    struct GlobalLockGuard(*mut c_void);

    impl Drop for GlobalLockGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = GlobalUnlock(self.0);
            }
        }
    }

    pub fn get_clipboard_text() -> Option<String> {
        let _clip = ClipboardGuard::open()?;
        unsafe {
            let handle = GetClipboardData(CF_UNICODETEXT);
            if handle.is_null() {
                return None;
            }
            let ptr = GlobalLock(handle) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let _lock = GlobalLockGuard(handle);
            let max_units = GlobalSize(handle) / std::mem::size_of::<u16>();
            let units = std::slice::from_raw_parts(ptr, max_units);
            Some(from_utf16_null_terminated(units))
        }
    }

    pub fn set_clipboard_text(text: &str) -> bool {
        let units = utf16_null_terminated(text);
        let Some(byte_len) = units.len().checked_mul(std::mem::size_of::<u16>()) else {
            return false;
        };
        unsafe {
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
            if hmem.is_null() {
                return false;
            }
            let dst = GlobalLock(hmem) as *mut u16;
            if dst.is_null() {
                let _ = GlobalFree(hmem);
                return false;
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), dst, units.len());
            let _ = GlobalUnlock(hmem);

            let Some(_clip) = ClipboardGuard::open() else {
                let _ = GlobalFree(hmem);
                return false;
            };
            if EmptyClipboard() == 0 {
                let _ = GlobalFree(hmem);
                return false;
            }
            if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                let _ = GlobalFree(hmem);
                return false;
            }
            true
        }
    }

    struct ScreenDcGuard(*mut c_void);

    impl Drop for ScreenDcGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = ReleaseDC(null_mut(), self.0);
                }
            }
        }
    }

    struct GdiObjectGuard(*mut c_void);

    impl Drop for GdiObjectGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = DeleteObject(self.0);
                }
            }
        }
    }

    unsafe fn get_bitmap_info(hbm: *mut c_void) -> Option<WinBitmap> {
        if hbm.is_null() {
            return None;
        }
        let mut bm = std::mem::zeroed::<WinBitmap>();
        let sz = std::mem::size_of::<WinBitmap>() as i32;
        if GetObjectW(hbm, sz, &mut bm as *mut WinBitmap as *mut c_void) < sz {
            return None;
        }
        Some(bm)
    }

    unsafe fn read_dib_1bpp(hdc: *mut c_void, hbm: *mut c_void, w: u32, h: u32) -> Option<Vec<u8>> {
        let stride = (w as usize).div_ceil(32) * 4;
        let len = stride.checked_mul(h as usize)?;
        let mut buf = vec![0u8; len];
        let mut bmi = WinBitmapInfoMono {
            bmi_header: WinBitmapInfoHeader {
                bi_size: std::mem::size_of::<WinBitmapInfoHeader>() as u32,
                bi_width: w as i32,
                bi_height: -(h as i32),
                bi_planes: 1,
                bi_bit_count: 1,
                bi_compression: BI_RGB,
                bi_size_image: 0,
                bi_x_pels_per_meter: 0,
                bi_y_pels_per_meter: 0,
                bi_clr_used: 2,
                bi_clr_important: 0,
            },
            bmi_colors: [
                WinRgbQuad {
                    rgb_blue: 0,
                    rgb_green: 0,
                    rgb_red: 0,
                    rgb_reserved: 0,
                },
                WinRgbQuad {
                    rgb_blue: 255,
                    rgb_green: 255,
                    rgb_red: 255,
                    rgb_reserved: 0,
                },
            ],
        };
        let got = GetDIBits(
            hdc,
            hbm,
            0,
            h,
            buf.as_mut_ptr() as *mut c_void,
            &mut bmi as *mut WinBitmapInfoMono as *mut c_void,
            DIB_RGB_COLORS,
        );
        if got == 0 {
            return None;
        }
        if bmi.bmi_colors[0].rgb_red > 128 && bmi.bmi_colors[1].rgb_red <= 128 {
            for byte in &mut buf {
                *byte = !*byte;
            }
        }
        Some(buf)
    }

    unsafe fn read_dib_32bpp(
        hdc: *mut c_void,
        hbm: *mut c_void,
        w: u32,
        h: u32,
    ) -> Option<Vec<u8>> {
        let len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        let mut buf = vec![0u8; len];
        let mut bmi = WinBitmapInfo {
            bmi_header: WinBitmapInfoHeader {
                bi_size: std::mem::size_of::<WinBitmapInfoHeader>() as u32,
                bi_width: w as i32,
                bi_height: -(h as i32),
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: BI_RGB,
                bi_size_image: 0,
                bi_x_pels_per_meter: 0,
                bi_y_pels_per_meter: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            },
            bmi_colors: [WinRgbQuad {
                rgb_blue: 0,
                rgb_green: 0,
                rgb_red: 0,
                rgb_reserved: 0,
            }],
        };
        let got = GetDIBits(
            hdc,
            hbm,
            0,
            h,
            buf.as_mut_ptr() as *mut c_void,
            &mut bmi as *mut WinBitmapInfo as *mut c_void,
            DIB_RGB_COLORS,
        );
        (got != 0).then_some(buf)
    }

    unsafe extern "system" fn enum_monitor_cb(
        hmonitor: *mut c_void,
        _hdc: *mut c_void,
        _lprect: *mut WinRect,
        lparam: isize,
    ) -> i32 {
        let list = &mut *(lparam as *mut Vec<(bool, MonitorRect)>);
        let mut info = WinMonitorInfo {
            cb_size: std::mem::size_of::<WinMonitorInfo>() as u32,
            rc_monitor: WinRect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            rc_work: WinRect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            dw_flags: 0,
        };
        if GetMonitorInfoW(hmonitor, &mut info) != 0
            && info.rc_monitor.right > info.rc_monitor.left
            && info.rc_monitor.bottom > info.rc_monitor.top
        {
            list.push((
                (info.dw_flags & MONITORINFOF_PRIMARY) != 0,
                MonitorRect {
                    left: info.rc_monitor.left,
                    top: info.rc_monitor.top,
                    right: info.rc_monitor.right,
                    bottom: info.rc_monitor.bottom,
                },
            ));
        }
        1
    }

    pub struct WindowsCapturer {
        mem_dc: *mut c_void,
        prev_obj: *mut c_void,
        dib_bmp: *mut c_void,
        dib_bits: *mut c_void,
        dib_width: u32,
        dib_height: u32,
        cached_hcursor: Option<(usize, i32, crate::cursor::RgbaCursor)>,
    }

    unsafe impl Send for WindowsCapturer {}

    impl WindowsCapturer {
        pub fn probe() -> Result<Self, String> {
            unsafe {
                let screen_dc = GetDC(null_mut());
                if screen_dc.is_null() {
                    return Err("GetDC(NULL) returned null".to_string());
                }
                let _screen_guard = ScreenDcGuard(screen_dc);
                let mem_dc = CreateCompatibleDC(screen_dc);
                if mem_dc.is_null() {
                    return Err("CreateCompatibleDC failed".to_string());
                }
                Ok(Self {
                    mem_dc,
                    prev_obj: null_mut(),
                    dib_bmp: null_mut(),
                    dib_bits: null_mut(),
                    dib_width: 0,
                    dib_height: 0,
                    cached_hcursor: None,
                })
            }
        }

        unsafe fn capture_cursor_shape(
            &self,
            h_cursor: *mut c_void,
        ) -> Option<crate::cursor::RgbaCursor> {
            let mut ii = std::mem::zeroed::<WinIconInfo>();
            if GetIconInfo(h_cursor, &mut ii) == 0 {
                return None;
            }
            let _mask_guard = GdiObjectGuard(ii.hbm_mask);
            let _color_guard = GdiObjectGuard(ii.hbm_color);

            let hot_x = ii.x_hotspot.min(u16::MAX as u32) as u16;
            let hot_y = ii.y_hotspot.min(u16::MAX as u32) as u16;
            if !ii.hbm_color.is_null() {
                let color_bm = get_bitmap_info(ii.hbm_color)?;
                if color_bm.bm_width <= 0
                    || color_bm.bm_height <= 0
                    || color_bm.bm_width > 256
                    || color_bm.bm_height > 256
                {
                    return None;
                }
                let w = color_bm.bm_width as u32;
                let h = color_bm.bm_height as u32;
                let bgra = read_dib_32bpp(self.mem_dc, ii.hbm_color, w, h)?;
                let mask = if let Some(mask_bm) = get_bitmap_info(ii.hbm_mask) {
                    if mask_bm.bm_width == color_bm.bm_width
                        && mask_bm.bm_height >= color_bm.bm_height
                    {
                        read_dib_1bpp(self.mem_dc, ii.hbm_mask, w, mask_bm.bm_height as u32)
                    } else {
                        None
                    }
                } else {
                    None
                };
                windows_color_cursor_to_rgba(w, h, hot_x, hot_y, &bgra, mask.as_deref())
            } else {
                let mask_bm = get_bitmap_info(ii.hbm_mask)?;
                if mask_bm.bm_width <= 0
                    || mask_bm.bm_height < 2
                    || mask_bm.bm_height % 2 != 0
                    || mask_bm.bm_width > 256
                {
                    return None;
                }
                let w = mask_bm.bm_width as u32;
                let h = (mask_bm.bm_height / 2) as u32;
                if h > 256 {
                    return None;
                }
                let full_mask =
                    read_dib_1bpp(self.mem_dc, ii.hbm_mask, w, mask_bm.bm_height as u32)?;
                let half_bytes = (w as usize).div_ceil(32) * 4 * (h as usize);
                if full_mask.len() < half_bytes * 2 {
                    return None;
                }
                windows_mono_cursor_to_rgba(
                    w,
                    h,
                    hot_x,
                    hot_y,
                    &full_mask[..half_bytes],
                    &full_mask[half_bytes..half_bytes * 2],
                )
            }
        }

        unsafe fn release_dib(&mut self) {
            if !self.mem_dc.is_null() && !self.prev_obj.is_null() {
                let _ = SelectObject(self.mem_dc, self.prev_obj);
            }
            if !self.dib_bmp.is_null() {
                let _ = DeleteObject(self.dib_bmp);
                self.dib_bmp = null_mut();
            }
            self.dib_bits = null_mut();
            self.dib_width = 0;
            self.dib_height = 0;
        }

        unsafe fn ensure_dib(&mut self, w: u32, h: u32) -> Result<(), String> {
            if !self.mem_dc.is_null()
                && !self.dib_bmp.is_null()
                && !self.dib_bits.is_null()
                && self.dib_width == w
                && self.dib_height == h
            {
                return Ok(());
            }
            self.release_dib();
            let bmi = WinBitmapInfo {
                bmi_header: WinBitmapInfoHeader {
                    bi_size: std::mem::size_of::<WinBitmapInfoHeader>() as u32,
                    bi_width: w as i32,
                    bi_height: -(h as i32),
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: BI_RGB,
                    bi_size_image: 0,
                    bi_x_pels_per_meter: 0,
                    bi_y_pels_per_meter: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                },
                bmi_colors: [WinRgbQuad {
                    rgb_blue: 0,
                    rgb_green: 0,
                    rgb_red: 0,
                    rgb_reserved: 0,
                }],
            };
            let mut bits: *mut c_void = null_mut();
            let bmp = CreateDIBSection(self.mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                if !bmp.is_null() {
                    let _ = DeleteObject(bmp);
                }
                return Err("CreateDIBSection failed".to_string());
            }
            let prev = SelectObject(self.mem_dc, bmp);
            if prev.is_null() {
                let _ = DeleteObject(bmp);
                return Err("SelectObject failed for DIB section".to_string());
            }
            if self.prev_obj.is_null() {
                self.prev_obj = prev;
            }
            self.dib_bmp = bmp;
            self.dib_bits = bits;
            self.dib_width = w;
            self.dib_height = h;
            Ok(())
        }
    }

    impl Drop for WindowsCapturer {
        fn drop(&mut self) {
            unsafe {
                self.release_dib();
                if !self.mem_dc.is_null() {
                    let _ = DeleteDC(self.mem_dc);
                    self.mem_dc = null_mut();
                }
            }
        }
    }

    impl Capturer for WindowsCapturer {
        fn enumerate_displays(&mut self) -> Result<Vec<MonitorRect>, String> {
            let mut list: Vec<(bool, MonitorRect)> = Vec::new();
            unsafe {
                let data_ptr = &mut list as *mut Vec<(bool, MonitorRect)> as isize;
                let _ =
                    EnumDisplayMonitors(null_mut(), null_mut(), Some(enum_monitor_cb), data_ptr);
            }
            list.sort_by_key(|(primary, r)| (!*primary, r.left, r.top));
            list.dedup_by(|a, b| a.1 == b.1);
            if !list.is_empty() {
                return Ok(list.into_iter().map(|(_, r)| r).collect());
            }
            let (vx, vy, vw, vh) = virtual_screen_metrics();
            Ok(vec![MonitorRect {
                left: vx,
                top: vy,
                right: vx.saturating_add(vw),
                bottom: vy.saturating_add(vh),
            }])
        }

        fn capture_screen(&mut self, rect: MonitorRect) -> Result<Vec<u8>, String> {
            let w = rect.width();
            let h = rect.height();
            if w == 0 || h == 0 {
                return Err("capture rect has zero dimensions".to_string());
            }
            if w > MAX_DISPLAY_WIDTH
                || h > MAX_DISPLAY_HEIGHT
                || (w as u64) * (h as u64) > MAX_DISPLAY_PIXELS
            {
                return Err("capture rect exceeds display limits".to_string());
            }
            let stride_bytes = (w as usize) * 4;
            let total_bytes = stride_bytes * (h as usize);
            unsafe {
                let screen_dc = GetDC(null_mut());
                if screen_dc.is_null() {
                    return Err("GetDC(NULL) returned null".to_string());
                }
                let _screen_guard = ScreenDcGuard(screen_dc);
                self.ensure_dib(w, h)?;
                if BitBlt(
                    self.mem_dc,
                    0,
                    0,
                    w as i32,
                    h as i32,
                    screen_dc,
                    rect.left,
                    rect.top,
                    SRCCOPY | CAPTUREBLT,
                ) == 0
                {
                    return Err("BitBlt screen capture failed".to_string());
                }
                let _ = GdiFlush();
                let raw = std::slice::from_raw_parts(self.dib_bits as *const u8, total_bytes);
                bgra_top_down_to_rgb555(raw, w, h, stride_bytes)
            }
        }

        fn cursor_position(&mut self) -> Option<(i32, i32)> {
            let mut pt = WinPoint { x: 0, y: 0 };
            unsafe { (GetCursorPos(&mut pt) != 0).then_some((pt.x, pt.y)) }
        }

        fn cursor_snapshot(&mut self) -> Option<CapturedCursor> {
            unsafe {
                let mut ci = WinCursorInfo {
                    cb_size: std::mem::size_of::<WinCursorInfo>() as u32,
                    flags: 0,
                    h_cursor: null_mut(),
                    pt_screen_pos: WinPoint { x: 0, y: 0 },
                };
                if GetCursorInfo(&mut ci) == 0 {
                    return self.cursor_position().map(|(x, y)| CapturedCursor {
                        x,
                        y,
                        shape: None,
                    });
                }
                let x = ci.pt_screen_pos.x;
                let y = ci.pt_screen_pos.y;
                if ci.h_cursor.is_null() {
                    return Some(CapturedCursor { x, y, shape: None });
                }
                let key = ci.h_cursor as usize;
                if let Some((cached_key, hash, cur)) = &self.cached_hcursor {
                    if *cached_key == key {
                        return Some(CapturedCursor {
                            x,
                            y,
                            shape: Some((*hash, cur.clone())),
                        });
                    }
                }
                let shape = self.capture_cursor_shape(ci.h_cursor).map(|cur| {
                    let hash = crate::cursor::compute_cursor_hash(&cur);
                    self.cached_hcursor = Some((key, hash, cur.clone()));
                    (hash, cur)
                });
                Some(CapturedCursor { x, y, shape })
            }
        }
    }

    fn virtual_screen_metrics() -> (i32, i32, i32, i32) {
        unsafe {
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if vw > 0 && vh > 0 {
                return (vx, vy, vw, vh);
            }
            (
                0,
                0,
                GetSystemMetrics(SM_CXSCREEN).max(1),
                GetSystemMetrics(SM_CYSCREEN).max(1),
            )
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum HeldMouseButton {
        Left,
        Right,
        Middle,
        X1,
        X2,
    }

    impl HeldMouseButton {
        fn up_input(self) -> WinInput {
            match self {
                Self::Left => WinInput::mouse(0, 0, 0, MOUSEEVENTF_LEFTUP),
                Self::Right => WinInput::mouse(0, 0, 0, MOUSEEVENTF_RIGHTUP),
                Self::Middle => WinInput::mouse(0, 0, 0, MOUSEEVENTF_MIDDLEUP),
                Self::X1 => WinInput::mouse(0, 0, XBUTTON1, MOUSEEVENTF_XUP),
                Self::X2 => WinInput::mouse(0, 0, XBUTTON2, MOUSEEVENTF_XUP),
            }
        }
    }

    fn is_extended_vk(vk: u8, scan: u16) -> bool {
        (scan & 0xFF00 == 0xE000)
            || (scan & 0x0100 != 0)
            || matches!(
                vk,
                0x03 | 0x21..=0x28 | 0x2C | 0x2D | 0x2E | 0x5B..=0x5D | 0x6F | 0x90 | 0xA3 | 0xA5
            )
    }

    fn send_inputs(inputs: &[WinInput]) {
        if inputs.is_empty() {
            return;
        }
        unsafe {
            let _ = SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<WinInput>() as i32,
            );
        }
    }

    pub struct WindowsInjector {
        held_keys: Vec<(u8, u16)>,
        held_buttons: Vec<HeldMouseButton>,
    }

    impl Default for WindowsInjector {
        fn default() -> Self {
            Self::new()
        }
    }

    impl WindowsInjector {
        pub fn new() -> Self {
            Self {
                held_keys: Vec::new(),
                held_buttons: Vec::new(),
            }
        }

        fn track_button(&mut self, btn: HeldMouseButton, pressed: bool) {
            if pressed {
                if !self.held_buttons.contains(&btn) {
                    self.held_buttons.push(btn);
                }
            } else {
                self.held_buttons.retain(|&b| b != btn);
            }
        }

        fn track_key(&mut self, vk: u8, scan: u16, pressed: bool) {
            if pressed {
                if !self.held_keys.iter().any(|&(k, _)| k == vk) {
                    self.held_keys.push((vk, scan));
                }
            } else {
                self.held_keys.retain(|&(k, _)| k != vk);
            }
        }
    }

    impl Drop for WindowsInjector {
        fn drop(&mut self) {
            self.release_all();
        }
    }

    impl Injector for WindowsInjector {
        fn inject_event(&mut self, packet: &[u8]) -> Result<(), String> {
            let Some(evt) = decode_host_input(packet) else {
                return Ok(());
            };
            match evt {
                HostInputEvent::Mouse {
                    msg,
                    wparam,
                    x,
                    y,
                    wheel,
                } => {
                    let has_explicit_xy = msg == 0x0200
                        || std::str::from_utf8(packet).is_ok_and(|t| t.split("|||").count() == 4);
                    let (dx, dy, move_flags) = if has_explicit_xy {
                        let (vx, vy, vw, vh) = virtual_screen_metrics();
                        let (nx, ny) = normalize_virtual_desktop_coord(x, y, vx, vy, vw, vh);
                        (
                            nx,
                            ny,
                            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                        )
                    } else {
                        (0, 0, 0)
                    };
                    match msg {
                        0x0200 => {
                            send_inputs(&[WinInput::mouse(dx, dy, 0, move_flags)]);
                        }
                        0x0201 | 0x0203 => {
                            self.track_button(HeldMouseButton::Left, true);
                            send_inputs(&[WinInput::mouse(
                                dx,
                                dy,
                                0,
                                move_flags | MOUSEEVENTF_LEFTDOWN,
                            )]);
                        }
                        0x0202 => {
                            self.track_button(HeldMouseButton::Left, false);
                            send_inputs(&[WinInput::mouse(
                                dx,
                                dy,
                                0,
                                move_flags | MOUSEEVENTF_LEFTUP,
                            )]);
                        }
                        0x0204 | 0x0206 => {
                            self.track_button(HeldMouseButton::Right, true);
                            send_inputs(&[WinInput::mouse(
                                dx,
                                dy,
                                0,
                                move_flags | MOUSEEVENTF_RIGHTDOWN,
                            )]);
                        }
                        0x0205 => {
                            self.track_button(HeldMouseButton::Right, false);
                            send_inputs(&[WinInput::mouse(
                                dx,
                                dy,
                                0,
                                move_flags | MOUSEEVENTF_RIGHTUP,
                            )]);
                        }
                        0x0207 | 0x0209 => {
                            self.track_button(HeldMouseButton::Middle, true);
                            send_inputs(&[WinInput::mouse(
                                dx,
                                dy,
                                0,
                                move_flags | MOUSEEVENTF_MIDDLEDOWN,
                            )]);
                        }
                        0x0208 => {
                            self.track_button(HeldMouseButton::Middle, false);
                            send_inputs(&[WinInput::mouse(
                                dx,
                                dy,
                                0,
                                move_flags | MOUSEEVENTF_MIDDLEUP,
                            )]);
                        }
                        0x020B | 0x020D => {
                            let xbtn = ((wparam >> 16) & 0xFFFF) as u32;
                            let (btn, data) = if xbtn == XBUTTON2 {
                                (HeldMouseButton::X2, XBUTTON2)
                            } else {
                                (HeldMouseButton::X1, XBUTTON1)
                            };
                            self.track_button(btn, true);
                            send_inputs(&[WinInput::mouse(
                                dx,
                                dy,
                                data,
                                move_flags | MOUSEEVENTF_XDOWN,
                            )]);
                        }
                        0x020C => {
                            let xbtn = ((wparam >> 16) & 0xFFFF) as u32;
                            let (btn, data) = if xbtn == XBUTTON2 {
                                (HeldMouseButton::X2, XBUTTON2)
                            } else {
                                (HeldMouseButton::X1, XBUTTON1)
                            };
                            self.track_button(btn, false);
                            send_inputs(&[WinInput::mouse(
                                dx,
                                dy,
                                data,
                                move_flags | MOUSEEVENTF_XUP,
                            )]);
                        }
                        0x020A => {
                            send_inputs(&[WinInput::mouse(
                                dx,
                                dy,
                                i32::from(wheel) as u32,
                                move_flags | MOUSEEVENTF_WHEEL,
                            )]);
                        }
                        0x020E => {
                            send_inputs(&[WinInput::mouse(
                                dx,
                                dy,
                                i32::from(wheel) as u32,
                                move_flags | MOUSEEVENTF_HWHEEL,
                            )]);
                        }
                        _ => {}
                    }
                }
                HostInputEvent::Key {
                    kind, vk, scan, ch, ..
                } => {
                    let down = kind == KEY_DOWN || kind == SYS_KEY_DOWN;
                    if vk == VK_PACKET {
                        if ch != 0 {
                            let mut flags = KEYEVENTF_UNICODE;
                            if !down {
                                flags |= KEYEVENTF_KEYUP;
                            }
                            send_inputs(&[WinInput::key(0, ch, flags)]);
                        }
                    } else {
                        let hw_scan = if scan != 0 {
                            scan & 0xFF
                        } else {
                            unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16 }
                        };
                        let mut flags = if is_extended_vk(vk, scan) {
                            KEYEVENTF_EXTENDEDKEY
                        } else {
                            0
                        };
                        if !down {
                            flags |= KEYEVENTF_KEYUP;
                        }
                        self.track_key(vk, scan, down);
                        send_inputs(&[WinInput::key(vk as u16, hw_scan, flags)]);
                    }
                }
            }
            Ok(())
        }

        fn release_all(&mut self) {
            let mut inputs = Vec::new();
            for (vk, scan) in std::mem::take(&mut self.held_keys).into_iter().rev() {
                let hw_scan = if scan != 0 {
                    scan & 0xFF
                } else {
                    unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16 }
                };
                let mut flags = KEYEVENTF_KEYUP;
                if is_extended_vk(vk, scan) {
                    flags |= KEYEVENTF_EXTENDEDKEY;
                }
                inputs.push(WinInput::key(vk as u16, hw_scan, flags));
            }
            for btn in std::mem::take(&mut self.held_buttons) {
                inputs.push(btn.up_input());
            }
            send_inputs(&inputs);
        }
    }

    struct ActiveWinKeyHook {
        target_hwnd: isize,
        tx: std::sync::mpsc::Sender<(i32, bool, bool)>,
        machine: super::KeyCaptureMachine,
    }

    static CAPTURE_ENABLED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    static HAS_HELD_KEYS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    static WIN_KEY_HOOK_STATE: std::sync::OnceLock<std::sync::Mutex<Option<ActiveWinKeyHook>>> =
        std::sync::OnceLock::new();

    fn win_key_hook_slot() -> &'static std::sync::Mutex<Option<ActiveWinKeyHook>> {
        WIN_KEY_HOOK_STATE.get_or_init(|| std::sync::Mutex::new(None))
    }

    unsafe fn is_target_hwnd_focused(target_hwnd: isize) -> bool {
        let target = target_hwnd as *mut c_void;
        if target.is_null() || IsWindowVisible(target) == 0 || IsIconic(target) != 0 {
            return false;
        }
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return false;
        }
        if fg == target || IsChild(target, fg) != 0 {
            return true;
        }
        let root = GetAncestor(fg, GA_ROOT);
        if !root.is_null() && root == target {
            return true;
        }
        let root_owner = GetAncestor(fg, GA_ROOTOWNER);
        !root_owner.is_null() && root_owner == target
    }

    unsafe extern "system" fn low_level_keyboard_proc(
        n_code: i32,
        w_param: usize,
        l_param: isize,
    ) -> isize {
        if n_code >= 0
            && l_param != 0
            && (CAPTURE_ENABLED.load(std::sync::atomic::Ordering::Acquire)
                || HAS_HELD_KEYS.load(std::sync::atomic::Ordering::Acquire))
        {
            let key_state = match w_param {
                WM_KEYDOWN_HOOK => Some((true, false)),
                WM_SYSKEYDOWN_HOOK => Some((true, true)),
                WM_KEYUP_HOOK => Some((false, false)),
                WM_SYSKEYUP_HOOK => Some((false, true)),
                _ => None,
            };
            if let Some((down, system)) = key_state {
                let info = &*(l_param as *const KbdLlHookStruct);
                let self_injected = (info.flags & LLKHF_INJECTED) != 0
                    && info.dw_extra_info == ULTRADESK_INJECTED_EXTRA_INFO;
                if let Ok(mut guard) = win_key_hook_slot().try_lock() {
                    if let Some(ref mut state) = *guard {
                        let focused = is_target_hwnd_focused(state.target_hwnd);
                        let capture_enabled =
                            CAPTURE_ENABLED.load(std::sync::atomic::Ordering::Acquire);
                        let action = state.machine.on_key_event(
                            info.vk_code,
                            down,
                            self_injected,
                            focused,
                            capture_enabled,
                        );
                        HAS_HELD_KEYS.store(
                            state.machine.has_active_capture(),
                            std::sync::atomic::Ordering::Release,
                        );
                        match action {
                            super::KeyCaptureAction::PassThrough => {}
                            super::KeyCaptureAction::SwallowOnly => return 1,
                            super::KeyCaptureAction::SwallowAndForward { vk, down } => {
                                let _ = state.tx.send((vk, down, system));
                                return 1;
                            }
                        }
                    }
                }
            }
        }
        CallNextHookEx(null_mut(), n_code, w_param, l_param)
    }

    fn helper_release_held(only_if_unfocused: bool) {
        if let Ok(mut guard) = win_key_hook_slot().lock() {
            if let Some(ref mut state) = *guard {
                if only_if_unfocused && unsafe { is_target_hwnd_focused(state.target_hwnd) } {
                    return;
                }
                let released = state.machine.release_all();
                HAS_HELD_KEYS.store(false, std::sync::atomic::Ordering::Release);
                for vk in released {
                    let _ = state.tx.send((vk, false, false));
                }
            }
        }
    }

    pub fn run_win_key_hook_helper(target_hwnd: isize, parent_pid: u32) -> i32 {
        if target_hwnd == 0 {
            return 1;
        }
        let (tx, rx) = std::sync::mpsc::channel::<(i32, bool, bool)>();
        std::thread::spawn(move || {
            use std::io::Write;
            let stdout = std::io::stdout();
            let mut out = stdout.lock();
            while let Ok((vk, down, system)) = rx.recv() {
                let line = super::format_hook_event_line(vk, down, system);
                if out.write_all(line.as_bytes()).is_err() || out.flush().is_err() {
                    break;
                }
            }
        });
        {
            let mut guard = win_key_hook_slot()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *guard = Some(ActiveWinKeyHook {
                target_hwnd,
                tx,
                machine: super::KeyCaptureMachine::new(),
            });
            CAPTURE_ENABLED.store(false, std::sync::atomic::Ordering::Release);
            HAS_HELD_KEYS.store(false, std::sync::atomic::Ordering::Release);
        }

        unsafe {
            let mut msg = WinMsg {
                hwnd: null_mut(),
                message: 0,
                w_param: 0,
                l_param: 0,
                time: 0,
                pt: WinPoint { x: 0, y: 0 },
            };
            let _ = PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
            let main_tid = GetCurrentThreadId();
            let hmod = GetModuleHandleW(std::ptr::null());
            let mut hhook = SetWindowsHookExW(WH_KEYBOARD_LL, low_level_keyboard_proc, hmod, 0);
            if hhook.is_null() {
                return 2;
            }

            if parent_pid != 0 {
                std::thread::spawn(move || {
                    let hproc = OpenProcess(SYNCHRONIZE, 0, parent_pid);
                    if !hproc.is_null() {
                        let _ = WaitForSingleObject(hproc, INFINITE_WAIT);
                        let _ = CloseHandle(hproc);
                        let _ = PostThreadMessageW(main_tid, WM_QUIT_MSG, 0, 0);
                    }
                });
            }

            std::thread::spawn(move || {
                use std::io::BufRead;
                let stdin = std::io::stdin();
                for line in stdin.lock().lines() {
                    let Ok(cmd) = line else {
                        break;
                    };
                    match super::parse_hook_control_command(&cmd) {
                        Some(super::HookControlCommand::Reinstall) => {
                            let _ = PostThreadMessageW(main_tid, WM_APP_REINSTALL_HOOK, 0, 0);
                        }
                        Some(super::HookControlCommand::FocusLost) => helper_release_held(true),
                        Some(super::HookControlCommand::ReleaseAll) => helper_release_held(false),
                        Some(super::HookControlCommand::SetCaptureEnabled(true)) => {
                            CAPTURE_ENABLED.store(true, std::sync::atomic::Ordering::Release);
                            let _ = PostThreadMessageW(main_tid, WM_APP_REINSTALL_HOOK, 0, 0);
                        }
                        Some(super::HookControlCommand::SetCaptureEnabled(false)) => {
                            CAPTURE_ENABLED.store(false, std::sync::atomic::Ordering::Release);
                            helper_release_held(false);
                        }
                        None => {}
                    }
                }
                let _ = PostThreadMessageW(main_tid, WM_QUIT_MSG, 0, 0);
            });

            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                if msg.hwnd.is_null() && msg.message == WM_APP_REINSTALL_HOOK {
                    if !HAS_HELD_KEYS.load(std::sync::atomic::Ordering::Acquire) {
                        let _ = UnhookWindowsHookEx(hhook);
                        hhook = SetWindowsHookExW(WH_KEYBOARD_LL, low_level_keyboard_proc, hmod, 0);
                        if hhook.is_null() {
                            break;
                        }
                    }
                    continue;
                }
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
            helper_release_held(false);
            if !hhook.is_null() {
                let _ = UnhookWindowsHookEx(hhook);
            }
        }
        if let Ok(mut guard) = win_key_hook_slot().lock() {
            *guard = None;
        }
        CAPTURE_ENABLED.store(false, std::sync::atomic::Ordering::Release);
        HAS_HELD_KEYS.store(false, std::sync::atomic::Ordering::Release);
        0
    }

    pub struct WindowsKeyCaptureHook {
        child: std::sync::Mutex<Option<std::process::Child>>,
        stdin: std::sync::Mutex<Option<std::process::ChildStdin>>,
    }

    impl WindowsKeyCaptureHook {
        pub fn install(
            target_hwnd: isize,
            session: crate::session::ControlSession,
        ) -> Option<Self> {
            if target_hwnd == 0 {
                return None;
            }
            let exe = std::env::current_exe().ok()?;
            let mut cmd = std::process::Command::new(exe);
            cmd.arg("--internal-win-key-hook")
                .arg(target_hwnd.to_string())
                .arg(std::process::id().to_string())
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null());
            super::configure_no_window(&mut cmd);
            let mut child = cmd.spawn().ok()?;
            let stdin = child.stdin.take()?;
            let stdout = child.stdout.take()?;

            std::thread::spawn(move || {
                use std::io::BufRead;
                let reader = std::io::BufReader::new(stdout);
                for line in reader.lines() {
                    let Ok(text) = line else {
                        break;
                    };
                    if let Some((vk, down, system)) = super::parse_hook_event_line(&text) {
                        if session.is_connected() {
                            let _ = session.send_input(crate::input::InputEvent {
                                event_type: "key".to_string(),
                                vk,
                                down,
                                system,
                                ..Default::default()
                            });
                        }
                    }
                }
            });

            Some(Self {
                child: std::sync::Mutex::new(Some(child)),
                stdin: std::sync::Mutex::new(Some(stdin)),
            })
        }

        fn send_cmd(&self, cmd: &[u8]) {
            use std::io::Write;
            if let Ok(mut guard) = self.stdin.lock() {
                if let Some(ref mut writer) = *guard {
                    let _ = writer.write_all(cmd);
                    let _ = writer.flush();
                }
            }
        }

        pub fn promote_to_front(&self) {
            self.send_cmd(
                super::format_hook_control_command(super::HookControlCommand::Reinstall).as_bytes(),
            );
        }

        pub fn on_focus_lost(&self) {
            self.send_cmd(
                super::format_hook_control_command(super::HookControlCommand::FocusLost).as_bytes(),
            );
        }

        pub fn release_all_held(&self) {
            self.send_cmd(
                super::format_hook_control_command(super::HookControlCommand::ReleaseAll)
                    .as_bytes(),
            );
        }

        pub fn set_capture_enabled(&self, enabled: bool) {
            self.send_cmd(
                super::format_hook_control_command(super::HookControlCommand::SetCaptureEnabled(
                    enabled,
                ))
                .as_bytes(),
            );
        }
    }

    impl Drop for WindowsKeyCaptureHook {
        fn drop(&mut self) {
            self.release_all_held();
            if let Ok(mut guard) = self.stdin.lock() {
                *guard = None;
            }
            if let Ok(mut guard) = self.child.lock() {
                if let Some(mut child) = guard.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub use win32::{
    attach_parent_console, fill_os_random, get_clipboard_text, init_dpi_awareness,
    run_win_key_hook_helper, set_clipboard_text, wait_pipe_readable, WindowsCapturer,
    WindowsInjector, WindowsKeyCaptureHook,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bgra_top_down_to_rgb555() {
        let row0 = [0xFFu8, 0x00, 0x00, 0xFF, 0x00, 0xFF, 0x00, 0x00];
        let pad0 = [0xAA, 0xBB, 0xCC, 0xDD];
        let row1 = [0x00u8, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
        let pad1 = [0x11, 0x22, 0x33, 0x44];
        let buf = [row0.as_slice(), &pad0, row1.as_slice(), &pad1].concat();

        let out = bgra_top_down_to_rgb555(&buf, 2, 2, 12).unwrap();
        assert_eq!(out, [0x1Fu8, 0x00, 0xE0, 0x03, 0x00, 0x7C, 0xFF, 0x7F]);

        assert!(bgra_top_down_to_rgb555(&buf, 0, 2, 8).is_err());
        assert!(bgra_top_down_to_rgb555(&buf, 2, 2, 4).is_err());
        assert!(bgra_top_down_to_rgb555(&buf[..8], 2, 2, 8).is_err());
    }

    #[test]
    fn test_normalize_virtual_desktop_coord() {
        assert_eq!(
            normalize_virtual_desktop_coord(0, 0, 0, 0, 1920, 1080),
            (0, 0)
        );
        assert_eq!(
            normalize_virtual_desktop_coord(1919, 1079, 0, 0, 1920, 1080),
            (65535, 65535)
        );
        assert_eq!(
            normalize_virtual_desktop_coord(-1920, 0, -1920, 0, 3840, 1080),
            (0, 0)
        );
        assert_eq!(
            normalize_virtual_desktop_coord(1919, 1079, -1920, 0, 3840, 1080),
            (65535, 65535)
        );
        let (mid_x, _) = normalize_virtual_desktop_coord(0, 540, -1920, 0, 3840, 1080);
        assert!((32768..=32785).contains(&mid_x));
        assert_eq!(
            normalize_virtual_desktop_coord(-5000, 5000, -1920, 0, 3840, 1080),
            (0, 65535)
        );
        assert_eq!(normalize_virtual_desktop_coord(10, 20, 0, 0, 0, 1), (0, 0));
        assert_eq!(
            normalize_virtual_desktop_coord(10, 20, 0, 0, -100, -50),
            (0, 0)
        );
    }

    #[test]
    fn test_parse_windows_mac_output() {
        let getmac_sample = "\
\"00-00-00-00-00-00\",\"Media disconnected\"\r\n\
\"01-00-5E-11-22-33\",\"\\Device\\Tcpip_{MULTICAST}\"\r\n\
\"D4-5D-64-1A-2B-3C\",\"\\Device\\Tcpip_{ABCDEF12-3456}\"\r\n";
        assert_eq!(
            parse_windows_mac_output(getmac_sample),
            Some("D45D641A2B3C".to_string())
        );

        let ipconfig_sample = "\
Windows IP Configuration\r\n\
\r\n\
Ethernet adapter Ethernet:\r\n\
   Description . . . . . . . . . . . : Intel(R) Ethernet Connection\r\n\
   Physical Address. . . . . . . . . : a4-83-e7-1b-2c-3d\r\n";
        assert_eq!(
            parse_windows_mac_output(ipconfig_sample),
            Some("A483E71B2C3D".to_string())
        );

        let only_invalid = "\"00-00-00-00-00-00\",\"N/A\"\r\n\"FF-FF-FF-FF-FF-FF\",\"Broadcast\"\r\n\"03-11-22-33-44-55\",\"Multicast\"\r\n";
        assert_eq!(parse_windows_mac_output(only_invalid), None);
    }

    #[test]
    fn test_utf16_null_terminated_roundtrip() {
        let text = "Xin chào UltraDesk Việt Nam — Tiếng Việt";
        let units = utf16_null_terminated(text);
        assert_eq!(units.last(), Some(&0));
        assert_eq!(from_utf16_null_terminated(&units), text);

        let with_trailing_garbage = [b'A' as u16, b'B' as u16, 0, b'X' as u16, b'Y' as u16];
        assert_eq!(from_utf16_null_terminated(&with_trailing_garbage), "AB");
        assert_eq!(from_utf16_null_terminated(&[]), "");
    }

    #[test]
    fn test_build_windows_update_cmd() {
        let cmd = build_windows_update_cmd(
            4242,
            Path::new(r"C:\Users\Alice\AppData\Local\ultradesk-rust\updates\extract-4242"),
            Path::new(r"C:\Program Files\UltraDesk"),
            "ultradesk-rust.exe",
        );
        assert!(cmd.contains("4242"));
        assert!(cmd.contains(
            r"C:\Users\Alice\AppData\Local\ultradesk-rust\updates\extract-4242\ultradesk-rust.exe"
        ));
        assert!(cmd.contains(r"C:\Program Files\UltraDesk\ultradesk-rust.exe"));
        assert!(cmd.contains("viewer.html"));
        assert!(cmd.contains("8bit.dat"));
        assert!(cmd.contains("start \"\" \"C:\\Program Files\\UltraDesk\\ultradesk-rust.exe\""));
        assert!(!cmd.contains('\0'));
    }

    fn press_and_release_chord(m: &mut KeyCaptureMachine, vks: &[u32]) {
        for &vk in vks {
            assert_eq!(
                m.on_key_event(vk, true, false, true, true),
                KeyCaptureAction::SwallowAndForward {
                    vk: vk as i32,
                    down: true,
                }
            );
        }
        assert!(m.has_active_capture());
        for &vk in vks.iter().rev() {
            assert_eq!(
                m.on_key_event(vk, false, false, true, true),
                KeyCaptureAction::SwallowAndForward {
                    vk: vk as i32,
                    down: false,
                }
            );
        }
        assert!(!m.has_active_capture());
    }

    #[test]
    fn test_key_capture_machine_win_and_system_shortcuts() {
        let mut m = KeyCaptureMachine::new();
        let vk_lshift = 0xA0u32;
        let vk_lctrl = 0xA2u32;
        let vk_lalt = 0xA4u32;
        let vk_tab = 0x09u32;
        let vk_esc = 0x1Bu32;
        let vk_space = 0x20u32;
        let vk_print_screen = 0x2Cu32;
        let vk_f4 = 0x73u32;

        press_and_release_chord(&mut m, &[VK_LWIN]);
        press_and_release_chord(&mut m, &[VK_LWIN, b'D' as u32]);
        press_and_release_chord(&mut m, &[VK_LWIN, vk_lshift, b'S' as u32]);
        press_and_release_chord(&mut m, &[vk_lctrl, VK_LWIN, b'D' as u32]);

        press_and_release_chord(&mut m, &[vk_lalt, vk_tab]);
        press_and_release_chord(&mut m, &[vk_lalt, vk_lshift, vk_tab]);
        press_and_release_chord(&mut m, &[vk_lalt, vk_f4]);
        press_and_release_chord(&mut m, &[vk_lalt, vk_space]);
        press_and_release_chord(&mut m, &[vk_lalt, vk_esc]);

        press_and_release_chord(&mut m, &[vk_lctrl, vk_esc]);
        press_and_release_chord(&mut m, &[vk_lctrl, vk_lshift, vk_esc]);
        press_and_release_chord(&mut m, &[vk_lctrl, b'C' as u32]);
        press_and_release_chord(&mut m, &[vk_lctrl, b'W' as u32]);
        press_and_release_chord(&mut m, &[vk_lctrl, vk_lshift, b'I' as u32]);
        press_and_release_chord(&mut m, &[vk_print_screen]);
        press_and_release_chord(&mut m, &[vk_lalt, vk_print_screen]);
    }

    #[test]
    fn test_key_capture_machine_unified_typing_repeat_and_mixed_sequences() {
        let mut m = KeyCaptureMachine::new();
        let vk_lshift = 0xA0u32;
        let vk_lctrl = 0xA2u32;

        press_and_release_chord(&mut m, &[b'A' as u32]);
        press_and_release_chord(&mut m, &[vk_lshift, b'B' as u32]);
        press_and_release_chord(&mut m, &[vk_lctrl, b'A' as u32]);

        assert_eq!(
            m.on_key_event(vk_lctrl, true, false, true, true),
            KeyCaptureAction::SwallowAndForward {
                vk: vk_lctrl as i32,
                down: true,
            }
        );
        assert_eq!(
            m.on_key_event(vk_lctrl, true, false, true, true),
            KeyCaptureAction::SwallowOnly
        );
        assert_eq!(
            m.on_key_event(b'A' as u32, true, false, true, true),
            KeyCaptureAction::SwallowAndForward {
                vk: b'A' as i32,
                down: true,
            }
        );
        assert_eq!(
            m.on_key_event(b'A' as u32, true, false, true, true),
            KeyCaptureAction::SwallowAndForward {
                vk: b'A' as i32,
                down: true,
            }
        );
        assert_eq!(
            m.on_key_event(vk_lctrl, false, false, true, true),
            KeyCaptureAction::SwallowAndForward {
                vk: vk_lctrl as i32,
                down: false,
            }
        );
        assert!(m.has_active_capture());
        assert_eq!(
            m.on_key_event(b'A' as u32, false, false, true, true),
            KeyCaptureAction::SwallowAndForward {
                vk: b'A' as i32,
                down: false,
            }
        );
        assert!(!m.has_active_capture());
    }

    #[test]
    fn test_key_capture_machine_f9_bare_vs_modified() {
        let mut m = KeyCaptureMachine::new();
        let vk_lctrl = 0xA2u32;
        let vk_lalt = 0xA4u32;
        let vk_lshift = 0xA0u32;

        assert_eq!(
            m.on_key_event(VK_F9, true, false, true, true),
            KeyCaptureAction::PassThrough
        );
        assert!(!m.has_active_capture());
        assert_eq!(
            m.on_key_event(VK_F9, false, false, true, true),
            KeyCaptureAction::PassThrough
        );

        for mod_vk in [vk_lctrl, vk_lalt, vk_lshift, VK_LWIN] {
            press_and_release_chord(&mut m, &[mod_vk, VK_F9]);
        }

        assert_eq!(
            m.on_key_event(vk_lctrl, true, false, true, true),
            KeyCaptureAction::SwallowAndForward {
                vk: vk_lctrl as i32,
                down: true,
            }
        );
        assert_eq!(
            m.on_key_event(VK_F9, true, false, true, true),
            KeyCaptureAction::SwallowAndForward {
                vk: VK_F9 as i32,
                down: true,
            }
        );
        assert_eq!(
            m.on_key_event(vk_lctrl, false, false, true, true),
            KeyCaptureAction::SwallowAndForward {
                vk: vk_lctrl as i32,
                down: false,
            }
        );
        assert_eq!(
            m.on_key_event(VK_F9, false, false, true, true),
            KeyCaptureAction::SwallowAndForward {
                vk: VK_F9 as i32,
                down: false,
            }
        );
        assert!(!m.has_active_capture());
    }

    #[test]
    fn test_key_capture_machine_boundaries_release_and_passthrough() {
        let mut m = KeyCaptureMachine::new();
        let vk_lshift = 0xA0u32;
        let vk_lctrl = 0xA2u32;
        let vk_lalt = 0xA4u32;
        let vk_tab = 0x09u32;

        assert_eq!(
            m.on_key_event(VK_LWIN, true, true, true, true),
            KeyCaptureAction::PassThrough
        );
        assert_eq!(
            m.on_key_event(VK_PACKET_U32, true, false, true, true),
            KeyCaptureAction::PassThrough
        );
        assert_eq!(
            m.on_key_event(0, true, false, true, true),
            KeyCaptureAction::PassThrough
        );
        assert_eq!(
            m.on_key_event(256, true, false, true, true),
            KeyCaptureAction::PassThrough
        );

        assert_eq!(
            m.on_key_event(VK_LWIN, true, false, false, true),
            KeyCaptureAction::PassThrough
        );
        assert_eq!(
            m.on_key_event(vk_lctrl, true, false, true, false),
            KeyCaptureAction::PassThrough
        );
        assert_eq!(
            m.on_key_event(b'C' as u32, true, false, true, false),
            KeyCaptureAction::PassThrough
        );

        assert_eq!(
            m.on_key_event(vk_tab, false, false, true, true),
            KeyCaptureAction::PassThrough
        );
        assert_eq!(
            m.on_key_event(vk_lalt, false, false, true, true),
            KeyCaptureAction::PassThrough
        );

        assert_eq!(
            m.on_key_event(vk_lctrl, true, false, true, true),
            KeyCaptureAction::SwallowAndForward {
                vk: vk_lctrl as i32,
                down: true,
            }
        );
        assert_eq!(
            m.on_key_event(b'C' as u32, true, false, true, true),
            KeyCaptureAction::SwallowAndForward {
                vk: b'C' as i32,
                down: true,
            }
        );
        assert_eq!(
            m.on_key_event(b'C' as u32, false, false, false, false),
            KeyCaptureAction::SwallowAndForward {
                vk: b'C' as i32,
                down: false,
            }
        );
        assert_eq!(
            m.on_key_event(vk_lctrl, false, false, true, false),
            KeyCaptureAction::SwallowAndForward {
                vk: vk_lctrl as i32,
                down: false,
            }
        );
        assert!(!m.has_active_capture());

        assert_eq!(
            m.on_key_event(VK_LWIN, true, false, true, true),
            KeyCaptureAction::SwallowAndForward {
                vk: VK_LWIN as i32,
                down: true,
            }
        );
        assert_eq!(
            m.on_key_event(vk_lshift, true, false, true, true),
            KeyCaptureAction::SwallowAndForward {
                vk: vk_lshift as i32,
                down: true,
            }
        );
        assert_eq!(
            m.on_key_event(b'S' as u32, true, false, true, true),
            KeyCaptureAction::SwallowAndForward {
                vk: b'S' as i32,
                down: true,
            }
        );
        assert_eq!(
            m.release_all(),
            vec![b'S' as i32, vk_lshift as i32, VK_LWIN as i32]
        );
        assert!(!m.has_active_capture());
        assert!(m.release_all().is_empty());
    }

    #[test]
    fn test_hook_control_command_roundtrip() {
        let cases = [
            (HookControlCommand::Reinstall, "R\n"),
            (HookControlCommand::FocusLost, "F\n"),
            (HookControlCommand::ReleaseAll, "A\n"),
            (HookControlCommand::SetCaptureEnabled(true), "C 1\n"),
            (HookControlCommand::SetCaptureEnabled(false), "C 0\n"),
        ];
        for (cmd, expected) in cases {
            let formatted = format_hook_control_command(cmd);
            assert_eq!(formatted, expected);
            assert_eq!(parse_hook_control_command(formatted), Some(cmd));
            assert_eq!(parse_hook_control_command(formatted.trim()), Some(cmd));
        }
        assert_eq!(
            parse_hook_control_command("C 1\r\n"),
            Some(HookControlCommand::SetCaptureEnabled(true))
        );
        assert_eq!(parse_hook_control_command(""), None);
        assert_eq!(parse_hook_control_command("C 2"), None);
        assert_eq!(parse_hook_control_command("X"), None);
    }

    #[test]
    fn test_hook_event_line_roundtrip() {
        let line = format_hook_event_line(VK_LWIN as i32, true, false);
        assert_eq!(line, "K 91 1 0\n");
        assert_eq!(parse_hook_event_line(&line), Some((91, true, false)));
        assert_eq!(
            parse_hook_event_line("K 68 0 1\r\n"),
            Some((68, false, true))
        );
        assert_eq!(parse_hook_event_line("K 256 1 0"), None);
        assert_eq!(parse_hook_event_line("X 91 1 0"), None);
        assert_eq!(parse_hook_event_line("K 91 2 0"), None);
    }

    #[test]
    fn test_windows_color_cursor_alpha_and_mask_and_cur_roundtrip() {
        let argb_bgra = vec![0, 0, 255, 255, 0, 255, 0, 128, 0, 0, 0, 0, 255, 0, 0, 255];
        let argb_cur = windows_color_cursor_to_rgba(2, 2, 1, 0, &argb_bgra, None).unwrap();
        assert_eq!(
            argb_cur.rgba,
            vec![255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 0, 0, 0, 0, 255, 255,]
        );
        let cur_bytes = crate::cursor::encode_cur_from_rgba(&argb_cur).unwrap();
        assert_eq!(
            crate::cursor::decode_cur_to_rgba(&cur_bytes).unwrap(),
            argb_cur
        );

        let zero_alpha_bgra = vec![
            255, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        let and_mask = vec![0x60, 0, 0, 0, 0x60, 0, 0, 0];
        let masked_cur =
            windows_color_cursor_to_rgba(3, 2, 0, 0, &zero_alpha_bgra, Some(&and_mask)).unwrap();
        assert_eq!(
            masked_cur.rgba,
            vec![
                0, 0, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255, 255, 0, 0, 255, 0, 0, 0, 0, 0, 0,
                0, 255,
            ]
        );
        let masked_cur_bytes = crate::cursor::encode_cur_from_rgba(&masked_cur).unwrap();
        assert_eq!(
            crate::cursor::decode_cur_to_rgba(&masked_cur_bytes).unwrap(),
            masked_cur
        );
    }

    #[test]
    fn test_windows_mono_ibeam_cursor_and_cur_roundtrip() {
        let and_mask = vec![0x80, 0, 0, 0, 0xE0, 0, 0, 0, 0xE0, 0, 0, 0];
        let xor_mask = vec![0x20, 0, 0, 0, 0x40, 0, 0, 0, 0x00, 0, 0, 0];
        let mono = windows_mono_cursor_to_rgba(3, 3, 1, 1, &and_mask, &xor_mask).unwrap();
        assert_eq!(
            mono.rgba,
            vec![
                0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255, 0,
                0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 0,
            ]
        );
        let cur_bytes = crate::cursor::encode_cur_from_rgba(&mono).unwrap();
        assert_eq!(crate::cursor::decode_cur_to_rgba(&cur_bytes).unwrap(), mono);
    }
}
