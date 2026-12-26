// CorzClient combat utilities ported to Asteroid Client: AutoPot,
// AutoAggroPearl and PerfectWindCharge. These are original Rust behaviours
// built from the portable helper API; no Java source, assets or services are
// copied. This mod is unofficial and is not endorsed by Horizon or CorzClient.
use super::Game;
use crate::game::asteroid_core::{self as core, State};
use std::cell::RefCell;

const SPLASH_POTION: &str = "minecraft:splash_potion";
const LINGERING_POTION: &str = "minecraft:lingering_potion";
const ENDER_PEARL: &str = "minecraft:ender_pearl";
const WIND_CHARGE: &str = "minecraft:wind_charge";

// One throw per cooldown window; the game itself has no per-item timer we can
// read, so we keep our own. Ticks are 20/s.
const POT_COOLDOWN: u64 = 20;
const PEARL_COOLDOWN: u64 = 30;
const WIND_COOLDOWN: u64 = 5;

#[derive(Default)]
struct Rt {
    pot_wait: u64,
    pearl_wait: u64,
    wind_wait: u64,
}
thread_local! {
    static RT: RefCell<Rt> = RefCell::new(Rt::default());
}

/// Resets the pending throw timers when one of these modules is switched off.
pub fn toggled(_: &mut Game<'_>, _: &mut State, name: &str, on: bool) {
    if on {
        return;
    }
    match name {
        "AutoPot" => RT.with(|rt| rt.borrow_mut().pot_wait = 0),
        "AutoAggroPearl" => RT.with(|rt| rt.borrow_mut().pearl_wait = 0),
        "PerfectWindCharge" => RT.with(|rt| rt.borrow_mut().wind_wait = 0),
        _ => return,
    }
}

pub fn tick(g: &mut Game<'_>, s: &mut State) {
    if !core::playing(g) {
        return;
    }
    RT.with(|rt| {
        let rt = &mut *rt.borrow_mut();
        rt.pot_wait = rt.pot_wait.saturating_sub(1);
        rt.pearl_wait = rt.pearl_wait.saturating_sub(1);
        rt.wind_wait = rt.wind_wait.saturating_sub(1);

        if s.on("AutoPot") {
            auto_pot(g, s, rt);
        }
        if s.on("AutoAggroPearl") {
            auto_aggro_pearl(g, s, rt);
        }
        if s.on("PerfectWindCharge") {
            perfect_wind_charge(g, s, rt);
        }
    });
}

fn throwable_potion(item: &str) -> bool {
    item == SPLASH_POTION || item == LINGERING_POTION
}

/// A harming/poison/weakness potion is thrown at an enemy; anything else is a
/// healing or utility potion for ourselves.
fn harmful_potion(stack: &horizon_client::items::ItemStack) -> bool {
    let Some(effect) = stack.data().and_then(|d| d.potion.as_ref()) else {
        return false;
    };
    let effect = &**effect;
    ["harming", "poison", "weakness", "slowness", "wither", "instant_damage"]
        .iter()
        .any(|h| effect.contains(*h))
}

/// Picks the launch angle whose simulated flight passes closest to `at`.
/// Potions (gravity 0.05, drag 0.99) and pearls (gravity 0.03) need an arc;
/// wind charges fly straight (gravity 0, no drag) and naturally get a direct aim. `lift` is what
/// the game adds to the throw's pitch (`shootFromRotation`): -20 degrees for a potion.
fn ballistic(
    g: &Game<'_>,
    eye: [f64; 3],
    at: [f64; 3],
    speed: f64,
    gravity: f64,
    drag: f64,
    lift: f32,
) -> (f32, f32) {
    let (yaw, _) = core::angles(eye, at);
    let mut best = (g.pitch, f64::INFINITY);
    for deg in (-80..=80).step_by(2) {
        let pitch = deg as f32;
        let level = crate::game::view_vector(yaw, pitch);
        let dir = [level[0], -f64::from((pitch + lift).to_radians().sin()), level[2]];
        let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt().max(1e-6);
        let dir = dir.map(|v| v / len);
        let mut pos = [eye[0], eye[1] - 0.1, eye[2]];
        let mut vel = [dir[0] * speed, dir[1] * speed, dir[2] * speed];
        let mut closest = f64::INFINITY;
        for _ in 0..60 {
            for a in 0..3 {
                vel[a] *= drag;
                pos[a] += vel[a];
            }
            vel[1] -= gravity;
            closest = closest.min(core::dist(pos, at));
            if core::solid(g, pos.map(|v| v.floor() as i32)) {
                break;
            }
        }
        if closest < best.1 {
            best = (pitch, closest);
        }
    }
    (yaw, best.0)
}

/// A hotbar slot with the item, pulling one out of the inventory when the
/// player's own inventory menu is open (the only safe moment to move slots).
fn item_slot(g: &mut Game<'_>, want: impl Fn(&str) -> bool) -> Option<usize> {
    if let Some(slot) = core::hotbar_find(g, |item| want(item)) {
        return Some(slot);
    }
    if core::inventory_menu(g) {
        if let Some(from) = core::inventory_find(g, |item| want(item)) {
            core::swap_slot(g, from, g.selected);
            return Some(g.selected);
        }
    }
    None
}

/// A potion that gives health back.
fn healing_potion(stack: &horizon_client::items::ItemStack) -> bool {
    stack.data().and_then(|d| d.potion.as_ref()).is_some_and(|p| p.contains("healing") || p.contains("regeneration"))
}

/// The hotbar slot of a throwable potion `want` takes; one in the inventory is moved to the hand.
fn potion_slot(g: &mut Game<'_>, want: fn(&horizon_client::items::ItemStack) -> bool) -> Option<usize> {
    let at = g
        .inventory
        .iter()
        .take(36)
        .position(|i| i.as_ref().is_some_and(|i| throwable_potion(&i.item) && want(i)))?;
    if at < 9 {
        return Some(at);
    }
    if !core::inventory_menu(g) {
        return None;
    }
    core::swap_slot(g, at, g.selected);
    Some(g.selected)
}

fn auto_pot(g: &mut Game<'_>, s: &mut State, rt: &mut Rt) {
    if rt.pot_wait > 0 || g.using.is_some() {
        return;
    }
    let holding = s.c("AutoPot", "Mode") == "While Holding";
    let health = g.player.as_ref().map(|p| p.health.health()).unwrap_or(0.0);
    if health <= 0.0 {
        return;
    }
    if !holding && f64::from(health) > s.n("AutoPot", "Health") {
        return;
    }

    let (original_yaw, original_pitch, original_slot) = (g.yaw, g.pitch, g.selected);
    let slot = if holding {
        // "While Holding" only fires the potion already in the main hand.
        if g.held().is_some_and(|h| throwable_potion(&h.item)) { Some(g.selected) } else { None }
    } else {
        // At low health: what heals, else what hurts the one who hits you. Never a swiftness potion.
        potion_slot(g, healing_potion).or_else(|| potion_slot(g, harmful_potion))
    };
    let Some(slot) = slot else {
        return;
    };
    let harmful = g
        .inventory
        .get(slot)
        .and_then(|stack| stack.as_ref())
        .is_some_and(harmful_potion);

    let Some(eye) = g.eye_position() else {
        return;
    };
    let (yaw, pitch) = if harmful {
        // Offensive potion: arc it onto the closest enemy (friends are already
        // filtered out by core::targets).
        let Some(target) = core::targets(g, s, 8.0, true, true, false).into_iter().next() else {
            return;
        };
        let lead = (target.distance / 0.5).min(20.0);
        let v = g.mobs[target.index].velocity;
        let at = [
            target.center[0] + v.x * lead,
            target.center[1],
            target.center[2] + v.z * lead,
        ];
        ballistic(g, eye, at, 0.5, 0.05, 0.99, -20.0)
    } else {
        // Healing/utility potion: throw it down at our own feet. Minecraft's
        // pitch is positive downward; the setting is the steepness of the
        // throw (90 = straight down, 70 still splashes at the player's feet).
        (g.yaw, s.n("AutoPot", "Pitch").clamp(50.0, 90.0) as f32)
    };

    g.selected = slot;
    g.yaw += core::wrap(yaw - g.yaw);
    g.pitch = pitch;
    core::click(g, true);
    rt.pot_wait = POT_COOLDOWN;
    core::restore_after_tick(original_yaw, original_pitch, original_slot);
}

fn auto_aggro_pearl(g: &mut Game<'_>, s: &mut State, rt: &mut Rt) {
    if rt.pearl_wait > 0 || g.using.is_some() || g.riding.is_some() {
        return;
    }
    let Some(eye) = g.eye_position() else {
        return;
    };
    let Some(target) = core::targets(g, s, 16.0, true, true, false).into_iter().find(|t| t.distance > 5.0) else {
        return;
    };
    if s.b("AutoAggroPearl", "Avoid Walls") {
        let d = core::dist(eye, target.center);
        let dir = [0, 1, 2].map(|a| (target.center[a] - eye[a]) / d.max(1e-6));
        if g.clip_ray(eye, dir, d).is_some() {
            return;
        }
    }
    let (original_yaw, original_pitch, original_slot) = (g.yaw, g.pitch, g.selected);
    let Some(slot) = item_slot(g, |i| i == ENDER_PEARL) else {
        return;
    };
    // Lead the target: a pearl travels 1.5 blocks/tick and drops under gravity.
    let lead = (target.distance / 1.5).min(20.0);
    let v = g.mobs[target.index].velocity;
    let at = [
        target.center[0] + v.x * lead,
        target.center[1],
        target.center[2] + v.z * lead,
    ];
    let (yaw, pitch) = ballistic(g, eye, at, 1.5, 0.03, 0.99, 0.0);

    g.selected = slot;
    g.yaw += core::wrap(yaw - g.yaw);
    g.pitch = pitch;
    core::click(g, true);
    rt.pearl_wait = PEARL_COOLDOWN;
    core::restore_after_tick(original_yaw, original_pitch, original_slot);
}

fn perfect_wind_charge(g: &mut Game<'_>, s: &mut State, rt: &mut Rt) {
    if rt.wind_wait > 0 || g.using.is_some() {
        return;
    }
    // Only acts while a wind charge is actually in the main hand.
    if !g.held().is_some_and(|h| &*h.item == WIND_CHARGE) {
        return;
    }
    let Some(eye) = g.eye_position() else {
        return;
    };
    // A target "in view": close enough, inside a forgiving cone of the
    // crosshair, and not behind a wall (a wind charge cannot pass one).
    let target = core::targets(g, s, 16.0, true, true, false)
        .into_iter()
        .find(|t| {
            let (yaw, pitch) = core::angles(eye, t.center);
            if core::wrap(yaw - g.yaw).abs() > 45.0 || (pitch - g.pitch).abs() > 45.0 {
                return false;
            }
            let d = core::dist(eye, t.center);
            let dir = [0, 1, 2].map(|a| (t.center[a] - eye[a]) / d.max(1e-6));
            g.clip_ray(eye, dir, d).is_none()
        });
    let Some(target) = target else {
        return;
    };
    // Wind charges fly dead straight at 1.5 blocks/tick, so a lead on the
    // target's velocity is all the compensation the aim needs.
    let lead = (target.distance / 1.5).min(20.0);
    let v = g.mobs[target.index].velocity;
    let at = [
        target.center[0] + v.x * lead,
        target.center[1],
        target.center[2] + v.z * lead,
    ];
    let (yaw, pitch) = core::angles(eye, at);

    let (original_yaw, original_pitch, original_slot) = (g.yaw, g.pitch, g.selected);
    g.yaw += core::wrap(yaw - g.yaw);
    g.pitch = pitch;
    core::click(g, true);
    rt.wind_wait = WIND_COOLDOWN;
    core::restore_after_tick(original_yaw, original_pitch, original_slot);
}
