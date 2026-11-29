// the game keeps one grid of solid tiles for the whole map, so she collides with tiles outside
// the room she is in: another room's, filler between rooms, and each room's edge tiles carried
// a little way out into empty space. this works that grid out the way the game's level loader
// does and gives every room the part of it that lies around the room

use crate::geom::Rect;
use crate::level::room::Room;

const TILE_SIZE: i32 = 8;
// pixels of empty map the game leaves around its rooms
const MAP_PADDING: i32 = 64;
// a room's edge tiles are carried out to one tile short of this
const EDGE_REACH: i32 = 4;
// the rows above and below a room whose side edges are carried out too
const SIDE_ROWS_PAST: i32 = 4;
// empty space above or below an open edge tile is closed to other rooms' tiles this far out
const OPEN_EDGE_REACH: i32 = 8;
// tiles each room keeps of what is around it. she can be 24 px above a room, and her wall
// checks reach a few pixels further
pub(crate) const ROOM_MARGIN: usize = 8;

// solid tiles over the whole map, in tile coordinates
struct SolidMap {
    bounds: Rect,
    solid: Vec<bool>,
    // tiles that belong to a room or to filler, which edge tiles are not carried into
    claimed: Vec<bool>,
}

impl SolidMap {
    fn new(bounds: Rect) -> SolidMap {
        let tiles = (bounds.width * bounds.height) as usize;
        SolidMap {
            bounds,
            solid: vec![false; tiles],
            claimed: vec![false; tiles],
        }
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        let (x, y) = (x - self.bounds.left, y - self.bounds.top);
        let inside = x >= 0 && x < self.bounds.width && y >= 0 && y < self.bounds.height;
        inside.then(|| (y * self.bounds.width + x) as usize)
    }

    fn is_solid(&self, x: i32, y: i32) -> bool {
        self.index(x, y).is_some_and(|index| self.solid[index])
    }

    fn is_claimed(&self, x: i32, y: i32) -> bool {
        self.index(x, y).is_some_and(|index| self.claimed[index])
    }

    fn set_solid(&mut self, x: i32, y: i32, solid: bool) {
        if let Some(index) = self.index(x, y) {
            self.solid[index] = solid;
        }
    }

    fn claim(&mut self, x: i32, y: i32) {
        if let Some(index) = self.index(x, y) {
            self.claimed[index] = true;
        }
    }

    // copies a tile outward, one step at a time, until it meets a claimed tile
    fn carry_out(&mut self, x: i32, y: i32, step_x: i32, step_y: i32) {
        let solid = self.is_solid(x, y);
        for steps in 1..EDGE_REACH {
            let (to_x, to_y) = (x + step_x * steps, y + step_y * steps);
            if self.is_claimed(to_x, to_y) {
                break;
            }
            self.set_solid(to_x, to_y, solid);
        }
    }
}

// a pixel rect in tiles, rounded the way the game rounds it
fn in_tiles(pixels: Rect) -> Rect {
    let tiles = |length: i32| (length + TILE_SIZE - 1) / TILE_SIZE;
    Rect::new(
        pixels.left / TILE_SIZE,
        pixels.top / TILE_SIZE,
        tiles(pixels.width),
        tiles(pixels.height),
    )
}

// the map's area in tiles. filler is given in tiles, and the game measures it as if it were pixels
fn map_bounds(rooms: &[Room], filler: &[Rect]) -> Rect {
    let rects = || {
        rooms
            .iter()
            .map(|room| room.bounds)
            .chain(filler.iter().copied())
    };
    let left = rects().map(|rect| rect.left).min().unwrap_or(0);
    let top = rects().map(|rect| rect.top).min().unwrap_or(0);
    let right = rects().map(|rect| rect.right()).max().unwrap_or(0);
    let bottom = rects().map(|rect| rect.bottom()).max().unwrap_or(0);

    in_tiles(Rect::new(
        left - MAP_PADDING,
        top - MAP_PADDING,
        right - left + 2 * MAP_PADDING,
        bottom - top + 2 * MAP_PADDING,
    ))
}

fn solid_map(rooms: &[Room], filler: &[Rect]) -> SolidMap {
    let mut map = SolidMap::new(map_bounds(rooms, filler));
    let areas: Vec<Rect> = rooms.iter().map(|room| in_tiles(room.bounds)).collect();

    for (room, area) in rooms.iter().zip(&areas) {
        for y in 0..room.height as i32 {
            for x in 0..room.width as i32 {
                map.set_solid(area.left + x, area.top + y, room.has_tile(x, y));
            }
        }
        for y in area.top..area.bottom() {
            for x in area.left..area.right() {
                map.claim(x, y);
            }
        }
    }

    // filler is always solid
    for rect in filler {
        for y in rect.top..rect.bottom() {
            for x in rect.left..rect.right() {
                map.set_solid(x, y, true);
                map.claim(x, y);
            }
        }
    }

    // where a room's top or bottom edge is open, the space past it stays open
    for area in &areas {
        for x in area.left..area.right() {
            if !map.is_solid(x, area.top) {
                for steps in 1..OPEN_EDGE_REACH {
                    map.claim(x, area.top - steps);
                }
            }
            if !map.is_solid(x, area.bottom() - 1) {
                for steps in 1..OPEN_EDGE_REACH {
                    map.claim(x, area.bottom() - 1 + steps);
                }
            }
        }
    }

    // every other edge tile is carried out. rooms are done in the map's order, as a later
    // room's sides pick up what an earlier one carried above or below it
    for area in &areas {
        for x in area.left..area.right() {
            map.carry_out(x, area.top, 0, -1);
            map.carry_out(x, area.bottom() - 1, 0, 1);
        }
        for y in area.top - SIDE_ROWS_PAST..area.bottom() + SIDE_ROWS_PAST {
            map.carry_out(area.left, y, -1, 0);
            map.carry_out(area.right() - 1, y, 1, 0);
        }
    }

    map
}

// gives every room the solid tiles around it
pub(crate) fn add_surroundings(rooms: &mut [Room], filler: &[Rect]) {
    let map = solid_map(rooms, filler);
    let margin = ROOM_MARGIN as i32;

    for room in rooms {
        let area = in_tiles(room.bounds);
        let (width, height) = (room.width as i32, room.height as i32);

        let mut tiles = Vec::new();
        for y in -margin..height + margin {
            for x in -margin..width + margin {
                tiles.push(map.is_solid(area.left + x, area.top + y));
            }
        }
        room.set_tiles_with_margin(ROOM_MARGIN, tiles);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::IVec2;

    fn room_at(x: i32, y: i32, tiles: &str) -> Room {
        Room::from_tiles(IVec2 { x, y }, tiles)
    }

    // a 3 by 3 room with a solid tile in the middle of each edge
    const EDGES: &str = "010\n101\n010";

    #[test]
    fn a_room_alone_keeps_its_own_tiles() {
        let mut rooms = [room_at(0, 0, EDGES)];
        let before = rooms[0].clone();
        add_surroundings(&mut rooms, &[]);

        for y in 0..3 {
            for x in 0..3 {
                assert_eq!(rooms[0].has_tile(x, y), before.has_tile(x, y));
            }
        }
    }

    #[test]
    fn solid_edge_tiles_are_carried_three_tiles_out() {
        let mut rooms = [room_at(0, 0, EDGES)];
        add_surroundings(&mut rooms, &[]);
        let room = &rooms[0];

        for steps in 1..=3 {
            assert!(room.has_tile(1, -steps), "above, {steps} out");
            assert!(room.has_tile(1, 2 + steps), "below, {steps} out");
            assert!(room.has_tile(-steps, 1), "left, {steps} out");
            assert!(room.has_tile(2 + steps, 1), "right, {steps} out");
        }
        assert!(!room.has_tile(1, -4));
        assert!(!room.has_tile(1, 6));
        assert!(!room.has_tile(-4, 1));
        assert!(!room.has_tile(6, 1));
    }

    #[test]
    fn open_edge_tiles_leave_the_space_past_them_open() {
        let mut rooms = [room_at(0, 0, EDGES)];
        add_surroundings(&mut rooms, &[]);
        let room = &rooms[0];

        for steps in 1..=3 {
            assert!(!room.has_tile(0, -steps));
            assert!(!room.has_tile(2, 2 + steps));
            assert!(!room.has_tile(-steps, 0));
            assert!(!room.has_tile(2 + steps, 2));
        }
    }

    #[test]
    fn she_collides_with_the_tiles_of_the_room_next_door() {
        // the second room is right of the first and is solid all down its left side
        let mut rooms = [room_at(0, 0, "000\n000\n000"), room_at(24, 0, "10\n10\n10")];
        add_surroundings(&mut rooms, &[]);

        assert!(rooms[0].touches_tiles(&Rect::new(24, 8, 4, 4)));
        assert!(!rooms[0].touches_tiles(&Rect::new(32, 8, 4, 4)));
        // and from the second room, the first is open
        assert!(!rooms[1].touches_tiles(&Rect::new(16, 8, 4, 4)));
    }

    #[test]
    fn edge_tiles_are_not_carried_into_another_room() {
        // the first room's right edge is solid, and the room beside it is open there
        let mut rooms = [room_at(0, 0, "001\n001\n001"), room_at(24, 0, "00\n00\n00")];
        add_surroundings(&mut rooms, &[]);

        assert!(!rooms[0].has_tile(3, 1));
        assert!(!rooms[1].has_tile(0, 1));
        assert!(rooms[1].has_tile(-1, 1));
    }

    #[test]
    fn the_sides_carry_out_what_was_carried_above_the_room() {
        // the top left tile is solid, so it goes up, and then left from the rows above
        let mut rooms = [room_at(0, 0, "100\n000\n000")];
        add_surroundings(&mut rooms, &[]);
        let room = &rooms[0];

        assert!(room.has_tile(0, -2));
        assert!(room.has_tile(-2, -2));
        assert!(room.has_tile(-3, -3));
        // the right side reads the room's last column, which was open above the room
        assert!(!room.has_tile(3, -2));
    }

    #[test]
    fn open_space_above_a_room_stops_a_neighbour_carrying_tiles_into_it() {
        // the left room is solid down its right side and reaches a tile higher than the
        // right room, whose top edge is open
        let mut rooms = [room_at(0, 0, "01\n01\n01"), room_at(16, 8, "00\n00")];
        add_surroundings(&mut rooms, &[]);

        // above the right room, beside the left room's top tile
        assert!(!rooms[1].touches_tiles(&Rect::new(18, 2, 4, 4)));
    }

    #[test]
    fn filler_is_solid() {
        // filler is in tiles: a 2 by 2 block right of the room
        let mut rooms = [room_at(0, 0, "00\n00")];
        add_surroundings(&mut rooms, &[Rect::new(2, 0, 2, 2)]);

        assert!(rooms[0].has_tile(2, 0));
        assert!(rooms[0].has_tile(3, 1));
        assert!(!rooms[0].has_tile(4, 0));
    }

    #[test]
    fn a_room_keeps_its_margin_of_surroundings_and_nothing_past_it() {
        // a long solid floor beside a small room
        let floor = "1".repeat(40);
        let mut rooms = [room_at(0, 0, "0\n0"), room_at(8, 0, &floor)];
        add_surroundings(&mut rooms, &[]);

        let margin = ROOM_MARGIN as i32;
        assert!(rooms[0].has_tile(margin, 0));
        assert!(!rooms[0].has_tile(margin + 1, 0));
    }

    #[test]
    fn rooms_at_negative_positions_line_up() {
        let mut rooms = [room_at(-48, -160, "000\n000"), room_at(-24, -160, "10\n10")];
        add_surroundings(&mut rooms, &[]);

        assert!(rooms[0].touches_tiles(&Rect::new(-24, -156, 4, 4)));
        assert!(!rooms[0].touches_tiles(&Rect::new(-28, -156, 4, 4)));
    }
}
