//! Check the complete subtree roots supplied by a lightwalletd server
//! against the frontier of the tree at the requested anchor.

use incrementalmerkletree::{
    frontier::{CommitmentTree, PathFiller},
    Hashable, Level,
};

/// The height of the subtrees a lightwalletd server reports roots for.
pub(crate) const SHARD_HEIGHT: u8 = 16;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RootError {
    /// Fewer roots than the tree at the anchor has complete subtrees.
    MissingRoots { have: usize, need: usize },
    /// The roots do not hash to the root of the tree at the anchor.
    RootMismatch,
}

/// The subtrees of a tree as of an anchor: the roots of the complete ones,
/// and the root of the last one when it has leaves and is not complete.
struct Shards<'a, H> {
    height: u8,
    complete: &'a [H],
    partial: Option<H>,
}

pub(crate) fn check<H: Hashable + Clone + PartialEq, const DEPTH: u8>(
    anchor: &CommitmentTree<H, DEPTH>,
    roots: &[H],
    height: u8,
) -> Result<(), RootError> {
    assert!(height > 0 && height < DEPTH);
    let leaves = anchor.size() as u64;
    let need = (leaves >> height) as usize;
    if roots.len() < need {
        return Err(RootError::MissingRoots {
            have: roots.len(),
            need,
        });
    }
    // The frontier's lowest parents and its leaves are the last subtree.
    let partial = if leaves.is_multiple_of(1u64 << height) {
        None
    } else {
        let lowest = CommitmentTree::<H, DEPTH>::from_parts(
            anchor.left().clone(),
            anchor.right().clone(),
            anchor
                .parents()
                .iter()
                .take(usize::from(height) - 1)
                .cloned()
                .collect(),
        )
        .map_err(|_| RootError::RootMismatch)?;
        Some(lowest.root_at_depth(height, PathFiller::empty()))
    };
    let shards = Shards {
        height,
        complete: &roots[..need],
        partial,
    };
    if shards.root(DEPTH, 0) != anchor.root() {
        return Err(RootError::RootMismatch);
    }
    Ok(())
}

impl<H: Hashable + Clone> Shards<'_, H> {
    /// The root of the node `index` of `level`, which is at or above the
    /// height of the subtrees.
    fn root(&self, level: u8, index: u64) -> H {
        let first = index << (level - self.height);
        let complete = self.complete.len() as u64;
        if first > complete || (first == complete && self.partial.is_none()) {
            return H::empty_root(Level::from(level));
        }
        if level == self.height {
            return if first < complete {
                self.complete[first as usize].clone()
            } else {
                self.partial.clone().expect("checked above")
            };
        }
        H::combine(
            Level::from(level - 1),
            &self.root(level - 1, index * 2),
            &self.root(level - 1, index * 2 + 1),
        )
    }
}

#[cfg(all(test, feature = "sapling-spend-build"))]
mod tests {
    use super::*;
    use sapling::Node;

    const DEPTH: u8 = sapling::NOTE_COMMITMENT_TREE_DEPTH;
    type Tree = CommitmentTree<Node, DEPTH>;

    fn leaf(i: u64) -> Node {
        let mut bytes = [0u8; 32];
        bytes[..8].copy_from_slice(&(i + 1).to_le_bytes());
        Option::from(Node::from_bytes(bytes)).expect("a small scalar")
    }

    #[test]
    fn roots_are_checked_through_the_last_complete_subtree() {
        const HEIGHT: u8 = 3;
        let mut tree = Tree::empty();
        let mut shard = Tree::empty();
        let mut roots = vec![];
        for i in 0..=43 {
            if i > 0 {
                tree.append(leaf(i)).unwrap();
                shard.append(leaf(i)).unwrap();
                if i % (1 << HEIGHT) == 0 {
                    roots.push(shard.root_at_depth(HEIGHT, PathFiller::empty()));
                    shard = Tree::empty();
                }
            }
            assert_eq!(check(&tree, &roots, HEIGHT), Ok(()));
        }
        let mut wrong = roots.clone();
        wrong[3] = leaf(999);
        assert_eq!(check(&tree, &wrong, HEIGHT), Err(RootError::RootMismatch));
        assert_eq!(
            check(&tree, &roots[..4], HEIGHT),
            Err(RootError::MissingRoots { have: 4, need: 5 })
        );
        roots.push(leaf(7));
        assert_eq!(check(&tree, &roots, HEIGHT), Ok(()));
    }
}
