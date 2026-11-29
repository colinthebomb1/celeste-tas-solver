// ways of watching a search work, to find out why it misses a route or whether its shortcuts
// are safe. none of this changes what a search finds

use crate::level::room::Chapter;
use crate::player::Input;
use crate::search::bucket_search::{Frontier, Limits};
use crate::search::goal::Goal;
use crate::search::inputs::InputLists;
use crate::search::key::{Bucket, bucket, key};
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

// plays a known route beside the search and says, for each frame of the chapter timer, what
// the search did with her. she is put back whenever she is dropped, so every frame is judged
// on its own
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

    for _ in 0..limits.max_frames {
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

        // the search's frame, a part at a time, to see where her bucket goes
        let her = key(chapter, &on_route);
        let runs = frontier.expand_keeping_twins(chapter);
        let reached = runs.iter().any(|run| run.reaches(her));
        let merged = frontier.merge(runs);
        let merged_in = merged.has(her);
        frontier.carry(chapter, merged);
        let carried = frontier.alive().any(|sim| key(chapter, sim) == her);

        let fate = match (reached, merged_in, carried) {
            (_, true, true) => Fate::Kept,
            (_, true, false) => Fate::TooFar,
            (true, false, _) => Fate::ReachedSooner,
            (false, false, _) => Fate::NotReached,
        };
        fates.push(fate);

        if fate != Fate::Kept {
            frontier.put_back(chapter, on_route.clone());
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
