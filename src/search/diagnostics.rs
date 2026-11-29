// ways of watching a search work, to find out why it misses a route or whether its shortcuts
// are safe. none of this changes what a search finds

use crate::geom::IVec2;
use crate::level::room::Chapter;
use crate::player::constants::DELTA_TIME;
use crate::player::{Input, State};
use crate::search::bucket_search::{Frontier, Limits};
use crate::search::distance::DistanceMap;
use crate::search::goal::Goal;
use crate::search::inputs::InputLists;
use crate::search::key::{Bucket, Key, bucket, key};
use crate::sim::{Sim, step_chapter, step_timer_frame};

// what the search did, on one frame, with the state a known route is in
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    // nothing the search stepped led to her bucket
    NotReached,
    // the search was in her bucket on an earlier frame, so it is ahead of her
    ReachedSooner,
    // dropped by the beam, as ranked too low
    TooFar,
    Kept,
}

// one thing about her state that the state the search had in her place did not share
#[derive(Debug, Clone, PartialEq)]
pub struct Difference {
    pub field: &'static str,
    pub hers: String,
    pub theirs: String,
}

// each of these fields of two players that is not the same, as a Difference
macro_rules! differing {
    ($hers:expr, $theirs:expr, $($($field:ident).+),+ $(,)?) => {{
        let mut found = Vec::new();
        $(
            if $hers.$($field).+ != $theirs.$($field).+ {
                found.push(Difference {
                    field: stringify!($($field).+),
                    hers: format!("{:?}", $hers.$($field).+),
                    theirs: format!("{:?}", $theirs.$($field).+),
                });
            }
        )+
        found
    }};
}

// everything that is not the same about two states
pub fn differences(hers: &Sim, theirs: &Sim) -> Vec<Difference> {
    let mut found = differing!(
        hers.player,
        theirs.player,
        position.x,
        position.y,
        subpixel.x,
        subpixel.y,
        speed.x,
        speed.y,
        facing,
        state,
        crouching,
        freeze_timer,
        dashes,
        stamina,
        max_fall,
        coyote_timer,
        jump_timer,
        jump_speed,
        auto_jump,
        move_x,
        was_on_ground,
        forced_move,
        forced_move_timer,
        held.jump,
        held.jump2,
        held.dash,
        held.demodash,
        wall.slide_timer,
        wall.slide_dir,
        wall.boost_dir,
        wall.boost_timer,
        wall.retained_speed,
        wall.retention_timer,
        climb.trigger_dir,
        climb.no_move_timer,
        climb.last_move,
        climb.hop_wait,
        climb.hop_speed,
        climb.hop_solid,
        dash.cooldown,
        dash.refill_cooldown,
        dash.dir.x,
        dash.dir.y,
        dash.speed_before.x,
        dash.speed_before.y,
        dash.started_on_ground,
        dash.attack_timer,
        lift.speed.x,
        lift.speed.y,
        lift.last_speed.x,
        lift.last_speed.y,
        lift.timer,
    );

    let other = |field: &'static str, differs: bool| {
        differs.then(|| Difference {
            field,
            hers: String::new(),
            theirs: String::new(),
        })
    };
    found.extend(other("room", hers.room != theirs.room));
    found.extend(other("entities", hers.entities != theirs.entities));
    // a field of the player this list has not been told about
    found.extend(other(
        "something not listed",
        found.is_empty() && hers != theirs,
    ));

    found
}

// one frame of a known route, and what the search did with her on it
#[derive(Debug, Clone, PartialEq)]
pub struct Traced {
    pub fate: Fate,
    // how the state the search had in her place a frame before was unlike hers. she and her
    // stand-in were in the same bucket, so these are things the bucket does not tell apart.
    // empty if the search had her state exactly
    pub stand_in_differed: Vec<Difference>,
    // whether pressing what she pressed, from the stand-in, leads to her bucket
    pub her_input_reaches: bool,
    // whether any input the search tries from the stand-in does
    pub a_tried_input_reaches: bool,
    // her rank, and the worst rank the search carried on from this frame
    pub rank: u32,
    pub worst_carried: Option<u32>,
}

// plays a known route beside the search and says, for each frame of the chapter timer, what
// the search did with her. when the search keeps a state in her bucket, that state stands in
// for her from then on, as it does in a search left alone. when it keeps none, she is put back,
// so every frame is judged on its own
pub fn follow_route(
    chapter: &Chapter,
    start: &Sim,
    route: &[Input],
    goal: Goal,
    limits: Limits,
) -> Vec<Traced> {
    let mut frontier = Frontier::new(chapter, start, goal, limits);
    let mut lists = InputLists::new();
    let mut on_route = start.clone();
    let mut stand_in = start.clone();
    let mut inputs = route.iter().copied();
    let mut traced = Vec::new();

    for _ in 0..limits.max_frames {
        let Some(pressed) = inputs.next() else {
            break;
        };
        let stand_in_differed = differences(&on_route, &stand_in);

        step_chapter(&mut on_route, chapter, pressed);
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

        // the search's frame, a part at a time, to see where her bucket goes
        let her = key(chapter, &on_route);
        let runs = frontier.expand_keeping_twins(chapter);
        let reached = runs.iter().any(|run| run.reaches(her));
        let merged = frontier.merge(runs);
        let merged_in = merged.has(her);
        frontier.carry(chapter, merged);
        let carried = frontier.alive().find(|sim| key(chapter, sim) == her);

        let fate = match (reached, merged_in, carried.is_some()) {
            (_, true, true) => Fate::Kept,
            (_, true, false) => Fate::TooFar,
            (true, false, _) => Fate::ReachedSooner,
            (false, false, _) => Fate::NotReached,
        };

        let leads_to_her = |input: Input| {
            let mut after = stand_in.clone();
            step_timer_frame(&mut after, chapter, input);
            key(chapter, &after) == her
        };
        let tried = lists.worth_trying(chapter, &stand_in).to_vec();
        traced.push(Traced {
            fate,
            stand_in_differed,
            her_input_reaches: leads_to_her(pressed),
            a_tried_input_reaches: tried.into_iter().any(leads_to_her),
            rank: frontier.rank(&on_route),
            worst_carried: frontier.worst_rank(),
        });

        stand_in = carried.unwrap_or(&on_route).clone();
        if fate != Fate::Kept {
            frontier.put_back(chapter, on_route.clone());
        }
        if !frontier.can_go_on() {
            break;
        }
    }

    traced
}

// what the search did with a known route on each frame of the chapter timer
pub fn trace_route(
    chapter: &Chapter,
    start: &Sim,
    route: &[Input],
    goal: Goal,
    limits: Limits,
) -> Vec<Fate> {
    follow_route(chapter, start, route, goal, limits)
        .into_iter()
        .map(|traced| traced.fate)
        .collect()
}

// one state a beam is choosing among
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Placed {
    // states only compete for a share with others of their group
    group: u32,
    // lower is better
    score: u32,
    key: Key,
}

// which of these a beam of `most` keeps. every group gets an equal share of the beam for its
// best, and what is left of the beam goes to the best of the rest whatever their group.
// with one group this is the best `most`. the same score goes by the lower key
fn kept_by_beam(placed: &[Placed], most: usize) -> Vec<bool> {
    let mut kept = vec![false; placed.len()];
    if placed.len() <= most {
        kept.fill(true);
        return kept;
    }

    let mut best_first: Vec<usize> = (0..placed.len()).collect();
    best_first.sort_unstable_by_key(|&index| (placed[index].score, placed[index].key));

    let mut groups: Vec<u32> = placed.iter().map(|state| state.group).collect();
    groups.sort_unstable();
    groups.dedup();
    let share = most / groups.len();

    let mut taken_of = vec![0; groups.len()];
    let mut room_left = most;
    for &index in &best_first {
        let group = groups
            .binary_search(&placed[index].group)
            .expect("every group is listed");
        if taken_of[group] < share {
            taken_of[group] += 1;
            kept[index] = true;
            room_left -= 1;
        }
    }
    for &index in &best_first {
        if room_left == 0 {
            break;
        }
        if !kept[index] {
            kept[index] = true;
            room_left -= 1;
        }
    }

    kept
}

// how many frames ahead the cuts that look ahead place her
const FRAMES_AHEAD: f32 = 8.0;
// sideways speeds this far apart, in px/s, are in different speed classes
const SPEED_CLASS: f32 = 100.0;

fn pixels_to_goal(distances: &DistanceMap, position: IVec2) -> u32 {
    distances.to_goal(position).unwrap_or(u32::MAX)
}

// pixels to the goal from where she is
fn where_she_is(distances: &DistanceMap, sim: &Sim) -> u32 {
    pixels_to_goal(distances, sim.player.position)
}

// pixels to the goal from where her speed would carry her in a few frames, if nothing were
// in the way. where that is nowhere she can be, from where she is
fn where_she_will_be(distances: &DistanceMap, sim: &Sim) -> u32 {
    let player = &sim.player;
    let ahead = |speed: f32| (speed * DELTA_TIME * FRAMES_AHEAD).round() as i32;
    let carried = IVec2 {
        x: player.position.x + ahead(player.speed.x),
        y: player.position.y + ahead(player.speed.y),
    };

    match distances.to_goal(carried) {
        Some(pixels) => pixels,
        None => where_she_is(distances, sim),
    }
}

fn one_group(_: &Sim) -> u32 {
    0
}

// states moving at about the same sideways speed, with the same dashes, doing the same thing
fn by_speed_dashes_and_state(sim: &Sim) -> u32 {
    let player = &sim.player;
    let speed_class = (player.speed.x.abs() / SPEED_CLASS) as u32;
    let state = match player.state {
        State::Normal => 0,
        State::Climb => 1,
        State::DashStart => 2,
        State::Dash { .. } => 3,
    };
    speed_class * 100 + player.dashes as u32 * 10 + state
}

// a way of choosing which states a beam keeps
#[derive(Clone, Copy)]
struct Cut {
    name: &'static str,
    group: fn(&Sim) -> u32,
    score: fn(&DistanceMap, &Sim) -> u32,
}

const CUTS: [Cut; 4] = [
    Cut {
        name: "nearest the goal (as the search cuts now)",
        group: one_group,
        score: where_she_is,
    },
    Cut {
        name: "nearest the goal, with a share for each speed, dashes and state",
        group: by_speed_dashes_and_state,
        score: where_she_is,
    },
    Cut {
        name: "nearest the goal in 8 frames at her speed",
        group: one_group,
        score: where_she_will_be,
    },
    Cut {
        name: "nearest in 8 frames, with a share for each speed, dashes and state",
        group: by_speed_dashes_and_state,
        score: where_she_will_be,
    },
];

// what one way of cutting the beam would have done with a known route
#[derive(Debug, Clone, PartialEq)]
pub struct CutTrial {
    pub name: &'static str,
    // the frames it would have dropped her on
    pub dropped_on: Vec<usize>,
}

// follows a known route beside the search and, on every frame the search's merge keeps her
// bucket, asks of several ways of cutting the beam whether each would have kept it too. the
// search itself goes on cutting the way it does, and she is put back whenever it drops her.
// also gives how many frames were asked about
pub fn try_cuts(
    chapter: &Chapter,
    start: &Sim,
    route: &[Input],
    goal: Goal,
    limits: Limits,
) -> (usize, Vec<CutTrial>) {
    let distances = DistanceMap::new(chapter, start.room, goal);
    let most = limits.beam.unwrap_or(usize::MAX);
    let mut frontier = Frontier::new(chapter, start, goal, limits);
    let mut on_route = start.clone();
    let mut inputs = route.iter().copied();

    let mut asked = 0;
    let mut trials: Vec<CutTrial> = CUTS
        .iter()
        .map(|cut| CutTrial {
            name: cut.name,
            dropped_on: Vec::new(),
        })
        .collect();

    for frame in 1..=limits.max_frames {
        let Some(pressed) = inputs.next() else {
            break;
        };
        step_chapter(&mut on_route, chapter, pressed);
        while on_route.frozen()
            && let Some(input) = inputs.next()
        {
            step_chapter(&mut on_route, chapter, input);
        }
        if on_route.player.dead || on_route.player.finished || on_route.in_transition() {
            break;
        }

        let her = key(chapter, &on_route);
        let runs = frontier.expand_keeping_twins(chapter);
        let merged = frontier.merge(runs);

        if merged.has(her) {
            asked += 1;
            let states = frontier.states_of(chapter, &merged);
            for (cut, trial) in CUTS.iter().zip(&mut trials) {
                let placed: Vec<Placed> = states
                    .iter()
                    .map(|(sim, key)| Placed {
                        group: (cut.group)(sim),
                        score: (cut.score)(&distances, sim),
                        key: *key,
                    })
                    .collect();
                let kept = kept_by_beam(&placed, most);
                let kept_her = states
                    .iter()
                    .zip(kept)
                    .any(|((_, key), kept)| kept && *key == her);
                if !kept_her {
                    trial.dropped_on.push(frame);
                }
            }
        }

        frontier.carry(chapter, merged);
        if !frontier.alive().any(|sim| key(chapter, sim) == her) {
            frontier.put_back(chapter, on_route.clone());
        }
        if !frontier.can_go_on() {
            break;
        }
    }

    (asked, trials)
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
        for sim in frontier.alive() {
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

        frontier.advance(chapter);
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
    use crate::search::fixtures::{LIMITS, NONE, RIGHT, playground, row_of_rooms};
    use crate::search::{Outcome, play};

    fn placed(group: u32, score: u32, key: Key) -> Placed {
        Placed { group, score, key }
    }

    #[test]
    fn with_one_group_a_beam_keeps_the_best() {
        let states = [
            placed(0, 50, 1),
            placed(0, 10, 2),
            placed(0, 40, 3),
            placed(0, 20, 4),
        ];
        assert_eq!(kept_by_beam(&states, 2), [false, true, false, true]);
    }

    #[test]
    fn a_beam_with_room_for_them_all_keeps_them_all() {
        let states = [placed(0, 50, 1), placed(1, 10, 2)];
        assert_eq!(kept_by_beam(&states, 2), [true, true]);
        assert_eq!(kept_by_beam(&states, 9), [true, true]);
    }

    #[test]
    fn the_same_score_goes_by_the_lower_key() {
        let states = [placed(0, 10, 9), placed(0, 10, 3), placed(0, 10, 5)];
        assert_eq!(kept_by_beam(&states, 2), [false, true, true]);
    }

    #[test]
    fn every_group_gets_a_share_for_its_best() {
        // group 1 is behind every state of group 0, and still keeps its best two
        let states = [
            placed(0, 10, 1),
            placed(0, 11, 2),
            placed(0, 12, 3),
            placed(0, 13, 4),
            placed(1, 90, 5),
            placed(1, 91, 6),
            placed(1, 92, 7),
        ];
        assert_eq!(
            kept_by_beam(&states, 4),
            [true, true, false, false, true, true, false]
        );
    }

    #[test]
    fn a_share_a_group_cannot_fill_goes_to_the_best_of_the_rest() {
        // group 1 has one state for its share of two, so group 0 gets a third
        let states = [
            placed(0, 10, 1),
            placed(0, 11, 2),
            placed(0, 12, 3),
            placed(0, 13, 4),
            placed(1, 90, 5),
        ];
        assert_eq!(kept_by_beam(&states, 4), [true, true, true, false, true]);
    }

    #[test]
    fn a_beam_never_keeps_more_than_it_holds() {
        let states: Vec<Placed> = (0..50)
            .map(|number| placed(number % 7, 100 - number, number as Key))
            .collect();
        for most in [1, 3, 7, 20, 49] {
            let kept = kept_by_beam(&states, most);
            assert_eq!(kept.iter().filter(|&&kept| kept).count(), most);
        }
    }

    #[test]
    fn looking_ahead_places_her_where_her_speed_carries_her() {
        let chapter = row_of_rooms();
        let distances = DistanceMap::new(&chapter, 0, Goal::Room(1));
        let still = Sim::new(&chapter, 0, at(20, 176));
        let mut running = still.clone();
        running.player.speed.x = 240.0;

        // 240 px/s for 8 frames is 32 px nearer the room to the right
        assert_eq!(
            where_she_is(&distances, &running),
            where_she_is(&distances, &still)
        );
        assert_eq!(
            where_she_will_be(&distances, &running) + 32,
            where_she_will_be(&distances, &still)
        );
    }

    #[test]
    fn looking_ahead_into_a_wall_places_her_where_she_is() {
        let chapter = row_of_rooms();
        let distances = DistanceMap::new(&chapter, 0, Goal::Room(1));
        let mut falling = Sim::new(&chapter, 0, at(20, 176));
        // straight down into the floor
        falling.player.speed.y = 240.0;

        assert_eq!(
            where_she_will_be(&distances, &falling),
            where_she_is(&distances, &falling)
        );
    }

    #[test]
    fn states_at_different_speeds_or_dashes_are_in_different_groups() {
        let chapter = row_of_rooms();
        let slow = Sim::new(&chapter, 0, at(20, 176));
        let mut fast = slow.clone();
        fast.player.speed.x = -250.0;
        let mut dashless = slow.clone();
        dashless.player.dashes = 0;
        let mut a_little_faster = slow.clone();
        a_little_faster.player.speed.x = 40.0;

        let group = by_speed_dashes_and_state;
        assert_ne!(group(&slow), group(&fast));
        assert_ne!(group(&slow), group(&dashless));
        assert_eq!(group(&slow), group(&a_little_faster));
    }

    #[test]
    fn every_cut_keeps_a_route_when_the_beam_has_room_for_everything() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(40, 176));
        let (asked, trials) = try_cuts(&chapter, &start, &[RIGHT; 5], Goal::Room(1), LIMITS);

        assert_eq!(asked, 5);
        assert_eq!(trials.len(), CUTS.len());
        for trial in &trials {
            assert_eq!(trial.dropped_on, [] as [usize; 0], "{}", trial.name);
        }
    }

    #[test]
    fn the_cut_the_search_uses_drops_a_route_that_walks_away_from_the_goal() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(40, 176));
        let left = Input { move_x: -1, ..NONE };
        let limits = Limits {
            beam: Some(1),
            ..LIMITS
        };

        let (_, trials) = try_cuts(&chapter, &start, &[left; 10], Goal::Room(1), limits);
        assert!(!trials[0].dropped_on.is_empty());
    }

    #[test]
    fn a_state_is_no_different_from_itself() {
        let chapter = row_of_rooms();
        let sim = Sim::new(&chapter, 0, at(40, 176));
        assert_eq!(differences(&sim, &sim.clone()), []);
    }

    #[test]
    fn differences_name_each_field_that_is_not_the_same() {
        let chapter = row_of_rooms();
        let hers = Sim::new(&chapter, 0, at(40, 176));
        let mut theirs = hers.clone();
        theirs.player.speed.x = 12.5;
        theirs.player.subpixel.y = 0.25;
        theirs.player.held.jump = true;
        theirs.player.dash.dir.y = 1.0;

        let fields: Vec<&str> = differences(&hers, &theirs)
            .iter()
            .map(|difference| difference.field)
            .collect();
        assert_eq!(fields, ["subpixel.y", "speed.x", "held.jump", "dash.dir.y"]);

        let speed = &differences(&hers, &theirs)[1];
        assert_eq!(
            (speed.hers.as_str(), speed.theirs.as_str()),
            ("0.0", "12.5")
        );
    }

    #[test]
    fn a_route_the_search_finds_is_followed_with_her_own_state() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(40, 176));
        let traced = follow_route(&chapter, &start, &[RIGHT; 5], Goal::Room(1), LIMITS);

        assert_eq!(traced.len(), 5);
        for frame in &traced {
            assert_eq!(frame.fate, Fate::Kept);
            assert!(frame.her_input_reaches);
            assert!(frame.a_tried_input_reaches);
        }
        // nothing is in her place but her on the first frame
        assert_eq!(traced[0].stand_in_differed, []);
    }

    #[test]
    fn following_gives_her_rank_beside_the_worst_the_search_carried() {
        // the goal is to the right and she walks left, with room in the beam for one state
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(40, 176));
        let left = Input { move_x: -1, ..NONE };
        let limits = Limits {
            beam: Some(1),
            ..LIMITS
        };

        let traced = follow_route(&chapter, &start, &[left; 10], Goal::Room(1), limits);
        let last = traced.last().expect("nothing was traced");
        assert_eq!(last.fate, Fate::TooFar);
        assert!(last.rank > last.worst_carried.expect("the search carried a state"));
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

        // standing still she is carried. once she runs, the search ran two frames sooner
        assert_eq!(fates[..2], [Fate::Kept; 2]);
        assert_eq!(fates[2..], [Fate::ReachedSooner; 3]);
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

    #[test]
    fn a_state_may_stay_in_the_bucket_it_is_in() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(40, 176));

        // standing still is the same bucket every frame, and she is still carried
        let fates = trace_route(&chapter, &start, &[NONE; 4], Goal::Room(1), LIMITS);
        assert_eq!(fates, vec![Fate::Kept; 4]);
    }

    #[test]
    fn the_trace_says_when_the_cap_drops_her_for_being_too_far() {
        // the goal is to the right and she walks left, with room in the cap for one state
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(40, 176));
        let left = Input { move_x: -1, ..NONE };
        let limits = Limits {
            beam: Some(1),
            ..LIMITS
        };

        let fates = trace_route(&chapter, &start, &[left; 10], Goal::Room(1), limits);
        assert_eq!(fates.last(), Some(&Fate::TooFar), "{fates:?}");
    }

    #[test]
    fn the_inputs_the_rules_skip_never_lead_anywhere_new() {
        let chapter = playground();
        let start = Sim::new(&chapter, 0, at(12, 64));
        let limits = Limits {
            max_frames: 40,
            beam: Some(120),
            ..LIMITS
        };

        // the goal can't be reached, so the search just spreads out
        let checked = check_input_rules(&chapter, &start, Goal::Finish, limits);
        assert!(
            checked.as_ref().is_ok_and(|&states| states > 2_000),
            "{checked:?}"
        );
    }
}
