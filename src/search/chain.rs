// getting through several rooms in a row. the fastest way out of a room is not always the best
// way into the next, so each room is searched from a few different ways in, and every way out
// found is kept as a way into the room after it

use crate::level::room::Chapter;
use crate::player::Input;
use crate::search::bucket_search::{Limits, search_exits};
use crate::search::goal::Goal;
use crate::search::key::{KeySet, key};
use crate::sim::{Sim, timer_frames};

// arrivals this many pixels apart, across or down, count as coming in at different places
const BAND: i32 = 16;

// her state on arriving somewhere, free to move, and how she got there
#[derive(Debug, Clone)]
pub struct Arrival {
    pub sim: Sim,
    // every input since the chapter began
    pub inputs: Vec<Input>,
    // what the chapter timer reads
    pub timer: usize,
}

impl Arrival {
    // the state the chapter starts in
    pub fn at_the_start(sim: &Sim) -> Arrival {
        Arrival {
            sim: sim.clone(),
            inputs: Vec::new(),
            timer: 0,
        }
    }
}

// what searching one room came to
#[derive(Debug, Clone)]
pub struct RoomReport {
    // every different way found of arriving at the goal, the earliest on the chapter timer first.
    // two ways that leave her in the same bucket count as one, and the earlier is kept
    pub arrivals: Vec<Arrival>,
    // states carried, over every search of the room
    pub states: usize,
}

// searches a room from each of these ways in. each search goes on for `slack` frames after it
// first gets out, to find the slower ways out too
pub fn through_room(
    chapter: &Chapter,
    entries: &[Arrival],
    goal: Goal,
    limits: Limits,
    slack: usize,
) -> RoomReport {
    let mut arrivals = Vec::new();
    let mut states = 0;

    for entry in entries {
        let found = search_exits(chapter, &entry.sim, goal, limits, slack);
        states += found.states_per_frame.iter().sum::<usize>();

        for exit in found.exits {
            let mut here = exit.inputs;
            here.resize(here.len() + exit.transition_frames, Input::default());

            arrivals.push(Arrival {
                timer: entry.timer + timer_frames(chapter, &entry.sim, &here),
                inputs: [entry.inputs.as_slice(), &here].concat(),
                sim: exit.arrival,
            });
        }
    }

    // the sort keeps ways out with the same timer in the order they were found
    arrivals.sort_by_key(|arrival| arrival.timer);
    let mut seen = KeySet::default();
    arrivals.retain(|arrival| seen.insert(key(chapter, &arrival.sim)));

    RoomReport { arrivals, states }
}

fn band(arrival: &Arrival) -> (i32, i32) {
    let position = arrival.sim.player.position;
    (position.x.div_euclid(BAND), position.y.div_euclid(BAND))
}

// the earliest arrival at each place she comes in, the earliest place first, up to this many.
// these are the ways in worth searching the next room from
pub fn spread(arrivals: &[Arrival], most: usize) -> Vec<Arrival> {
    let mut bands = Vec::new();
    let mut chosen = Vec::new();

    for arrival in arrivals {
        if chosen.len() == most {
            break;
        }
        if !bands.contains(&band(arrival)) {
            bands.push(band(arrival));
            chosen.push(arrival.clone());
        }
    }

    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::at;
    use crate::geom::Rect;
    use crate::search::fixtures::{LIMITS, row_of_rooms};
    use crate::search::{Outcome, play};
    use crate::sim::step_chapter;

    fn start(chapter: &Chapter, x: i32) -> Arrival {
        Arrival::at_the_start(&Sim::new(chapter, 0, at(x, 176)))
    }

    // her state after these inputs from the start of the chapter
    fn after(chapter: &Chapter, start: &Sim, inputs: &[Input]) -> Sim {
        let mut sim = start.clone();
        for &input in inputs {
            step_chapter(&mut sim, chapter, input);
        }
        sim
    }

    #[test]
    fn every_arrival_is_where_its_inputs_really_lead() {
        let chapter = row_of_rooms();
        let entry = start(&chapter, 70);
        let report = through_room(
            &chapter,
            std::slice::from_ref(&entry),
            Goal::Room(1),
            LIMITS,
            3,
        );

        assert!(!report.arrivals.is_empty());
        for arrival in &report.arrivals {
            let sim = after(&chapter, &entry.sim, &arrival.inputs);
            assert_eq!(sim, arrival.sim);
            assert_eq!(sim.room, 1);
            assert!(!sim.in_transition());
            assert_eq!(
                arrival.timer,
                timer_frames(&chapter, &entry.sim, &arrival.inputs)
            );
        }
    }

    #[test]
    fn arrivals_come_earliest_first_and_never_twice_in_a_bucket() {
        let chapter = row_of_rooms();
        let report = through_room(&chapter, &[start(&chapter, 70)], Goal::Room(1), LIMITS, 4);

        let timers: Vec<usize> = report
            .arrivals
            .iter()
            .map(|arrival| arrival.timer)
            .collect();
        assert!(timers.is_sorted());

        let mut keys: Vec<u64> = report
            .arrivals
            .iter()
            .map(|arrival| key(&chapter, &arrival.sim))
            .collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), report.arrivals.len());
    }

    #[test]
    fn searching_on_after_the_first_way_out_finds_slower_ones() {
        let chapter = row_of_rooms();
        let entry = [start(&chapter, 70)];
        let first_only = through_room(&chapter, &entry, Goal::Room(1), LIMITS, 0);
        let with_slack = through_room(&chapter, &entry, Goal::Room(1), LIMITS, 4);

        assert!(with_slack.arrivals.len() > first_only.arrivals.len());
        assert_eq!(with_slack.arrivals[0].timer, first_only.arrivals[0].timer);
        let last = with_slack.arrivals.last().expect("no arrivals");
        assert_eq!(last.timer, first_only.arrivals[0].timer + 4);
    }

    #[test]
    fn a_second_room_is_searched_from_where_the_first_left_her() {
        let chapter = row_of_rooms();
        let begin = start(&chapter, 70);
        let first = through_room(
            &chapter,
            std::slice::from_ref(&begin),
            Goal::Room(1),
            LIMITS,
            0,
        );
        let entries = spread(&first.arrivals, 1);

        // a row of floors is run across, which takes more than the 30 frames of LIMITS
        let limits = Limits {
            max_frames: 60,
            beam: Some(2_000),
            ..LIMITS
        };
        let second = through_room(&chapter, &entries, Goal::Room(2), limits, 0);
        let best = second
            .arrivals
            .first()
            .expect("no way through the second room");

        assert!(best.timer > entries[0].timer);
        assert_eq!(after(&chapter, &begin.sim, &best.inputs).room, 2);
    }

    #[test]
    fn the_finish_is_an_arrival_with_no_transition() {
        let mut chapter = row_of_rooms();
        chapter.rooms[0].finish_trigger = Some(Rect::new(60, 160, 16, 16));
        let entry = start(&chapter, 50);
        let report = through_room(
            &chapter,
            std::slice::from_ref(&entry),
            Goal::Finish,
            LIMITS,
            0,
        );

        let best = report.arrivals.first().expect("she never finished");
        assert!(best.sim.player.finished);
        assert_eq!(
            play(&chapter, &entry.sim, &best.inputs),
            Outcome::Finished {
                frames: best.inputs.len()
            }
        );
    }

    #[test]
    fn a_room_with_no_way_out_gives_no_arrivals() {
        let chapter = row_of_rooms();
        let limits = Limits {
            max_frames: 3,
            ..LIMITS
        };
        let report = through_room(&chapter, &[start(&chapter, 20)], Goal::Room(1), limits, 2);
        assert!(report.arrivals.is_empty());
    }

    fn arriving_at(chapter: &Chapter, x: i32, y: i32, timer: usize) -> Arrival {
        Arrival {
            sim: Sim::new(chapter, 0, at(x, y)),
            inputs: Vec::new(),
            timer,
        }
    }

    #[test]
    fn spread_takes_the_earliest_arrival_at_each_place() {
        let chapter = row_of_rooms();
        let arrivals = [
            arriving_at(&chapter, 4, 176, 10),
            arriving_at(&chapter, 4, 184, 11),
            arriving_at(&chapter, 4, 100, 12),
            arriving_at(&chapter, 4, 102, 13),
            arriving_at(&chapter, 4, 40, 20),
        ];

        // 176 and 184 are in one band, and 100 and 102 in another
        let timers = |most| -> Vec<usize> {
            spread(&arrivals, most)
                .iter()
                .map(|arrival| arrival.timer)
                .collect()
        };
        assert_eq!(timers(1), [10]);
        assert_eq!(timers(2), [10, 12]);
        assert_eq!(timers(5), [10, 12, 20]);
    }
}
