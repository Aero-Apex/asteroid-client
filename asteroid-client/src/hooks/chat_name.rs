fn asteroid_chat_name(message: &mut Message) {
    asteroid_client::names::rename(&mut message.content);
}
