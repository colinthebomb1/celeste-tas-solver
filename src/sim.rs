use crate::entities::Entities;
use crate::entities::crumble_block::update_crumble_blocks;
use crate::entities::crystal::update_crystals;
use crate::entities::falling_block::update_falling_blocks;
use crate::entities::solid::reset_lift_speeds;
use crate::entities::zipper::update_zippers;
use crate::level::room::{Chapter, Room};
use crate::level::transition::{
    TRANSITION_FRAMES, Transition, before_transition, check_room_edges, finish_transition,
};
use crate::player::state::track_buttons;
use crate::player::{Input, Player, step};

// one frame of the room
pub fn step_room(player: Player, input: Input, room: &Room, entities: &mut Entities) -> Player {
    // entities skip a frame that began frozen, step counts the freeze down
    let frozen = player.freeze_timer > 0.0;
    let mut player = step(player, input, room, entities);

    if !frozen {
        reset_lift_speeds(entities);
        update_crystals(entities, &mut player);
        update_zippers(room, entities, &mut player);
        update_falling_blocks(room, entities, &mut player);
        update_crumble_blocks(entities, &player);
    }

    player
}

// everything that changes as she plays through a chapter
#[derive(Debug, Clone, PartialEq)]
pub struct Sim {
    pub player: Player,
    // index into Chapter::rooms
    pub room: usize,
    pub entities: Entities,
    // the transition if happening, and how many frames of it are left
    transition: Option<(Transition, usize)>,
}

impl Sim {
    pub fn new(chapter: &Chapter, room: usize, player: Player) -> Sim {
        Sim {
            player,
            room,
            entities: chapter.rooms[room].initial.clone(),
            transition: None,
        }
    }

    pub fn in_transition(&self) -> bool {
        self.transition.is_some()
    }

    // the room a transition under way leads to
    pub fn entering(&self) -> Option<usize> {
        self.transition.map(|(transition, _)| transition.to)
    }

    // the game is frozen this frame, which stops the chapter timer
    pub fn frozen(&self) -> bool {
        let playing = !self.player.dead && !self.player.finished && !self.in_transition();
        playing && self.player.freeze_timer > 0.0
    }
}

// one frame of the chapter, which may start or continue a room transition
pub fn step_chapter(sim: &mut Sim, chapter: &Chapter, input: Input) {
    if sim.player.finished {
        return;
    }

    let Some((transition, frames_left)) = sim.transition else {
        sim.player = step_room(
            sim.player,
            input,
            &chapter.rooms[sim.room],
            &mut sim.entities,
        );

        if !sim.player.dead
            && let Some(found) = check_room_edges(&mut sim.player, chapter, sim.room, &sim.entities)
        {
            before_transition(&mut sim.player, found.direction);
            sim.transition = Some((found, TRANSITION_FRAMES));
        }
        return;
    };

    // she doesn't move during a transition, but buttons let go of count as presses afterwards
    track_buttons(&mut sim.player, input);

    if frames_left > 1 {
        sim.transition = Some((transition, frames_left - 1));
    } else {
        finish_transition(&mut sim.player, chapter, &sim.entities, transition);
        sim.room = transition.to;
        sim.entities = chapter.rooms[sim.room].initial.clone();
        sim.transition = None;
    }
}

// one frame on the chapter timer: this input, then nothing pressed through any freeze it starts.
// returns how many frames were frozen
pub fn step_timer_frame(sim: &mut Sim, chapter: &Chapter, input: Input) -> u8 {
    step_chapter(sim, chapter, input);

    let mut frozen_frames = 0;
    while sim.frozen() {
        step_chapter(sim, chapter, Input::default());
        frozen_frames += 1;
    }
    frozen_frames
}

// plays out a room transition she has begun, with nothing pressed, until she can move again.
// gives the frames it took
pub fn sit_through_transition(sim: &mut Sim, chapter: &Chapter) -> usize {
    let mut frames = 0;
    while sim.in_transition() {
        step_chapter(sim, chapter, Input::default());
        frames += 1;
    }
    frames
}

// frames the chapter timer counts while these inputs play
pub fn timer_frames(chapter: &Chapter, start: &Sim, inputs: &[Input]) -> usize {
    let mut sim = start.clone();
    let mut frames = 0;

    for &input in inputs {
        if !sim.frozen() {
            frames += 1;
        }
        step_chapter(&mut sim, chapter, input);
    }

    frames
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::Crystal;
    use crate::fixtures::at;
    use crate::geom::IVec2;

    const RIGHT: Input = Input {
        move_x: 1,
        move_y: 0,
        jump: false,
        jump2: false,
        dash: false,
        grab: false,
        demodash: false,
    };

    // two rooms side by side, each 88 px wide with a floor whose top is y = 176
    fn two_rooms() -> Chapter {
        let tiles = format!("{}11111111111", "00000000000\n".repeat(22));
        let room = |x: i32| Room::from_tiles(IVec2 { x, y: 0 }, &tiles);
        Chapter {
            rooms: vec![room(0), room(88)],
        }
    }

    const DASH: Input = Input {
        dash: true,
        ..RIGHT
    };
    const DASH_FREEZE_FRAMES: usize = 3;

    #[test]
    fn the_timer_counts_every_frame_of_running() {
        let chapter = two_rooms();
        let start = Sim::new(&chapter, 0, at(20, 176));
        assert_eq!(timer_frames(&chapter, &start, &[RIGHT; 10]), 10);
    }

    #[test]
    fn the_timer_stops_for_the_freeze_at_the_start_of_a_dash() {
        let chapter = two_rooms();
        let start = Sim::new(&chapter, 0, at(20, 176));

        // the press counts, the freeze after it doesn't
        assert_eq!(timer_frames(&chapter, &start, &[DASH]), 1);
        assert_eq!(
            timer_frames(&chapter, &start, &[DASH; 1 + DASH_FREEZE_FRAMES]),
            1
        );
        assert_eq!(
            timer_frames(&chapter, &start, &[DASH; 2 + DASH_FREEZE_FRAMES]),
            2
        );
    }

    #[test]
    fn the_timer_runs_through_a_transition() {
        let chapter = two_rooms();
        let sim = at_the_start_of_a_transition(&chapter);
        assert_eq!(
            timer_frames(&chapter, &sim, &[RIGHT; TRANSITION_FRAMES]),
            TRANSITION_FRAMES
        );
    }

    #[test]
    fn a_timer_frame_of_running_is_one_frame() {
        let chapter = two_rooms();
        let mut sim = Sim::new(&chapter, 0, at(20, 176));
        let mut one_step = sim.clone();

        assert_eq!(step_timer_frame(&mut sim, &chapter, RIGHT), 0);
        step_chapter(&mut one_step, &chapter, RIGHT);
        assert_eq!(sim, one_step);
    }

    #[test]
    fn a_timer_frame_of_dashing_plays_out_the_freeze() {
        let chapter = two_rooms();
        let mut sim = Sim::new(&chapter, 0, at(20, 176));

        let frozen_frames = step_timer_frame(&mut sim, &chapter, DASH);
        assert_eq!(frozen_frames as usize, DASH_FREEZE_FRAMES);
        assert!(!sim.frozen());

        // the same as pressing dash and then nothing until the freeze is over
        let mut by_hand = Sim::new(&chapter, 0, at(20, 176));
        step_chapter(&mut by_hand, &chapter, DASH);
        for _ in 0..DASH_FREEZE_FRAMES {
            assert!(by_hand.frozen());
            step_chapter(&mut by_hand, &chapter, Input::default());
        }
        assert_eq!(sim, by_hand);
    }

    #[test]
    fn nothing_is_frozen_once_she_is_dead() {
        let chapter = two_rooms();
        let mut sim = Sim::new(&chapter, 0, at(20, 176));
        sim.player.freeze_timer = 0.05;
        assert!(sim.frozen());

        // a dead player's freeze never counts down, so it must not hold a timer frame open
        sim.player.dead = true;
        assert!(!sim.frozen());
        assert_eq!(step_timer_frame(&mut sim, &chapter, RIGHT), 0);
    }

    // she runs right from near the first room's edge until a transition starts
    fn at_the_start_of_a_transition(chapter: &Chapter) -> Sim {
        let mut sim = Sim::new(chapter, 0, at(80, 176));
        for _ in 0..30 {
            if sim.in_transition() {
                return sim;
            }
            step_chapter(&mut sim, chapter, RIGHT);
        }
        panic!("she never left the room");
    }

    #[test]
    fn stays_in_her_room_until_she_walks_out_of_it() {
        let chapter = two_rooms();
        let mut sim = Sim::new(&chapter, 0, at(40, 176));
        step_chapter(&mut sim, &chapter, RIGHT);
        assert!(!sim.in_transition());
        assert_eq!(sim.entering(), None);
        assert_eq!(sim.room, 0);
    }

    #[test]
    fn a_transition_knows_the_room_it_leads_to() {
        let chapter = two_rooms();
        let sim = at_the_start_of_a_transition(&chapter);
        assert_eq!(sim.entering(), Some(1));
    }

    #[test]
    fn a_transition_holds_her_still_for_its_frames_then_puts_her_in_the_next_room() {
        let chapter = two_rooms();
        let mut sim = at_the_start_of_a_transition(&chapter);
        let before = sim.player.position;

        for _ in 0..TRANSITION_FRAMES - 1 {
            step_chapter(&mut sim, &chapter, RIGHT);
            assert!(sim.in_transition());
            assert_eq!(sim.room, 0);
            assert_eq!(sim.player.position, before);
        }

        step_chapter(&mut sim, &chapter, RIGHT);
        assert!(!sim.in_transition());
        assert_eq!(sim.room, 1);
        // 4 px inside the new room
        assert_eq!(sim.player.position, IVec2 { x: 92, y: 176 });
    }

    #[test]
    fn an_edge_with_no_room_past_it_holds_her_in() {
        let chapter = two_rooms();
        let left = Input {
            move_x: -1,
            ..RIGHT
        };
        let mut sim = Sim::new(&chapter, 0, at(10, 176));
        for _ in 0..30 {
            step_chapter(&mut sim, &chapter, left);
        }

        // her hitbox is 8 px wide, so its left side is on the room's edge.
        // the edge is not a wall: her speed builds up again until she next crosses it
        for _ in 0..10 {
            step_chapter(&mut sim, &chapter, left);
            assert!(!sim.in_transition());
            assert_eq!(sim.room, 0);
            assert_eq!(sim.player.position.x, 4);
        }
    }

    #[test]
    fn nothing_changes_after_she_finishes_the_chapter() {
        let mut chapter = two_rooms();
        chapter.rooms[0].finish_trigger = Some(crate::geom::Rect::new(40, 160, 16, 16));
        let mut sim = Sim::new(&chapter, 0, at(48, 176));

        step_chapter(&mut sim, &chapter, RIGHT);
        assert!(sim.player.finished);

        let done = sim.clone();
        step_chapter(&mut sim, &chapter, RIGHT);
        assert_eq!(sim, done);
    }

    #[test]
    fn a_room_starts_fresh_each_time_she_enters() {
        let mut chapter = two_rooms();
        chapter.rooms[1]
            .initial
            .crystals
            .push(Crystal::new(120, 100, false, false));
        let mut sim = at_the_start_of_a_transition(&chapter);

        // whatever happened to the room she left is dropped
        sim.entities
            .crystals
            .push(Crystal::new(40, 100, false, false));
        for _ in 0..TRANSITION_FRAMES {
            step_chapter(&mut sim, &chapter, RIGHT);
        }
        assert_eq!(sim.entities, chapter.rooms[1].initial);
    }

    #[test]
    fn buttons_are_still_read_during_a_transition() {
        let chapter = two_rooms();
        let held = Input {
            jump: true,
            ..RIGHT
        };

        // pressed during the transition and held through it: not a new press afterwards
        let mut sim = at_the_start_of_a_transition(&chapter);
        for _ in 0..TRANSITION_FRAMES + 1 {
            step_chapter(&mut sim, &chapter, held);
        }
        assert!(sim.player.speed.y >= 0.0);

        // let go of before it ends: holding it afterwards is a press, so she jumps
        let mut sim = at_the_start_of_a_transition(&chapter);
        step_chapter(&mut sim, &chapter, held);
        for _ in 0..TRANSITION_FRAMES - 1 {
            step_chapter(&mut sim, &chapter, RIGHT);
        }
        step_chapter(&mut sim, &chapter, held);
        assert!(sim.player.speed.y < 0.0);
    }
}
