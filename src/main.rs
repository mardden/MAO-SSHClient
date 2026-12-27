// No console window behind the program on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::path::PathBuf;

use eframe::egui;
use mao_sshclient::app::App;
use mao_sshclient::i18n::{self, Lang};
use mao_sshclient::vault::Vault;
use mao_sshclient::{tr, trf};

#[cfg(feature = "devtools")]
mod demo;
#[cfg(feature = "devtools")]
mod video;

fn usage() -> &'static str {
    tr!(
        "Uso: mao-sshclient [--vault <arquivo do cofre>] [--screenshot <imagem.png>] [--lang pt-BR|en-US]",
        "Usage: mao-sshclient [--vault <vault file>] [--screenshot <picture.png>] [--lang pt-BR|en-US]"
    )
}

#[derive(Default)]
struct Options {
    screenshot: Option<PathBuf>,
    vault: Option<PathBuf>,
    demo: Option<String>,
    lang: Option<Lang>,
}

fn options() -> Result<Options, String> {
    let mut o = Options::default();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    // The language first, so every message below is already in it.
    let asked = args.iter().position(|a| a == "--lang").and_then(|i| args.get(i + 1));
    o.lang = asked.and_then(|l| l.to_str()).and_then(Lang::from_code);
    i18n::start(o.lang);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next().ok_or_else(|| trf!("Falta um valor depois de {arg:?}.\n{}", "Missing a value after {arg:?}.\n{}", usage()))
        };
        match arg.to_str() {
            Some("--screenshot") => o.screenshot = Some(value()?.into()),
            Some("--vault") => o.vault = Some(value()?.into()),
            Some("--demo") if cfg!(feature = "devtools") => o.demo = value()?.into_string().ok(),
            Some("--lang") => {
                let text = value()?;
                if o.lang.is_none() {
                    return Err(trf!(
                        "Idioma desconhecido: {text:?}. Use pt-BR ou en-US.",
                        "Unknown language: {text:?}. Use pt-BR or en-US."
                    ));
                }
            }
            _ => return Err(trf!("Opção desconhecida: {arg:?}.\n{}", "Unknown option: {arg:?}.\n{}", usage())),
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
        // The version comes from Cargo.toml, so every release shows its own, the same on every system.
        .with_title(concat!("MAO-SSHClient v.", env!("CARGO_PKG_VERSION")))
        .with_app_id("mao-sshclient")
        .with_inner_size([1123.0, 768.0]) // the original's window
        .with_min_inner_size([640.0, 420.0]);
    #[cfg(target_os = "macos")]
    {
        // An empty picture keeps the application's own icon in the Dock.
        viewport = viewport.with_icon(egui::IconData::default());
    }
    #[cfg(not(target_os = "macos"))]
    {
        let icon = include_bytes!("../packaging/windows/mao-sshclient.png");
        viewport = viewport.with_icon(eframe::icon_data::from_png_bytes(icon).expect("the icon is a picture"));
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
                if name == "video" {
                    video::prepare(&mut app, &cc.egui_ctx);
                } else {
                    demo::prepare(&mut app, &cc.egui_ctx, name);
                }
            }
            let _ = &options.demo;
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = result {
        eprintln!("{}", trf!("Não foi possível abrir a janela: {e}", "Could not open the window: {e}"));
        std::process::exit(1);
    }
}
