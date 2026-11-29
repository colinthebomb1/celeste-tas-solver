// the game's own chapter 1A and the community TAS of it, to measure the simulator and the search against

use crate::geom::{IVec2, Vec2};
use crate::level::map::{Element, find_celeste_dir, load_chapter, load_map};
use crate::level::room::Chapter;
use crate::player::{Input, Player, State};
use crate::search::{Goal, Outcome, play};
use crate::sim::{Sim, step_chapter};
use crate::trace::parse_trace;

// every frame of the community TAS as the game played it
const TAS_TRACE_1A: &str = include_str!("../tests/traces/community/1A_full.txt");

pub fn map_1a() -> Option<Element> {
    let path = find_celeste_dir()?.join("Content/Maps/1-ForsakenCity.bin");
    Some(load_map(&path).expect("failed to read 1A map"))
}

pub fn chapter_1a() -> Option<Chapter> {
    Some(load_chapter(&map_1a()?).expect("failed to load 1A"))
}

pub fn column(line: &str, index: usize) -> &str {
    line.split('\t').nth(index).expect("missing column")
}

// position is read as f64 so the subpixel keeps all its bits away from the origin
pub fn start_state(text: &str) -> Player {
    let first = parse_trace(text)[0];
    let row = text.lines().nth(1).expect("empty trace");
    let (x, y) = column(row, 4).split_once(", ").expect("bad position");
    let (x, y): (f64, f64) = (x.parse().unwrap(), y.parse().unwrap());
    let position = IVec2 {
        x: x.round() as i32,
        y: y.round() as i32,
    };
    let subpixel = Vec2 {
        x: (x - x.round()) as f32,
        y: (y - y.round()) as f32,
    };
    Player::new(position, subpixel, first.speed)
}

// the trace's Inputs column looks like "3/   5,R,X"
pub fn input_from_row(row: &str) -> Input {
    let (_, line) = column(row, 1).split_once('/').expect("bad inputs column");
    let mut input = Input::default();
    for key in line.split(',').skip(1) {
        match key.trim() {
            "L" => input.move_x = -1,
            "R" => input.move_x = 1,
            "U" => input.move_y = -1,
            "D" => input.move_y = 1,
            "J" => input.jump = true,
            "K" => input.jump2 = true,
            "X" | "C" => input.dash = true,
            "Z" | "V" => input.demodash = true,
            "G" => input.grab = true,
            _ => {}
        }
    }
    input
}

// the state chapter 1 starts in, and the community TAS's inputs for the whole of it
pub fn tas_1a(chapter: &Chapter) -> (Sim, Vec<Input>) {
    let first_two_lines: String = TAS_TRACE_1A
        .lines()
        .take(2)
        .map(|line| format!("{line}\n"))
        .collect();
    let room = chapter.room_named("lvl_1").expect("no lvl_1");
    let start = Sim::new(chapter, room, start_state(&first_two_lines));

    // row 0 is the starting state. each row after it is one frame's input
    let inputs = TAS_TRACE_1A.lines().skip(2).map(input_from_row).collect();
    (start, inputs)
}

// her state on arriving in a room, free to move, and every input since the chapter began
#[derive(Clone)]
pub struct Entry {
    pub sim: Sim,
    pub inputs: Vec<Input>,
}

// plays these inputs from the start of the chapter until she is in this room and free to move.
// once they run out nothing is pressed, which is how a saved route sits through a transition
pub fn enter(chapter: &Chapter, start: &Sim, inputs: &[Input], room: usize) -> Entry {
    let mut sim = start.clone();
    let mut played = Vec::new();

    while sim.room != room || sim.in_transition() {
        assert!(!sim.player.dead, "she died on the way to the room");
        assert!(played.len() < 100_000, "she never got to the room");

        let input = inputs.get(played.len()).copied().unwrap_or_default();
        step_chapter(&mut sim, chapter, input);
        played.push(input);
    }

    Entry {
        sim,
        inputs: played,
    }
}

// one room of the chapter as the TAS plays it
#[derive(Clone)]
pub struct Visit {
    // an index into Chapter::rooms
    pub room: usize,
    // her state on arriving, free to move
    pub entry: Sim,
    // how many of the TAS's inputs were played before she arrived
    pub arrived_after: usize,
    // the TAS's inputs from then until the frame it gets out
    pub inputs: Vec<Input>,
    // where the TAS goes next
    pub goal: Goal,
}

// every room the TAS goes through, in order, up to the one it finishes the chapter in
pub fn visits_1a(chapter: &Chapter) -> Vec<Visit> {
    let (mut sim, tas) = tas_1a(chapter);
    let mut played = 0;
    let mut visits = Vec::new();

    loop {
        let rest = &tas[played..];
        let (frames, goal) = match play(chapter, &sim, rest) {
            Outcome::LeftRoom { frames, to } => (frames, Goal::Room(to)),
            Outcome::Finished { frames } => (frames, Goal::Finish),
            other => panic!(
                "the TAS does not get out of {}: {other:?}",
                chapter.rooms[sim.room].name
            ),
        };
        visits.push(Visit {
            room: sim.room,
            entry: sim.clone(),
            arrived_after: played,
            inputs: rest[..frames].to_vec(),
            goal,
        });
        if goal == Goal::Finish {
            return visits;
        }

        // out of this room, then through the transition into the next
        let mut left = frames;
        while left > 0 || sim.in_transition() {
            let input = tas.get(played).copied().unwrap_or_default();
            step_chapter(&mut sim, chapter, input);
            played += 1;
            left = left.saturating_sub(1);
        }
    }
}

// the game prints Math.Round(v, 12): scale by 1e12 as a double, round half to even
fn rounded(value: f64) -> String {
    let scaled = (value.abs() * 1e12).round_ties_even() as u64;
    let sign = if value < 0.0 { "-" } else { "" };
    format!(
        "{sign}{}.{:012}",
        scaled / 1_000_000_000_000,
        scaled % 1_000_000_000_000
    )
}

fn has_status(row: &str, status: &str) -> bool {
    column(row, 7).split(' ').any(|word| word == status)
}

// her position, speed and state the way a trace row shows them
fn as_the_game_shows(player: &Player) -> String {
    let x = player.position.x as f64 + player.subpixel.x as f64;
    let y = player.position.y as f64 + player.subpixel.y as f64;
    let state = match player.state {
        State::Normal => "StNormal",
        State::Climb => "StClimb",
        State::DashStart | State::Dash { .. } => "StDash",
    };
    format!(
        "at {}, {} going {}, {} in {state}{}",
        rounded(x),
        rounded(y),
        rounded(player.speed.x as f64),
        rounded(player.speed.y as f64),
        if player.dead { ", dead" } else { "" }
    )
}

fn as_the_row_shows(row: &str) -> String {
    format!(
        "at {} going {} in {}{}",
        column(row, 4),
        column(row, 5),
        column(row, 6),
        if has_status(row, "Dead") {
            ", dead"
        } else {
            ""
        }
    )
}

// the first frame the simulator and the game disagree on
#[derive(Debug, Clone, PartialEq)]
pub struct Desync {
    // frames since the trace began
    pub frame: usize,
    // the room the simulator has her in
    pub room: String,
    // the TAS file's line, the inputs held and the chapter timer, as the trace gives them
    pub line: String,
    pub inputs: String,
    pub timer: String,
    pub simulator: String,
    pub game: String,
}

// plays the inputs in a trace the game exported from the start of chapter 1 and checks her
// position, speed and state against it on every frame. gives how many frames matched, and the
// first that didn't. frames of a room transition are passed over, as she isn't simulated then
pub fn follow_trace(chapter: &Chapter, text: &str) -> (usize, Option<Desync>) {
    // the run ends when the ending cutscene takes over
    let rows: Vec<&str> = text
        .lines()
        .skip(1)
        .take_while(|row| !has_status(row, "Cutscene"))
        .collect();
    let first_two_lines: String = text
        .lines()
        .take(2)
        .map(|line| format!("{line}\n"))
        .collect();

    let room = chapter.room_named("lvl_1").expect("no lvl_1");
    let mut sim = Sim::new(chapter, room, start_state(&first_two_lines));
    let mut matched = 0;

    for (frame, &row) in rows.iter().enumerate().skip(1) {
        let mid_transition = sim.in_transition();
        step_chapter(&mut sim, chapter, input_from_row(row));
        if mid_transition && sim.in_transition() {
            continue;
        }

        let (simulator, game) = (as_the_game_shows(&sim.player), as_the_row_shows(row));
        if simulator != game {
            let desync = Desync {
                frame,
                room: chapter.rooms[sim.room].name.clone(),
                line: column(row, 0).trim().to_string(),
                inputs: column(row, 1).trim().to_string(),
                timer: column(row, 3).trim().to_string(),
                simulator,
                game,
            };
            return (matched, Some(desync));
        }
        matched = frame;
    }

    (matched, None)
}
