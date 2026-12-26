fn asteroid_mod_keys(action: horizon_client::keymapping::KeyAction) -> std::ops::ControlFlow<()> {
    // The emote wheel and other mods' keys don't open behind the ClickGUI. A release goes through.
    if !matches!(action, horizon_client::keymapping::KeyAction::Release) && crate::game::asteroid_core::gui_open() {
        std::ops::ControlFlow::Break(())
    } else {
        std::ops::ControlFlow::Continue(())
    }
}
