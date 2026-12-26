fn asteroid_key_press(key: winit::keyboard::KeyCode) -> std::ops::ControlFlow<Result<bool>> {
    // With the ClickGUI open no key opens the inventory, the emote wheel or another screen behind it.
    if crate::game::asteroid_core::panel_takes(key) {
        std::ops::ControlFlow::Break(Ok(false))
    } else {
        std::ops::ControlFlow::Continue(())
    }
}
