// which states a search keeps when it has more than it may carry

use std::collections::BTreeMap;

use crate::player::State;
use crate::search::distance::DistanceMap;
use crate::sim::Sim;

// sideways speeds this far apart, in px/s, are in different speed classes
const SPEED_CLASS: f32 = 100.0;

// every thread of a search reads the ranking at once
pub trait Ranking: Sync {
    // how good a state is to keep. the states with the lowest ranks are kept
    fn rank(&self, sim: &Sim) -> u32;

    // the kind of state it is. each kind keeps a share of the search's room for its own best,
    // so a state setting something up is not crowded out by states that are already ahead
    fn group(&self, sim: &Sim) -> u32;
}

// states moving at about the same sideways speed, with the same dashes, doing the same thing
pub(crate) fn by_speed_dashes_and_state(sim: &Sim) -> u32 {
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

// nearest the goal first, in pixels along the shortest open path. a place with no way to the
// goal comes last
impl Ranking for DistanceMap {
    fn rank(&self, sim: &Sim) -> u32 {
        self.to_goal(sim.player.position).unwrap_or(u32::MAX)
    }

    fn group(&self, sim: &Sim) -> u32 {
        by_speed_dashes_and_state(sim)
    }
}

// one of the states a search is choosing among
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Placed {
    pub(crate) group: u32,
    // lower is better
    pub(crate) rank: u32,
    // tells apart states of the same rank, lowest first. no two states have the same
    pub(crate) tie: u64,
}

impl Placed {
    fn order(&self) -> (u32, u64) {
        (self.rank, self.tie)
    }
}

// the first `most` of these by rank, in no order, and then the rest
fn split_off_best(
    placed: &[Placed],
    mut indexes: Vec<usize>,
    most: usize,
) -> (Vec<usize>, Vec<usize>) {
    if indexes.len() <= most {
        return (indexes, Vec::new());
    }
    if most == 0 {
        return (Vec::new(), indexes);
    }

    // no two are the same, so which are picked does not depend on how the selection goes
    // about it
    indexes.select_nth_unstable_by_key(most - 1, |&index| placed[index].order());
    let rest = indexes.split_off(most);
    (indexes, rest)
}

// picks the states to keep, up to this many, and gives where each is in the list, best first.
// every group gets an equal share for its best, and what is left of the room goes to the best
// of the rest, whatever their group.
//
// the order matters as much as which are picked: of the twins made on the next frame, the
// search keeps the one that comes from the state nearest the front
pub(crate) fn best_first(placed: &[Placed], most: usize) -> Vec<usize> {
    let mut groups: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (index, state) in placed.iter().enumerate() {
        groups.entry(state.group).or_default().push(index);
    }
    let share = most / groups.len().max(1);

    let mut kept = Vec::new();
    let mut passed_over = Vec::new();
    for (_, indexes) in groups {
        let (best, rest) = split_off_best(placed, indexes, share);
        kept.extend(best);
        passed_over.extend(rest);
    }
    let (best, _) = split_off_best(placed, passed_over, most - kept.len());
    kept.extend(best);

    kept.sort_unstable_by_key(|&index| placed[index].order());
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::at;
    use crate::search::Goal;
    use crate::search::fixtures::row_of_rooms;

    // states of one group, each with a rank and a tie number
    fn one_group(places: &[(u32, u64)]) -> Vec<Placed> {
        places
            .iter()
            .map(|&(rank, tie)| Placed {
                group: 0,
                rank,
                tie,
            })
            .collect()
    }

    // states with a group and a rank, told apart by the order they are given in
    fn grouped(places: &[(u32, u32)]) -> Vec<Placed> {
        places
            .iter()
            .zip(0..)
            .map(|(&(group, rank), tie)| Placed { group, rank, tie })
            .collect()
    }

    #[test]
    fn the_best_are_the_ones_with_the_lowest_ranks() {
        let placed = one_group(&[(20, 0), (70, 1), (40, 2), (60, 3)]);
        assert_eq!(best_first(&placed, 2), [0, 2]);
    }

    #[test]
    fn they_come_best_first() {
        let placed = one_group(&[(60, 0), (20, 1), (70, 2), (10, 3), (80, 4), (40, 5)]);
        assert_eq!(best_first(&placed, 4), [3, 1, 5, 0]);
    }

    #[test]
    fn they_are_put_best_first_even_when_there_is_room_for_them_all() {
        let placed = one_group(&[(20, 0), (70, 1), (40, 2)]);
        assert_eq!(best_first(&placed, 10), [0, 2, 1]);
    }

    #[test]
    fn the_same_rank_goes_by_the_tie_number() {
        let placed = one_group(&[(5, 50), (5, 10), (5, 40), (5, 20), (5, 30)]);
        assert_eq!(best_first(&placed, 3), [1, 3, 4]);
    }

    #[test]
    fn rank_comes_before_the_tie_number() {
        let placed = one_group(&[(9, 1), (3, 2)]);
        assert_eq!(best_first(&placed, 1), [1]);
    }

    #[test]
    fn the_order_they_are_given_in_does_not_change_which_are_picked() {
        let picked = |places: &[(u32, u64)]| -> Vec<(u32, u64)> {
            best_first(&one_group(places), 2)
                .into_iter()
                .map(|index| places[index])
                .collect()
        };
        assert_eq!(picked(&[(5, 4), (5, 2), (1, 9), (5, 7)]), [(1, 9), (5, 2)]);
        assert_eq!(picked(&[(5, 7), (1, 9), (5, 2), (5, 4)]), [(1, 9), (5, 2)]);
    }

    #[test]
    fn none_of_nothing_is_nothing() {
        assert_eq!(best_first(&[], 5), [] as [usize; 0]);
        assert_eq!(best_first(&one_group(&[(1, 1)]), 0), [] as [usize; 0]);
    }

    #[test]
    fn every_group_gets_a_share_for_its_best() {
        // group 1 is behind every state of group 0, and still keeps its best two
        let placed = grouped(&[
            (0, 10),
            (0, 11),
            (0, 12),
            (0, 13),
            (1, 90),
            (1, 91),
            (1, 92),
        ]);
        assert_eq!(best_first(&placed, 4), [0, 1, 4, 5]);
    }

    #[test]
    fn a_share_a_group_cannot_fill_goes_to_the_best_of_the_rest() {
        // group 1 has one state for its share of two, so group 0 gets a third
        let placed = grouped(&[(0, 10), (0, 11), (0, 12), (0, 13), (1, 90)]);
        assert_eq!(best_first(&placed, 4), [0, 1, 2, 4]);
    }

    #[test]
    fn room_that_does_not_divide_evenly_goes_to_the_best_of_the_rest() {
        // three groups share a room of 5: one each, and the two left over by rank
        let placed = grouped(&[
            (0, 10),
            (0, 11),
            (0, 12),
            (1, 50),
            (1, 51),
            (2, 90),
            (2, 91),
        ]);
        assert_eq!(best_first(&placed, 5), [0, 1, 2, 3, 5]);
    }

    #[test]
    fn with_more_groups_than_room_the_best_are_kept_whatever_their_group() {
        let placed = grouped(&[(0, 40), (1, 10), (2, 30), (3, 20)]);
        assert_eq!(best_first(&placed, 2), [1, 3]);
    }

    #[test]
    fn it_never_keeps_more_than_there_is_room_for() {
        let placed: Vec<Placed> = (0..50)
            .map(|number| Placed {
                group: number % 7,
                rank: 100 - number,
                tie: number as u64,
            })
            .collect();
        for most in [0, 1, 3, 7, 20, 49, 50, 80] {
            assert_eq!(best_first(&placed, most).len(), most.min(50));
        }
    }

    #[test]
    fn states_at_different_speeds_or_dashes_are_in_different_groups() {
        let chapter = row_of_rooms();
        let slow = Sim::new(&chapter, 0, at(20, 176));
        let mut fast = slow.clone();
        fast.player.speed.x = -250.0;
        let mut dashless = slow.clone();
        dashless.player.dashes = 0;
        let mut climbing = slow.clone();
        climbing.player.state = State::Climb;
        let mut a_little_faster = slow.clone();
        a_little_faster.player.speed.x = 40.0;

        let group = by_speed_dashes_and_state;
        assert_ne!(group(&slow), group(&fast));
        assert_ne!(group(&slow), group(&dashless));
        assert_ne!(group(&slow), group(&climbing));
        assert_eq!(group(&slow), group(&a_little_faster));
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
