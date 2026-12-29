//! Asteroid Client's own crate: what does not need the game's private code.
//!
//! The modules themselves (`core.rs`, `movement.rs`, ...) are not declared here: `horizon-mod.toml`
//! puts them inside the game as `[[native.module]]` rows, so they can use its private fields, and
//! the one-function files in `hooks/` are the `[[native.mixin]]` helpers that call them. Those can
//! call this crate; this crate can't call them. So what both sides need lives here: the flags the
//! server thread reads, NameChanger's names and StreamProof's overlay window.

pub mod flags;
pub mod names;
pub mod overlay;

use mod_api::{
    ClientHost, EntityInvulnerabilityCheckEvent, EntityOutlineEvent, Flow, FoodLevelChangedEvent, Hooks,
    LevelSide, LivingFallEvent, LoopContext, PlayerStaysOnGroundSurfaceEvent, ServerHost,
};

#[derive(Default)]
struct Asteroid;

/// A single player's world runs in this same process, on its own thread: all but the outline one
/// change what that server does to this player, and to no one else in the world.
#[mod_api::horizon_mod]
impl Hooks for Asteroid {
    /// GodMode.
    fn entity_invulnerability_check(
        &self,
        _: LevelSide<'_>,
        event: &mut EntityInvulnerabilityCheckEvent<'_>,
    ) {
        if flags::god_mode() && flags::is_own_entity(event.entity) {
            event.invulnerable = true;
        }
    }
    /// NoFall and Flight: the landing still happens (its sound, trampling), but costs nothing.
    fn living_fall(&self, _: &dyn LoopContext, event: &mut LivingFallEvent<'_>) -> Flow {
        if flags::no_fall() && flags::is_own_entity(event.entity as i32) {
            event.multiplier = 0.0;
        }
        Flow::Continue
    }
    /// SafeWalk: the player holds to an edge as if crouching, without the slow walk.
    fn player_stays_on_ground_surface(&self, _: &dyn LoopContext, event: &mut PlayerStaysOnGroundSurfaceEvent) {
        if flags::safe_walk() && flags::is_own_entity(event.entity as i32) {
            event.staying = true;
        }
    }
    /// NoHunger: the food bar goes back to full instead of down.
    fn food_level_changed(&self, _: &mut dyn ServerHost, event: &mut FoodLevelChangedEvent<'_>) -> Flow {
        if flags::no_hunger() && flags::is_own_player(event.player) && event.to < event.from {
            event.to = 20;
        }
        Flow::Continue
    }
    /// Empty on purpose: the game asks for the outline of boats, minecarts and the player's own
    /// skinned body only while some mod listens here. The colour comes from `hooks/entity_outline.rs`.
    fn entity_outline(&self, _: &dyn ClientHost, _: &mut EntityOutlineEvent<'_>) {}
}
