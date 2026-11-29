use crate::player::Input;

// the keys held on one frame, in the order TAS files list them
fn keys(input: Input) -> Vec<&'static str> {
    let held = [
        (input.move_x == -1, "L"),
        (input.move_x == 1, "R"),
        (input.move_y == -1, "U"),
        (input.move_y == 1, "D"),
        (input.jump, "J"),
        (input.jump2, "K"),
        (input.dash, "X"),
        (input.demodash, "Z"),
        (input.grab, "G"),
    ];

    held.into_iter()
        .filter(|(down, _)| *down)
        .map(|(_, key)| key)
        .collect()
}

// the lines of a TAS file for these inputs: a frame count, then the keys held that long
pub fn tas_lines(inputs: &[Input]) -> String {
    let mut lines = String::new();

    for same in inputs.chunk_by(|a, b| a == b) {
        let mut parts = vec![format!("{:4}", same.len())];
        parts.extend(keys(same[0]).into_iter().map(String::from));

        lines.push_str(&parts.join(","));
        lines.push('\n');
    }

    lines
}

// where the inputs of a route file begin: the first frame she can move in chapter 1
pub const ROUTE_LABEL: &str = "#lvl_1";

// a TAS file that plays these inputs from the start of chapter 1. if a trace path is given,
// the game writes what it did on every frame there as it plays, for the desync command to check
pub fn route_file(title: &str, inputs: &[Input], trace: Option<&str>) -> String {
    // chapter 1 opens with 1 frame and then 88 before she can move. the last of those is the
    // first row of a trace, which is the state the simulator starts from
    let (start_export, end_export) = match trace {
        Some(path) => (format!("ExportGameInfo {path}\n"), "EndExportGameInfo\n"),
        None => (String::new(), ""),
    };

    format!(
        "# {title}\nconsole load 1\n   1\n\n#Start\n  87\n{start_export}   1\n\n{ROUTE_LABEL}\n{}  60\n{end_export}",
        tas_lines(inputs)
    )
}

// the inputs in a TAS file from the line after this label on, one for each frame.
// labels, commands and blank lines are skipped
pub fn inputs_from_tas(text: &str, label: &str) -> Vec<Input> {
    let mut inputs = Vec::new();

    for line in text.lines().skip_while(|line| line.trim() != label).skip(1) {
        let mut parts = line.trim().split(',');
        let Some(Ok(frames)) = parts.next().map(|count| count.trim().parse::<usize>()) else {
            continue;
        };

        let mut input = Input::default();
        for key in parts {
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
        inputs.extend(std::iter::repeat_n(input, frames));
    }

    inputs
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn frames_with_the_same_keys_share_a_line() {
        let dash = Input {
            dash: true,
            ..RIGHT
        };
        let jump = Input {
            jump: true,
            ..RIGHT
        };
        let inputs = [vec![dash; 5], vec![jump; 6], vec![RIGHT; 5]].concat();

        assert_eq!(tas_lines(&inputs), "   5,R,X\n   6,R,J\n   5,R\n");
    }

    #[test]
    fn frames_with_no_keys_are_just_a_count() {
        assert_eq!(tas_lines(&[NONE; 40]), "  40\n");
    }

    #[test]
    fn no_inputs_is_no_lines() {
        assert_eq!(tas_lines(&[]), "");
    }

    #[test]
    fn every_key_has_its_letter() {
        let left_up = Input {
            move_x: -1,
            move_y: -1,
            jump2: true,
            demodash: true,
            ..NONE
        };
        let right_down = Input {
            move_y: 1,
            jump: true,
            dash: true,
            grab: true,
            ..RIGHT
        };

        assert_eq!(tas_lines(&[left_up]), "   1,L,U,K,Z\n");
        assert_eq!(tas_lines(&[right_down]), "   1,R,D,J,X,G\n");
    }

    #[test]
    fn a_file_reads_back_as_the_inputs_it_was_written_from() {
        let dash = Input {
            move_y: -1,
            dash: true,
            ..RIGHT
        };
        let hop = Input {
            move_x: -1,
            jump2: true,
            grab: true,
            ..NONE
        };
        let inputs = [vec![dash; 5], vec![NONE; 3], vec![hop; 1], vec![RIGHT; 7]].concat();

        let file = format!("#room\n{}", tas_lines(&inputs));
        assert_eq!(inputs_from_tas(&file, "#room"), inputs);
    }

    #[test]
    fn reading_skips_everything_that_is_not_a_line_of_frames() {
        let file = "console load 1\n   1\n\n#Start\n  88\n\n#lvl_1\n   2,R\n\n#lvl_2\nSet, Player.X, 5\n   1\n";

        // the lines before the label are left out, and the label after it is passed over
        assert_eq!(inputs_from_tas(file, "#lvl_1"), vec![RIGHT, RIGHT, NONE]);
    }

    #[test]
    fn reading_knows_both_dash_buttons_and_both_demodash_buttons() {
        let dash = Input { dash: true, ..NONE };
        let demodash = Input {
            demodash: true,
            ..NONE
        };

        let file = "#room\n   1,X\n   1,C\n   1,Z\n   1,V\n";
        assert_eq!(
            inputs_from_tas(file, "#room"),
            vec![dash, dash, demodash, demodash]
        );
    }

    #[test]
    fn a_label_that_is_not_there_gives_no_inputs() {
        assert_eq!(inputs_from_tas("#lvl_1\n   5,R\n", "#lvl_9"), vec![]);
    }

    #[test]
    fn the_same_keys_apart_get_separate_lines() {
        let inputs = [RIGHT, NONE, RIGHT];
        assert_eq!(tas_lines(&inputs), "   1,R\n   1\n   1,R\n");
    }
}
