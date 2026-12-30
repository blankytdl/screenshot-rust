#![windows_subsystem = "windows"]
use std::{fs, mem::zeroed, path::PathBuf, ptr::{null, null_mut}, time::{Duration, Instant}};
use serde_json::{json, Value};
mod window;
mod gpu;
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, System::{Diagnostics::Debug::MessageBeep, LibraryLoader::GetModuleHandleW,
    Registry::*, SystemInformation::GetLocalTime, Threading::*}, UI::{HiDpi::*, Input::KeyboardAndMouse::GetAsyncKeyState, Shell::*, WindowsAndMessaging::*}};

const TRAY: u32 = WM_APP + 1;

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
fn text(b: &[u16]) -> String { String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]) }
fn data_dir() -> PathBuf { PathBuf::from(std::env::var("APPDATA").unwrap_or_default()).join("GameShot") }
fn load(name: &str) -> Value {
    fs::read_to_string(data_dir().join(name)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null)
}

/// Steam stores the ID of the running game here; 0 means no game.
fn steam_game_running() -> bool {
    let (mut id, mut len) = (0u32, 4u32);
    let ok = unsafe { RegGetValueW(HKEY_CURRENT_USER, wide("Software\\Valve\\Steam").as_ptr(), wide("RunningAppID").as_ptr(),
        RRF_RT_REG_DWORD, null_mut(), &mut id as *mut u32 as *mut _, &mut len) };
    ok == 0 && id != 0
}

const KEYS: [(&str, i32); 17] = [("ctrl", 0x11), ("shift", 0x10), ("alt", 0x12), ("windows", 0x5B), ("print screen", 0x2C),
    ("insert", 0x2D), ("delete", 0x2E), ("home", 0x24), ("end", 0x23), ("page up", 0x21), ("page down", 0x22), ("space", 0x20),
    ("tab", 0x09), ("enter", 0x0D), ("mouse:middle", 0x04), ("mouse:x", 0x05), ("mouse:x2", 0x06)];

fn key_name(vk: i32) -> String {
    if let Some(k) = KEYS.iter().find(|k| k.1 == vk) { return k.0.into(); }
    match vk { 0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_ascii_lowercase().to_string(),
        0x70..=0x87 => format!("f{}", vk - 0x6F), _ => format!("vk:{vk}") }
}
fn parse_hotkey(spec: &str) -> Option<Vec<i32>> {
    spec.split('+').map(|k| (3..256).find(|&v| key_name(v) == k.trim().to_lowercase())).collect()
}

unsafe extern "system" fn add_monitor(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
    (*(out as *mut Vec<HMONITOR>)).push(m);
    1
}
fn monitors() -> Vec<HMONITOR> {
    let mut v: Vec<HMONITOR> = Vec::new();
    unsafe { EnumDisplayMonitors(0, null(), Some(add_monitor), &mut v as *mut _ as LPARAM); }
    v
}

/// Small click-through popup that never steals focus and is left out of screenshots.
unsafe fn toast(cfg: &Value, message: &str) -> HWND {
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY), &mut mi);
    let (m, pos) = (mi.rcWork, cfg["toast_position"].as_str().unwrap_or("Top right"));
    let x = if pos.contains("left") { m.left + 20 } else { m.right - 380 };
    let y = if pos.starts_with("Bottom") { m.bottom - 80 } else { m.top + 20 };
    let h = CreateWindowExW(WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_LAYERED,
        wide("STATIC").as_ptr(), wide(message).as_ptr(), WS_POPUP | WS_BORDER | 0x201, x, y, 360, 60, 0, 0, 0, null());
    SetLayeredWindowAttributes(h, 0, 235, LWA_ALPHA);
    SetWindowDisplayAffinity(h, 0x11);
    ShowWindow(h, SW_SHOWNOACTIVATE);
    h
}

fn show_window() { if let Ok(exe) = std::env::current_exe() { let _ = std::process::Command::new(exe).arg("--window").spawn(); } }

unsafe fn game_name(hwnd: HWND, detect: bool) -> String {
    let (mut pid, mut buf, mut len) = (0u32, [0u16; 1024], 1024u32);
    GetWindowThreadProcessId(hwnd, &mut pid);
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if process != 0 {
        QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(process);
    }
    let path = text(&buf);
    let exe = path.rsplit('\\').next().unwrap_or("").to_lowercase();
    let mut games = load("games.json");
    if games["ignored"].as_array().is_some_and(|a| a.iter().any(|v| v.as_str() == Some(&exe))) { return "Desktop".into(); }
    if let Some(name) = games["games"][&exe]["name"].as_str().map(clean) {
        let count = games["games"][&exe]["count"].as_u64().unwrap_or(0);
        games["games"][&exe]["count"] = json!(count + 1);
        save("games.json", &games);
        return name;
    }
    // Otherwise only a borderless fullscreen window counts as a game.
    let (mut r, mut mi): (RECT, MONITORINFO) = (zeroed(), zeroed());
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    GetWindowRect(hwnd, &mut r);
    GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
    let m = mi.rcMonitor;
    let full = r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
        && GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION != WS_CAPTION;
    let shell = ["explorer.exe", "chrome.exe", "msedge.exe", "firefox.exe", "vlc.exe"].contains(&exe.as_str());
    let mut title = [0u16; 256];
    GetWindowTextW(hwnd, title.as_mut_ptr(), 256);
    let title = clean(&text(&title));
    if !(detect && full && !shell && !title.is_empty()) { return "Desktop".into(); }
    if !games.is_object() { games = json!({}); }
    games["games"][&exe] = json!({"name": title, "count": 1});
    save("games.json", &games);
    title
}

fn save(name: &str, v: &Value) { let _ = fs::write(data_dir().join(name), format!("{v:#}")); }

fn clean(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control() && !"<>:\"/\\|?*™®©".contains(*c)).take(60).collect();
    s.trim_matches([' ', '.']).to_string()
}

/// "Compatible" engine: copies the screen with GDI (BGRA).
unsafe fn gdi(r: RECT) -> Option<Vec<u8>> {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let screen = GetDC(0);
    let mem = CreateCompatibleDC(screen);
    let bmp = CreateCompatibleBitmap(screen, w, h);
    let old = SelectObject(mem, bmp);
    let copied = BitBlt(mem, 0, 0, w, h, screen, r.left, r.top, SRCCOPY | CAPTUREBLT);
    SelectObject(mem, old);
    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..zeroed() };
    let mut px = vec![0u8; w as usize * h as usize * 4];
    let rows = GetDIBits(mem, bmp, 0, h as u32, px.as_mut_ptr() as *mut _, &mut info, DIB_RGB_COLORS);
    DeleteObject(bmp);
    DeleteDC(mem);
    ReleaseDC(0, screen);
    (copied != 0 && rows != 0).then_some(px)
}

/// Grabs one screenshot, then saves it on a background thread.
unsafe fn capture(cfg: &Value) -> Option<String> {
    let hwnd = GetForegroundWindow();
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let chosen = cfg["monitor"].as_u64().and_then(|i| monitors().get(i as usize).copied());
    let monitor = chosen.unwrap_or_else(|| MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY));
    GetMonitorInfoW(monitor, &mut mi);
    let m = mi.rcMonitor;
    let mut r = m;
    if cfg["capture_area"] == "window" {
        GetWindowRect(hwnd, &mut r);
        r = RECT { left: r.left.max(m.left), top: r.top.max(m.top), right: r.right.min(m.right), bottom: r.bottom.min(m.bottom) };
    }
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if w <= 0 || h <= 0 { return None; }

    let engine = cfg["capture_engine"].as_str().unwrap_or("auto");
    let mut shot = None;
    if engine != "compat" {
        match gpu::grab(monitor) {
            Ok(Some((fw, fh, full))) if fw == (m.right - m.left) as usize && fh == (m.bottom - m.top) as usize => {
                let (x, y) = ((r.left - m.left) as usize, (r.top - m.top) as usize);
                let mut part = Vec::with_capacity(w as usize * h as usize * 4);
                for row in full.chunks_exact(fw * 4).skip(y).take(h as usize) { part.extend_from_slice(&row[x * 4..(x + w as usize) * 4]); }
                shot = Some(part);
            }
            other => { let _ = fs::write(data_dir().join("gameshot.log"), format!("GPU capture gave no usable frame: {:?}", other.err())); }
        }
    }
    let Some(mut px) = shot.or_else(|| if engine == "gpu" { None } else { gdi(r) }) else { MessageBeep(MB_ICONERROR); return None; };

    let game = game_name(hwnd, cfg["auto_detect_games"].as_bool().unwrap_or(true));
    let mut folder = cfg["save_folder"].as_str().map(PathBuf::from).unwrap_or_else(default_folder);
    if cfg["subfolder_by_game"].as_bool().unwrap_or(true) { folder.push(&game); }
    let mut t: SYSTEMTIME = zeroed();
    GetLocalTime(&mut t);
    let date = format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay);
    let time = format!("{:02}-{:02}-{:02}", t.wHour, t.wMinute, t.wSecond);
    let mut name = clean(&cfg["filename_template"].as_str().unwrap_or("{game}_{date}_{time}")
        .replace("{game}", &game.replace(' ', "_")).replace("{date}", &date).replace("{time}", &time));
    if name.is_empty() { name = format!("{date}_{time}"); }
    let ext = match cfg["image_format"].as_str() { Some("jpg") => "jpg", Some("webp") => "webp", _ => "png" };
    let quality = cfg["jpg_quality"].as_u64().unwrap_or(95).clamp(1, 100) as u8;
    let clipboard = cfg["copy_to_clipboard"] == true;
    if cfg["play_sound"].as_bool().unwrap_or(true) { MessageBeep(MB_OK); }

    std::thread::spawn(move || {
        for p in px.chunks_exact_mut(4) { p.swap(0, 2); p[3] = 255; }
        let save = || -> Result<(), Box<dyn std::error::Error>> {
            fs::create_dir_all(&folder)?;
            let mut path = folder.join(format!("{name}.{ext}"));
            let mut n = 0;
            let file = loop {
                match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                    Ok(f) => break f,
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => { n += 1; path = folder.join(format!("{name}_{n}.{ext}")); }
                    Err(e) => return Err(e.into()),
                }
            };
            let mut out = std::io::BufWriter::new(file);
            let rgb: Vec<u8> = px.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
            let img = image::RgbImage::from_raw(w as u32, h as u32, rgb).ok_or("bad image")?;
            match ext {
                "jpg" => img.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality))?,
                "webp" => img.write_with_encoder(image::codecs::webp::WebPEncoder::new_lossless(&mut out))?,
                _ => img.write_with_encoder(image::codecs::png::PngEncoder::new(&mut out))?,
            }
            std::io::Write::flush(&mut out)?;
            if clipboard {
                arboard::Clipboard::new()?.set_image(arboard::ImageData { width: w as usize, height: h as usize, bytes: px.as_slice().into() })?;
            }
            Ok(())
        };
        if let Err(e) = save() { let _ = fs::write(data_dir().join("gameshot.log"), e.to_string()); }
    });
    Some(game)
}

fn default_folder() -> PathBuf {
    PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Pictures\\GameScreenshots")
}

unsafe fn open(path: PathBuf) {
    ShellExecuteW(0, wide("open").as_ptr(), wide(&path.to_string_lossy()).as_ptr(), null(), null(), SW_SHOWNORMAL);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_APP + 2 { PostQuitMessage(0); return 0; }
    if msg != TRAY || (lp as u32 != WM_RBUTTONUP && lp as u32 != WM_LBUTTONUP) { return DefWindowProcW(hwnd, msg, wp, lp); }
    let menu = CreatePopupMenu();
    for (id, label) in [(1, "Open GameShot"), (2, "Open screenshots"), (3, "Quit")] {
        AppendMenuW(menu, MF_STRING, id, wide(label).as_ptr());
    }
    let mut p: POINT = zeroed();
    GetCursorPos(&mut p);
    SetForegroundWindow(hwnd);
    match TrackPopupMenu(menu, TPM_RETURNCMD, p.x, p.y, 0, hwnd, null()) {
        1 => show_window(),
        2 => open(load("settings.json")["save_folder"].as_str().map(PathBuf::from).unwrap_or_else(default_folder)),
        3 => PostQuitMessage(0),
        _ => {}
    }
    DestroyMenu(menu);
    0
}

fn main() { unsafe {
    if std::env::args().any(|a| a == "--window") { window::run(); return; }
    CreateMutexW(null(), 0, wide("Global\\GameShotSingletonMutex").as_ptr());
    if GetLastError() == ERROR_ALREADY_EXISTS { show_window(); return; }
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

    let _ = fs::create_dir_all(data_dir());
    let file = data_dir().join("settings.json");
    if !file.exists() {
        let defaults = json!({"hotkey": "f12", "save_folder": default_folder(), "capture_area": "monitor",
            "subfolder_by_game": true, "play_sound": true});
        let _ = fs::write(&file, format!("{defaults:#}"));
    }

    let class = wide("GameShot");
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = Some(wndproc);
    wc.hInstance = GetModuleHandleW(null());
    wc.lpszClassName = class.as_ptr();
    RegisterClassW(&wc);
    let hwnd = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, 0, 0, wc.hInstance, null());
    let mut tray: NOTIFYICONDATAW = zeroed();
    tray.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    tray.hWnd = hwnd;
    tray.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    tray.uCallbackMessage = TRAY;
    tray.hIcon = LoadIconW(0, IDI_APPLICATION);
    Shell_NotifyIconW(NIM_ADD, &tray);

    if !std::env::args().any(|a| a == "--minimized") && load("settings.json")["start_minimized"] != true { show_window(); }
    let (mut popup, mut popup_until, mut pending): (HWND, Instant, Option<Instant>) = (0, Instant::now(), None);

    // The hotkey is polled, not captured, so Steam still receives F12.
    let (mut cfg, mut keys, mut was_down, mut tick) = (Value::Null, vec![0x7B], false, 0u32);
    let mut msg: MSG = zeroed();
    loop {
        while PeekMessageW(&mut msg, 0, 0, 0, PM_REMOVE) != 0 {
            if msg.message == WM_QUIT { Shell_NotifyIconW(NIM_DELETE, &tray); return; }
            DispatchMessageW(&msg);
        }
        if tick % 100 == 0 { // reload settings about once a second
            cfg = load("settings.json");
            keys = parse_hotkey(cfg["hotkey"].as_str().unwrap_or("f12")).unwrap_or_else(|| vec![0x7B]);
        }
        tick = tick.wrapping_add(1);
        let down = keys.iter().all(|&k| GetAsyncKeyState(k) < 0);
        // Ignore the button while GameShot's own window is in front (e.g. while recording a new one).
        let own = FindWindowW(null(), wide("GameShot Window").as_ptr());
        if down && !was_down && (own == 0 || own != GetForegroundWindow()) && !steam_game_running() {
            pending = Some(Instant::now() + Duration::from_secs(cfg["delay"].as_u64().unwrap_or(0).min(30)));
        }
        if pending.is_some_and(|t| Instant::now() >= t) {
            pending = None;
            if !steam_game_running() {
                if let Some(game) = capture(&cfg) {
                    if cfg["show_toast"].as_bool().unwrap_or(true) {
                        if popup != 0 { DestroyWindow(popup); }
                        popup = toast(&cfg, &format!("Screenshot saved: {game}"));
                        popup_until = Instant::now() + Duration::from_millis(2500);
                    }
                }
            }
        }
        if popup != 0 && Instant::now() >= popup_until { DestroyWindow(popup); popup = 0; }
        was_down = down;
        Sleep(10);
    }
}}
