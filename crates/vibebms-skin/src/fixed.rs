//! A skin loaded the same each time, for a preview (`vibebms skin
//! render`): while a time is fixed on a thread ([`set`]), what a skin
//! loaded there would pick by chance or by the clock is fixed too. A `*`
//! in a file path picks the first matching file by name; Lua scripts are
//! given that time by `os.time` and `os.date` (as UTC), 0 by `os.clock`,
//! and `math.random` seeded with it; the game's clock numbers show it.
//! Never fixed in the game.

use std::cell::Cell;

thread_local! {
    static AT: Cell<Option<i64>> = const { Cell::new(None) };
}

/// Fix the time on this thread from here on, in seconds since 1970 UTC
/// (`None`: none, as in the game); what was fixed before.
pub fn set(at: Option<i64>) -> Option<i64> {
    AT.replace(at)
}

/// The time fixed on this thread, if one is.
pub fn at() -> Option<i64> {
    AT.get()
}
