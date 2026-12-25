# Toolbox

[简体中文](README.zh-CN.md)

A lightweight Windows tray utility: screenshots, OCR, whiteboard, hardware monitor and program launchers. Built in Rust with no GUI framework dependencies — windows are drawn with softbuffer/GDI.

## Features

- **Region capture** — global hotkey `Ctrl+Alt+A` or a left-click on the tray icon, with an on-screen editor (annotation, shapes, font size, undo)
- **Full-screen capture** — save to `Pictures/Toolbox` and copy to clipboard
- **OCR** — recognize text from the selection (prefers Simplified Chinese, falls back to the user language), save as `.txt` and copy to clipboard
- **Whiteboard** — pen/shape drawing window, save PNG and copy to clipboard
- **Hardware monitor** — small translucent overlay: disk/CPU/GPU temperature, CPU/GPU/memory usage, refreshed every second
- **Launchers** — quick program shortcuts in the tray menu, persisted to a config file
- **Run at startup** — registry toggle from the tray menu
- **Bilingual UI (Chinese / English)** — Chinese by default; see below

## Language

- Default language is **Chinese**.
- Override with the environment variable `TOOLBOX_LANG=zh|en`, or persist a choice in `%APPDATA%` (or XDG config) under `Toolbox/settings.txt`.
- The tray menu has a **Language / 语言** submenu; switching there is persisted.
- Console logs are not translated.

## Build

```sh
cargo build --release
```

Requires Windows (Win32/WinRT APIs). Run `cargo test` for the unit tests; some tests are `#[ignore]`d because they need the local OCR language pack or real hardware sensors.

## Debug mode

Running `toolbox --shot` captures one full-screen image and prints the save result without starting the tray.

## License

MIT License. See [LICENSE](LICENSE).
