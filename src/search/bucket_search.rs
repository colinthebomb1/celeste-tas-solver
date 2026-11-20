use std::collections::HashMap;
use std::collections::hash_map::{DefaultHasher, Entry};
use std::hash::{BuildHasherDefault, Hash, Hasher};

use rayon::prelude::*;

use crate::level::room::Chapter;
use crate::player::collision::on_ground;
use crate::player::constants::{CLIMB_JUMP_COST, DELTA_TIME};
use crate::player::{Input, State};
use crate::search::distance::DistanceMap;
use crate::search::inputs::InputLists;
use crate::sim::{Sim, step_chapter, step_timer_frame};

// position buckets per pixel. any coarser and a slow climb looks like standing still
const POSITION_STEPS_PER_PIXEL: f32 = 8.0;
// speed bucket size in px/s
const SPEED_BUCKET: f32 = 5.0;
// she has 0, 1 or 2 dashes
const DASH_COUNTS: usize = 3;
// fewest states handed to a thread at once
const MIN_RUN: usize = 16;

// where a search is trying to get to
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    // an index into Chapter::rooms
    Room(usize),
    Finish,
}

// when a search gives up
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_frames: usize,
    // most states carried from one frame to the next
    pub max_states: usize,
    pub cut: Option<Cut>,
    // drops a state that reaches a pixel more than this many frames after the first state
    // to get there with at least as many dashes
    pub max_late: Option<usize>,
    // keeps only this many states each frame, the ones nearest the goal
    pub nearest: Option<usize>,
    // tries every input from every state, to check the rules that skip some
    pub all_inputs: bool,
    // each frame, keeps one of the new states that differ only in where they are inside a pixel
    pub drop_twins: bool,
}

// drops any state that could not reach the goal in time, even on the shortest path at top speed
#[derive(Debug, Clone, Copy)]
pub struct Cut {
    // the frame the goal has to be reached by
    pub frames: usize,
    // the fastest she is assumed to travel, in px/s
    pub top_speed: f32,
}

impl Cut {
    // fewest frames it takes to cover this many pixels
    fn frames_for(self, pixels: u32) -> usize {
        (pixels as f32 / (self.top_speed * DELTA_TIME)).ceil() as usize
    }

    // whether a state this far from the goal after this many frames can no longer make it
    fn too_late(self, frame: usize, to_goal: Option<u32>) -> bool {
        match to_goal {
            Some(pixels) => frame + self.frames_for(pixels) > self.frames,
            None => true,
        }
    }
}

// what a search found, and how much work it did
#[derive(Debug, Clone)]
pub struct Report {
    // the fastest inputs found that reach the goal
    pub inputs: Option<Vec<Input>>,
    // how many states were alive after each frame
    pub states_per_frame: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Bucket {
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
}

fn frames(seconds: f32) -> i32 {
    (seconds / DELTA_TIME).round() as i32
}

fn bucket(chapter: &Chapter, sim: &Sim) -> Bucket {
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
    let exact_x = player.position.x as f32 + player.subpixel.x;
    let exact_y = player.position.y as f32 + player.subpixel.y;

    Bucket {
        room: sim.room,
        x: (exact_x * POSITION_STEPS_PER_PIXEL).floor() as i32,
        y: (exact_y * POSITION_STEPS_PER_PIXEL).floor() as i32,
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
    }
}

// the fingerprint shared by states that differ only in where they are inside a pixel
fn twin(bucket: &Bucket, sim: &Sim) -> u64 {
    fingerprint(&Bucket {
        x: sim.player.position.x,
        y: sim.player.position.y,
        ..*bucket
    })
}

// how a state was reached: the link of the state before it, and the input pressed
#[derive(Debug, Clone, Copy, PartialEq)]
struct Link {
    parent: Option<usize>,
    input: Input,
    // frames of freeze after the input, with nothing pressed
    frozen_frames: u8,
}

fn route_to(links: &[Link], last: Link) -> Vec<Input> {
    let mut inputs = Vec::new();
    let mut link = Some(last);

    // built backwards, so each link's freeze goes in before its input
    while let Some(Link {
        parent,
        input,
        frozen_frames,
    }) = link
    {
        inputs.extend(std::iter::repeat_n(
            Input::default(),
            frozen_frames as usize,
        ));
        inputs.push(input);
        link = parent.map(|index| links[index]);
    }

    inputs.reverse();
    inputs
}

// a quick hash for maps whose keys are one number
#[derive(Default)]
struct OneNumber(u64);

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

type NumberMap<V> = HashMap<u64, V, BuildHasherDefault<OneNumber>>;

// a bucket boiled down to one number. two sharing a number is possible but very unlikely
fn fingerprint(bucket: &Bucket) -> u64 {
    let mut hasher = DefaultHasher::new();
    bucket.hash(&mut hasher);
    hasher.finish()
}

fn pixel_key(sim: &Sim) -> u64 {
    let position = sim.player.position;
    ((position.x as u32 as u64) << 32) | position.y as u32 as u64
}

// the frame each pixel was first reached on, for each number of dashes left
type FirstArrivals = NumberMap<[Option<usize>; DASH_COUNTS]>;

// notes that a state is here on this frame. returns how many frames ago the first state
// with at least as many dashes was
fn frames_behind(first_at: &mut FirstArrivals, sim: &Sim, frame: usize) -> usize {
    let dashes = (sim.player.dashes as usize).min(DASH_COUNTS - 1);
    let first = first_at.entry(pixel_key(sim)).or_default();

    first[dashes].get_or_insert(frame);
    let earliest = first[dashes..].iter().flatten().min();
    frame - earliest.copied().unwrap_or(frame)
}

fn pixels_to_goal(distances: &Option<DistanceMap>, sim: &Sim) -> Option<u32> {
    distances.as_ref()?.to_goal(sim.player.position)
}

// keeps the states nearest the goal, up to this many
fn keep_nearest(states: &mut Vec<(Sim, Link)>, most: usize, distances: &Option<DistanceMap>) {
    if states.len() <= most {
        return;
    }

    // a place with no way to the goal sorts last
    states.select_nth_unstable_by_key(most, |(sim, _)| {
        pixels_to_goal(distances, sim).unwrap_or(u32::MAX)
    });
    states.truncate(most);
}

// a state one input on from a living one, before the search has decided whether to keep it
struct Candidate {
    sim: Sim,
    link: Link,
    // of its bucket, and of the bucket it shares with its twins
    fingerprint: u64,
    twin: u64,
    // about to dash and not moving yet, which is not the same as being behind
    held_still: bool,
}

// what stepping a run of states leads to
#[derive(Default)]
struct Expanded {
    candidates: Vec<Candidate>,
    // the first step that reached the goal
    reached_goal: Option<Link>,
}

// what every thread reads while stepping states. none of it changes during a frame
#[derive(Clone, Copy)]
struct Step<'a> {
    chapter: &'a Chapter,
    limits: Limits,
    distances: &'a Option<DistanceMap>,
    stop_at: Option<Goal>,
    frame: usize,
}

impl Step<'_> {
    // steps each state by each input worth trying, in order, stopping if one reaches the goal
    fn expand(self, lists: &mut InputLists, states: &[(Sim, Option<usize>)]) -> Expanded {
        let mut expanded = Expanded::default();

        for (sim, parent) in states {
            let inputs = if self.limits.all_inputs {
                lists.all()
            } else {
                lists.worth_trying(self.chapter, sim)
            };
            let siblings = expanded.candidates.len();

            for &input in inputs {
                let mut after = sim.clone();
                let frozen_frames = step_timer_frame(&mut after, self.chapter, input);
                let link = Link {
                    parent: *parent,
                    input,
                    frozen_frames,
                };

                let reached = if after.player.finished {
                    Some(Goal::Finish)
                } else {
                    after.entering().map(Goal::Room)
                };
                if reached.is_some() && reached == self.stop_at {
                    expanded.reached_goal = Some(link);
                    return expanded;
                }

                // dead, or out by a way that is not the goal
                if reached.is_some() || after.player.dead {
                    continue;
                }

                let too_late = self.limits.cut.is_some_and(|cut| {
                    cut.too_late(self.frame, pixels_to_goal(self.distances, &after))
                });
                if too_late {
                    continue;
                }

                // only the first input from a state to reach a bucket can be kept
                let bucket = bucket(self.chapter, &after);
                let fingerprint = fingerprint(&bucket);
                let repeat = expanded.candidates[siblings..]
                    .iter()
                    .any(|sibling| sibling.fingerprint == fingerprint);
                if repeat {
                    continue;
                }

                let held_still = after.player.state == State::DashStart;
                let twin = twin(&bucket, &after);
                expanded.candidates.push(Candidate {
                    sim: after,
                    link,
                    fingerprint,
                    twin,
                    held_still,
                });
            }
        }

        expanded
    }
}

// the states a search is carrying, and every bucket it has been in
struct Frontier {
    limits: Limits,
    // pixels to the goal from each place. only made when a limit uses it
    distances: Option<DistanceMap>,
    // the frame each bucket was first reached on, by the bucket's fingerprint
    seen: NumberMap<usize>,
    links: Vec<Link>,
    // each state alive, with the link that reached it
    alive: Vec<(Sim, Option<usize>)>,
    first_at: FirstArrivals,
}

impl Frontier {
    fn new(chapter: &Chapter, start: &Sim, goal: Goal, limits: Limits) -> Frontier {
        let uses_distances = limits.cut.is_some() || limits.nearest.is_some();

        Frontier {
            limits,
            distances: uses_distances.then(|| DistanceMap::new(chapter, start.room, goal)),
            seen: NumberMap::from_iter([(fingerprint(&bucket(chapter, start)), 0)]),
            links: Vec::new(),
            alive: vec![(start.clone(), None)],
            first_at: FirstArrivals::default(),
        }
    }

    // steps every state alive by every input. returns the route of the first to reach stop_at,
    // and what became of the states like the one being watched
    fn advance(
        &mut self,
        chapter: &Chapter,
        stop_at: Option<Goal>,
        frame: usize,
        watch: Option<u64>,
    ) -> (Option<Vec<Input>>, Fate) {
        let step = Step {
            chapter,
            limits: self.limits,
            distances: &self.distances,
            stop_at,
            frame,
        };

        // each thread steps a run of states. the runs come back in order, so the result is the same
        let run = (self.alive.len() / (rayon::current_num_threads() * 4)).max(MIN_RUN);
        let runs: Vec<Expanded> = self
            .alive
            .par_chunks(run)
            .map_init(InputLists::new, |lists, states| step.expand(lists, states))
            .collect();

        if let Some(link) = runs.iter().find_map(|run| run.reached_goal) {
            return (Some(route_to(&self.links, link)), Fate::NotReached);
        }

        // the furthest any state like the watched one gets, and the ones still in the running
        let mut fate = Fate::NotReached;
        let mut like_her: Vec<Link> = Vec::new();

        // where each candidate still in the running is: its run, and its place in that run
        let mut picks: Vec<(usize, usize)> = Vec::new();
        let mut twins = NumberMap::default();
        for (run, expanded) in runs.iter().enumerate() {
            for (index, candidate) in expanded.candidates.iter().enumerate() {
                let watched = watch == Some(candidate.twin);

                if !candidate.held_still {
                    let behind = frames_behind(&mut self.first_at, &candidate.sim, frame);
                    if self.limits.max_late.is_some_and(|most| behind > most) {
                        if watched {
                            fate = fate.max(Fate::Late);
                        }
                        continue;
                    }
                }

                match self.seen.entry(candidate.fingerprint) {
                    Entry::Occupied(first) => {
                        if watched && *first.get() < frame {
                            fate = fate.max(Fate::ReachedSooner);
                        }
                    }
                    Entry::Vacant(unseen) => {
                        unseen.insert(frame);
                        if self.limits.drop_twins && twins.insert(candidate.twin, ()).is_some() {
                            continue;
                        }

                        picks.push((run, index));
                        if watched {
                            like_her.push(candidate.link);
                        }
                    }
                }
            }
        }

        let mut next: Vec<(Sim, Link)> = picks
            .iter()
            .map(|&(run, index)| {
                let candidate = &runs[run].candidates[index];
                (candidate.sim.clone(), candidate.link)
            })
            .collect();
        if let Some(most) = self.limits.nearest {
            keep_nearest(&mut next, most, &self.distances);

            let before = like_her.len();
            like_her.retain(|link| next.iter().any(|(_, kept)| kept == link));
            if before > 0 && like_her.is_empty() {
                fate = fate.max(Fate::TooFar);
            }
        }
        if !like_her.is_empty() {
            fate = Fate::Kept;
        }

        // only the states kept get a link
        self.alive.clear();
        for (sim, link) in next {
            self.links.push(link);
            self.alive.push((sim, Some(self.links.len() - 1)));
        }
        (None, fate)
    }

    fn can_go_on(&self) -> bool {
        !self.alive.is_empty() && self.alive.len() <= self.limits.max_states
    }
}

// tries every input one frame at a time. a state is dropped if its bucket was reached before.
// frames are the chapter timer's, so the freeze at the start of a dash costs nothing
pub fn bucket_search(chapter: &Chapter, start: &Sim, goal: Goal, limits: Limits) -> Report {
    let mut frontier = Frontier::new(chapter, start, goal, limits);
    let mut states_per_frame = Vec::new();

    for frame in 1..=limits.max_frames {
        let (found, _) = frontier.advance(chapter, Some(goal), frame, None);
        states_per_frame.push(frontier.alive.len());

        if found.is_some() || !frontier.can_go_on() {
            return Report {
                inputs: found,
                states_per_frame,
            };
        }
    }

    Report {
        inputs: None,
        states_per_frame,
    }
}

// what the search did, on one frame, with the states like a known route's. the order is how
// far they got before being dropped
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fate {
    // nothing the search stepped led to where she is
    NotReached,
    // dropped for arriving too long after another state
    Late,
    // the search was in her bucket on an earlier frame, so it is ahead of her
    ReachedSooner,
    // dropped by the cap, as too far from the goal
    TooFar,
    Kept,
}

// plays a known route beside the search and says, for each frame, what the search did with her.
// she is put back whenever she is dropped, so every frame is judged on its own
pub fn trace_route(
    chapter: &Chapter,
    start: &Sim,
    route: &[Input],
    goal: Goal,
    limits: Limits,
) -> Vec<Fate> {
    let mut frontier = Frontier::new(chapter, start, goal, limits);
    let mut on_route = start.clone();
    let mut inputs = route.iter().copied();
    let mut fates = Vec::new();

    for frame in 1..=limits.max_frames {
        let Some(input) = inputs.next() else {
            break;
        };
        step_chapter(&mut on_route, chapter, input);
        // the route presses what it likes during a freeze
        while on_route.frozen()
            && let Some(input) = inputs.next()
        {
            step_chapter(&mut on_route, chapter, input);
        }

        let over = on_route.player.dead || on_route.player.finished || on_route.in_transition();
        if over {
            break;
        }

        let her_bucket = bucket(chapter, &on_route);
        let like_her = twin(&her_bucket, &on_route);
        let (_, fate) = frontier.advance(chapter, None, frame, Some(like_her));
        fates.push(fate);

        if fate != Fate::Kept {
            frontier
                .seen
                .entry(fingerprint(&her_bucket))
                .or_insert(frame);
            frontier.alive.push((on_route.clone(), None));
        }
        if !frontier.can_go_on() {
            break;
        }
    }

    fates
}

// the new states each input leads to, in the order the search would keep them
fn new_states(chapter: &Chapter, sim: &Sim, inputs: &[Input]) -> Vec<(Bucket, Sim)> {
    let mut found: Vec<(Bucket, Sim)> = Vec::new();
    for &input in inputs {
        let mut after = sim.clone();
        step_timer_frame(&mut after, chapter, input);
        let bucket = bucket(chapter, &after);
        if !found.iter().any(|(seen, _)| *seen == bucket) {
            found.push((bucket, after));
        }
    }
    found
}

// runs a search and checks, for every state it carries, that the inputs the rules skip lead
// nowhere the kept ones don't. gives how many states it checked, or the first one the rules fail
pub fn check_input_rules(
    chapter: &Chapter,
    start: &Sim,
    goal: Goal,
    limits: Limits,
) -> Result<usize, String> {
    let mut frontier = Frontier::new(chapter, start, goal, limits);
    let mut lists = InputLists::new();
    let mut checked = 0;

    for frame in 1..=limits.max_frames {
        for (sim, _) in &frontier.alive {
            let every = new_states(chapter, sim, lists.all());
            let chosen = lists.worth_trying(chapter, sim).to_vec();
            if new_states(chapter, sim, &chosen) != every {
                return Err(format!(
                    "frame {frame}: the rules lose a state from {:?}",
                    sim.player
                ));
            }
            checked += 1;
        }

        frontier.advance(chapter, None, frame, None);
        if !frontier.can_go_on() {
            break;
        }
    }

    Ok(checked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::at;
    use crate::geom::{IVec2, Rect};
    use crate::level::room::Room;
    use crate::search::{Outcome, play};
    use crate::sim::timer_frames;

    const NONE: Input = Input {
        move_x: 0,
        move_y: 0,
        jump: false,
        jump2: false,
        dash: false,
        grab: false,
        demodash: false,
    };
    const RIGHT: Input = Input { move_x: 1, ..NONE };
    const LIMITS: Limits = Limits {
        max_frames: 30,
        max_states: 1_000_000,
        cut: None,
        max_late: None,
        nearest: None,
        all_inputs: false,
        drop_twins: false,
    };

    // 88 px wide, with a floor whose top is y = 176
    fn floor_room_at(x: i32) -> Room {
        let tiles = format!("{}11111111111", "00000000000\n".repeat(22));
        Room::from_tiles(IVec2 { x, y: 0 }, &tiles)
    }

    // the frame on the chapter timer a search found its route on
    fn frames_taken(report: &Report) -> usize {
        assert!(report.inputs.is_some(), "no route found");
        report.states_per_frame.len()
    }

    // three rooms in a row
    fn row_of_rooms() -> Chapter {
        Chapter {
            rooms: vec![floor_room_at(0), floor_room_at(88), floor_room_at(176)],
        }
    }

    #[test]
    fn it_finds_a_route_that_really_reaches_the_room() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(80, 176));
        let report = bucket_search(&chapter, &start, Goal::Room(1), LIMITS);

        let inputs = report.inputs.expect("no route found");
        assert_eq!(
            play(&chapter, &start, &inputs),
            Outcome::LeftRoom {
                frames: inputs.len(),
                to: 1
            }
        );
    }

    #[test]
    fn it_is_at_least_as_fast_as_running() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(80, 176));
        let Outcome::LeftRoom {
            frames: running, ..
        } = play(&chapter, &start, &[RIGHT; 60])
        else {
            panic!("running should get her out");
        };

        let report = bucket_search(&chapter, &start, Goal::Room(1), LIMITS);
        assert!(report.inputs.expect("no route found").len() <= running);
    }

    #[test]
    fn it_only_stops_at_the_room_it_was_asked_for() {
        // she starts in the middle room, 6 px from the left one and 76 px from the right one
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 1, at(98, 176));
        let report = bucket_search(&chapter, &start, Goal::Room(0), LIMITS);

        let inputs = report.inputs.expect("no route found");
        assert!(matches!(
            play(&chapter, &start, &inputs),
            Outcome::LeftRoom { to: 0, .. }
        ));
    }

    #[test]
    fn it_can_aim_for_the_finish_trigger() {
        let mut chapter = row_of_rooms();
        chapter.rooms[0].finish_trigger = Some(Rect::new(60, 160, 16, 16));
        let start = Sim::new(&chapter, 0, at(50, 176));
        let report = bucket_search(&chapter, &start, Goal::Finish, LIMITS);

        let inputs = report.inputs.expect("no route found");
        assert_eq!(
            play(&chapter, &start, &inputs),
            Outcome::Finished {
                frames: inputs.len()
            }
        );
    }

    #[test]
    fn it_gives_up_when_it_runs_out_of_frames() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(40, 176));
        let limits = Limits {
            max_frames: 3,
            ..LIMITS
        };
        let report = bucket_search(&chapter, &start, Goal::Room(1), limits);

        assert!(report.inputs.is_none());
        assert_eq!(report.states_per_frame.len(), 3);
    }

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
    fn the_search_keeps_up_with_a_route_it_could_have_found() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(40, 176));
        let fates = trace_route(&chapter, &start, &[RIGHT; 5], Goal::Room(1), LIMITS);

        assert_eq!(fates, vec![Fate::Kept; 5]);
    }

    #[test]
    fn the_search_is_ahead_of_a_route_that_wastes_frames() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(40, 176));
        let dawdling = [vec![NONE; 2], vec![RIGHT; 3]].concat();
        let fates = trace_route(&chapter, &start, &dawdling, Goal::Room(1), LIMITS);

        // the search made the same moves two frames sooner, so it never needs her
        assert_eq!(fates[0], Fate::ReachedSooner);
        assert!(
            fates.iter().all(|fate| *fate >= Fate::ReachedSooner),
            "{fates:?}"
        );
    }

    #[test]
    fn following_stops_when_the_route_leaves_the_room() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(80, 176));
        let Outcome::LeftRoom { frames, .. } = play(&chapter, &start, &[RIGHT; 60]) else {
            panic!("running should get her out");
        };

        let fates = trace_route(&chapter, &start, &[RIGHT; 60], Goal::Room(1), LIMITS);
        assert_eq!(fates.len(), frames - 1);
    }

    #[test]
    fn following_stops_at_the_frame_limit() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(40, 176));
        let limits = Limits {
            max_frames: 3,
            ..LIMITS
        };
        assert_eq!(
            trace_route(&chapter, &start, &[RIGHT; 5], Goal::Room(1), limits).len(),
            3
        );
    }

    fn cut(frames: usize) -> Limits {
        Limits {
            cut: Some(Cut {
                frames,
                top_speed: 480.0,
            }),
            ..LIMITS
        }
    }

    #[test]
    fn top_speed_sets_how_many_frames_a_distance_takes() {
        // 480 px/s is 8 px a frame
        let cut = Cut {
            frames: 10,
            top_speed: 480.0,
        };
        assert_eq!(cut.frames_for(0), 0);
        assert_eq!(cut.frames_for(8), 1);
        assert_eq!(cut.frames_for(9), 2);

        assert!(!cut.too_late(8, Some(16)));
        assert!(cut.too_late(9, Some(16)));
        assert!(cut.too_late(1, None));
    }

    #[test]
    fn a_cut_the_best_route_fits_inside_finds_the_same_route() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(80, 176));
        let free = bucket_search(&chapter, &start, Goal::Room(1), LIMITS);

        let with_cut = bucket_search(&chapter, &start, Goal::Room(1), cut(frames_taken(&free)));
        assert_eq!(with_cut.inputs, free.inputs);
    }

    #[test]
    fn a_cut_carries_fewer_states() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(80, 176));
        let free = bucket_search(&chapter, &start, Goal::Room(1), LIMITS);

        // at 2 px a frame, anything still far from the exit near the end is too late
        let slow = Limits {
            cut: Some(Cut {
                frames: frames_taken(&free),
                top_speed: 120.0,
            }),
            ..LIMITS
        };
        let with_cut = bucket_search(&chapter, &start, Goal::Room(1), slow);

        let total = |report: &Report| report.states_per_frame.iter().sum::<usize>();
        assert!(total(&with_cut) < total(&free));
    }

    #[test]
    fn a_cut_too_tight_for_any_route_finds_nothing() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(80, 176));
        let free = bucket_search(&chapter, &start, Goal::Room(1), LIMITS);

        let report = bucket_search(
            &chapter,
            &start,
            Goal::Room(1),
            cut(frames_taken(&free) - 1),
        );
        assert!(report.inputs.is_none());
    }

    #[test]
    fn a_state_is_behind_by_the_frames_since_the_first_one_there() {
        let chapter = row_of_rooms();
        let sim = Sim::new(&chapter, 0, at(40, 176));
        let mut first_at = FirstArrivals::default();

        assert_eq!(frames_behind(&mut first_at, &sim, 3), 0);
        assert_eq!(frames_behind(&mut first_at, &sim, 3), 0);
        assert_eq!(frames_behind(&mut first_at, &sim, 7), 4);
    }

    #[test]
    fn a_state_is_not_behind_one_that_had_fewer_dashes() {
        let chapter = row_of_rooms();
        let with_dash = Sim::new(&chapter, 0, at(40, 176));
        let mut without = with_dash.clone();
        without.player.dashes = 0;
        let mut first_at = FirstArrivals::default();

        // the first one here had used its dash, so a later one that still has it is not behind
        assert_eq!(frames_behind(&mut first_at, &without, 2), 0);
        assert_eq!(frames_behind(&mut first_at, &with_dash, 6), 0);
        // and from then on a dashless one is behind the earlier of the two
        assert_eq!(frames_behind(&mut first_at, &without, 9), 7);
    }

    #[test]
    fn dropping_late_states_still_finds_the_route_with_fewer_states() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(56, 176));
        let free = bucket_search(&chapter, &start, Goal::Room(1), LIMITS);
        let strict = Limits {
            max_late: Some(0),
            ..LIMITS
        };
        let pruned = bucket_search(&chapter, &start, Goal::Room(1), strict);

        let total = |report: &Report| report.states_per_frame.iter().sum::<usize>();
        assert_eq!(frames_taken(&pruned), frames_taken(&free));
        assert!(total(&pruned) < total(&free));
    }

    #[test]
    fn keeping_the_nearest_drops_the_ones_furthest_from_the_goal() {
        let chapter = row_of_rooms();
        let distances = Some(DistanceMap::new(&chapter, 0, Goal::Room(1)));
        let link = Link {
            parent: None,
            input: NONE,
            frozen_frames: 0,
        };
        let mut states: Vec<(Sim, Link)> = [20, 70, 40, 60]
            .into_iter()
            .map(|x| (Sim::new(&chapter, 0, at(x, 176)), link))
            .collect();

        keep_nearest(&mut states, 2, &distances);
        let mut kept: Vec<i32> = states
            .iter()
            .map(|(sim, _)| sim.player.position.x)
            .collect();
        kept.sort();
        assert_eq!(kept, vec![60, 70]);
    }

    #[test]
    fn the_search_never_carries_more_than_it_is_told_to_keep() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(80, 176));
        let narrow = Limits {
            nearest: Some(50),
            ..LIMITS
        };
        let report = bucket_search(&chapter, &start, Goal::Room(1), narrow);

        assert!(report.inputs.is_some());
        assert!(report.states_per_frame.iter().all(|&states| states <= 50));
    }

    #[test]
    fn a_dash_is_not_dropped_as_late_before_it_starts_moving() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(20, 176));
        let dash = Input {
            dash: true,
            ..RIGHT
        };
        let strict = Limits {
            max_late: Some(0),
            ..LIMITS
        };

        // the press, 3 frames of freeze the timer skips, and 4 more
        let fates = trace_route(&chapter, &start, &[dash; 8], Goal::Room(1), strict);
        assert_eq!(fates, vec![Fate::Kept; 5]);

        // after standing a frame, the press finds her where she already was
        let stood_first = [vec![NONE], vec![dash; 4]].concat();
        let fates = trace_route(&chapter, &start, &stood_first, Goal::Room(1), strict);
        assert_eq!(fates[1], Fate::Kept);
    }

    #[test]
    fn a_route_with_a_dash_takes_the_frames_the_chapter_timer_counts() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(56, 176));
        let report = bucket_search(&chapter, &start, Goal::Room(1), LIMITS);
        let frames = frames_taken(&report);
        let inputs = report.inputs.expect("no route found");

        // from here dashing is fastest, and its freeze is in the route but not in the count
        assert!(inputs.iter().any(|input| input.dash || input.demodash));
        assert_eq!(timer_frames(&chapter, &start, &inputs), frames);
        assert!(inputs.len() > frames);
        assert_eq!(
            play(&chapter, &start, &inputs),
            Outcome::LeftRoom {
                frames: inputs.len(),
                to: 1
            }
        );
    }

    #[test]
    fn the_search_takes_a_dash_that_saves_timer_frames_but_not_inputs() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(56, 176));
        let report = bucket_search(&chapter, &start, Goal::Room(1), LIMITS);
        let found = report.inputs.expect("no route found");

        // running takes fewer inputs than the dash and its freeze, and more of the timer
        let running = [RIGHT; 60];
        let Outcome::LeftRoom { frames: run, .. } = play(&chapter, &start, &running) else {
            panic!("running should get her out");
        };
        let run_timer = timer_frames(&chapter, &start, &running[..run]);
        assert!(timer_frames(&chapter, &start, &found) < run_timer);
    }

    #[test]
    fn different_buckets_get_different_fingerprints() {
        let chapter = row_of_rooms();
        let here = Sim::new(&chapter, 0, at(40, 176));
        let there = Sim::new(&chapter, 0, at(41, 176));

        let print = |sim: &Sim| fingerprint(&bucket(&chapter, sim));
        assert_eq!(print(&here), print(&here.clone()));
        assert_ne!(print(&here), print(&there));
    }

    // a floor with a pit in it, a wall to climb on the right and a low ceiling on the left
    fn playground() -> Chapter {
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

    #[test]
    fn the_inputs_the_rules_skip_never_lead_anywhere_new() {
        let chapter = playground();
        let start = Sim::new(&chapter, 0, at(12, 64));
        let limits = Limits {
            max_frames: 40,
            nearest: Some(120),
            drop_twins: true,
            ..LIMITS
        };

        // the goal can't be reached, so the search just spreads out
        let checked = check_input_rules(&chapter, &start, Goal::Finish, limits);
        assert!(
            checked.as_ref().is_ok_and(|&states| states > 2_000),
            "{checked:?}"
        );
    }

    #[test]
    fn skipping_inputs_finds_the_same_route_with_the_same_states() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(80, 176));
        let every_input = Limits {
            all_inputs: true,
            ..LIMITS
        };

        let skipping = bucket_search(&chapter, &start, Goal::Room(1), LIMITS);
        let trying_all = bucket_search(&chapter, &start, Goal::Room(1), every_input);
        assert_eq!(skipping.inputs, trying_all.inputs);
        assert_eq!(skipping.states_per_frame, trying_all.states_per_frame);
    }

    #[test]
    fn the_number_of_threads_does_not_change_what_is_found() {
        let chapter = playground();
        let start = Sim::new(&chapter, 0, at(12, 64));
        let limits = Limits {
            max_frames: 25,
            nearest: Some(300),
            drop_twins: true,
            max_late: Some(4),
            ..LIMITS
        };
        // the goal can't be reached, so every frame is searched
        let search = || bucket_search(&chapter, &start, Goal::Finish, limits).states_per_frame;
        let on_threads = |threads: usize| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("could not start the threads")
                .install(search)
        };

        let alone = on_threads(1);
        assert_eq!(alone.len(), 25);
        assert_eq!(on_threads(2), alone);
        assert_eq!(on_threads(7), alone);
    }

    #[test]
    fn states_that_differ_only_inside_the_pixel_are_twins() {
        let chapter = row_of_rooms();
        let here = Sim::new(&chapter, 0, at(40, 176));
        let mut nudged = here.clone();
        nudged.player.subpixel.x = 0.3;
        let mut faster = here.clone();
        faster.player.speed.x = 30.0;

        let twin_of = |sim: &Sim| twin(&bucket(&chapter, sim), sim);
        assert_ne!(bucket(&chapter, &here), bucket(&chapter, &nudged));
        assert_eq!(twin_of(&here), twin_of(&nudged));
        assert_ne!(twin_of(&here), twin_of(&faster));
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
    fn dropping_twins_leaves_one_state_for_each_kind_of_twin() {
        let chapter = playground();
        let start = Sim::new(&chapter, 0, at(12, 64));
        let limits = Limits {
            max_frames: 12,
            nearest: Some(2_000),
            drop_twins: true,
            ..LIMITS
        };
        let mut frontier = Frontier::new(&chapter, &start, Goal::Finish, limits);

        for frame in 1..=limits.max_frames {
            frontier.advance(&chapter, None, frame, None);

            let mut twins: Vec<u64> = frontier
                .alive
                .iter()
                .map(|(sim, _)| twin(&bucket(&chapter, sim), sim))
                .collect();
            let states = twins.len();
            twins.sort();
            twins.dedup();
            assert_eq!(twins.len(), states, "frame {frame} kept two twins");
        }
    }

    #[test]
    fn dropping_twins_carries_fewer_states() {
        let chapter = playground();
        let start = Sim::new(&chapter, 0, at(12, 64));
        let limits = Limits {
            max_frames: 7,
            ..LIMITS
        };
        let without_twins = Limits {
            drop_twins: true,
            ..limits
        };

        let total = |limits| {
            bucket_search(&chapter, &start, Goal::Finish, limits)
                .states_per_frame
                .iter()
                .sum::<usize>()
        };
        assert!(total(without_twins) < total(limits));
    }

    #[test]
    fn the_trace_says_when_the_cap_drops_her_for_being_too_far() {
        // the goal is to the right and she walks left, with room in the cap for one state
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(40, 176));
        let left = Input { move_x: -1, ..NONE };
        let limits = Limits {
            nearest: Some(1),
            ..LIMITS
        };

        let fates = trace_route(&chapter, &start, &[left; 10], Goal::Room(1), limits);
        assert_eq!(fates.last(), Some(&Fate::TooFar), "{fates:?}");
    }

    #[test]
    fn the_trace_says_when_she_is_dropped_as_late() {
        // she stands still for two frames and then walks where others already have
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(40, 176));
        let dawdling = [vec![NONE; 6], vec![RIGHT; 12]].concat();
        let limits = Limits {
            max_frames: 18,
            max_late: Some(2),
            nearest: Some(500),
            ..LIMITS
        };

        let fates = trace_route(&chapter, &start, &dawdling, Goal::Room(1), limits);
        assert!(fates.contains(&Fate::Late), "{fates:?}");
    }
}
