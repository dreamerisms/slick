// Slick for Windows: the same scene pages as the Android app, in a native window,
// with Windows audio (loopback of any output, or any input) and Windows media sessions behind the bridge.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod media;

use std::sync::Arc;
use tauri::{Manager, State, WebviewUrl, WebviewWindowBuilder};

struct App {
    audio: Arc<audio::Engine>,
    media: Arc<media::Media>,
}

#[tauri::command]
fn audio_read(app: State<App>) -> String {
    app.audio.read()
}

#[tauri::command]
fn audio_start(app: State<App>, target: String) -> Result<String, String> {
    app.audio.start(&target)
}

#[tauri::command]
fn audio_stop(app: State<App>) {
    app.audio.stop()
}

#[tauri::command]
fn audio_devices(app: State<App>) -> String {
    audio::devices(&app.audio).to_string()
}

#[tauri::command]
fn media_json(app: State<App>) -> String {
    app.media.json.lock().unwrap().clone()
}

#[tauri::command]
fn media_cmd(app: State<App>, cmd: String) {
    app.media.command(&cmd)
}

#[tauri::command]
fn toggle_fullscreen(window: tauri::WebviewWindow, on: Option<bool>) {
    let next = on.unwrap_or_else(|| !window.is_fullscreen().unwrap_or(false));
    let _ = window.set_fullscreen(next);
}

fn main() {
    let audio = audio::Engine::new();
    let media = media::Media::new();
    media::spawn(Arc::clone(&media));
    tauri::Builder::default()
        .manage(App { audio, media })
        .invoke_handler(tauri::generate_handler![audio_read, audio_start, audio_stop, audio_devices, media_json, media_cmd, toggle_fullscreen])
        .setup(|app| {
            let win = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Slick")
                .inner_size(1280.0, 720.0)
                .min_inner_size(480.0, 300.0)
                .background_color(tauri::window::Color(0, 0, 0, 255))
                .initialization_script(include_str!("bridge.js"))
                .build()?;
            let _ = win.maximize();
            let _ = app.get_webview_window("main");
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Slick");
}
