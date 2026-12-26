fn asteroid_client_chat(message: &horizon_client::text::Text) -> std::ops::ControlFlow<bool> {
    // False: the line is not shown.
    if crate::game::asteroid_extra::drop_repeat(&message.plain()) {
        std::ops::ControlFlow::Break(false)
    } else {
        std::ops::ControlFlow::Continue(())
    }
}
