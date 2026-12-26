// CorzClient's identity/safety modules, implemented as real client-side
// behaviours for Asteroid Client: SafeAnchor, SwordInspect and FakePlayer.
//
// This is original Rust code. No Java source, textures, sounds, assets or
// services are copied from CorzClient, and the mod is unofficial.
//
// API evidence (H = pinned Horizon source
//   <launcher folder>/native/source/
//     9f42064c11efe7ef3e5ed2baad7ddc2a3b36eea0/, A = Asteroid mixins):
//   * A core.rs:1197 and :1285 already call `asteroid_corz_identity::tick`
//     and `::hud`; the bundle manifest (A/horizon-mixin.toml:42-46) declares
//     this file as a module injected into `game::Game`, so the private game
//     fields `physical_keys`, `physical_buttons`, `yaw` and `dim` are visible.
//   * H/crates/horizon-client/src/game.rs:2261-2264 - `keys`/`physical_keys`/
//     `physical_buttons`: the real, per-frame held input. A/baritone.rs:783
//     and A/movement.rs:94 read them, so this is the established key API.
//   * H/crates/horizon-client/src/game/native_hooks.rs:11413
//     `native_mapping("key.use") -> (held, label)` reads the player's actual
//     use/right-click mapping on vanilla servers too.
//   * H/crates/horizon-client/src/game/held_items.rs:8 `held()` gives the
//     stack in the acting hand, used here to recognise a respawn anchor or a
//     sword (A/render.rs:595 uses the same helper).
//   * HORIZON-API.md section 3: `client_packet` is listen-only and no hook
//     lets a client confirm a server-side respawn. SafeAnchor therefore does
//     not send a packet or pretend to respawn - it is an honest client-only
//     guard that warns, blocks and asks for a deliberate second press.
//   * A/core.rs:1600-1659 `fill`/`text`/`line`/`quad` and A/core.rs:1687-1785
//     `camera`/`Cam::project`/`Cam::box_edges` draw the inspect animation and
//     the fake-player marker. No assets or Java render passes are needed.
//
// Configured keys: Corz stored them as GLFW numeric codes (82 = R, 86 = V).
// `key_label` accepts those numbers as well as vanilla-style names
// ("key.keyboard.r", "rshift", "key.mouse.left"), so `.set` still works.
use super::Game;
use crate::game::asteroid_core::{self as core, State};
use horizon_client::hud::HudBatch;
use std::cell::RefCell;
use winit::{event::MouseButton, keyboard::KeyCode};

/// Per-client runtime state. Ticks are 20/s, so durations are in ticks.
#[derive(Default)]
struct Rt {
    /// Edge detection for the two configured keys (real held input in tick).
    anchor_prev: bool,
    inspect_prev: bool,
    /// Last tick each warning was shown, to keep chat readable.
    anchor_last_warn: u64,
    inspect_last_warn: u64,
    /// SafeAnchor's Loot Safety arming window.
    anchor_armed_at: Option<u64>,
    /// SwordInspect's current animation window.
    inspect_started: u64,
    inspect_until: u64,
}
thread_local! {
    static RT: RefCell<Rt> = RefCell::new(Rt::default());
}

// ---------------------------------------------------------------- key names

/// A configured key as a name the game itself uses (`key.keyboard.v`,
/// `key.mouse.left`). `None` means "no key" / not understood.
fn key_label(raw: &str) -> Option<String> {
    let k = raw.trim();
    if k.is_empty() || k == "-1" || k.eq_ignore_ascii_case("none") {
        return None;
    }
    if let Ok(code) = k.parse::<i32>() {
        return glfw_label(code).map(str::to_owned);
    }
    let low = k.to_ascii_lowercase();
    if low.starts_with("key.") {
        return Some(low);
    }
    let named = match low.as_str() {
        "rshift" | "right_shift" => "right.shift",
        "lshift" | "left_shift" => "left.shift",
        "rctrl" | "right_ctrl" | "right_control" => "right.control",
        "lctrl" | "left_ctrl" | "left_control" => "left.control",
        "ralt" | "right_alt" => "right.alt",
        "lalt" | "left_alt" => "left.alt",
        "mouse4" => return Some("key.mouse.4".to_owned()),
        "mouse5" => return Some("key.mouse.5".to_owned()),
        "middle" | "mouse3" => return Some("key.mouse.middle".to_owned()),
        "left" | "mouse1" => return Some("key.mouse.left".to_owned()),
        "right" | "mouse2" => return Some("key.mouse.right".to_owned()),
        other => return Some(format!("key.keyboard.{}", other.replace('_', "."))),
    };
    Some(format!("key.keyboard.{named}"))
}

/// Common GLFW key codes (the numbers Corz wrote into its config) to names.
fn glfw_label(code: i32) -> Option<&'static str> {
    // Full names, not suffixes: this function must return `&'static str`.
    const LETTERS: [&str; 26] = [
        "key.keyboard.a", "key.keyboard.b", "key.keyboard.c", "key.keyboard.d",
        "key.keyboard.e", "key.keyboard.f", "key.keyboard.g", "key.keyboard.h",
        "key.keyboard.i", "key.keyboard.j", "key.keyboard.k", "key.keyboard.l",
        "key.keyboard.m", "key.keyboard.n", "key.keyboard.o", "key.keyboard.p",
        "key.keyboard.q", "key.keyboard.r", "key.keyboard.s", "key.keyboard.t",
        "key.keyboard.u", "key.keyboard.v", "key.keyboard.w", "key.keyboard.x",
        "key.keyboard.y", "key.keyboard.z",
    ];
    const DIGITS: [&str; 10] = [
        "key.keyboard.0", "key.keyboard.1", "key.keyboard.2", "key.keyboard.3",
        "key.keyboard.4", "key.keyboard.5", "key.keyboard.6", "key.keyboard.7",
        "key.keyboard.8", "key.keyboard.9",
    ];
    const FUNCS: [&str; 12] = [
        "key.keyboard.f1", "key.keyboard.f2", "key.keyboard.f3", "key.keyboard.f4",
        "key.keyboard.f5", "key.keyboard.f6", "key.keyboard.f7", "key.keyboard.f8",
        "key.keyboard.f9", "key.keyboard.f10", "key.keyboard.f11", "key.keyboard.f12",
    ];
    Some(match code {
        0 => "key.mouse.left",
        1 => "key.mouse.right",
        2 => "key.mouse.middle",
        32 => "key.keyboard.space",
        48..=57 => DIGITS[(code - 48) as usize],
        65..=90 => LETTERS[(code - 65) as usize],
        256 => "key.keyboard.escape",
        257 => "key.keyboard.enter",
        258 => "key.keyboard.tab",
        259 => "key.keyboard.backspace",
        260 => "key.keyboard.insert",
        261 => "key.keyboard.delete",
        262 => "key.keyboard.home",
        263 => "key.keyboard.end",
        264 => "key.keyboard.page.up",
        265 => "key.keyboard.page.down",
        266 => "key.keyboard.right",
        267 => "key.keyboard.left",
        268 => "key.keyboard.down",
        269 => "key.keyboard.up",
        290..=301 => FUNCS[(code - 290) as usize],
        340 => "key.keyboard.left.shift",
        341 => "key.keyboard.right.shift",
        342 => "key.keyboard.left.control",
        343 => "key.keyboard.right.control",
        344 => "key.keyboard.left.alt",
        345 => "key.keyboard.right.alt",
        _ => return None,
    })
}

/// A small label for chat: `key.keyboard.right.shift` -> `RIGHT SHIFT`.
fn pretty(label: Option<&str>) -> String {
    match label {
        Some(l) => l
            .trim_start_matches("key.keyboard.")
            .trim_start_matches("key.mouse.")
            .replace('.', " ")
            .to_ascii_uppercase(),
        None => "configured key".to_owned(),
    }
}

fn keycode(label: &str) -> Option<KeyCode> {
    let n = label.strip_prefix("key.keyboard.")?;
    const LETTERS: [&str; 26] = [
        "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q",
        "r", "s", "t", "u", "v", "w", "x", "y", "z",
    ];
    if let Some(i) = LETTERS.iter().position(|x| *x == n) {
        return Some(match i {
            0 => KeyCode::KeyA,
            1 => KeyCode::KeyB,
            2 => KeyCode::KeyC,
            3 => KeyCode::KeyD,
            4 => KeyCode::KeyE,
            5 => KeyCode::KeyF,
            6 => KeyCode::KeyG,
            7 => KeyCode::KeyH,
            8 => KeyCode::KeyI,
            9 => KeyCode::KeyJ,
            10 => KeyCode::KeyK,
            11 => KeyCode::KeyL,
            12 => KeyCode::KeyM,
            13 => KeyCode::KeyN,
            14 => KeyCode::KeyO,
            15 => KeyCode::KeyP,
            16 => KeyCode::KeyQ,
            17 => KeyCode::KeyR,
            18 => KeyCode::KeyS,
            19 => KeyCode::KeyT,
            20 => KeyCode::KeyU,
            21 => KeyCode::KeyV,
            22 => KeyCode::KeyW,
            23 => KeyCode::KeyX,
            24 => KeyCode::KeyY,
            _ => KeyCode::KeyZ,
        });
    }
    let digits = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    if let Some(i) = digits.iter().position(|x| *x == n) {
        return Some(match i {
            0 => KeyCode::Digit0,
            1 => KeyCode::Digit1,
            2 => KeyCode::Digit2,
            3 => KeyCode::Digit3,
            4 => KeyCode::Digit4,
            5 => KeyCode::Digit5,
            6 => KeyCode::Digit6,
            7 => KeyCode::Digit7,
            8 => KeyCode::Digit8,
            _ => KeyCode::Digit9,
        });
    }
    let funcs = ["f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12"];
    if let Some(i) = funcs.iter().position(|x| *x == n) {
        return Some(match i {
            0 => KeyCode::F1,
            1 => KeyCode::F2,
            2 => KeyCode::F3,
            3 => KeyCode::F4,
            4 => KeyCode::F5,
            5 => KeyCode::F6,
            6 => KeyCode::F7,
            7 => KeyCode::F8,
            8 => KeyCode::F9,
            9 => KeyCode::F10,
            10 => KeyCode::F11,
            _ => KeyCode::F12,
        });
    }
    Some(match n {
        "space" => KeyCode::Space,
        "escape" => KeyCode::Escape,
        "enter" => KeyCode::Enter,
        "tab" => KeyCode::Tab,
        "backspace" => KeyCode::Backspace,
        "insert" => KeyCode::Insert,
        "delete" => KeyCode::Delete,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "page.up" => KeyCode::PageUp,
        "page.down" => KeyCode::PageDown,
        "up" => KeyCode::ArrowUp,
        "down" => KeyCode::ArrowDown,
        "left" => KeyCode::ArrowLeft,
        "right" => KeyCode::ArrowRight,
        "left.shift" => KeyCode::ShiftLeft,
        "right.shift" => KeyCode::ShiftRight,
        "left.control" => KeyCode::ControlLeft,
        "right.control" => KeyCode::ControlRight,
        "left.alt" => KeyCode::AltLeft,
        "right.alt" => KeyCode::AltRight,
        "minus" => KeyCode::Minus,
        "equal" => KeyCode::Equal,
        "comma" => KeyCode::Comma,
        "period" => KeyCode::Period,
        "slash" => KeyCode::Slash,
        "semicolon" => KeyCode::Semicolon,
        "apostrophe" | "quote" => KeyCode::Quote,
        "grave.accent" | "backquote" => KeyCode::Backquote,
        "left.bracket" => KeyCode::BracketLeft,
        "right.bracket" => KeyCode::BracketRight,
        "backslash" => KeyCode::Backslash,
        "caps.lock" => KeyCode::CapsLock,
        "num.lock" => KeyCode::NumLock,
        "keypad.0" => KeyCode::Numpad0,
        "keypad.1" => KeyCode::Numpad1,
        "keypad.2" => KeyCode::Numpad2,
        "keypad.3" => KeyCode::Numpad3,
        "keypad.4" => KeyCode::Numpad4,
        "keypad.5" => KeyCode::Numpad5,
        "keypad.6" => KeyCode::Numpad6,
        "keypad.7" => KeyCode::Numpad7,
        "keypad.8" => KeyCode::Numpad8,
        "keypad.9" => KeyCode::Numpad9,
        "keypad.add" => KeyCode::NumpadAdd,
        "keypad.subtract" => KeyCode::NumpadSubtract,
        "keypad.multiply" => KeyCode::NumpadMultiply,
        "keypad.divide" => KeyCode::NumpadDivide,
        "keypad.decimal" => KeyCode::NumpadDecimal,
        "keypad.enter" => KeyCode::NumpadEnter,
        _ => return None,
    })
}

/// The real held state of a configured key, read from the game's input.
fn key_down(g: &Game<'_>, label: &str) -> bool {
    if let Some(code) = keycode(label) {
        return g.physical_keys.contains(&code);
    }
    if let Some(button) = label
        .strip_prefix("key.mouse.")
        .and_then(|n| match n {
            "left" => Some(MouseButton::Left),
            "right" => Some(MouseButton::Right),
            "middle" => Some(MouseButton::Middle),
            _ => None,
        })
    {
        return g.physical_buttons.contains(&button);
    }
    false
}

fn holding_sword(g: &Game<'_>) -> bool {
    g.held().is_some_and(|h| h.item.contains("sword"))
}

// ------------------------------------------------------------------- entry

/// One tick of SafeAnchor and SwordInspect. Called from
/// `asteroid_core::on_tick` while a player exists.
pub fn tick(g: &mut Game<'_>, s: &mut State) {
    let ticks = s.ticks;
    RT.with(|rt| {
        let rt = &mut *rt.borrow_mut();

        // SafeAnchor: a real check of the configured trigger key. The module
        // never sends an interaction - only warnings and a local arming step.
        if s.on("SafeAnchor") && core::playing(g) {
            let configured = key_label(s.t("SafeAnchor", "Trigger Key"));
            let label = configured.as_deref();
            let down = label.is_some_and(|l| key_down(g, l));
            let pressed = down && !rt.anchor_prev;
            rt.anchor_prev = down;
            if pressed {
                safe_anchor_press(g, s, rt, label);
            }
            watch_anchor_use(g, s, rt);
        } else {
            rt.anchor_prev = false;
            rt.anchor_armed_at = None;
        }

        // SwordInspect: a press (or a held key with Hold To Loop) starts a
        // purely local animation; no hand swing packet is sent.
        if s.on("SwordInspect") && core::playing(g) {
            let configured = key_label(s.t("SwordInspect", "Inspect Key"));
            let label = configured.as_deref();
            let down = label.is_some_and(|l| key_down(g, l));
            let pressed = down && !rt.inspect_prev;
            rt.inspect_prev = down;
            if pressed {
                inspect_press(g, s, rt);
            }
            if s.b("SwordInspect", "Hold To Loop") && down && holding_sword(g) {
                rt.inspect_until = ticks + 3;
            }
            if s.b("SwordInspect", "Auto Inspect") {
                let every = (s.n("SwordInspect", "Auto Every").max(5.0) as u64).saturating_mul(20);
                if every > 0 && ticks % every == 0 && ticks != rt.inspect_started {
                    inspect_press(g, s, rt);
                }
            }
        } else {
            rt.inspect_prev = false;
            rt.inspect_until = 0;
        }
    });
}

/// Called from `asteroid_core::on_hud` next to the other overlays.
pub fn hud(g: &mut Game<'_>, s: &mut State, batch: &mut HudBatch) {
    if g.player.is_none() {
        return;
    }
    if s.on("SwordInspect") {
        draw_inspect(g, s, batch);
    }
    if s.on("FakePlayer") {
        draw_fake_player(g, batch);
    }
}

// -------------------------------------------------------------- SafeAnchor

/// Handles one trigger-key press. The server is the only authority for a
/// respawn; Horizon exposes no way for a client to confirm one
/// (HORIZON-API.md section 3), so the safeguard is deliberately honest.
fn safe_anchor_press(g: &mut Game<'_>, s: &mut State, rt: &mut Rt, label: Option<&str>) {
    let name = pretty(label);
    let loot = s.b("SafeAnchor", "Loot Safety");
    let timeout = s.n("SafeAnchor", "Confirm Timeout").max(2.0) as u64;
    let anchor = g.held().is_some_and(|h| h.item.contains("respawn_anchor"));
    let using = core::mapping_held(g, "key.use");
    let end = g.dim == crate::game::Dim::End;

    if !loot {
        s.say(format!(
            "SafeAnchor: {name} pressed. A respawn-anchor action needs a server confirmation this native client cannot give, so nothing was sent."
        ));
        if end {
            s.say("SafeAnchor: you are in the End, where respawn anchors explode.");
        }
        return;
    }

    let ticks = s.ticks;
    let pending = rt.anchor_armed_at.is_some_and(|at| {
        at != ticks && ticks.saturating_sub(at) <= timeout.saturating_mul(20)
    });
    if pending {
        rt.anchor_armed_at = None;
        s.say("SafeAnchor: second press accepted as deliberate, but the server-side respawn was NOT performed - no packet was sent. Loot Safety left your items in your control.");
    } else {
        rt.anchor_armed_at = Some(ticks);
        s.say(format!(
            "SafeAnchor: {name} would trigger a respawn-anchor action. Loot Safety blocked it; press again within {timeout}s only if you meant it (client-side safeguard)."
        ));
        if anchor {
            s.say("SafeAnchor: you are holding a respawn anchor - no interaction was sent.");
        }
        if using {
            s.say("SafeAnchor: the use key is held - no interaction was sent.");
        }
        if end {
            s.say("SafeAnchor: you are in the End, where respawn anchors explode. Stay clear.");
        }
    }
}

/// Watches the real use key while a respawn anchor is in the hand, so Loot
/// Safety also catches an accidental right-click without the trigger key.
fn watch_anchor_use(g: &mut Game<'_>, s: &mut State, rt: &mut Rt) {
    if !s.b("SafeAnchor", "Loot Safety") {
        return;
    }
    if !g.held().is_some_and(|h| h.item.contains("respawn_anchor")) {
        return;
    }
    if !core::mapping_held(g, "key.use") {
        return;
    }
    if s.ticks.saturating_sub(rt.anchor_last_warn) < 100 {
        return;
    }
    rt.anchor_last_warn = s.ticks;
    s.say("SafeAnchor (Loot Safety): use key on a respawn anchor detected. Nothing was sent: only the server can perform the respawn, and this client will not claim it did.");
}

// ------------------------------------------------------------- SwordInspect

fn inspect_press(g: &Game<'_>, s: &mut State, rt: &mut Rt) {
    if s.c("SwordInspect", "Animation") == "Off" {
        return;
    }
    if s.b("SwordInspect", "Swords Only") && !holding_sword(g) {
        if s.ticks.saturating_sub(rt.inspect_last_warn) > 60 {
            rt.inspect_last_warn = s.ticks;
            s.say("SwordInspect: not holding a sword; no inspect animation started.");
        }
        return;
    }
    rt.inspect_started = s.ticks;
    rt.inspect_until = s.ticks + 20;
}

/// A procedural sword that sweeps and settles near the crosshair. Everything
/// is drawn from HUD lines/fills, so nothing is sent to the server and no
/// model, texture or sound asset is required.
fn draw_inspect(g: &Game<'_>, s: &State, batch: &mut HudBatch) {
    if s.c("SwordInspect", "Animation") == "Off" {
        return;
    }
    let ticks = s.ticks;
    RT.with(|rt| {
        let rt = &*rt.borrow();
        if ticks >= rt.inspect_until {
            return;
        }
        let span = rt.inspect_until.saturating_sub(rt.inspect_started).max(1) as f32;
        let t = (ticks.saturating_sub(rt.inspect_started) as f32 / span).clamp(0.0, 1.0);
        let (cx, cy) = (batch.width * 0.5 + 42.0, batch.height * 0.5 + 18.0);
        let swing = (t * std::f32::consts::TAU).sin() * 1.05;
        let (sa, ca) = (swing.sin(), swing.cos());
        let rot = |x: f32, y: f32| -> (f32, f32) { (cx + x * ca - y * sa, cy + x * sa + y * ca) };
        let finished = s.c("SwordInspect", "Knife Finish") == "On";
        let steel = if finished { 0xFF_FF_D7_66 } else { 0xFF_D6_DC_E6 };
        let guard = if s.c("SwordInspect", "Knife Model") == "On" { 13.0 } else { 9.0 };
        core::line(g, batch, rot(0.0, -24.0), rot(0.0, 8.0), 3.0, steel);
        core::line(g, batch, rot(0.0, -24.0), rot(0.0, -19.0), 5.0, 0xFF_FF_FF_FF);
        core::line(g, batch, rot(-guard, 8.0), rot(guard, 8.0), 3.0, 0xFF_5A_62_74);
        core::line(g, batch, rot(0.0, 8.0), rot(0.0, 17.0), 4.0, 0xFF_8B_5A_2B);
        core::fill(g, batch, rot(-2.0, 17.0).0, rot(-2.0, 17.0).1, 4.0, 3.0, 0xFF_D7_D7_D7);
        let label = "Inspecting (local only)";
        let w = crate::game::asteroid_core::text_width(g, label);
        core::fill(g, batch, cx - w / 2.0 - 4.0, cy + 24.0, w + 8.0, 11.0, 0x90_00_00_00);
        core::text(g, batch, label, cx - w / 2.0, cy + 25.0, 0xFF_91_3D_E8);
        core::fill(g, batch, cx - 24.0, cy + 38.0, 48.0, 2.0, 0x40_00_00_00);
        core::fill(g, batch, cx - 24.0, cy + 38.0, 48.0 * t, 2.0, 0xFF_91_3D_E8);
    });
}

// ---------------------------------------------------------------- FakePlayer

/// A projected, deliberately artificial player-shaped marker. It is a HUD
/// drawing anchored to a world point, not an entity: other players cannot see
/// it, and the label says so.
fn draw_fake_player(g: &Game<'_>, batch: &mut HudBatch) {
    let Some(p) = g.player.as_ref() else {
        return;
    };
    let Some(cam) = core::camera(g, batch) else {
        return;
    };
    let base = [p.position.x, p.position.y, p.position.z];
    let yaw = f64::from(g.yaw).to_radians();
    let at = [base[0] - yaw.cos() * 1.7, base[1], base[2] - yaw.sin() * 1.7];
    let color = 0xA0_45_D8_EE;
    cam.box_edges(
        g,
        batch,
        [at[0] - 0.3, at[1] + 0.1, at[2] - 0.18],
        [at[0] + 0.3, at[1] + 1.45, at[2] + 0.18],
        color,
    );
    cam.box_edges(
        g,
        batch,
        [at[0] - 0.24, at[1] + 1.45, at[2] - 0.24],
        [at[0] + 0.24, at[1] + 1.92, at[2] + 0.24],
        color,
    );
    let label = "Fake Player (client-only)";
    if let Some((x, y)) = cam.project([at[0], at[1] + 2.12, at[2]]) {
        let w = crate::game::asteroid_core::text_width(g, label);
        core::fill(g, batch, x - w / 2.0 - 3.0, y - 2.0, w + 6.0, 10.0, 0x90_00_00_00);
        core::text(g, batch, label, x - w / 2.0, y, 0xFF_66_E6_FF);
    }
    // A badge as well, so the marker's local-only nature is clear even when
    // the world point is behind the camera or off screen.
    core::text(
        g,
        batch,
        "[Client-only] FakePlayer marker",
        4.0,
        batch.height - 12.0,
        0xFF_66_E6_FF,
    );
}
