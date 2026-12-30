use crate::*;
use eframe::egui::{self, ComboBox, Slider, TextureHandle, Ui};
use std::{collections::BTreeSet, sync::mpsc};

struct App { cfg: Value, games: Value, tab: u8, keys: Option<BTreeSet<i32>>, new_exe: String,
    incoming: Option<mpsc::Receiver<(PathBuf, egui::ColorImage)>>, shots: Vec<(PathBuf, TextureHandle)>, error: String, gpu_test: String }

pub fn run() {
    let mut app = App { cfg: load("settings.json"), games: load("games.json"), tab: 0, keys: None, new_exe: String::new(),
        incoming: None, shots: Vec::new(), error: String::new(), gpu_test: String::new() };
    if !app.cfg.is_object() { app.cfg = json!({}); }
    if !app.games["games"].is_object() { app.games = json!({"games": {}}); }
    app.refresh();
    let _ = eframe::run_native("GameShot Window", Default::default(), Box::new(|_| Ok(Box::new(app))));
    let cfg = load("settings.json");
    if cfg["minimize_to_tray"] == false {
        unsafe { let tray = FindWindowW(wide("GameShot").as_ptr(), null()); if tray != 0 { PostMessageW(tray, WM_APP + 2, 0, 0); } }
    }
}

fn folder(cfg: &Value) -> PathBuf { cfg["save_folder"].as_str().map(PathBuf::from).unwrap_or_else(default_folder) }

fn find(dir: PathBuf, depth: u8, out: &mut Vec<(std::time::SystemTime, PathBuf)>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() { if depth < 2 { find(p, depth + 1, out); } }
        else if p.extension().is_some_and(|x| ["png", "jpg", "webp"].iter().any(|k| x == *k)) {
            if let Ok(t) = e.metadata().and_then(|m| m.modified()) { out.push((t, p)); }
        }
    }
}

fn check(ui: &mut Ui, cfg: &mut Value, key: &str, default: bool, label: &str) -> bool {
    let mut v = cfg[key].as_bool().unwrap_or(default);
    let changed = ui.checkbox(&mut v, label).changed();
    if changed { cfg[key] = json!(v); }
    changed
}
fn combo(ui: &mut Ui, cfg: &mut Value, key: &str, label: &str, options: &[&str]) {
    let current = cfg[key].as_str().unwrap_or(options[0]).to_string();
    ComboBox::from_label(label).selected_text(&current).show_ui(ui, |ui| {
        for o in options { if ui.selectable_label(current == *o, *o).clicked() { cfg[key] = json!(o); } }
    });
}
fn number(ui: &mut Ui, cfg: &mut Value, key: &str, default: u64, max: u64, label: &str) {
    let mut v = cfg[key].as_u64().unwrap_or(default);
    if ui.add(Slider::new(&mut v, 0..=max).text(label)).changed() { cfg[key] = json!(v); }
}
fn text_field(ui: &mut Ui, cfg: &mut Value, key: &str, default: &str, label: &str) {
    let mut v = cfg[key].as_str().unwrap_or(default).to_string();
    ui.label(label);
    if ui.text_edit_singleline(&mut v).changed() { cfg[key] = json!(v); }
}

/// Same task as the Python version: elevated at logon, runs on battery, no time limit.
fn autostart(on: bool) -> bool {
    let exe = std::env::current_exe().unwrap_or_default().to_string_lossy().replace('\'', "''");
    let script = if on {
        format!("$ErrorActionPreference='Stop'; $u=[Security.Principal.WindowsIdentity]::GetCurrent().Name; \
            Register-ScheduledTask -TaskName GameShot -Force -Action (New-ScheduledTaskAction -Execute '{exe}' -Argument '--minimized') \
            -Trigger (New-ScheduledTaskTrigger -AtLogOn -User $u) \
            -Settings (New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero)) \
            -Principal (New-ScheduledTaskPrincipal -UserId $u -LogonType Interactive -RunLevel Highest)")
    } else { "Unregister-ScheduledTask -TaskName GameShot -Confirm:$false -ErrorAction Stop".into() };
    use std::os::windows::process::CommandExt;
    std::process::Command::new("powershell").args(["-NoProfile", "-Command", &script]).creation_flags(0x08000000)
        .status().is_ok_and(|s| s.success())
}

impl App {
    fn refresh(&mut self) {
        let (tx, rx) = mpsc::channel();
        let dir = folder(&self.cfg);
        self.shots.clear();
        self.incoming = Some(rx);
        std::thread::spawn(move || {
            let mut found = Vec::new();
            find(dir, 0, &mut found);
            found.sort_by(|a, b| b.cmp(a));
            for (_, p) in found.into_iter().take(12) {
                if let Ok(i) = image::open(&p) {
                    let t = i.thumbnail(240, 135).to_rgba8();
                    let size = [t.width() as usize, t.height() as usize];
                    let _ = tx.send((p, egui::ColorImage::from_rgba_unmultiplied(size, &t)));
                }
            }
        });
    }

    fn record(&mut self) {
        let Some(seen) = self.keys.as_mut() else { return };
        // Skip left/right mouse (1, 2) and the left/right copies of Shift, Ctrl and Alt.
        let down: Vec<i32> = (3..256).filter(|v| !(0xA0..=0xA5).contains(v) && unsafe { GetAsyncKeyState(*v) } < 0).collect();
        if down.contains(&0x1B) { self.keys = None; return; }
        if seen.iter().any(|k| !down.contains(k)) {
            let mut all: Vec<i32> = seen.iter().copied().collect();
            all.sort_by_key(|k| ![0x10, 0x11, 0x12, 0x5B].contains(k)); // modifiers first
            self.cfg["hotkey"] = json!(all.into_iter().map(key_name).collect::<Vec<_>>().join("+"));
            self.keys = None;
        } else { seen.extend(down); }
    }

    fn settings(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(format!("Screenshot button: {}", self.cfg["hotkey"].as_str().unwrap_or("f12").to_uppercase()));
            let label = if self.keys.is_some() { "Press it now (Esc cancels)" } else { "Record new button" };
            if ui.button(label).clicked() { self.keys = Some(BTreeSet::new()); }
            if ui.button("Reset to F12").clicked() { self.cfg["hotkey"] = json!("f12"); }
        });
        let c = &mut self.cfg;
        let dir = folder(c).to_string_lossy().into_owned();
        text_field(ui, c, "save_folder", &dir, "Save folder");
        if ui.button("Browse…").clicked() { if let Some(p) = rfd::FileDialog::new().pick_folder() { c["save_folder"] = json!(p); } }
        text_field(ui, c, "filename_template", "{game}_{date}_{time}", "File name ({game}, {date}, {time})");
        combo(ui, c, "image_format", "Format", &["png", "jpg", "webp"]);
        number(ui, c, "jpg_quality", 95, 100, "JPG quality");
        combo(ui, c, "capture_area", "Capture area", &["monitor", "window"]);
        let chosen = c["monitor"].as_u64();
        ComboBox::from_label("Monitor").selected_text(chosen.map_or("Auto".into(), |i| format!("Monitor {}", i + 1))).show_ui(ui, |ui| {
            if ui.selectable_label(chosen.is_none(), "Auto").clicked() { c["monitor"] = json!("auto"); }
            for i in 0..monitors().len() as u64 {
                if ui.selectable_label(chosen == Some(i), format!("Monitor {}", i + 1)).clicked() { c["monitor"] = json!(i); }
            }
        });
        number(ui, c, "delay", 0, 30, "Capture delay (seconds)");
        check(ui, c, "subfolder_by_game", true, "Folder per game");
        check(ui, c, "auto_detect_games", true, "Detect games automatically");
        check(ui, c, "play_sound", true, "Play sound");
        check(ui, c, "show_toast", true, "Show popup notification");
        combo(ui, c, "toast_position", "Popup position", &["Top right", "Top left", "Bottom right", "Bottom left"]);
        check(ui, c, "copy_to_clipboard", false, "Copy to clipboard");
        check(ui, c, "start_minimized", false, "Start minimized");
        if check(ui, c, "start_with_windows", false, "Start with Windows") {
            let on = c["start_with_windows"] == true;
            self.error.clear();
            if !autostart(on) { c["start_with_windows"] = json!(!on); self.error = "Could not change the startup task.".into(); }
        }
        combo(ui, c, "capture_engine", "Capture engine (auto = GPU, then compatible)", &["auto", "gpu", "compat"]);
        check(ui, c, "minimize_to_tray", true, "Keep running in the tray when this window closes");
        combo(ui, c, "theme", "Theme", &["Dark", "Light", "System"]);
        combo(ui, c, "accent", "Accent colour", &["Blue", "Green", "Purple", "Orange", "Red", "Pink"]);
        let current = c["ui_scale"].as_u64().unwrap_or(100);
        ComboBox::from_label("Interface size").selected_text(format!("{current}%")).show_ui(ui, |ui| {
            for v in [90, 100, 110, 125, 150] { if ui.selectable_label(current == v, format!("{v}%")).clicked() { c["ui_scale"] = json!(v); } }
        });
        ui.colored_label(egui::Color32::RED, &self.error);
    }

    fn about(&mut self, ui: &mut Ui) {
        ui.heading(concat!("GameShot ", env!("CARGO_PKG_VERSION")));
        ui.label(format!("Settings folder: {}", data_dir().display()));
        if ui.button("Open log").clicked() { unsafe { open(data_dir().join("gameshot.log")) } }
        if ui.button("Test GPU capture").clicked() {
            self.gpu_test = match unsafe { gpu::grab(MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY)) } {
                Ok(Some((w, h, _))) => format!("Working: {w}×{h}"),
                Ok(None) => "No frame received".into(),
                Err(e) => format!("Failed: {e}"),
            };
        }
        ui.label(&self.gpu_test);
    }

    /// Minimizes this window, takes one screenshot, then brings the window back.
    fn shoot(&self, ctx: &egui::Context) {
        let (cfg, ctx) = (self.cfg.clone(), ctx.clone());
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(600) + Duration::from_secs(cfg["delay"].as_u64().unwrap_or(0).min(30)));
            if !steam_game_running() { unsafe { capture(&cfg); } }
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.request_repaint();
        });
    }

    fn style(&self, ctx: &egui::Context) {
        ctx.set_theme(match self.cfg["theme"].as_str() {
            Some("Light") => egui::ThemePreference::Light,
            Some("System") => egui::ThemePreference::System,
            _ => egui::ThemePreference::Dark,
        });
        let (r, g, b) = match self.cfg["accent"].as_str() {
            Some("Green") => (22, 163, 74), Some("Purple") => (124, 58, 237), Some("Orange") => (234, 108, 12),
            Some("Red") => (220, 38, 38), Some("Pink") => (219, 39, 119), _ => (37, 99, 235),
        };
        let accent = egui::Color32::from_rgb(r, g, b);
        ctx.all_styles_mut(|s| {
            s.visuals.selection.bg_fill = accent;
            s.visuals.selection.stroke.color = egui::Color32::WHITE;
            s.visuals.widgets.hovered.bg_stroke.color = accent;
            s.visuals.hyperlink_color = accent;
        });
        ctx.set_zoom_factor(self.cfg["ui_scale"].as_u64().unwrap_or(100).clamp(90, 150) as f32 / 100.0);
    }

    fn gallery(&mut self, ui: &mut Ui) {
        if ui.button("Refresh").clicked() { self.refresh(); }
        ui.horizontal_wrapped(|ui| {
            for (path, tex) in &self.shots {
                if ui.add(egui::Button::image(tex)).on_hover_text(path.to_string_lossy()).clicked() { unsafe { open(path.clone()) } }
            }
        });
    }

    fn games_tab(&mut self, ui: &mut Ui) {
        let root = folder(&self.cfg);
        let before = self.games.clone();
        if ui.button("Reload").clicked() { self.games = load("games.json"); return; }
        let Some(list) = self.games["games"].as_object_mut() else { return };
        let mut forget = None;
        for (exe, g) in list.iter_mut() {
            ui.horizontal(|ui| {
                let mut name = g["name"].as_str().unwrap_or("").to_string();
                if ui.text_edit_singleline(&mut name).changed() { g["name"] = json!(name); }
                ui.label(format!("{exe} · {} shots", g["count"].as_u64().unwrap_or(0)));
                if ui.button("Folder").clicked() { unsafe { open(root.join(clean(&name))) } }
                if ui.button("Forget").clicked() { forget = Some(exe.clone()); }
            });
        }
        if let Some(exe) = forget { list.remove(&exe); }
        ui.horizontal(|ui| {
            ui.label("Add game (file name, e.g. game.exe)");
            ui.text_edit_singleline(&mut self.new_exe);
            let exe = self.new_exe.trim().to_lowercase();
            if ui.button("Add").clicked() && exe.ends_with(".exe") {
                list.insert(exe.clone(), json!({"name": exe.trim_end_matches(".exe"), "count": 0}));
                self.new_exe.clear();
            }
        });
        if self.games != before { save("games.json", &self.games); }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let before = self.cfg.clone();
        self.style(ctx);
        self.record();
        if let Some(rx) = &self.incoming {
            for (p, img) in rx.try_iter() {
                let tex = ctx.load_texture(p.to_string_lossy(), img, Default::default());
                self.shots.push((p, tex));
            }
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| for (i, n) in ["Settings", "Gallery", "Games", "About"].iter().enumerate() { ui.selectable_value(&mut self.tab, i as u8, *n); });
            if ui.button("Take screenshot").clicked() { self.shoot(ctx); }
            ui.separator();
            egui::ScrollArea::vertical().show(ui, |ui| match self.tab { 0 => self.settings(ui), 1 => self.gallery(ui), 2 => self.games_tab(ui), _ => self.about(ui) });
        });
        if self.cfg != before { save("settings.json", &self.cfg); }
        ctx.request_repaint_after(Duration::from_millis(30));
    }
}
