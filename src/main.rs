// No console window behind the program on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::path::PathBuf;

use eframe::egui;
use mao_sshclient::app::App;
use mao_sshclient::vault::Vault;

#[cfg(feature = "devtools")]
mod demo;

const USAGE: &str = "Uso: mao-sshclient [--vault <arquivo do cofre>] [--screenshot <imagem.png>]";

#[derive(Default)]
struct Options {
    screenshot: Option<PathBuf>,
    vault: Option<PathBuf>,
    demo: Option<String>,
}

fn options() -> Result<Options, String> {
    let mut o = Options::default();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("Falta um valor depois de {arg:?}.\n{USAGE}"));
        match arg.to_str() {
            Some("--screenshot") => o.screenshot = Some(value()?.into()),
            Some("--vault") => o.vault = Some(value()?.into()),
            Some("--demo") if cfg!(feature = "devtools") => o.demo = value()?.into_string().ok(),
            _ => return Err(format!("Opção desconhecida: {arg:?}.\n{USAGE}")),
        }
    }
    Ok(o)
}

fn main() {
    let options = options().unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("MAO-SSHClient")
        .with_app_id("mao-sshclient")
        .with_inner_size([1123.0, 768.0]) // the original's window
        .with_min_inner_size([640.0, 420.0]);
    #[cfg(target_os = "macos")]
    {
        // An empty picture keeps the application's own icon in the Dock.
        viewport = viewport.with_icon(egui::IconData::default());
    }
    let mut native = eframe::NativeOptions {
        // Ctrl+C must reach the terminal; the program does copy and paste itself.
        clipboard_shortcuts: false,
        ..Default::default()
    };
    if options.screenshot.is_some() {
        // Stay out of the person's way: no focus, behind the other windows.
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
        #[cfg(target_os = "macos")]
        {
            native.event_loop_builder = Some(Box::new(|builder| {
                use winit::platform::macos::EventLoopBuilderExtMacOS;
                builder.with_activate_ignoring_other_apps(false);
            }));
        }
    }
    native.viewport = viewport;

    let vault = options.vault.unwrap_or_else(Vault::default_path);
    let result = eframe::run_native(
        "mao-sshclient",
        native,
        Box::new(move |cc| {
            #[allow(unused_mut)]
            let mut app = App::new(&cc.egui_ctx, vault, options.screenshot);
            #[cfg(feature = "devtools")]
            if let Some(name) = &options.demo {
                demo::prepare(&mut app, &cc.egui_ctx, name);
            }
            let _ = &options.demo;
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = result {
        eprintln!("Não foi possível abrir a janela: {e}");
        std::process::exit(1);
    }
}
