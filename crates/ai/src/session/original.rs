//! What a block said before the model changed it, for a review to show
//! against what it says now, whatever others did to the document since.

use std::collections::HashSet;

use lotype_core::{BlockId, Span};

use super::AiSession;
use crate::Op;

fn target_block(op: &Op) -> Option<BlockId> {
    match op {
        Op::Update { block, .. } | Op::ReplaceSelectedText { block, .. } | Op::Delete { block } => {
            Some(*block)
        }
        Op::Add { .. } => None,
    }
}

impl AiSession {
    /// Reads the text of the block `op` would change or remove, when this
    /// session has not recorded an original snapshot for that block yet.
    pub(super) fn snapshot_original(&self, op: &Op) -> Option<(BlockId, Vec<Span>)> {
        let block = target_block(op)?;
        if self.original.contains_key(&block) {
            return None;
        }
        Some((block, self.copy.document().spans(block).ok()?))
    }

    /// Drops recorded originals for blocks no longer modified by any completed
    /// or active streaming edit.
    pub(super) fn prune_original(&mut self) {
        let kept: HashSet<BlockId> = self
            .done
            .iter()
            .map(|done| &done.op)
            .chain(
                self.call
                    .as_ref()
                    .and_then(|call| call.made.as_ref())
                    .map(|(op, _)| op),
            )
            .filter_map(target_block)
            .collect();
        self.original.retain(|block, _| kept.contains(block));
    }

    /// The text of `block` as it was before the session changed or removed
    /// it. `None` for a block the session left alone, or one without text.
    pub fn original_spans(&self, block: BlockId) -> Option<&[Span]> {
        self.original.get(&block).map(Vec::as_slice)
    }
}
