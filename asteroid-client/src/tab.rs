// Inside the game's remote module, for its private fields: NameChanger's name on
// the player's own tab list entry, on the death screen and in the chat's lines.
use horizon_client::text::{ClickEvent, Span, Text};

pub fn rename(game: &mut crate::game::Game<'_>) {
    asteroid_client::names::set_renamer(|any, real, shown| {
        if let Some(text) = any.downcast_mut::<Text>()
            && let Some(renamed) = renamed(text, real, shown)
        {
            *text = renamed;
        }
    });
    let Some(r) = game.remote.as_mut() else {
        return;
    };
    let real = r.profile_name.clone();
    if real.is_empty() {
        return;
    }
    for player in r.tab_players.values_mut() {
        if let Some(name) = crate::game::asteroid_core::tab_name(&player.name, &real) {
            player.name = name;
        }
    }
    if let Some(shown) = asteroid_client::names::shown()
        && let Some(message) = r.death_message.as_mut()
        && let Some(text) = renamed(message, &real, &shown)
    {
        *message = text;
    }
}

/// `text` with the name changed where it is shown, and in what hovering, clicking or
/// shift-clicking it gives. None when the name is nowhere in it.
fn renamed(text: &Text, real: &str, shown: &str) -> Option<Text> {
    let swap = |s: &str| asteroid_client::names::replace(s, real, shown);
    let mut changed = false;
    let spans: Vec<Span> = text
        .spans
        .iter()
        .map(|span| {
            let mut span = match swap(&span.text) {
                Some(t) => {
                    changed = true;
                    span.with_text(t)
                }
                None => span.clone(),
            };
            let style = &mut span.style;
            if let Some(hover) = style.hover.as_mut()
                && let Some(t) = renamed(hover, real, shown)
            {
                changed = true;
                *hover = std::sync::Arc::new(t);
            }
            if let Some(entity) = style.hover_entity.as_mut()
                && let Some(t) = swap(&entity.to_string())
                && let Ok(value) = serde_json::from_str::<serde_json::Value>(&t)
            {
                changed = true;
                *entity = std::sync::Arc::new(value);
            }
            if let Some(insertion) = style.insertion.as_mut()
                && let Some(t) = swap(insertion)
            {
                changed = true;
                *insertion = t;
            }
            if let Some(
                ClickEvent::SuggestCommand(c) | ClickEvent::RunCommand(c) | ClickEvent::CopyToClipboard(c),
            ) = style.click.as_mut()
                && let Some(t) = swap(c)
            {
                changed = true;
                *c = t;
            }
            span
        })
        .collect();
    changed.then(|| Text::from_spans(spans))
}

/// This player's ping as the server last gave it.
pub fn own_ping(game: &crate::game::Game<'_>) -> Option<i32> {
    let r = game.remote.as_ref()?;
    r.tab_players.get(&r.profile).map(|p| p.latency)
}

/// Whether the client is in a level: not while the server moves it back to configuration.
pub fn in_level(game: &crate::game::Game<'_>) -> bool {
    game.remote.as_ref().is_some_and(|r| r.reconfiguring.is_none())
}

/// This player's entity id and UUID, while connected.
pub fn own(game: &crate::game::Game<'_>) -> (Option<i32>, u128) {
    game.remote.as_ref().map_or((None, 0), |r| (Some(r.entity_id), r.profile))
}
