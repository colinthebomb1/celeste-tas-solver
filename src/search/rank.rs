// which states a search keeps when it has more than it may carry

use crate::search::distance::DistanceMap;
use crate::sim::Sim;

pub trait Ranking {
    // how good a state is to keep. the states with the lowest ranks are kept
    fn rank(&self, sim: &Sim) -> u32;
}

// nearest the goal first, in pixels along the shortest open path. a place with no way to the
// goal comes last
impl Ranking for DistanceMap {
    fn rank(&self, sim: &Sim) -> u32 {
        self.to_goal(sim.player.position).unwrap_or(u32::MAX)
    }
}

// keeps the best states, up to this many, and puts them best first. states that rank the same
// go by their tie numbers, lowest first, which have to be different for every state.
//
// the order matters as much as which are kept: of the twins made on the next frame, the search
// keeps the one that comes from the state nearest the front
pub(crate) fn keep_best<T>(
    states: &mut Vec<(Sim, T)>,
    ties: &[u64],
    most: usize,
    ranking: &dyn Ranking,
) {
    // no two states have the same rank and tie number, so which are kept does not depend on
    // how the selection goes about it
    let places: Vec<(u32, u64)> = states
        .iter()
        .zip(ties)
        .map(|((sim, _), &tie)| (ranking.rank(sim), tie))
        .collect();
    let first_dropped = (places.len() > most).then(|| {
        let mut sorting = places.clone();
        *sorting.select_nth_unstable(most).1
    });

    // the states dropped are dropped where they lie, and only the ones kept are moved
    let mut every_place = places.iter();
    let mut kept_places = Vec::new();
    states.retain(|_| {
        let place = *every_place.next().expect("a place for every state");
        let kept = first_dropped.is_none_or(|dropped| place < dropped);
        if kept {
            kept_places.push(place);
        }
        kept
    });

    let mut best_first: Vec<usize> = (0..states.len()).collect();
    best_first.sort_unstable_by_key(|&index| kept_places[index]);
    let mut kept: Vec<Option<(Sim, T)>> = states.drain(..).map(Some).collect();
    states.extend(
        best_first
            .into_iter()
            .map(|index| kept[index].take().expect("each state is moved once")),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::at;
    use crate::level::room::Chapter;
    use crate::search::Goal;
    use crate::search::fixtures::row_of_rooms;

    // states standing at each of these places on the floor, numbered in the order given
    fn standing_at(chapter: &Chapter, places: &[i32]) -> Vec<(Sim, usize)> {
        places
            .iter()
            .enumerate()
            .map(|(number, &x)| (Sim::new(chapter, 0, at(x, 176)), number))
            .collect()
    }

    fn xs(states: &[(Sim, usize)]) -> Vec<i32> {
        states
            .iter()
            .map(|(sim, _)| sim.player.position.x)
            .collect()
    }

    fn numbers(states: &[(Sim, usize)]) -> Vec<usize> {
        states.iter().map(|(_, number)| *number).collect()
    }

    // the goal is the room to the right, so the further right the better
    fn to_the_right(chapter: &Chapter) -> DistanceMap {
        DistanceMap::new(chapter, 0, Goal::Room(1))
    }

    #[test]
    fn keeping_the_best_drops_the_ones_furthest_from_the_goal() {
        let chapter = row_of_rooms();
        let mut states = standing_at(&chapter, &[20, 70, 40, 60]);

        keep_best(&mut states, &[0, 1, 2, 3], 2, &to_the_right(&chapter));
        assert_eq!(xs(&states), [70, 60]);
    }

    #[test]
    fn the_states_kept_come_best_first() {
        let chapter = row_of_rooms();
        let mut states = standing_at(&chapter, &[60, 20, 70, 10, 80, 40]);

        keep_best(&mut states, &[0, 1, 2, 3, 4, 5], 4, &to_the_right(&chapter));
        assert_eq!(xs(&states), [80, 70, 60, 40]);
    }

    #[test]
    fn states_are_put_best_first_even_when_there_is_room_for_them_all() {
        let chapter = row_of_rooms();
        let mut states = standing_at(&chapter, &[20, 70, 40]);

        keep_best(&mut states, &[0, 1, 2], 10, &to_the_right(&chapter));
        assert_eq!(xs(&states), [70, 40, 20]);
    }

    #[test]
    fn states_that_rank_the_same_go_by_their_tie_numbers() {
        let chapter = row_of_rooms();
        // all in one place, so all the same rank
        let mut states = standing_at(&chapter, &[40, 40, 40, 40, 40]);

        keep_best(
            &mut states,
            &[50, 10, 40, 20, 30],
            3,
            &to_the_right(&chapter),
        );
        assert_eq!(numbers(&states), [1, 3, 4]);
    }

    #[test]
    fn rank_comes_before_the_tie_number() {
        let chapter = row_of_rooms();
        let mut states = standing_at(&chapter, &[20, 70]);

        keep_best(&mut states, &[1, 2], 1, &to_the_right(&chapter));
        assert_eq!(xs(&states), [70]);
    }

    #[test]
    fn the_order_the_states_came_in_does_not_change_what_is_kept() {
        let chapter = row_of_rooms();
        let ranking = to_the_right(&chapter);

        let mut one_way = standing_at(&chapter, &[40, 40, 70, 40]);
        keep_best(&mut one_way, &[4, 2, 9, 7], 2, &ranking);
        let mut another = standing_at(&chapter, &[40, 70, 40, 40]);
        keep_best(&mut another, &[7, 9, 2, 4], 2, &ranking);

        // the one at 70, then the one with tie number 2, wherever they were in line
        assert_eq!(numbers(&one_way), [2, 1]);
        assert_eq!(numbers(&another), [1, 2]);
    }

    #[test]
    fn a_place_with_no_way_to_the_goal_ranks_last() {
        let chapter = row_of_rooms();
        let distances = to_the_right(&chapter);

        // inside the floor
        let stuck = Sim::new(&chapter, 0, at(40, 184));
        let far = Sim::new(&chapter, 0, at(8, 176));
        assert_eq!(distances.rank(&stuck), u32::MAX);
        assert!(distances.rank(&far) < distances.rank(&stuck));
    }
}
