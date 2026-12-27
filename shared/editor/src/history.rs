//! Undo tree. Every edit is a node; undoing then editing creates a new branch instead of
//! discarding the redo history. Redo follows the most recently used branch. Consecutive
//! edits can share a group (e.g. typing a word) so they undo as one step.

use crate::change::ChangeSet;
use crate::selection::Selection;

#[derive(Debug, Clone)]
struct Node {
    parent: usize,
    children: Vec<usize>,
    /// The child that redo follows.
    last_child: Option<usize>,
    forward: ChangeSet,
    inverse: ChangeSet,
    before: Selection,
    after: Selection,
    group: u64,
}

#[derive(Debug, Clone)]
pub struct History {
    nodes: Vec<Node>,
    current: usize,
    next_group: u64,
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

/// One step to apply when undoing or redoing.
#[derive(Debug, Clone)]
pub struct Step {
    pub changes: ChangeSet,
    pub selection: Selection,
}

impl History {
    pub fn new() -> Self {
        Self {
            nodes: vec![Node {
                parent: 0,
                children: Vec::new(),
                last_child: None,
                forward: ChangeSet::default(),
                inverse: ChangeSet::default(),
                before: Selection::point(0),
                after: Selection::point(0),
                group: 0,
            }],
            current: 0,
            next_group: 1,
        }
    }

    /// The id of the current state, for "is this the saved state?" checks.
    pub fn current(&self) -> usize {
        self.current
    }

    pub fn len(&self) -> usize {
        self.nodes.len() - 1
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Records an applied edit. With `merge`, it joins the current node's group.
    pub fn commit(
        &mut self,
        forward: ChangeSet,
        inverse: ChangeSet,
        before: Selection,
        after: Selection,
        merge: bool,
    ) {
        let group = if merge && self.current != 0 {
            self.nodes[self.current].group
        } else {
            self.next_group += 1;
            self.next_group
        };
        let id = self.nodes.len();
        self.nodes.push(Node {
            parent: self.current,
            children: Vec::new(),
            last_child: None,
            forward,
            inverse,
            before,
            after,
            group,
        });
        let parent = &mut self.nodes[self.current];
        parent.children.push(id);
        parent.last_child = Some(id);
        self.current = id;
    }

    /// Steps to undo the current group, in order. Moves `current` to before the group.
    pub fn undo(&mut self) -> Vec<Step> {
        let mut steps = Vec::new();
        if self.current == 0 {
            return steps;
        }
        let group = self.nodes[self.current].group;
        while self.current != 0 && self.nodes[self.current].group == group {
            let node = &self.nodes[self.current];
            steps.push(Step {
                changes: node.inverse.clone(),
                selection: node.before.clone(),
            });
            let parent = node.parent;
            self.nodes[parent].last_child = Some(self.current);
            self.current = parent;
        }
        steps
    }

    /// Steps to redo the next group along the most recent branch.
    pub fn redo(&mut self) -> Vec<Step> {
        let mut steps = Vec::new();
        let Some(first) = self.nodes[self.current].last_child else {
            return steps;
        };
        let group = self.nodes[first].group;
        let mut next = Some(first);
        while let Some(id) = next {
            if self.nodes[id].group != group {
                break;
            }
            let node = &self.nodes[id];
            steps.push(Step {
                changes: node.forward.clone(),
                selection: node.after.clone(),
            });
            self.current = id;
            next = node.last_child;
        }
        steps
    }

    /// Number of branches at the current node (more than one means an undo tree fork).
    pub fn branches_here(&self) -> usize {
        self.nodes[self.current].children.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ropey::Rope;

    fn edit(h: &mut History, rope: &mut Rope, from: usize, to: usize, text: &str, merge: bool) {
        let cs = ChangeSet::single(from, to, text);
        let (inv, _) = cs.apply(rope);
        h.commit(
            cs,
            inv,
            Selection::point(from),
            Selection::point(from),
            merge,
        );
    }

    fn run(rope: &mut Rope, steps: Vec<Step>) -> usize {
        let n = steps.len();
        for s in steps {
            s.changes.apply(rope);
        }
        n
    }

    #[test]
    fn grouped_undo_redo() {
        let mut rope = Rope::new();
        let mut h = History::new();
        edit(&mut h, &mut rope, 0, 0, "a", false);
        edit(&mut h, &mut rope, 1, 1, "b", true);
        edit(&mut h, &mut rope, 2, 2, " ", false);
        assert_eq!(rope.to_string(), "ab ");
        assert_eq!(run(&mut rope, h.undo()), 1);
        assert_eq!(rope.to_string(), "ab");
        assert_eq!(run(&mut rope, h.undo()), 2);
        assert_eq!(rope.to_string(), "");
        assert_eq!(run(&mut rope, h.undo()), 0);
        assert_eq!(run(&mut rope, h.redo()), 2);
        assert_eq!(rope.to_string(), "ab");
        assert_eq!(run(&mut rope, h.redo()), 1);
        assert_eq!(rope.to_string(), "ab ");
        assert_eq!(run(&mut rope, h.redo()), 0);
    }

    #[test]
    fn branches_are_kept() {
        let mut rope = Rope::new();
        let mut h = History::new();
        edit(&mut h, &mut rope, 0, 0, "x", false);
        run(&mut rope, h.undo());
        edit(&mut h, &mut rope, 0, 0, "y", false);
        assert_eq!(rope.to_string(), "y");
        run(&mut rope, h.undo());
        assert_eq!(h.branches_here(), 2);
        // Redo follows the most recent branch ("y"); the "x" branch is still in the tree.
        run(&mut rope, h.redo());
        assert_eq!(rope.to_string(), "y");
        assert_eq!(h.len(), 2);
    }
}
