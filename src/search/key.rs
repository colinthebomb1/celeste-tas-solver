// which states a search treats as the same. two states in one bucket are twins, and the search
// carries only one of them

use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{BuildHasherDefault, Hash, Hasher};

use crate::level::room::Chapter;
use crate::player::State;
use crate::player::collision::on_ground;
use crate::player::constants::{CLIMB_JUMP_COST, DELTA_TIME};
use crate::sim::Sim;

// speed bucket size in px/s
const SPEED_BUCKET: f32 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Bucket {
    room: usize,
    x: i32,
    y: i32,
    speed_x: i32,
    speed_y: i32,
    dashes: u8,
    dash_ready: bool,
    state: u8,
    dash_frames_left: i32,
    freeze_frames_left: i32,
    on_ground: bool,
    crouching: bool,
    facing: i8,
    // both zero unless speed is being held against a wall
    retained_speed: i32,
    retention_frames_left: i32,
    // both zero unless a wallboost can still happen
    wallboost_dir: i8,
    wallboost_frames_left: i32,
    // how many climb jumps her stamina still pays for
    climb_jumps_left: i32,
    // the sideways speed she had before a dash, which the dash keeps if it is the faster.
    // zero unless a dash is about to pick its direction, as it is not read after that
    speed_before_dash: i32,
}

fn frames(seconds: f32) -> i32 {
    (seconds / DELTA_TIME).round() as i32
}

pub(crate) fn bucket(chapter: &Chapter, sim: &Sim) -> Bucket {
    let player = &sim.player;
    let (state, dash_frames_left) = match player.state {
        State::Normal => (0, 0),
        State::Climb => (1, 0),
        State::DashStart => (2, 0),
        State::Dash { timer } => (3, frames(timer)),
    };
    let wall = player.wall;
    let retaining = wall.retention_timer > 0.0;
    let can_wallboost = wall.boost_timer > 0.0;
    let dash_starting = player.state == State::DashStart;

    Bucket {
        room: sim.room,
        x: player.position.x,
        y: player.position.y,
        speed_x: (player.speed.x / SPEED_BUCKET).floor() as i32,
        speed_y: (player.speed.y / SPEED_BUCKET).floor() as i32,
        dashes: player.dashes,
        dash_ready: player.dash.cooldown <= 0.0,
        state,
        dash_frames_left,
        freeze_frames_left: frames(player.freeze_timer),
        on_ground: on_ground(player, &chapter.rooms[sim.room], &sim.entities),
        crouching: player.crouching,
        facing: player.facing,
        retained_speed: if retaining {
            (wall.retained_speed / SPEED_BUCKET).floor() as i32
        } else {
            0
        },
        retention_frames_left: if retaining {
            frames(wall.retention_timer)
        } else {
            0
        },
        wallboost_dir: if can_wallboost { wall.boost_dir } else { 0 },
        wallboost_frames_left: if can_wallboost {
            frames(wall.boost_timer)
        } else {
            0
        },
        climb_jumps_left: (player.stamina / CLIMB_JUMP_COST).floor() as i32,
        speed_before_dash: if dash_starting {
            (player.dash.speed_before.x / SPEED_BUCKET).floor() as i32
        } else {
            0
        },
    }
}

// a bucket boiled down to one number. two sharing a number is possible but very unlikely
pub(crate) type Key = u64;

pub(crate) fn key(chapter: &Chapter, sim: &Sim) -> Key {
    let mut hasher = DefaultHasher::new();
    bucket(chapter, sim).hash(&mut hasher);
    hasher.finish()
}

// a quick hash for sets of keys, which are well mixed already
#[derive(Default)]
pub(crate) struct OneNumber(u64);

impl Hasher for OneNumber {
    fn write(&mut self, _: &[u8]) {
        unreachable!("only for keys that are one u64");
    }

    fn write_u64(&mut self, key: u64) {
        let mixed = key.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = mixed ^ (mixed >> 32);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

pub(crate) type KeySet = HashSet<Key, BuildHasherDefault<OneNumber>>;

// how many parts keys are split into, so that each part can be worked on by its own thread
pub(crate) const PARTS: usize = 64;

// the part a key belongs to, from its top bits
pub(crate) fn part_of(key: Key) -> usize {
    (key >> (Key::BITS - PARTS.trailing_zeros())) as usize
}

// a set of keys kept as one set for each part
pub(crate) struct KeyParts {
    parts: Vec<KeySet>,
}

impl KeyParts {
    pub(crate) fn new() -> KeyParts {
        KeyParts {
            parts: (0..PARTS).map(|_| KeySet::default()).collect(),
        }
    }

    pub(crate) fn contains(&self, key: Key) -> bool {
        self.parts[part_of(key)].contains(&key)
    }

    // whether the key was not in the set before
    pub(crate) fn insert(&mut self, key: Key) -> bool {
        self.parts[part_of(key)].insert(key)
    }

    // how many keys are in the set
    pub(crate) fn len(&self) -> usize {
        self.parts.iter().map(|part| part.len()).sum()
    }

    // the set for each part, in order, to add to
    pub(crate) fn parts_mut(&mut self) -> &mut [KeySet] {
        &mut self.parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::at;
    use crate::player::Input;
    use crate::search::fixtures::{NONE, RIGHT, row_of_rooms};
    use crate::sim::step_chapter;

    #[test]
    fn a_frozen_state_is_not_mistaken_for_one_already_seen() {
        // the frames of a dash's freeze are in the same place at the same speed
        let chapter = row_of_rooms();
        let mut sim = Sim::new(&chapter, 0, at(40, 176));
        let dash = Input {
            dash: true,
            ..RIGHT
        };

        step_chapter(&mut sim, &chapter, dash);
        let first = bucket(&chapter, &sim);
        step_chapter(&mut sim, &chapter, dash);
        assert_ne!(bucket(&chapter, &sim), first);
    }

    #[test]
    fn retained_speed_only_counts_while_it_is_being_held() {
        let chapter = row_of_rooms();
        let mut sim = Sim::new(&chapter, 0, at(40, 176));
        let plain = bucket(&chapter, &sim);

        // left over from an old wall hit: the timer has run out, so it can't come back
        sim.player.wall.retained_speed = 200.0;
        assert_eq!(bucket(&chapter, &sim), plain);

        sim.player.wall.retention_timer = 0.05;
        let holding_200 = bucket(&chapter, &sim);
        assert_ne!(holding_200, plain);

        sim.player.wall.retained_speed = 250.0;
        assert_ne!(bucket(&chapter, &sim), holding_200);
    }

    #[test]
    fn a_wallboost_only_counts_while_it_can_still_happen() {
        let chapter = row_of_rooms();
        let mut sim = Sim::new(&chapter, 0, at(40, 176));
        let plain = bucket(&chapter, &sim);

        sim.player.wall.boost_dir = -1;
        assert_eq!(bucket(&chapter, &sim), plain);

        sim.player.wall.boost_timer = 0.2;
        assert_ne!(bucket(&chapter, &sim), plain);
    }

    #[test]
    fn the_speed_before_a_dash_only_counts_while_the_dash_is_starting() {
        let chapter = row_of_rooms();
        let mut sim = Sim::new(&chapter, 0, at(40, 176));
        let plain = bucket(&chapter, &sim);

        // left over from an old dash, and never read again
        sim.player.dash.speed_before.x = 200.0;
        assert_eq!(bucket(&chapter, &sim), plain);

        // a dash that is about to start keeps this speed if it is faster than the dash
        sim.player.state = State::DashStart;
        let starting_at_200 = bucket(&chapter, &sim);
        sim.player.dash.speed_before.x = 250.0;
        assert_ne!(bucket(&chapter, &sim), starting_at_200);

        // inside one speed bucket it is the same
        sim.player.dash.speed_before.x = 251.0;
        let starting_at_251 = bucket(&chapter, &sim);
        sim.player.dash.speed_before.x = 253.0;
        assert_eq!(bucket(&chapter, &sim), starting_at_251);
    }

    #[test]
    fn two_dashes_frozen_in_one_place_are_told_apart_by_the_speed_they_had() {
        // she presses dash while running at two different speeds. during the freeze her speed
        // reads as nothing either way
        let chapter = row_of_rooms();
        let dash = Input {
            dash: true,
            ..RIGHT
        };
        let dashing_from = |speed: f32| {
            let mut sim = Sim::new(&chapter, 0, at(40, 176));
            sim.player.speed.x = speed;
            crate::sim::step_timer_frame(&mut sim, &chapter, dash);
            sim
        };

        let (slow, fast) = (dashing_from(250.0), dashing_from(300.0));
        assert_eq!(slow.player.state, State::DashStart);
        assert_eq!(slow.player.speed, fast.player.speed);
        assert_ne!(bucket(&chapter, &slow), bucket(&chapter, &fast));
    }

    #[test]
    fn facing_the_other_way_is_a_different_bucket() {
        let chapter = row_of_rooms();
        let mut sim = Sim::new(&chapter, 0, at(40, 176));
        let facing_right = bucket(&chapter, &sim);

        sim.player.facing = -1;
        assert_ne!(bucket(&chapter, &sim), facing_right);
    }

    #[test]
    fn standing_still_stays_in_one_bucket() {
        let chapter = row_of_rooms();
        let mut sim = Sim::new(&chapter, 0, at(40, 176));
        step_chapter(&mut sim, &chapter, NONE);
        let first = bucket(&chapter, &sim);
        step_chapter(&mut sim, &chapter, NONE);
        assert_eq!(bucket(&chapter, &sim), first);
    }

    #[test]
    fn states_that_differ_only_inside_the_pixel_share_a_bucket() {
        let chapter = row_of_rooms();
        let here = Sim::new(&chapter, 0, at(40, 176));
        let mut nudged = here.clone();
        nudged.player.subpixel.x = 0.3;
        let mut faster = here.clone();
        faster.player.speed.x = 30.0;

        assert_eq!(bucket(&chapter, &here), bucket(&chapter, &nudged));
        assert_ne!(bucket(&chapter, &here), bucket(&chapter, &faster));
    }

    #[test]
    fn stamina_that_pays_for_fewer_climb_jumps_is_a_different_bucket() {
        let chapter = row_of_rooms();
        let fresh = Sim::new(&chapter, 0, at(40, 176));
        let mut a_little_used = fresh.clone();
        a_little_used.player.stamina -= 1.0;
        let mut tired = fresh.clone();
        tired.player.stamina = 50.0;

        assert_ne!(bucket(&chapter, &fresh), bucket(&chapter, &tired));
        // 109 still pays for three climb jumps, and so does 82.5
        let mut one_jump_spent = fresh.clone();
        one_jump_spent.player.stamina = 82.5;
        assert_eq!(
            bucket(&chapter, &a_little_used),
            bucket(&chapter, &one_jump_spent)
        );
    }

    #[test]
    fn every_key_has_a_part() {
        assert_eq!(part_of(0), 0);
        assert_eq!(part_of(Key::MAX), PARTS - 1);
        // the top bits pick the part, so the parts are equal runs of keys
        assert_eq!(part_of(Key::MAX / 2), PARTS / 2 - 1);
        assert_eq!(part_of(Key::MAX / 2 + 1), PARTS / 2);
    }

    #[test]
    fn key_parts_hold_keys_like_one_set() {
        let mut keys = KeyParts::new();
        let (low, high) = (7, Key::MAX - 7);

        assert!(!keys.contains(low));
        assert_eq!(keys.len(), 0);
        assert!(keys.insert(low));
        assert!(!keys.insert(low));
        assert!(keys.contains(low));
        assert!(!keys.contains(high));
        assert_eq!(keys.len(), 1);

        // a key is kept in the set of its own part
        assert!(keys.insert(high));
        assert!(keys.parts_mut()[0].contains(&low));
        assert!(keys.parts_mut()[PARTS - 1].contains(&high));
        assert!(!keys.parts_mut()[0].contains(&high));
    }

    #[test]
    fn different_buckets_get_different_keys() {
        let chapter = row_of_rooms();
        let here = Sim::new(&chapter, 0, at(40, 176));
        let there = Sim::new(&chapter, 0, at(41, 176));

        assert_eq!(key(&chapter, &here), key(&chapter, &here.clone()));
        assert_ne!(key(&chapter, &here), key(&chapter, &there));
    }
}
