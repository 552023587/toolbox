#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod annotate;
mod autostart;
mod canvas;
mod capture;
mod hardware;
mod i18n;
mod launchers;
mod monitor;
mod ocr;
mod overlay;
mod text;
mod toolbar;
mod tray;
mod whiteboard;

use std::time::Duration;

use anyhow::Result;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use image::RgbaImage;
use tray_icon::TrayIconEvent;
use tray_icon::menu::MenuEvent;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::WindowId;

use i18n::{Key, t};
use overlay::{Selection, Signal};
use tray::Tray;

pub enum UserEvent {
    Menu(MenuEvent),
    Tray(TrayIconEvent),
    Hotkey(GlobalHotKeyEvent),
    Hardware(hardware::Snapshot),
    Ocr(Result<ocr::Outcome>),
    ToastExpired,
}

struct App {
    tray: Tray,
    launchers: Vec<launchers::Launcher>,
    _hotkeys: Option<GlobalHotKeyManager>,
    hotkey_id: Option<u32>,
    selection: Option<Selection>,
    whiteboard: Option<whiteboard::Whiteboard>,
    monitor: Option<monitor::Monitor>,
    sampler: Option<hardware::Sampler>,
    proxy: EventLoopProxy<UserEvent>,
    ctrl: bool,
    shift: bool,
}

impl App {
    fn start_region_capture(&mut self, event_loop: &ActiveEventLoop) {
        if self.selection.is_some() {
            return;
        }
        // 等托盘菜单的收起动画结束，避免把菜单截进画面
        std::thread::sleep(Duration::from_millis(150));
        match capture::capture_virtual_screen().and_then(|cap| Selection::open(event_loop, cap)) {
            Ok(selection) => self.selection = Some(selection),
            Err(error) => {
                eprintln!("区域截图失败: {error:#}");
                capture::beep(false);
                capture::show_warning(&format!("{}\n{error:#}", t(Key::ErrRegionFailed)));
            }
        }
    }

    fn full_screenshot(&self) {
        std::thread::sleep(Duration::from_millis(150));
        match capture::capture_virtual_screen() {
            Ok(cap) => finish_capture(cap.to_image()),
            Err(error) => {
                eprintln!("全屏截图失败: {error:#}");
                capture::beep(false);
                capture::show_warning(&format!("{}\n{error:#}", t(Key::ErrFullFailed)));
            }
        }
    }

    fn open_shots_dir(&self) {
        let dir = capture::shots_dir();
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
    }

    fn toggle_autostart(&mut self) {
        let enable = !autostart::enabled();
        match autostart::set_enabled(enable) {
            Ok(()) => {
                self.tray.set_autostart_checked(enable);
                println!("开机启动: {}", if enable { "已开启" } else { "已关闭" });
                capture::beep(true);
            }
            Err(error) => {
                eprintln!("设置开机启动失败: {error:#}");
                capture::beep(false);
                capture::show_error(&format!("{}\n{error:#}", t(Key::ErrAutostartFailed)));
            }
        }
    }

    fn add_launcher(&mut self) {
        // 等托盘菜单的收起动画结束，避免弹框出现时菜单仍在展开
        std::thread::sleep(Duration::from_millis(150));
        match launchers::pick_program(std::ptr::null_mut()) {
            Ok(Some(path)) => {
                let original = self.launchers.clone();
                if let Err(error) = launchers::add(&mut self.launchers, path) {
                    eprintln!("添加快捷入口失败: {error:#}");
                    capture::beep(false);
                    capture::show_warning(&format!("{}\n{error:#}", t(Key::ErrAddLauncher)));
                    return;
                }
                match launchers::save(&self.launchers) {
                    Ok(()) => {
                        if let Err(error) = self.tray.refresh_menu(&self.launchers) {
                            eprintln!("刷新快捷入口菜单失败: {error:#}");
                        }
                        capture::beep(true);
                    }
                    Err(error) => {
                        // 保存失败则回滚，保持内存与配置文件一致
                        self.launchers = original;
                        eprintln!("保存快捷入口失败: {error:#}");
                        capture::beep(false);
                        capture::show_warning(&format!("{}\n{error:#}", t(Key::ErrSaveLauncher)));
                    }
                }
            }
            Ok(None) => {} // 用户取消了选择
            Err(error) => {
                eprintln!("打开文件选择框失败: {error:#}");
                capture::beep(false);
                capture::show_warning(&format!("{}\n{error:#}", t(Key::ErrOpenPicker)));
            }
        }
    }

    fn launch_program(&mut self, index: &str) {
        let Ok(index) = index.parse::<usize>() else {
            capture::show_warning(t(Key::InvalidLauncherIndex));
            return;
        };
        match self.launchers.get(index) {
            Some(launcher) => match launchers::launch(launcher) {
                Ok(()) => capture::beep(true),
                Err(error) => {
                    eprintln!("启动程序失败: {error:#}");
                    capture::beep(false);
                    capture::show_warning(&format!("{}\n{error:#}", t(Key::ErrLaunchFailed)));
                }
            },
            None => {
                capture::beep(false);
                capture::show_warning(t(Key::LauncherGone));
            }
        }
    }

    fn remove_launcher(&mut self, index: &str) {
        let Ok(index) = index.parse::<usize>() else {
            capture::show_warning(t(Key::InvalidLauncherIndex));
            return;
        };
        if index >= self.launchers.len() {
            capture::beep(false);
            capture::show_warning(t(Key::LauncherGone));
            return;
        }
        let name = self.launchers[index].name.clone();
        let original = self.launchers.clone();
        self.launchers.remove(index);
        match launchers::save(&self.launchers) {
            Ok(()) => {
                if let Err(error) = self.tray.refresh_menu(&self.launchers) {
                    eprintln!("刷新快捷入口菜单失败: {error:#}");
                }
                println!("已移除快捷入口: {name}");
                capture::beep(true);
            }
            Err(error) => {
                // 保存失败则回滚，保持内存与配置文件一致
                self.launchers = original;
                eprintln!("保存快捷入口失败: {error:#}");
                capture::beep(false);
                capture::show_warning(&format!("{}\n{error:#}", t(Key::ErrSaveLauncher)));
            }
        }
    }

    fn open_whiteboard(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(board) = self.whiteboard.as_ref() {
            board.focus();
            return;
        }
        match whiteboard::Whiteboard::open(event_loop) {
            Ok(board) => self.whiteboard = Some(board),
            Err(error) => {
                eprintln!("打开白板失败: {error:#}");
                capture::beep(false);
                capture::show_warning(&format!("{}\n{error:#}", t(Key::ErrOpenWhiteboard)));
            }
        }
    }

    fn toggle_hardware(&mut self, event_loop: &ActiveEventLoop) {
        if self.monitor.is_some() {
            self.stop_hardware();
            return;
        }
        match monitor::Monitor::open(event_loop) {
            Ok(monitor) => {
                self.sampler = Some(hardware::Sampler::start(self.proxy.clone()));
                self.monitor = Some(monitor);
                self.tray.set_hardware_checked(true);
            }
            Err(error) => {
                eprintln!("打开硬件监控失败: {error:#}");
                capture::beep(false);
                capture::show_warning(&format!("{}\n{error:#}", t(Key::ErrOpenMonitor)));
                self.tray.set_hardware_checked(false);
            }
        }
    }

    fn stop_hardware(&mut self) {
        self.monitor = None;
        self.sampler = None;
        self.tray.set_hardware_checked(false);
    }

    fn handle_menu(&mut self, event_loop: &ActiveEventLoop, id: &str) {
        if let Some(index) = id.strip_prefix("launch:") {
            self.launch_program(index);
            return;
        }
        if let Some(index) = id.strip_prefix("remove:") {
            self.remove_launcher(index);
            return;
        }
        match id {
            "region" => self.start_region_capture(event_loop),
            "full" => self.full_screenshot(),
            "whiteboard" => self.open_whiteboard(event_loop),
            "hardware" => self.toggle_hardware(event_loop),
            "autostart" => self.toggle_autostart(),
            "open_dir" => self.open_shots_dir(),
            "launcher_add" => self.add_launcher(),
            "lang_zh" => self.set_language(i18n::Lang::Zh),
            "lang_en" => self.set_language(i18n::Lang::En),
            "quit" => event_loop.exit(),
            _ => {}
        }
    }

    fn set_language(&mut self, lang: i18n::Lang) {
        i18n::set_lang(lang);
        self.tray.refresh_tooltip();
        if let Err(error) = self.tray.refresh_menu(&self.launchers) {
            eprintln!("刷新菜单失败: {error:#}");
        }
    }

    fn apply_signal(&mut self, signal: Signal) {
        match signal {
            Signal::None => {}
            Signal::Cancel => self.selection = None,
            Signal::Done(image) => {
                self.selection = None;
                finish_capture(image);
            }
            Signal::SaveRequest(image) => {
                let owner = self
                    .selection
                    .as_ref()
                    .map(Selection::hwnd)
                    .unwrap_or(std::ptr::null_mut());
                match capture::save_png_as(&image, owner) {
                    Ok(Some(path)) => {
                        self.selection = None;
                        println!("截图已保存: {}", path.display());
                        capture::beep(true);
                    }
                    Ok(None) => {
                        // 用户取消了另存为，保留编辑界面
                        if let Some(selection) = self.selection.as_ref() {
                            selection.focus();
                        }
                    }
                    Err(error) => {
                        eprintln!("保存失败: {error:#}");
                        capture::beep(false);
                        capture::show_error(&format!("{}\n{error:#}", t(Key::ErrSaveFailed)));
                        if let Some(selection) = self.selection.as_ref() {
                            selection.focus();
                        }
                    }
                }
            }
            Signal::Ocr(image) => {
                // WinRT 识别会阻塞，放到后台线程，编辑界面保持打开
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let outcome = ocr::recognize(&image);
                    let _ = proxy.send_event(UserEvent::Ocr(outcome));
                });
            }
        }
    }

    fn show_toast(&mut self, text: &str, seconds: u64) {
        let Some(selection) = self.selection.as_mut() else {
            return;
        };
        selection.show_toast(text);

        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(seconds));
            let _ = proxy.send_event(UserEvent::ToastExpired);
        });
    }

    fn finish_ocr(&mut self, outcome: Result<ocr::Outcome>) {
        match outcome {
            Ok(outcome) => {
                let saved = ocr::save_txt(&outcome.text);
                let copied = capture::copy_text(&outcome.text);
                match saved {
                    Ok(path) => {
                        println!("文字识别完成（语言 {}）", outcome.language);
                        match &copied {
                            Ok(()) => println!("已复制到剪贴板并保存: {}", path.display()),
                            Err(error) => println!(
                                "已保存到 {}（复制到剪贴板失败: {error:#}）",
                                path.display()
                            ),
                        }
                        capture::beep(true);
                    }
                    Err(error) => {
                        eprintln!("文字识别完成但保存失败: {error:#}");
                        if copied.is_ok() {
                            capture::beep(true);
                        } else {
                            capture::beep(false);
                        }
                    }
                }

                // 不用模态对话框（会把置顶的编辑窗口压在下面，看起来像卡死），用窗口内 toast
                if copied.is_ok() {
                    self.show_toast(t(Key::ToastCopied), 3);
                } else {
                    self.show_toast(t(Key::ToastOcrDoneNoClipboard), 4);
                }
            }
            Err(error) => {
                eprintln!("文字识别失败: {error:#}");
                capture::beep(false);
                let message: String = error.to_string().chars().take(80).collect();
                self.show_toast(&format!("{}: {message}", t(Key::ToastOcrFailed)), 5);
            }
        }

        // 识别期间界面保持打开，把焦点还给编辑窗口
        if let Some(selection) = self.selection.as_ref() {
            selection.focus();
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Menu(event) => self.handle_menu(event_loop, &event.id.0),
            UserEvent::Tray(TrayIconEvent::Click {
                button: tray_icon::MouseButton::Left,
                button_state: tray_icon::MouseButtonState::Up,
                ..
            }) => self.start_region_capture(event_loop),
            UserEvent::Tray(_) => {}
            UserEvent::Hotkey(event) => {
                if Some(event.id) == self.hotkey_id && event.state == HotKeyState::Pressed {
                    self.start_region_capture(event_loop);
                }
            }
            UserEvent::Hardware(snapshot) => {
                if let Some(monitor) = self.monitor.as_mut() {
                    monitor.update(snapshot);
                }
            }
            UserEvent::Ocr(outcome) => self.finish_ocr(outcome),
            UserEvent::ToastExpired => {
                if let Some(selection) = self.selection.as_mut() {
                    selection.clear_toast();
                }
            }
        }
    }

    fn window_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if let WindowEvent::ModifiersChanged(modifiers) = &event {
            self.ctrl = modifiers.state().control_key();
            self.shift = modifiers.state().shift_key();
            return;
        }

        let is_monitor = self
            .monitor
            .as_ref()
            .is_some_and(|monitor| monitor.id() == window_id);
        if is_monitor {
            match event {
                WindowEvent::RedrawRequested | WindowEvent::Resized(_) => {
                    if let Some(monitor) = self.monitor.as_mut() {
                        monitor.repaint();
                    }
                }
                WindowEvent::ScaleFactorChanged { .. } => {
                    if let Some(monitor) = self.monitor.as_mut() {
                        monitor.repaint();
                    }
                }
                WindowEvent::CloseRequested => self.stop_hardware(),
                _ => {}
            }
            return;
        }

        let is_whiteboard = self
            .whiteboard
            .as_ref()
            .is_some_and(|board| board.id() == window_id);
        if is_whiteboard {
            match event {
                WindowEvent::RedrawRequested => {
                    if let Some(board) = self.whiteboard.as_mut() {
                        board.repaint();
                    }
                }
                WindowEvent::Resized(size) => {
                    if let Some(board) = self.whiteboard.as_mut() {
                        board.on_resize(size.width, size.height);
                    }
                }
                WindowEvent::CursorMoved { position, .. } => {
                    if let Some(board) = self.whiteboard.as_mut() {
                        board.on_move(position.x, position.y);
                    }
                }
                WindowEvent::CursorLeft { .. } => {
                    if let Some(board) = self.whiteboard.as_mut() {
                        board.on_cursor_left();
                    }
                }
                WindowEvent::MouseInput { state, button, .. } => match (button, state) {
                    (MouseButton::Left, ElementState::Pressed) => {
                        if let Some(board) = self.whiteboard.as_mut() {
                            board.on_press();
                        }
                    }
                    (MouseButton::Left, ElementState::Released) => {
                        if let Some(board) = self.whiteboard.as_mut() {
                            board.on_release();
                        }
                    }
                    _ => {}
                },
                WindowEvent::KeyboardInput { event, .. } => {
                    if event.state == ElementState::Pressed
                        && let Some(board) = self.whiteboard.as_mut()
                    {
                        board.on_key(&event.logical_key, self.ctrl);
                    }
                }
                WindowEvent::CloseRequested => self.whiteboard = None,
                _ => {}
            }
            return;
        }

        let Some(selection) = self.selection.as_mut() else {
            return;
        };
        if selection.id() != window_id {
            return;
        }

        let mut signal = Signal::None;

        match event {
            WindowEvent::RedrawRequested => selection.redraw(),
            WindowEvent::CursorMoved { position, .. } => {
                selection.on_move(position.x, position.y);
            }
            WindowEvent::MouseInput { state, button, .. } => match (button, state) {
                (MouseButton::Left, ElementState::Pressed) => signal = selection.on_press(),
                (MouseButton::Left, ElementState::Released) => signal = selection.on_release(),
                (MouseButton::Right, ElementState::Pressed) => signal = selection.on_right_click(),
                _ => {}
            },
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    let typed = event.text.as_ref().map(|character| character.as_str());
                    signal = selection.on_key(&event.logical_key, self.ctrl, self.shift, typed);
                }
            }
            WindowEvent::Ime(event) => {
                selection.on_ime(&event);
            }
            WindowEvent::CloseRequested => signal = Signal::Cancel,
            _ => {}
        }

        self.apply_signal(signal);
    }
}

fn finish_capture(image: RgbaImage) {
    let copied = capture::copy_image(&image);
    let saved = capture::save_png(&image);

    match (saved, copied) {
        (Ok(path), Ok(())) => {
            println!("截图已保存并复制到剪贴板: {}", path.display());
            capture::beep(true);
        }
        (Ok(path), Err(error)) => {
            println!(
                "截图已保存: {}（复制到剪贴板失败: {error:#}）",
                path.display()
            );
            capture::beep(true);
        }
        (Err(error), Ok(())) => {
            eprintln!("截图已复制到剪贴板，但保存失败: {error:#}");
            capture::beep(false);
            capture::show_error(&format!("{}\n{error:#}", t(Key::ErrSavedCopyFailed)));
        }
        (Err(error), Err(copy_error)) => {
            eprintln!("保存失败: {error:#}；复制到剪贴板失败: {copy_error:#}");
            capture::beep(false);
            capture::show_error(&format!(
                "{}\n{error:#}\n\n{copy_error:#}",
                t(Key::ErrSaveBothFailed)
            ));
        }
    }
}

fn register_hotkey(proxy: EventLoopProxy<UserEvent>) -> Option<(GlobalHotKeyManager, u32)> {
    let manager = match GlobalHotKeyManager::new() {
        Ok(manager) => manager,
        Err(error) => {
            eprintln!("初始化全局快捷键失败: {error}");
            capture::show_warning(&format!(
                "{}: {error}\n\n{}",
                t(Key::ErrHotkeyInit),
                t(Key::HotkeyFallback)
            ));
            return None;
        }
    };
    let hotkey = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyA);
    if let Err(error) = manager.register(hotkey) {
        eprintln!("注册快捷键 Ctrl+Alt+A 失败（可能被其他程序占用）: {error}");
        capture::show_warning(&format!(
            "{}: {error}\n\n{}",
            t(Key::ErrHotkeyRegister),
            t(Key::HotkeyFallback)
        ));
        return None;
    }

    GlobalHotKeyEvent::set_event_handler(Some(move |event| {
        let _ = proxy.send_event(UserEvent::Hotkey(event));
    }));

    Some((manager, hotkey.id()))
}

fn main() {
    i18n::init();
    capture::init();
    if let Err(error) = run() {
        eprintln!("工具箱启动失败: {error:#}");
        capture::show_error(&format!("{}\n{error:#}", t(Key::ErrStartup)));
    }
}

fn run() -> Result<()> {
    // 调试模式：不启动托盘，直接截一张全屏图并保存，便于验证捕获链路
    if std::env::args().any(|arg| arg == "--shot") {
        let cap = capture::capture_virtual_screen()?;
        let image = cap.to_image();
        let path = capture::save_png(&image)?;
        let copied = capture::copy_image(&image);
        println!(
            "saved: {} ({}x{}) clipboard: {}",
            path.display(),
            image.width(),
            image.height(),
            match &copied {
                Ok(()) => "ok".to_string(),
                Err(error) => format!("failed: {error:#}"),
            }
        );
        return Ok(());
    }

    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let proxy = event_loop.create_proxy();

    let launchers = launchers::load();
    let tray = tray::build(proxy.clone(), &launchers)?;
    let (hotkey_manager, hotkey_id) = match register_hotkey(proxy.clone()) {
        Some((manager, id)) => (Some(manager), Some(id)),
        None => (None, None),
    };

    let mut app = App {
        tray,
        launchers,
        _hotkeys: hotkey_manager,
        hotkey_id,
        selection: None,
        whiteboard: None,
        monitor: None,
        sampler: None,
        proxy: proxy.clone(),
        ctrl: false,
        shift: false,
    };

    event_loop.run_app(&mut app)?;
    Ok(())
}
