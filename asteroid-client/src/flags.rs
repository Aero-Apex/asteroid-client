//! What the crate's hooks read on the server thread (a single player's integrated server runs
//! there), set each tick by the mod on the window's thread.
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicI32, Ordering},
};

static GOD: AtomicBool = AtomicBool::new(false);
static NO_FALL: AtomicBool = AtomicBool::new(false);
static NO_HUNGER: AtomicBool = AtomicBool::new(false);
static SAFE_WALK: AtomicBool = AtomicBool::new(false);
/// This player's entity id in the world they are in, or -1.
static OWN_ENTITY: AtomicI32 = AtomicI32::new(-1);
/// This player's UUID, or 0.
static OWN_UUID: Mutex<u128> = Mutex::new(0);

/// Who this player is, so the others in a world opened to LAN are left alone.
pub fn set_own(entity: Option<i32>, uuid: u128) {
    OWN_ENTITY.store(entity.unwrap_or(-1), Ordering::Relaxed);
    if let Ok(mut own) = OWN_UUID.lock() {
        *own = uuid;
    }
}
/// Sets god mode, no fall damage and no hunger.
pub fn set(god: bool, no_fall: bool, no_hunger: bool) {
    GOD.store(god, Ordering::Relaxed);
    NO_FALL.store(no_fall, Ordering::Relaxed);
    NO_HUNGER.store(no_hunger, Ordering::Relaxed);
}
pub fn is_own_entity(id: i32) -> bool {
    id >= 0 && OWN_ENTITY.load(Ordering::Relaxed) == id
}
pub fn is_own_player(uuid: u128) -> bool {
    uuid != 0 && OWN_UUID.lock().is_ok_and(|own| *own == uuid)
}
/// Sets whether the player holds to an edge without crouching.
pub fn set_safe_walk(on: bool) {
    SAFE_WALK.store(on, Ordering::Relaxed);
}
pub fn safe_walk() -> bool {
    SAFE_WALK.load(Ordering::Relaxed)
}
/// Whether the player can't be hurt.
pub fn god_mode() -> bool {
    GOD.load(Ordering::Relaxed)
}
/// Whether landing doesn't hurt.
pub fn no_fall() -> bool {
    NO_FALL.load(Ordering::Relaxed)
}
/// Whether the food bar stays full.
pub fn no_hunger() -> bool {
    NO_HUNGER.load(Ordering::Relaxed)
}
