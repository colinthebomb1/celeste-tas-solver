use celeste_tas_solver::level::room::Chapter;
use celeste_tas_solver::player::{Input, Player};
use celeste_tas_solver::search::bucket_search::{
    Fate, Goal, Limits, bucket_search, check_input_rules, trace_route,
};
use celeste_tas_solver::search::distance::DistanceMap;
use celeste_tas_solver::search::{Outcome, improve, play};
use celeste_tas_solver::sim::{Sim, step_chapter, timer_frames};
use celeste_tas_solver::tas::{inputs_from_tas, tas_lines};

mod common;
use common::{Entry, enter, or_skip, tas_1a};

// inputs the community TAS uses to leave the first room
const TAS_FRAMES_IN_ROOM_1: usize = 92;
// what the chapter timer reads when the community TAS finishes, as Studio shows it
const TAS_CHAPTER_TIMER: usize = 2887;

// the first room as the chapter starts, and the community TAS's inputs for the whole chapter
fn room_1() -> Option<(Chapter, Sim, Vec<Input>)> {
    let chapter = common::chapter_1a()?;
    let (start, inputs) = tas_1a(&chapter);
    Some((chapter, start, inputs))
}

#[test]
fn the_tas_leaves_room_1_on_its_frame() {
    let (chapter, start, inputs) = or_skip!(room_1());

    assert_eq!(
        play(&chapter, &start, &inputs),
        Outcome::LeftRoom {
            frames: TAS_FRAMES_IN_ROOM_1,
            to: chapter.room_named("lvl_2").expect("no lvl_2"),
        }
    );
}

// the frame count in a trace row's Time column, which is the one Studio shows
fn timer_in_row(row: &str) -> usize {
    let (_, frames) = common::column(row, 3)
        .split_once('(')
        .expect("no timer in the row");
    frames
        .trim_end_matches(')')
        .parse()
        .expect("bad timer in the row")
}

#[test]
fn the_chapter_timer_matches_the_game_on_every_frame() {
    let (chapter, start, inputs) = or_skip!(room_1());
    let text = include_str!("traces/community/1A_full.txt");
    // the first row after the header is the starting state
    let rows = text.lines().skip(2);

    let mut sim = start.clone();
    let mut timer = 0;
    for (&input, row) in inputs.iter().zip(rows) {
        timer += timer_frames(&chapter, &sim, &[input]);
        step_chapter(&mut sim, &chapter, input);
        assert_eq!(timer, timer_in_row(row), "after {row}");

        if sim.player.finished {
            break;
        }
    }

    assert!(sim.player.finished);
    assert_eq!(timer, TAS_CHAPTER_TIMER);
    assert_eq!(timer_frames(&chapter, &start, &inputs[..3106]), timer);
}

#[test]
fn the_tas_cut_one_frame_short_is_still_in_room_1() {
    let (chapter, start, inputs) = or_skip!(room_1());

    let short = &inputs[..TAS_FRAMES_IN_ROOM_1 - 1];
    assert_eq!(play(&chapter, &start, short), Outcome::RanOut);
}

#[test]
fn doing_nothing_in_room_1_gets_nowhere() {
    let (chapter, start, _) = or_skip!(room_1());

    let idle = vec![Input::default(); 300];
    assert_eq!(play(&chapter, &start, &idle), Outcome::RanOut);
}

// run with: cargo test --test search improving -- --nocapture
#[test]
fn improving_the_tas_in_room_1_never_makes_it_slower() {
    let (chapter, start, inputs) = or_skip!(room_1());

    let tas = &inputs[..TAS_FRAMES_IN_ROOM_1];
    let improved = improve(&chapter, &start, tas);

    let room_2 = chapter.room_named("lvl_2").expect("no lvl_2");
    match play(&chapter, &start, &improved) {
        Outcome::LeftRoom { to, .. } if to == room_2 => {
            let before = timer_frames(&chapter, &start, tas);
            let after = timer_frames(&chapter, &start, &improved);
            eprintln!("room 1: the TAS takes {before} frames on the timer, improve got {after}");
            assert!(after <= before);
        }
        other => panic!("she did not go into room 2: {other:?}"),
    }
}

// frames these inputs take to get from the start of room 1 into room 2
fn frames_into_room_2(chapter: &Chapter, start: &Sim, inputs: &[Input]) -> usize {
    let room_2 = chapter.room_named("lvl_2").expect("no lvl_2");
    match play(chapter, start, inputs) {
        Outcome::LeftRoom { frames, to } if to == room_2 => frames,
        other => panic!("she did not go into room 2: {other:?}"),
    }
}

// the TAS can't be improved a frame at a time, so these two make it worse first.
// each one fails if improve hands back what it was given

#[test]
fn improve_takes_out_idle_frames_put_in_front_of_the_tas() {
    let (chapter, start, inputs) = or_skip!(room_1());

    let tas = &inputs[..TAS_FRAMES_IN_ROOM_1];
    let padded = [vec![Input::default(); 5], tas.to_vec()].concat();
    assert_eq!(
        frames_into_room_2(&chapter, &start, &padded),
        TAS_FRAMES_IN_ROOM_1 + 5
    );

    let improved = improve(&chapter, &start, &padded);
    assert_eq!(
        frames_into_room_2(&chapter, &start, &improved),
        TAS_FRAMES_IN_ROOM_1
    );
}

#[test]
fn improve_repairs_the_tas_after_one_of_its_frames_is_blanked() {
    let (chapter, start, inputs) = or_skip!(room_1());

    // letting go of everything on frame 54 costs three frames. the inputs run past the
    // TAS's exit so the slower run still has buttons to press
    let mut damaged = inputs[..TAS_FRAMES_IN_ROOM_1 + 30].to_vec();
    damaged[53] = Input::default();
    assert_eq!(
        frames_into_room_2(&chapter, &start, &damaged),
        TAS_FRAMES_IN_ROOM_1 + 3
    );

    let improved = improve(&chapter, &start, &damaged);
    assert_eq!(
        frames_into_room_2(&chapter, &start, &improved),
        TAS_FRAMES_IN_ROOM_1
    );
}

// the limits the searches below use. each can be set from the environment to try others:
// NEAREST=200000 MAX_LATE=4 ALL_INPUTS=1
fn search_limits() -> Limits {
    let setting = |name: &str| std::env::var(name).ok();
    let number = |name: &str| setting(name).and_then(|value| value.parse().ok());

    Limits {
        max_frames: 400,
        max_states: usize::MAX,
        cut: None,
        max_late: number("MAX_LATE"),
        nearest: Some(number("NEAREST").unwrap_or(50_000)),
        all_inputs: setting("ALL_INPUTS").is_some(),
    }
}

// = kept, + the search was there sooner, L late, F too far, X not reached
fn fate_letter(fate: Fate) -> char {
    match fate {
        Fate::Kept => '=',
        Fate::ReachedSooner => '+',
        Fate::Late => 'L',
        Fate::TooFar => 'F',
        Fate::NotReached => 'X',
    }
}

// where routes saved by these tests begin: the first frame she can move in chapter 1
const ROUTE_LABEL: &str = "#lvl_1";

// the room named by ROOM, lvl_1 if it isn't set, as the TAS plays it: how the TAS arrives,
// its inputs while there, and where it goes next
fn room_as_the_tas_plays_it(chapter: &Chapter) -> (String, Entry, Vec<Input>, Goal) {
    let name = std::env::var("ROOM").unwrap_or("lvl_1".to_string());
    let room = chapter.room_named(&name).expect("no room of that name");
    let (chapter_start, tas) = tas_1a(chapter);

    let entry = enter(chapter, &chapter_start, &tas, room);
    let rest = &tas[entry.inputs.len()..];
    let (frames, goal) = match play(chapter, &entry.sim, rest) {
        Outcome::LeftRoom { frames, to } => (frames, Goal::Room(to)),
        Outcome::Finished { frames } => (frames, Goal::Finish),
        other => panic!("the TAS does not get out of {name}: {other:?}"),
    };

    (name, entry, rest[..frames].to_vec(), goal)
}

// frames these inputs take to reach the goal, if they do
fn frames_to(chapter: &Chapter, start: &Sim, inputs: &[Input], goal: Goal) -> Option<usize> {
    match (play(chapter, start, inputs), goal) {
        (Outcome::LeftRoom { frames, to }, Goal::Room(room)) if to == room => Some(frames),
        (Outcome::Finished { frames }, Goal::Finish) => Some(frames),
        _ => None,
    }
}

// what Studio's timer reads when these inputs, played from the start of the chapter, get her out.
// it shows the next room a frame after she leaves this one
fn timer_shown(chapter: &Chapter, chapter_start: &Sim, inputs: &[Input], goal: Goal) -> usize {
    let timer = timer_frames(chapter, chapter_start, inputs);
    match goal {
        Goal::Room(_) => timer + 1,
        Goal::Finish => timer,
    }
}

// her state after the last of these inputs
fn after(chapter: &Chapter, start: &Sim, inputs: &[Input]) -> Player {
    let mut sim = start.clone();
    for &input in inputs {
        step_chapter(&mut sim, chapter, input);
    }
    sim.player
}

fn describe(player: &Player) -> String {
    format!(
        "at ({}, {}) going ({:.0}, {:.0}) with {} dashes and {:.0} stamina",
        player.position.x,
        player.position.y,
        player.speed.x,
        player.speed.y,
        player.dashes,
        player.stamina
    )
}

// searches one room for the fastest way to where the TAS goes next. slow without --release:
// cargo test --release --test search search_a_room -- --ignored --nocapture
// ROOM=lvl_2 picks the room. AFTER=target/routes/1A_lvl_1.tas arrives by that route, not the TAS's
#[test]
#[ignore]
fn search_a_room() {
    let chapter = or_skip!(common::chapter_1a());
    let (name, tas_entry, tas_here, goal) = room_as_the_tas_plays_it(&chapter);
    let (chapter_start, _) = tas_1a(&chapter);

    let after_route = std::env::var("AFTER").ok();
    let entry = match &after_route {
        Some(file) => {
            let text = std::fs::read_to_string(file).expect("could not read the route");
            let room = chapter.room_named(&name).expect("no room of that name");
            enter(
                &chapter,
                &chapter_start,
                &inputs_from_tas(&text, ROUTE_LABEL),
                room,
            )
        }
        None => tas_entry.clone(),
    };
    eprintln!("{name}: she arrives {}", describe(&entry.sim.player));
    eprintln!(
        "{name}: the TAS arrives {}",
        describe(&tas_entry.sim.player)
    );

    let began = std::time::Instant::now();
    let report = bucket_search(&chapter, &entry.sim, goal, search_limits());
    let seconds = began.elapsed().as_secs_f64();
    let most = report.states_per_frame.iter().max().copied().unwrap_or(0);
    let total: usize = report.states_per_frame.iter().sum();
    eprintln!("{name}: at most {most} states in a frame, {total} in all");
    let Some(found) = report.inputs else {
        let frames = report.states_per_frame.len();
        eprintln!("{name}: no route after {frames} frames, {seconds:.1} s");
        return;
    };

    // the route has to be real, and single-frame tweaks may shorten it
    assert_eq!(
        frames_to(&chapter, &entry.sim, &found, goal),
        Some(found.len())
    );
    let polished = improve(&chapter, &entry.sim, &found);
    let timer = timer_frames(&chapter, &entry.sim, &polished);
    eprintln!(
        "{name}: a route of {} frames on the chapter timer, {timer} after improve, in {seconds:.1} s. the TAS takes {}",
        timer_frames(&chapter, &entry.sim, &found),
        timer_frames(&chapter, &tas_entry.sim, &tas_here)
    );

    let whole = [entry.inputs.clone(), polished.clone()].concat();
    let tas_whole = [tas_entry.inputs.clone(), tas_here.clone()].concat();
    eprintln!(
        "{name}: Studio shows {} as she gets out, {} for the TAS",
        timer_shown(&chapter, &chapter_start, &whole, goal),
        timer_shown(&chapter, &chapter_start, &tas_whole, goal)
    );

    // how she leaves matters for the next room
    let leaves = after(&chapter, &entry.sim, &polished);
    let tas_leaves = after(&chapter, &tas_entry.sim, &tas_here);
    eprintln!("{name}: she leaves {}", describe(&leaves));
    eprintln!("{name}: the TAS leaves {}", describe(&tas_leaves));

    let arrived = if after_route.is_some() {
        "_after_route"
    } else {
        ""
    };
    let routes = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/routes");
    let path = routes.join(format!("1A_{name}{arrived}.tas"));
    // the game writes what it did on every frame here as it plays the route, to check with:
    // cargo run --release -- desync target/routes/1A_lvl_1_trace.txt
    let trace = routes.join(format!("1A_{name}{arrived}_trace.txt"));
    let trace = trace.display().to_string().replace('\\', "/");

    // chapter 1 opens with 1 frame and then 88 before she can move. the last of those is the
    // first row of the trace, which is the state the simulator starts from
    let file = format!(
        "# {name} in {timer} frames on the chapter timer, found by the search\nconsole load 1\n   1\n\n#Start\n  87\nExportGameInfo {trace}\n   1\n\n{ROUTE_LABEL}\n{}  60\nEndExportGameInfo\n",
        tas_lines(&whole)
    );
    std::fs::create_dir_all(&routes).expect("could not make the routes folder");
    std::fs::write(&path, file).expect("could not write the route");
    eprintln!("{name}: written to {}", path.display());
}

// what the search does with the TAS on each timer frame of a room, where she is then, and how
// many pixels from the goal the cap counts that as. slow without --release:
// ROOM=lvl_3 cargo test --release --test search the_tas_through_a_room -- --ignored --nocapture
#[test]
#[ignore]
fn the_tas_through_a_room() {
    let chapter = or_skip!(common::chapter_1a());
    let (name, entry, tas, goal) = room_as_the_tas_plays_it(&chapter);

    let fates = trace_route(&chapter, &entry.sim, &tas, goal, search_limits());
    let distances = DistanceMap::new(&chapter, entry.sim.room, goal);

    let mut sim = entry.sim.clone();
    let mut inputs = tas.iter().copied();
    for (frame, &fate) in (1..).zip(&fates) {
        // one frame on the timer is an input and then the freeze it starts, if any
        let mut pressed = inputs.next();
        while let Some(input) = pressed {
            step_chapter(&mut sim, &chapter, input);
            pressed = if sim.frozen() { inputs.next() } else { None };
        }

        let player = &sim.player;
        eprintln!(
            "{frame:4} {} at ({}, {}) going ({:.0}, {:.0}), {:?} px to go",
            fate_letter(fate),
            player.position.x,
            player.position.y,
            player.speed.x,
            player.speed.y,
            distances.to_goal(player.position)
        );
    }

    let count = |fate: Fate| fates.iter().filter(|&&f| f == fate).count();
    let letters: String = fates.iter().copied().map(fate_letter).collect();
    eprintln!("{name}: {letters}");
    eprintln!(
        "{name}: kept {}, sooner {}, late {}, too far {}, not reached {}",
        count(Fate::Kept),
        count(Fate::ReachedSooner),
        count(Fate::Late),
        count(Fate::TooFar),
        count(Fate::NotReached)
    );
}

// checks, on the states a search of a room carries, that the inputs the rules skip lead nowhere new:
// ROOM=lvl_2 cargo test --release --test search the_input_rules_hold_in_a_room -- --ignored --nocapture
#[test]
#[ignore]
fn the_input_rules_hold_in_a_room() {
    let chapter = or_skip!(common::chapter_1a());
    let (name, entry, _, goal) = room_as_the_tas_plays_it(&chapter);

    match check_input_rules(&chapter, &entry.sim, goal, search_limits()) {
        Ok(checked) => eprintln!("{name}: {checked} states checked, none lost by the rules"),
        Err(lost) => panic!("{name}: {lost}"),
    }
}
