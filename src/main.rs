use std::io::Write;
use std::time::Instant;

use celeste_tas_solver::level::room::Chapter;
use celeste_tas_solver::player::Input;
use celeste_tas_solver::reference::{Visit, chapter_1a, follow_trace, visits_1a};
use celeste_tas_solver::search::bucket_search::{Limits, Timings, bucket_search};
use celeste_tas_solver::search::diagnostics::{Fate, follow_route, trace_route, try_cuts};
use celeste_tas_solver::search::{Goal, Outcome, play};
use celeste_tas_solver::sim::timer_frames;

const USAGE: &str =
    "usage: celeste-tas-solver scoreboard [--beam STATES] [--no-trace] [--all | ROOM...]

searches each room of 1A the community TAS goes through, entered the way the TAS enters it,
and sets the route found beside the TAS's. only the first few rooms are searched, unless --all
asks for every room or the rooms wanted are named

usage: celeste-tas-solver losses [--beam STATES] ROOM...

follows the TAS through each room named and, for every frame the search does not keep her on,
says why: how the state the search had in her place differed from hers, and how she ranked

usage: celeste-tas-solver cuts [--beam STATES] ROOM...

follows the TAS through each room named and counts the frames each of several ways of cutting
the beam would have dropped her on

usage: celeste-tas-solver desync TRACE

plays the inputs in a trace the game exported from the start of 1A, and says where the simulator
first disagrees with the game";

// most states carried from one frame to the next, unless --beam says otherwise
const BEAM: usize = 200_000;
// rooms searched when none are named and --all isn't given. every room takes a long while
const FIRST_ROOMS: usize = 5;
// a search gives up this many frames after the TAS would have been out
const FRAMES_PAST_THE_TAS: usize = 60;

struct Options {
    beam: usize,
    // also follow the TAS through each room, to see what the search does with it
    trace: bool,
    // every room the TAS goes through, not only the first few
    all: bool,
    // the rooms to search, by name. empty to go by `all`
    rooms: Vec<String>,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    match command.as_deref() {
        Some("scoreboard") | Some("losses") | Some("cuts") => {}
        Some("desync") => match args.next() {
            Some(trace) => return desync(&trace),
            None => give_up(USAGE),
        },
        _ => give_up(USAGE),
    }

    let mut options = Options {
        beam: BEAM,
        trace: true,
        all: false,
        rooms: Vec::new(),
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--beam" => match args.next().and_then(|states| states.parse().ok()) {
                Some(states) => options.beam = states,
                None => give_up(USAGE),
            },
            "--no-trace" => options.trace = false,
            "--all" => options.all = true,
            room => options.rooms.push(room.to_string()),
        }
    }

    match command.as_deref() {
        Some("losses") => losses(&options),
        Some("cuts") => cuts(&options),
        _ => scoreboard(&options),
    }
}

fn give_up(why: &str) -> ! {
    eprintln!("{why}");
    std::process::exit(2);
}

// what one room's search came to
struct Score {
    tas_frames: usize,
    // frames on the chapter timer of the route found, if there was one
    found_frames: Option<usize>,
    most_states: usize,
    all_states: usize,
    // how many different buckets the search reached
    buckets: usize,
    seconds: f64,
    // where the search's time went
    timings: Timings,
    // what the search did with the TAS on each of its frames
    fates: Vec<Fate>,
}

fn limits(options: &Options, tas_frames: usize) -> Limits {
    Limits {
        max_frames: tas_frames + FRAMES_PAST_THE_TAS,
        beam: Some(options.beam),
        all_inputs: false,
    }
}

// whether these inputs end at the goal on their last frame
fn reaches(chapter: &Chapter, visit: &Visit, inputs: &[Input]) -> bool {
    match (play(chapter, &visit.entry, inputs), visit.goal) {
        (Outcome::LeftRoom { frames, to }, Goal::Room(room)) => {
            to == room && frames == inputs.len()
        }
        (Outcome::Finished { frames }, Goal::Finish) => frames == inputs.len(),
        _ => false,
    }
}

fn score(chapter: &Chapter, visit: &Visit, options: &Options) -> Score {
    let tas_frames = timer_frames(chapter, &visit.entry, &visit.inputs);
    let limits = limits(options, tas_frames);

    let began = Instant::now();
    let report = bucket_search(chapter, &visit.entry, visit.goal, limits);
    let seconds = began.elapsed().as_secs_f64();

    let found_frames = report.inputs.map(|found| {
        assert!(
            reaches(chapter, visit, &found),
            "the search's route does not reach the goal"
        );
        timer_frames(chapter, &visit.entry, &found)
    });
    let fates = if options.trace {
        trace_route(chapter, &visit.entry, &visit.inputs, visit.goal, limits)
    } else {
        Vec::new()
    };

    Score {
        tas_frames,
        found_frames,
        most_states: report.states_per_frame.iter().max().copied().unwrap_or(0),
        all_states: report.states_per_frame.iter().sum(),
        buckets: report.buckets,
        seconds,
        timings: report.timings,
        fates,
    }
}

fn goal_name(chapter: &Chapter, goal: Goal) -> &str {
    match goal {
        Goal::Room(room) => &chapter.rooms[room].name,
        Goal::Finish => "finish",
    }
}

fn scoreboard(options: &Options) {
    let Some(chapter) = chapter_1a() else {
        give_up("Celeste install could not be found, try setting CELESTE_DIR");
    };
    let named = |visit: &Visit| options.rooms.contains(&chapter.rooms[visit.room].name);
    let wanted = if options.all || !options.rooms.is_empty() {
        usize::MAX
    } else {
        FIRST_ROOMS
    };
    let visits: Vec<Visit> = visits_1a(&chapter)
        .into_iter()
        .filter(|visit| options.rooms.is_empty() || named(visit))
        .take(wanted)
        .collect();
    if visits.is_empty() {
        give_up("the TAS goes through no room of that name");
    }

    println!(
        "a beam of {} states on {} threads, giving up {FRAMES_PAST_THE_TAS} frames after the TAS",
        options.beam,
        rayon::current_num_threads()
    );
    // frames are the chapter timer's. buckets is how many different buckets the search
    // reached, which grows when the key tells more states apart. step, merge and keep are the seconds spent stepping
    // states on every thread, then merging twins and keeping the best on one. the last four
    // columns count the TAS's frames by what the search did with her: kept, reached sooner,
    // dropped as too far, never reached
    println!(
        "{:<10} {:<10} {:>5} {:>5} {:>5} {:>8} {:>10} {:>10} {:>7} {:>6} {:>6} {:>6}  {:>5} {:>6} {:>5} {:>5}",
        "room",
        "to",
        "tas",
        "found",
        "diff",
        "most",
        "states",
        "buckets",
        "seconds",
        "step",
        "merge",
        "keep",
        "kept",
        "sooner",
        "far",
        "lost"
    );

    let mut scores = Vec::new();
    for visit in &visits {
        let score = score(&chapter, visit, options);
        let count = |fate: Fate| score.fates.iter().filter(|&&f| f == fate).count();
        let (found, diff) = match score.found_frames {
            Some(frames) => (
                frames.to_string(),
                format!("{:+}", frames as i64 - score.tas_frames as i64),
            ),
            None => ("none".to_string(), String::new()),
        };

        println!(
            "{:<10} {:<10} {:>5} {:>5} {:>5} {:>8} {:>10} {:>10} {:>7.1} {:>6.1} {:>6.1} {:>6.1}  {:>5} {:>6} {:>5} {:>5}",
            chapter.rooms[visit.room].name,
            goal_name(&chapter, visit.goal),
            score.tas_frames,
            found,
            diff,
            score.most_states,
            score.all_states,
            score.buckets,
            score.seconds,
            score.timings.stepping.as_secs_f64(),
            score.timings.merging.as_secs_f64(),
            score.timings.keeping.as_secs_f64(),
            count(Fate::Kept),
            count(Fate::ReachedSooner),
            count(Fate::TooFar),
            count(Fate::NotReached)
        );
        std::io::stdout().flush().expect("could not write the row");
        scores.push(score);
    }

    let solved: Vec<&Score> = scores
        .iter()
        .filter(|score| score.found_frames.is_some())
        .collect();
    let sum = |frames: fn(&Score) -> usize| solved.iter().map(|score| frames(score)).sum::<usize>();
    println!(
        "{} of {} rooms solved. in those, the TAS takes {} frames and the search {}. {:.0} s searching",
        solved.len(),
        scores.len(),
        sum(|score| score.tas_frames),
        sum(|score| score.found_frames.unwrap_or(0)),
        scores.iter().map(|score| score.seconds).sum::<f64>()
    );
}

fn desync(trace: &str) {
    let Some(chapter) = chapter_1a() else {
        give_up("Celeste install could not be found, try setting CELESTE_DIR");
    };
    let Ok(text) = std::fs::read_to_string(trace) else {
        give_up("could not read the trace");
    };

    match follow_trace(&chapter, &text) {
        (matched, None) => println!("no desync. all {matched} frames match the game"),
        (matched, Some(desync)) => {
            println!(
                "desync on frame {} of the trace, in {}, after {matched} frames that match",
                desync.frame, desync.room
            );
            println!(
                "tas line {}, inputs {}, timer {}",
                desync.line, desync.inputs, desync.timer
            );
            println!("simulator: {}", desync.simulator);
            println!("game:      {}", desync.game);
        }
    }
}

// follows the TAS through the rooms named and says why the search loses her where it does
fn losses(options: &Options) {
    let Some(chapter) = chapter_1a() else {
        give_up("Celeste install could not be found, try setting CELESTE_DIR");
    };
    let visits: Vec<Visit> = visits_1a(&chapter)
        .into_iter()
        .filter(|visit| options.rooms.contains(&chapter.rooms[visit.room].name))
        .collect();
    if visits.is_empty() {
        give_up("name the rooms to follow the TAS through");
    }

    for visit in &visits {
        let tas_frames = timer_frames(&chapter, &visit.entry, &visit.inputs);
        let limits = limits(options, tas_frames);
        let traced = follow_route(&chapter, &visit.entry, &visit.inputs, visit.goal, limits);
        println!(
            "{}, {} frames of the TAS, a beam of {}",
            chapter.rooms[visit.room].name,
            traced.len(),
            options.beam
        );

        // how often each field differed on the frames she was not reached
        let mut tally: Vec<(&str, usize)> = Vec::new();
        for (frame, step) in (1..).zip(&traced) {
            if step.fate == Fate::Kept {
                continue;
            }

            let what = match step.fate {
                Fate::NotReached => "not reached",
                Fate::ReachedSooner => "reached sooner",
                Fate::TooFar => "dropped as too far",
                Fate::Kept => "kept",
            };
            let cut = step
                .worst_carried
                .map_or("nothing".to_string(), |rank| rank.to_string());
            let from_stand_in = match (step.her_input_reaches, step.a_tried_input_reaches) {
                (true, true) => "her input leads to her bucket",
                (true, false) => {
                    "her input leads to her bucket, but the search tries none that does"
                }
                (false, true) => {
                    "her input misses her bucket, though another the search tries leads there"
                }
                (false, false) => "no input leads to her bucket",
            };
            println!(
                "  frame {frame}: {what}. she ranks {}, the worst carried {cut}. from the state in her place, {from_stand_in}",
                step.rank
            );

            if step.stand_in_differed.is_empty() {
                println!("      the state in her place was hers exactly");
            }
            for difference in &step.stand_in_differed {
                println!(
                    "      {:<22} hers {:<14} theirs {}",
                    difference.field, difference.hers, difference.theirs
                );
                if step.fate == Fate::NotReached {
                    match tally
                        .iter_mut()
                        .find(|(field, _)| *field == difference.field)
                    {
                        Some((_, count)) => *count += 1,
                        None => tally.push((difference.field, 1)),
                    }
                }
            }
        }

        let count = |fate: Fate| traced.iter().filter(|step| step.fate == fate).count();
        let as_a_twin = traced
            .iter()
            .filter(|step| !step.stand_in_differed.is_empty())
            .count();
        println!(
            "  kept {}, reached sooner {}, too far {}, not reached {}. a twin stood in for her on {} frames",
            count(Fate::Kept),
            count(Fate::ReachedSooner),
            count(Fate::TooFar),
            count(Fate::NotReached),
            as_a_twin
        );

        tally.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
        let fields: Vec<String> = tally
            .iter()
            .map(|(field, count)| format!("{field} {count}"))
            .collect();
        println!(
            "  on the frames she was not reached, her stand-in differed in: {}",
            if fields.is_empty() {
                "nothing".to_string()
            } else {
                fields.join(", ")
            }
        );
    }
}

// follows the TAS through the rooms named and counts what each way of cutting the beam would
// have done with her
fn cuts(options: &Options) {
    let Some(chapter) = chapter_1a() else {
        give_up("Celeste install could not be found, try setting CELESTE_DIR");
    };
    let visits: Vec<Visit> = visits_1a(&chapter)
        .into_iter()
        .filter(|visit| options.rooms.contains(&chapter.rooms[visit.room].name))
        .collect();
    if visits.is_empty() {
        give_up("name the rooms to follow the TAS through");
    }

    for visit in &visits {
        let tas_frames = timer_frames(&chapter, &visit.entry, &visit.inputs);
        let limits = limits(options, tas_frames);
        let (asked, trials) = try_cuts(&chapter, &visit.entry, &visit.inputs, visit.goal, limits);
        println!(
            "{}, a beam of {}. of the {asked} frames the TAS's bucket was up for the cut, it would be dropped on:",
            chapter.rooms[visit.room].name, options.beam
        );

        for trial in &trials {
            let frames: Vec<String> = trial
                .dropped_on
                .iter()
                .map(|frame| frame.to_string())
                .collect();
            println!("  {:>3}  {}", trial.dropped_on.len(), trial.name);
            if !frames.is_empty() {
                println!("       frames {}", frames.join(" "));
            }
        }
        std::io::stdout().flush().expect("could not write the room");
    }
}
