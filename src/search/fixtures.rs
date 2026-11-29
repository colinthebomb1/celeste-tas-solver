// rooms and inputs shared by the search's unit tests

use crate::geom::IVec2;
use crate::level::room::{Chapter, Room};
use crate::player::Input;
use crate::search::bucket_search::Limits;

pub const NONE: Input = Input {
    move_x: 0,
    move_y: 0,
    jump: false,
    jump2: false,
    dash: false,
    grab: false,
    demodash: false,
};
pub const RIGHT: Input = Input { move_x: 1, ..NONE };

// every state is carried, for 30 frames
pub const LIMITS: Limits = Limits {
    max_frames: 30,
    beam: None,
    all_inputs: false,
};

// 88 px wide, with a floor whose top is y = 176
fn floor_room_at(x: i32) -> Room {
    let tiles = format!("{}11111111111", "00000000000\n".repeat(22));
    Room::from_tiles(IVec2 { x, y: 0 }, &tiles)
}

// three rooms in a row
pub fn row_of_rooms() -> Chapter {
    Chapter {
        rooms: vec![floor_room_at(0), floor_room_at(88), floor_room_at(176)],
    }
}

// a floor with a pit in it, a wall to climb on the right and a low ceiling on the left
pub fn playground() -> Chapter {
    let rows = [
        "11110000001",
        "00000000001",
        "00000000001",
        "00000000001",
        "00000000001",
        "00000000001",
        "00000000001",
        "00000000001",
        "11100011111",
        "11100011111",
    ];
    Chapter {
        rooms: vec![Room::from_tiles(IVec2 { x: 0, y: 0 }, &rows.join("\n"))],
    }
}
