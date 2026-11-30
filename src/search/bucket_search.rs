// the search itself. it goes one frame of the chapter timer at a time: every state alive is
// stepped by every input worth trying, twins are merged, and if there are still too many the
// best are kept. key.rs says which states are twins and rank.rs which are best

use std::time::{Duration, Instant};

use rayon::prelude::*;

use crate::level::room::Chapter;
use crate::player::Input;
use crate::search::distance::DistanceMap;
use crate::search::goal::{Goal, reached};
use crate::search::inputs::InputLists;
use crate::search::key::{Key, KeyParts, KeySet, PARTS, key, part_of};
use crate::search::rank::{Placed, Ranking, best_first};
use crate::sim::{Sim, sit_through_transition, step_timer_frame};

// fewest states handed to a thread at once
const MIN_RUN: usize = 16;

// how long a search goes on, and how much it carries
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_frames: usize,
    // most states carried from one frame to the next. None carries them all
    pub beam: Option<usize>,
    // tries every input from every state, to check the rules that skip some
    pub all_inputs: bool,
}

// how long a search spent in each part of its frames
#[derive(Debug, Clone, Copy, Default)]
pub struct Timings {
    // stepping every state alive by every input, on every thread
    pub stepping: Duration,
    // merging twins, on every thread
    pub merging: Duration,
    // picking the best of what is left on one thread, and making those states on every thread
    pub keeping: Duration,
}

// what a search found, and how much work it did
#[derive(Debug, Clone)]
pub struct Report {
    // the fastest inputs found that reach the goal
    pub inputs: Option<Vec<Input>>,
    // how many states were alive after each frame
    pub states_per_frame: Vec<usize>,
    // how many different buckets the search reached
    pub buckets: usize,
    pub timings: Timings,
}

// a way to the goal, and how she arrives there
#[derive(Debug, Clone)]
pub struct Exit {
    // the inputs from the search's start to the frame she gets out or finishes
    pub inputs: Vec<Input>,
    // frames of room transition after that, with nothing pressed. none at the finish
    pub transition_frames: usize,
    // her state once she can move again in the room she went to, or as she finished
    pub arrival: Sim,
}

// every way to the goal a search found, and how much work it did
#[derive(Debug, Clone, Default)]
pub struct Exits {
    // the earliest first. two that leave her in the same bucket count as one
    pub exits: Vec<Exit>,
    // how many states were alive after each frame
    pub states_per_frame: Vec<usize>,
    // how many different buckets the search reached
    pub buckets: usize,
    pub timings: Timings,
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

// a step from a living state, before the search has decided whether to keep where it leads.
// the state it leads to is not kept with it, as most steps are dropped. the ones that are
// carried on are stepped again
#[derive(Clone, Copy)]
struct Candidate {
    link: Link,
    // the place among the states alive of the one this step was made from
    from: usize,
    // of the state it leads to
    key: Key,
    rank: u32,
    // the kind of state it leads to, which it shares the search's room with
    group: u32,
    // still in the bucket the state before it was in
    stays: bool,
}

// what stepping a run of states leads to
pub(crate) struct Expanded {
    // the steps, in the order they were made, split up by the part their key belongs to
    parts: Vec<Vec<Candidate>>,
    // each step that reached the goal, and her state after it
    reached_goal: Vec<(Sim, Link)>,
}

impl Expanded {
    fn new() -> Expanded {
        Expanded {
            parts: vec![Vec::new(); PARTS],
            reached_goal: Vec::new(),
        }
    }

    // whether any step led to this bucket
    pub(crate) fn reaches(&self, key: Key) -> bool {
        self.parts[part_of(key)]
            .iter()
            .any(|candidate| candidate.key == key)
    }
}

// what every thread reads while stepping states. none of it changes during a frame
#[derive(Clone, Copy)]
struct Step<'a> {
    chapter: &'a Chapter,
    all_inputs: bool,
    stop_at: Option<Goal>,
    // a step into one of these buckets is dropped, unless the state was in it already
    known: Option<&'a KeyParts>,
    ranking: &'a dyn Ranking,
}

// steps each state by each input worth trying, in order. `first` is the place among the
// states alive of the first of these
fn expand(
    step: Step,
    lists: &mut InputLists,
    first: usize,
    states: &[(Sim, Option<usize>)],
) -> Expanded {
    let Step {
        chapter,
        all_inputs,
        stop_at,
        known,
        ranking,
    } = step;
    let mut expanded = Expanded::new();
    // the buckets the state being stepped has led to so far
    let mut siblings: Vec<Key> = Vec::new();

    for (from, (sim, parent)) in (first..).zip(states) {
        let inputs = if all_inputs {
            lists.all()
        } else {
            lists.worth_trying(chapter, sim)
        };
        siblings.clear();
        let came_from = key(chapter, sim);

        for &input in inputs {
            let mut after = sim.clone();
            let frozen_frames = step_timer_frame(&mut after, chapter, input);
            let link = Link {
                parent: *parent,
                input,
                frozen_frames,
            };

            let reached = reached(&after);
            if reached.is_some() && reached == stop_at {
                expanded.reached_goal.push((after, link));
                continue;
            }

            // dead, or out by a way that is not the goal
            if reached.is_some() || after.player.dead {
                continue;
            }

            let key = key(chapter, &after);
            let stays = key == came_from;
            if !stays && known.is_some_and(|known| known.contains(key)) {
                continue;
            }

            // only the first input from a state to reach a bucket can be kept
            if siblings.contains(&key) {
                continue;
            }
            siblings.push(key);

            expanded.parts[part_of(key)].push(Candidate {
                link,
                from,
                key,
                rank: ranking.rank(&after),
                group: ranking.group(&after),
                stays,
            });
        }
    }

    expanded
}

// the steps of a frame that lead somewhere new, one for each bucket, before any are dropped
// for room
#[derive(Default)]
pub(crate) struct Merged {
    candidates: Vec<Candidate>,
}

impl Merged {
    pub(crate) fn has(&self, key: Key) -> bool {
        self.candidates.iter().any(|candidate| candidate.key == key)
    }
}

// the states a search is carrying, and every bucket it has been in
pub(crate) struct Frontier {
    limits: Limits,
    ranking: Box<dyn Ranking>,
    seen: KeyParts,
    // the buckets she has arrived at the goal in
    arrived: KeySet,
    links: Vec<Link>,
    // each state alive, with the link that reached it
    alive: Vec<(Sim, Option<usize>)>,
}

impl Frontier {
    pub(crate) fn new(chapter: &Chapter, start: &Sim, goal: Goal, limits: Limits) -> Frontier {
        let mut seen = KeyParts::new();
        seen.insert(key(chapter, start));

        Frontier {
            limits,
            ranking: Box::new(DistanceMap::new(chapter, start.room, goal)),
            seen,
            arrived: KeySet::default(),
            links: Vec::new(),
            alive: vec![(start.clone(), None)],
        }
    }

    pub(crate) fn alive(&self) -> impl Iterator<Item = &Sim> {
        self.alive.iter().map(|(sim, _)| sim)
    }

    pub(crate) fn can_go_on(&self) -> bool {
        !self.alive.is_empty()
    }

    pub(crate) fn rank(&self, sim: &Sim) -> u32 {
        self.ranking.rank(sim)
    }

    // the rank of the worst state alive. they are kept best first
    pub(crate) fn worst_rank(&self) -> Option<u32> {
        self.alive.last().map(|(sim, _)| self.rank(sim))
    }

    // the state each of these steps leads to, with its key, in the order they are held.
    // each is stepped again from the state it started at, which is a lot of work
    pub(crate) fn states_of(&self, chapter: &Chapter, merged: &Merged) -> Vec<(Sim, Key)> {
        merged
            .candidates
            .par_iter()
            .map(|candidate| {
                let mut sim = self.alive[candidate.from].0.clone();
                step_timer_frame(&mut sim, chapter, candidate.link.input);
                (sim, candidate.key)
            })
            .collect()
    }

    // one frame of a search that is not going anywhere, only spreading out
    pub(crate) fn advance(&mut self, chapter: &Chapter) {
        let runs = self.expand(chapter, None);
        let merged = self.merge(runs);
        self.carry(chapter, merged);
    }

    // takes the steps that reached the goal out of these, and gives one way out for each
    // bucket she arrives in that no way out before it did
    pub(crate) fn exits(&mut self, chapter: &Chapter, runs: &mut [Expanded]) -> Vec<Exit> {
        let mut exits = Vec::new();

        for run in runs {
            for (mut arrival, link) in std::mem::take(&mut run.reached_goal) {
                let transition_frames = sit_through_transition(&mut arrival, chapter);
                if self.arrived.insert(key(chapter, &arrival)) {
                    exits.push(Exit {
                        inputs: route_to(&self.links, link),
                        transition_frames,
                        arrival,
                    });
                }
            }
        }

        exits
    }

    // steps every state alive by every input worth trying. steps into a bucket reached on an
    // earlier frame are dropped as they are made, since merging would drop them anyway
    pub(crate) fn expand(&self, chapter: &Chapter, stop_at: Option<Goal>) -> Vec<Expanded> {
        self.step_all(chapter, stop_at, Some(&self.seen))
    }

    // the same, keeping the steps into buckets reached before, for watching where they go
    pub(crate) fn expand_keeping_twins(&self, chapter: &Chapter) -> Vec<Expanded> {
        self.step_all(chapter, None, None)
    }

    // each thread steps a run of states, and the runs come back in order, so the result is
    // the same however many threads there are
    fn step_all(
        &self,
        chapter: &Chapter,
        stop_at: Option<Goal>,
        known: Option<&KeyParts>,
    ) -> Vec<Expanded> {
        let step = Step {
            chapter,
            all_inputs: self.limits.all_inputs,
            stop_at,
            known,
            ranking: self.ranking.as_ref(),
        };
        let run = (self.alive.len() / (rayon::current_num_threads() * 4)).max(MIN_RUN);

        self.alive
            .par_chunks(run)
            .enumerate()
            .map_init(InputLists::new, |lists, (index, states)| {
                expand(step, lists, index * run, states)
            })
            .collect()
    }

    // keeps one step for each bucket never reached before, the first made. a bucket reached
    // on an earlier frame keeps only the step of the state that was already in it.
    //
    // twins have the same key, so they are in the same part, and each part is merged on its
    // own thread. within a part the steps are gone through in the order they were made
    pub(crate) fn merge(&mut self, runs: Vec<Expanded>) -> Merged {
        let kept: Vec<Vec<Candidate>> = self
            .seen
            .parts_mut()
            .par_iter_mut()
            .enumerate()
            .map(|(part, seen)| {
                let mut kept = Vec::new();
                let mut staying = KeySet::default();

                for candidate in runs.iter().flat_map(|run| &run.parts[part]) {
                    let first_here = seen.insert(candidate.key);
                    if first_here || (candidate.stays && staying.insert(candidate.key)) {
                        kept.push(*candidate);
                    }
                }
                kept
            })
            .collect();

        Merged {
            candidates: kept.concat(),
        }
    }

    // makes the states the best of these steps lead to the states alive, as many as the beam
    // holds, best first. every group of states keeps a share of the beam for its own best.
    // steps that rank the same go in the order of the keys of their buckets, which is no
    // order at all
    pub(crate) fn carry(&mut self, chapter: &Chapter, merged: Merged) {
        let places: Vec<Placed> = merged
            .candidates
            .iter()
            .map(|candidate| Placed {
                group: candidate.group,
                rank: candidate.rank,
                tie: candidate.key,
            })
            .collect();
        let most = self.limits.beam.unwrap_or(usize::MAX);

        // each step kept is made again from the state it started at, on every thread
        let before = &self.alive;
        let next: Vec<(Sim, Link)> = best_first(&places, most)
            .into_par_iter()
            .map(|index| {
                let candidate = merged.candidates[index];
                let mut sim = before[candidate.from].0.clone();
                step_timer_frame(&mut sim, chapter, candidate.link.input);
                (sim, candidate.link)
            })
            .collect();

        // only the states kept get a link
        self.alive.clear();
        for (sim, link) in next {
            self.links.push(link);
            self.alive.push((sim, Some(self.links.len() - 1)));
        }
    }

    // adds a state the search did not get to by itself, with no route behind it
    pub(crate) fn put_back(&mut self, chapter: &Chapter, sim: Sim) {
        self.seen.insert(key(chapter, &sim));
        self.alive.push((sim, None));
    }
}

// finds the ways it can from this state to the goal, and goes on for `slack` frames after the
// first to find slower ones that leave her somewhere else. frames are the chapter timer's, so
// the freeze at the start of a dash costs nothing
pub fn search_exits(
    chapter: &Chapter,
    start: &Sim,
    goal: Goal,
    limits: Limits,
    slack: usize,
) -> Exits {
    let mut frontier = Frontier::new(chapter, start, goal, limits);
    let mut found = Exits::default();
    let mut slack_left = slack;

    for _ in 0..limits.max_frames {
        let began = Instant::now();
        let mut runs = frontier.expand(chapter, Some(goal));
        found.timings.stepping += began.elapsed();
        found.exits.extend(frontier.exits(chapter, &mut runs));

        let last_frame = !found.exits.is_empty() && slack_left == 0;
        if !found.exits.is_empty() {
            slack_left = slack_left.saturating_sub(1);
        }

        // nothing is carried on from the frame the search stops at
        if !last_frame {
            let began = Instant::now();
            let merged = frontier.merge(runs);
            found.timings.merging += began.elapsed();

            let began = Instant::now();
            frontier.carry(chapter, merged);
            found.timings.keeping += began.elapsed();
        }
        found.states_per_frame.push(frontier.alive.len());

        if last_frame || !frontier.can_go_on() {
            break;
        }
    }

    found.buckets = frontier.seen.len();
    found
}

// finds the fastest inputs it can from this state to the goal
pub fn bucket_search(chapter: &Chapter, start: &Sim, goal: Goal, limits: Limits) -> Report {
    let found = search_exits(chapter, start, goal, limits, 0);

    Report {
        inputs: found.exits.into_iter().next().map(|exit| exit.inputs),
        states_per_frame: found.states_per_frame,
        buckets: found.buckets,
        timings: found.timings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::at;
    use crate::geom::Rect;
    use crate::search::fixtures::{LIMITS, RIGHT, playground, row_of_rooms};
    use crate::search::{Outcome, play};
    use crate::sim::timer_frames;

    // the frame on the chapter timer a search found its route on
    fn frames_taken(report: &Report) -> usize {
        assert!(report.inputs.is_some(), "no route found");
        report.states_per_frame.len()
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
    fn the_search_never_carries_more_than_it_is_told_to_keep() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(80, 176));
        let narrow = Limits {
            beam: Some(50),
            ..LIMITS
        };
        let report = bucket_search(&chapter, &start, Goal::Room(1), narrow);

        assert!(report.inputs.is_some());
        assert!(report.states_per_frame.iter().all(|&states| states <= 50));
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
            beam: Some(300),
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
    fn a_search_says_how_many_buckets_it_reached() {
        let chapter = row_of_rooms();
        let start = Sim::new(&chapter, 0, at(40, 176));
        let report = bucket_search(&chapter, &start, Goal::Room(1), LIMITS);

        // every state alive is in a bucket of its own, and she has left others behind her
        let most_alive = report.states_per_frame.iter().max().copied().unwrap_or(0);
        assert!(report.buckets > most_alive);
    }

    #[test]
    fn no_two_states_alive_share_a_bucket() {
        let chapter = playground();
        let start = Sim::new(&chapter, 0, at(12, 64));
        let limits = Limits {
            max_frames: 12,
            beam: Some(2_000),
            ..LIMITS
        };
        let mut frontier = Frontier::new(&chapter, &start, Goal::Finish, limits);

        for frame in 1..=limits.max_frames {
            frontier.advance(&chapter);

            let mut prints: Vec<u64> = frontier
                .alive
                .iter()
                .map(|(sim, _)| key(&chapter, sim))
                .collect();
            let states = prints.len();
            prints.sort();
            prints.dedup();
            assert_eq!(
                prints.len(),
                states,
                "frame {frame} kept two states in a bucket"
            );
        }
    }
}
