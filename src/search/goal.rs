use crate::sim::Sim;

// where a search is trying to get to
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    // an index into Chapter::rooms
    Room(usize),
    Finish,
}

// the goal she is at, if she has just finished the chapter or begun to leave the room
pub(crate) fn reached(sim: &Sim) -> Option<Goal> {
    if sim.player.finished {
        Some(Goal::Finish)
    } else {
        sim.entering().map(Goal::Room)
    }
}
