// each test file uses a different part of this
#![allow(dead_code, unused_imports)]

use celeste_tas_solver::level::map::load_room;
use celeste_tas_solver::level::room::Room;
use celeste_tas_solver::player::Input;
pub use celeste_tas_solver::reference::{
    Entry, chapter_1a, column, enter, input_from_row, map_1a, start_state, tas_1a,
};

// unwraps something loaded from the game's files. without a Celeste install it ends the test
macro_rules! or_skip {
    ($loaded:expr) => {
        match $loaded {
            Some(loaded) => loaded,
            None => {
                eprintln!("skipped. Celeste install could not be found, try setting CELESTE_DIR");
                return;
            }
        }
    };
}
pub(crate) use or_skip;

pub fn room(name: &str) -> Option<Room> {
    Some(load_room(&map_1a()?, name).expect("failed to load room"))
}

pub const NONE: Input = Input {
    move_x: 0,
    move_y: 0,
    jump: false,
    jump2: false,
    dash: false,
    grab: false,
    demodash: false,
};
