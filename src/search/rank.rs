// which states a search keeps when it has more than it may carry

use crate::search::distance::DistanceMap;
use crate::sim::Sim;

// every thread of a search reads the ranking at once
pub trait Ranking: Sync {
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

// picks the best of these, up to this many, and gives where each is in the list, best first.
// each is a rank and then a tie number, lowest first, and no two may be the same.
//
// the order matters as much as which are picked: of the twins made on the next frame, the
// search keeps the one that comes from the state nearest the front
pub(crate) fn best_first(places: &[(u32, u64)], most: usize) -> Vec<usize> {
    let mut best: Vec<usize> = (0..places.len()).collect();

    // no two are the same, so which are picked does not depend on how the selection goes
    // about it
    if best.len() > most {
        best.select_nth_unstable_by_key(most, |&index| places[index]);
        best.truncate(most);
    }
    best.sort_unstable_by_key(|&index| places[index]);

    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::at;
    use crate::search::Goal;
    use crate::search::fixtures::row_of_rooms;

    #[test]
    fn the_best_are_the_ones_with_the_lowest_ranks() {
        let places = [(20, 0), (70, 1), (40, 2), (60, 3)];
        assert_eq!(best_first(&places, 2), [0, 2]);
    }

    #[test]
    fn they_come_best_first() {
        let places = [(60, 0), (20, 1), (70, 2), (10, 3), (80, 4), (40, 5)];
        assert_eq!(best_first(&places, 4), [3, 1, 5, 0]);
    }

    #[test]
    fn they_are_put_best_first_even_when_there_is_room_for_them_all() {
        let places = [(20, 0), (70, 1), (40, 2)];
        assert_eq!(best_first(&places, 10), [0, 2, 1]);
    }

    #[test]
    fn the_same_rank_goes_by_the_tie_number() {
        let places = [(5, 50), (5, 10), (5, 40), (5, 20), (5, 30)];
        assert_eq!(best_first(&places, 3), [1, 3, 4]);
    }

    #[test]
    fn rank_comes_before_the_tie_number() {
        let places = [(9, 1), (3, 2)];
        assert_eq!(best_first(&places, 1), [1]);
    }

    #[test]
    fn the_order_they_are_given_in_does_not_change_which_are_picked() {
        let one_way = [(5, 4), (5, 2), (1, 9), (5, 7)];
        let another = [(5, 7), (1, 9), (5, 2), (5, 4)];

        let picked = |places: &[(u32, u64)]| -> Vec<(u32, u64)> {
            best_first(places, 2)
                .into_iter()
                .map(|index| places[index])
                .collect()
        };
        assert_eq!(picked(&one_way), [(1, 9), (5, 2)]);
        assert_eq!(picked(&another), [(1, 9), (5, 2)]);
    }

    #[test]
    fn none_of_nothing_is_nothing() {
        assert_eq!(best_first(&[], 5), [] as [usize; 0]);
        assert_eq!(best_first(&[(1, 1)], 0), [] as [usize; 0]);
    }

    #[test]
    fn nearer_the_goal_ranks_better() {
        let chapter = row_of_rooms();
        let distances = DistanceMap::new(&chapter, 0, Goal::Room(1));

        // the goal is the room to the right
        let near = Sim::new(&chapter, 0, at(70, 176));
        let far = Sim::new(&chapter, 0, at(8, 176));
        assert!(distances.rank(&near) < distances.rank(&far));
    }

    #[test]
    fn a_place_with_no_way_to_the_goal_ranks_last() {
        let chapter = row_of_rooms();
        let distances = DistanceMap::new(&chapter, 0, Goal::Room(1));

        // inside the floor
        let stuck = Sim::new(&chapter, 0, at(40, 184));
        let far = Sim::new(&chapter, 0, at(8, 176));
        assert_eq!(distances.rank(&stuck), u32::MAX);
        assert!(distances.rank(&far) < distances.rank(&stuck));
    }
}
