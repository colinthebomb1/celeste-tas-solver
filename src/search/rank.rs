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

// keeps the best states, up to this many
pub(crate) fn keep_best<T>(states: &mut Vec<(Sim, T)>, most: usize, ranking: &dyn Ranking) {
    if states.len() <= most {
        return;
    }

    states.select_nth_unstable_by_key(most, |(sim, _)| ranking.rank(sim));
    states.truncate(most);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::at;
    use crate::search::Goal;
    use crate::search::fixtures::row_of_rooms;

    #[test]
    fn keeping_the_best_drops_the_ones_furthest_from_the_goal() {
        let chapter = row_of_rooms();
        let distances = DistanceMap::new(&chapter, 0, Goal::Room(1));
        let mut states: Vec<(Sim, ())> = [20, 70, 40, 60]
            .into_iter()
            .map(|x| (Sim::new(&chapter, 0, at(x, 176)), ()))
            .collect();

        keep_best(&mut states, 2, &distances);
        let mut kept: Vec<i32> = states
            .iter()
            .map(|(sim, _)| sim.player.position.x)
            .collect();
        kept.sort();
        assert_eq!(kept, vec![60, 70]);
    }

    #[test]
    fn nothing_is_dropped_when_there_is_room_for_every_state() {
        let chapter = row_of_rooms();
        let distances = DistanceMap::new(&chapter, 0, Goal::Room(1));
        let mut states: Vec<(Sim, ())> = [20, 70]
            .into_iter()
            .map(|x| (Sim::new(&chapter, 0, at(x, 176)), ()))
            .collect();

        keep_best(&mut states, 2, &distances);
        assert_eq!(states.len(), 2);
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
