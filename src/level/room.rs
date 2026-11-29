use crate::entities::{Entities, JumpThru, Spikes, Spring};
use crate::geom::{IVec2, Rect};

const TILE_SIZE: i32 = 8;
const SCREEN_HEIGHT: i32 = 180;

#[derive(Debug, Clone, PartialEq)]
pub struct Room {
    pub name: String,
    // the room's area in world pixels
    pub bounds: Rect,
    // world position of the room's top-left corner, in pixels
    pub origin: IVec2,
    // size in tiles
    pub width: usize,
    pub height: usize,
    // tiles kept of what is around the room, on every side. she collides with those too
    margin: usize,
    // tile (x, y) is at index (y + margin) * (width + 2 * margin) + x + margin
    tiles: Vec<bool>,
    pub spikes: Vec<Spikes>,
    // platforms she can jump up through and stand on
    pub jump_thrus: Vec<JumpThru>,
    pub springs: Vec<Spring>,
    // touching this ends the chapter. only the last room has one
    pub finish_trigger: Option<Rect>,
    // its blocks and crystals as they are when she enters
    pub initial: Entities,
}

impl Room {
    pub fn from_tiles(origin: IVec2, text: &str) -> Room {
        let height = text.lines().count();
        let width = text
            .lines()
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(0);
        let mut tiles = vec![false; width * height];

        for (y, line) in text.lines().enumerate() {
            for (x, ch) in line.chars().enumerate() {
                if ch != '0' {
                    tiles[y * width + x] = true;
                }
            }
        }

        let mut room = Room {
            name: String::new(),
            bounds: Rect {
                left: origin.x,
                top: origin.y,
                width: 0,
                height: 0,
            },
            origin,
            width,
            height,
            margin: 0,
            tiles,
            spikes: Vec::new(),
            jump_thrus: Vec::new(),
            springs: Vec::new(),
            finish_trigger: None,
            initial: Entities::default(),
        };
        room.set_size(width as i32 * TILE_SIZE, height as i32 * TILE_SIZE);
        room
    }

    // size in pixels
    pub fn set_size(&mut self, width: i32, height: i32) {
        self.bounds.width = width;
        // the game treats a 184 px tall room as 180
        self.bounds.height = if height == 184 { SCREEN_HEIGHT } else { height };
    }

    // world y of the room's bottom edge
    pub fn bottom(&self) -> i32 {
        self.bounds.bottom()
    }

    // replaces the room's tiles with these, which reach this many tiles past it on every side
    pub(crate) fn set_tiles_with_margin(&mut self, margin: usize, tiles: Vec<bool>) {
        assert_eq!(
            tiles.len(),
            (self.width + 2 * margin) * (self.height + 2 * margin),
            "the tiles don't fit the room and its margin"
        );
        self.margin = margin;
        self.tiles = tiles;
    }

    // tile (0, 0) is the room's top left. tiles in the margin around the room have
    // coordinates below zero or past its size
    pub fn has_tile(&self, tile_x: i32, tile_y: i32) -> bool {
        let margin = self.margin as i32;
        let across = self.width as i32 + 2 * margin;
        let down = self.height as i32 + 2 * margin;
        let (x, y) = (tile_x + margin, tile_y + margin);

        if x < 0 || x >= across || y < 0 || y >= down {
            return false;
        }
        self.tiles[(y * across + x) as usize]
    }

    // ground tiles only, not blocks
    pub fn touches_tiles(&self, rect: &Rect) -> bool {
        // div_euclid rounds down, so pixels left of or above the room get negative tiles
        let tile_left = (rect.left - self.origin.x).div_euclid(TILE_SIZE);
        let tile_right = (rect.right() - 1 - self.origin.x).div_euclid(TILE_SIZE);
        let tile_top = (rect.top - self.origin.y).div_euclid(TILE_SIZE);
        let tile_bottom = (rect.bottom() - 1 - self.origin.y).div_euclid(TILE_SIZE);

        (tile_top..=tile_bottom)
            .any(|tile_y| (tile_left..=tile_right).any(|tile_x| self.has_tile(tile_x, tile_y)))
    }

    // anything she can't pass through: tiles and blocks
    pub fn is_solid(&self, entities: &Entities, rect: &Rect) -> bool {
        self.touches_tiles(rect) || entities.touches_solid(rect)
    }

    // one pixel
    pub fn is_solid_at(&self, entities: &Entities, x: i32, y: i32) -> bool {
        self.is_solid(entities, &Rect::new(x, y, 1, 1))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chapter {
    pub rooms: Vec<Room>,
}

impl Chapter {
    pub fn room_at(&self, x: f32, y: f32) -> Option<usize> {
        self.rooms
            .iter()
            .position(|room| room.bounds.contains(x, y))
    }

    pub fn room_named(&self, name: &str) -> Option<usize> {
        self.rooms.iter().position(|room| room.name == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collide_rect_hits_a_zipper_where_it_is_now() {
        let mut room = at_origin("0000\n0000\n0000\n0000");
        room.initial.add_zipper(8, 8, 16, 8, 8, 0);
        assert!(room.is_solid(&room.initial, &Rect::new(10, 10, 2, 2)));
        assert!(!room.is_solid(&room.initial, &Rect::new(10, 2, 2, 2)));

        room.initial.solids[0].rect.top = 0;
        assert!(!room.is_solid(&room.initial, &Rect::new(10, 10, 2, 2)));
        assert!(room.is_solid(&room.initial, &Rect::new(10, 2, 2, 2)));
    }

    #[test]
    fn collide_rect_skips_a_zipper_that_is_not_collidable() {
        let mut room = at_origin("0000\n0000\n0000\n0000");
        room.initial.add_zipper(8, 8, 16, 8, 8, 0);
        room.initial.solids[room.initial.zippers[0].solid_id].collidable = false;
        assert!(!room.is_solid(&room.initial, &Rect::new(10, 10, 2, 2)));
    }

    #[test]
    fn collide_rect_hits_a_dash_block_until_it_is_broken() {
        let mut room = at_origin("0000\n0000\n0000\n0000");
        room.initial.add_dash_block(8, 8, 16, 8);
        assert!(room.is_solid(&room.initial, &Rect::new(10, 10, 2, 2)));
        assert!(!room.is_solid(&room.initial, &Rect::new(2, 2, 2, 2)));

        room.initial.solids[room.initial.dash_blocks[0].solid_id].collidable = false;
        assert!(!room.is_solid(&room.initial, &Rect::new(10, 10, 2, 2)));
    }

    #[test]
    fn from_tiles_bounds_cover_the_grid() {
        let room = Room::from_tiles(IVec2 { x: 100, y: -200 }, "000\n000");
        assert_eq!(room.bounds, rect(100, -200, 24, 16));
    }

    #[test]
    fn set_size_applies_the_180_rule() {
        let mut room = at_origin("0");
        room.set_size(320, 184);
        assert_eq!(room.bounds, rect(0, 0, 320, 180));
        room.set_size(392, 192);
        assert_eq!(room.bounds, rect(0, 0, 392, 192));
    }

    #[test]
    fn rect_contains_excludes_the_right_and_bottom_edges() {
        let r = rect(10, 20, 30, 40);
        assert!(r.contains(10.0, 20.0));
        assert!(r.contains(39.5, 59.5));
        assert!(!r.contains(40.0, 30.0));
        assert!(!r.contains(20.0, 60.0));
        assert!(!r.contains(9.5, 30.0));
    }

    #[test]
    fn chapter_finds_rooms_by_point_and_name() {
        let mut a = Room::from_tiles(IVec2 { x: 0, y: 0 }, "00\n00");
        a.name = "a".to_string();
        let mut b = Room::from_tiles(IVec2 { x: 16, y: 0 }, "00\n00");
        b.name = "b".to_string();
        let chapter = Chapter { rooms: vec![a, b] };
        assert_eq!(chapter.room_at(15.5, 8.0), Some(0));
        assert_eq!(chapter.room_at(16.0, 8.0), Some(1));
        assert_eq!(chapter.room_at(40.0, 8.0), None);
        assert_eq!(chapter.room_named("b"), Some(1));
        assert_eq!(chapter.room_named("c"), None);
    }

    fn at_origin(text: &str) -> Room {
        Room::from_tiles(IVec2 { x: 0, y: 0 }, text)
    }

    fn rect(left: i32, top: i32, width: i32, height: i32) -> Rect {
        Rect {
            left,
            top,
            width,
            height,
        }
    }

    #[test]
    fn rects_overlap() {
        let a = rect(10, 10, 8, 8);
        assert!(a.overlaps(&rect(17, 17, 8, 8)));
        assert!(a.overlaps(&rect(3, 3, 8, 8)));
        assert!(a.overlaps(&rect(12, 12, 2, 2)));
        assert!(a.overlaps(&rect(0, 0, 100, 100)));
        assert!(a.overlaps(&a));
    }

    #[test]
    fn rects_touching_edges_do_not_overlap() {
        let a = rect(10, 10, 8, 8);
        assert!(!a.overlaps(&rect(18, 10, 8, 8)));
        assert!(!a.overlaps(&rect(2, 10, 8, 8)));
        assert!(!a.overlaps(&rect(10, 18, 8, 8)));
        assert!(!a.overlaps(&rect(10, 2, 8, 8)));
    }

    #[test]
    fn rects_apart_do_not_overlap() {
        let a = rect(10, 10, 8, 8);
        assert!(!a.overlaps(&rect(100, 10, 8, 8)));
        assert!(!a.overlaps(&rect(10, -50, 8, 8)));
    }

    #[test]
    fn from_tiles_has_no_spikes() {
        assert!(at_origin("01").spikes.is_empty());
    }

    #[test]
    fn bottom_is_in_world_pixels() {
        let room = Room::from_tiles(IVec2 { x: 100, y: -200 }, "0\n0\n0");
        assert_eq!(room.bottom(), -176);
    }

    #[test]
    fn bottom_of_a_184_px_room_is_at_180() {
        let room = Room::from_tiles(IVec2 { x: 0, y: -200 }, &"0\n".repeat(23));
        assert_eq!(room.bottom(), -20);
    }

    #[test]
    fn from_tiles_measures_the_grid() {
        let room = at_origin("0010\n11\n0");
        assert_eq!(room.width, 4);
        assert_eq!(room.height, 3);
    }

    #[test]
    fn from_tiles_handles_windows_line_endings() {
        let room = at_origin("01\r\n10\r\n");
        assert_eq!(room.width, 2);
        assert_eq!(room.height, 2);
        assert!(room.has_tile(0, 1));
        assert!(!room.has_tile(1, 1));
    }

    #[test]
    fn is_solid_reads_tiles() {
        let room = at_origin("010\n001");
        assert!(room.has_tile(1, 0));
        assert!(room.has_tile(2, 1));
        assert!(!room.has_tile(0, 0));
        assert!(!room.has_tile(1, 1));
    }

    #[test]
    fn any_character_but_zero_is_solid() {
        let room = at_origin("0a3");
        assert!(!room.has_tile(0, 0));
        assert!(room.has_tile(1, 0));
        assert!(room.has_tile(2, 0));
    }

    #[test]
    fn short_rows_are_air_on_the_right() {
        let room = at_origin("0001\n1");
        assert!(room.has_tile(0, 1));
        assert!(!room.has_tile(3, 1));
    }

    #[test]
    fn outside_the_room_is_not_solid() {
        let room = at_origin("11\n11");
        assert!(!room.has_tile(-1, 0));
        assert!(!room.has_tile(0, -1));
        assert!(!room.has_tile(2, 0));
        assert!(!room.has_tile(0, 2));
    }

    fn one_block() -> Room {
        at_origin("000\n010\n000")
    }

    #[test]
    fn collide_rect_overlapping_a_solid_tile() {
        let room = one_block();
        assert!(room.touches_tiles(&Rect::new(10, 10, 2, 2)));
        assert!(room.touches_tiles(&Rect::new(0, 0, 24, 24)));
    }

    #[test]
    fn collide_rect_touching_edges_is_not_a_collision() {
        let room = one_block();
        assert!(!room.touches_tiles(&Rect::new(0, 8, 8, 8)));
        assert!(!room.touches_tiles(&Rect::new(16, 8, 8, 8)));
        assert!(!room.touches_tiles(&Rect::new(8, 0, 8, 8)));
        assert!(!room.touches_tiles(&Rect::new(8, 16, 8, 8)));
    }

    #[test]
    fn collide_rect_one_pixel_overlap() {
        let room = one_block();
        assert!(room.touches_tiles(&Rect::new(1, 8, 8, 8)));
        assert!(room.touches_tiles(&Rect::new(15, 8, 8, 8)));
        assert!(room.touches_tiles(&Rect::new(8, 1, 8, 8)));
        assert!(room.touches_tiles(&Rect::new(8, 15, 8, 8)));
    }

    #[test]
    fn collide_rect_uses_world_coordinates() {
        let room = Room::from_tiles(IVec2 { x: 100, y: -200 }, "000\n010\n000");
        assert!(room.is_solid_at(&room.initial, 108, -192));
        assert!(!room.is_solid_at(&room.initial, 8, 8));
    }

    #[test]
    fn collide_rect_outside_the_room() {
        let room = at_origin("1");
        assert!(!room.touches_tiles(&Rect::new(-50, -50, 8, 11)));
        assert!(!room.touches_tiles(&Rect::new(1000, 1000, 8, 8)));
        assert!(!room.touches_tiles(&Rect::new(-8, 0, 8, 8)));
        assert!(room.touches_tiles(&Rect::new(-4, -4, 8, 8)));
    }
}
