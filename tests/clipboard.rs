//! What the program copies must reach the other programs. eframe only does that with its `clipboard`
//! feature; without it, copied text silently stays in a memory of its own.

/// Replaces what is in this computer's clipboard, so it only runs when asked for:
///     cargo test --test clipboard -- --ignored
/// On Linux it looks at X11; under Wayland a program may only copy after a real click in its window.
#[test]
#[ignore]
fn copied_text_reaches_the_system() {
    let mut system = arboard::Clipboard::new().expect("a computer with a screen");
    // SAFETY: without a display handle there is nothing that has to stay alive.
    #[allow(unsafe_code)]
    let mut window = unsafe { egui_winit::clipboard::Clipboard::new(None) };
    window.set_text("copiado do terminal".into());
    assert_eq!(system.get_text().unwrap_or_default(), "copiado do terminal");
}
