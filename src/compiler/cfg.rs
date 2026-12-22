//! Control-flow graph over register IR (V3 P1 slice 3): basic
//! blocks, successor/predecessor edges, reachability and
//! dominators. The optimizer has its own pass-internal CFG; this
//! is the shared, typed-HIR-facing view used by the verifier,
//! `prismforge ir` reporting and future backend lowering.

use crate::script::Instr;

#[derive(Clone, Debug)]
pub struct Block {
    pub id: usize,
    /// Instruction range [start, end) in the stream.
    pub start: usize,
    pub end: usize,
    pub successors: Vec<usize>,
    pub predecessors: Vec<usize>,
}

#[derive(Clone, Debug)]
pub struct Cfg {
    pub blocks: Vec<Block>,
    /// Block id per instruction index.
    pub block_of: Vec<usize>,
}

pub(crate) fn build_cfg(instrs: &[Instr]) -> Cfg {
    if instrs.is_empty() {
        return Cfg {
            blocks: Vec::new(),
            block_of: Vec::new(),
        };
    }
    let mut leaders = vec![false; instrs.len()];
    leaders[0] = true;
    for (index, instr) in instrs.iter().enumerate() {
        match instr {
            Instr::Jump(target) | Instr::JumpIfFalse(_, target) => {
                let target = *target as usize;
                if target < instrs.len() {
                    leaders[target] = true;
                }
                if index + 1 < instrs.len() {
                    leaders[index + 1] = true;
                }
            }
            _ => {}
        }
    }
    let starts: Vec<usize> = (0..instrs.len()).filter(|index| leaders[*index]).collect();
    let mut block_of = vec![0usize; instrs.len()];
    let mut blocks = Vec::new();
    for (id, start) in starts.iter().enumerate() {
        let end = starts.get(id + 1).copied().unwrap_or(instrs.len());
        for slot in block_of.iter_mut().take(end).skip(*start) {
            *slot = id;
        }
        blocks.push(Block {
            id,
            start: *start,
            end,
            successors: Vec::new(),
            predecessors: Vec::new(),
        });
    }
    let block_at = |instruction: usize| -> Option<usize> {
        if instruction >= instrs.len() {
            // Jump to end-of-stream is the exit edge.
            None
        } else {
            Some(block_of[instruction])
        }
    };
    for block in blocks.iter_mut() {
        let last = block.end - 1;
        let mut successors = Vec::new();
        match instrs[last] {
            Instr::Jump(target) => {
                if let Some(block) = block_at(target as usize) {
                    successors.push(block);
                }
            }
            Instr::JumpIfFalse(_, target) => {
                if let Some(block) = block_at(target as usize) {
                    successors.push(block);
                }
                if let Some(block) = block_at(last + 1) {
                    successors.push(block);
                }
            }
            _ => {
                if let Some(block) = block_at(last + 1) {
                    successors.push(block);
                }
            }
        }
        successors.sort_unstable();
        successors.dedup();
        block.successors = successors;
    }
    let edges: Vec<(usize, Vec<usize>)> = blocks
        .iter()
        .map(|block| (block.id, block.successors.clone()))
        .collect();
    for (id, successors) in edges {
        for successor in successors {
            blocks[successor].predecessors.push(id);
        }
    }
    Cfg { blocks, block_of }
}

impl Cfg {
    pub fn reachable(&self) -> Vec<bool> {
        let mut seen = vec![false; self.blocks.len()];
        let mut stack = vec![0usize];
        while let Some(id) = stack.pop() {
            if id >= self.blocks.len() || seen[id] {
                continue;
            }
            seen[id] = true;
            stack.extend(self.blocks[id].successors.iter().copied());
        }
        seen
    }

    pub fn unreachable_blocks(&self) -> Vec<usize> {
        self.reachable()
            .iter()
            .enumerate()
            .filter(|(_, reachable)| !**reachable)
            .map(|(id, _)| id)
            .collect()
    }

    /// Immediate dominators (Cooper et al. iterative algorithm);
    /// `None` for the entry block and unreachable blocks.
    pub fn immediate_dominators(&self) -> Vec<Option<usize>> {
        let count = self.blocks.len();
        let mut idom: Vec<Option<usize>> = vec![None; count];
        if count == 0 {
            return idom;
        }
        // Reverse postorder.
        let mut postorder = Vec::new();
        let mut seen = vec![false; count];
        fn visit(cfg: &Cfg, id: usize, seen: &mut [bool], postorder: &mut Vec<usize>) {
            if seen[id] {
                return;
            }
            seen[id] = true;
            for successor in &cfg.blocks[id].successors {
                visit(cfg, *successor, seen, postorder);
            }
            postorder.push(id);
        }
        visit(self, 0, &mut seen, &mut postorder);
        let mut rpo_index = vec![usize::MAX; count];
        for (index, id) in postorder.iter().rev().enumerate() {
            rpo_index[*id] = index;
        }
        idom[0] = Some(0);
        let intersect = |idom: &[Option<usize>], mut a: usize, mut b: usize| -> usize {
            while a != b {
                while rpo_index[a] > rpo_index[b] {
                    a = idom[a].unwrap_or(a);
                }
                while rpo_index[b] > rpo_index[a] {
                    b = idom[b].unwrap_or(b);
                }
            }
            a
        };
        let mut changed = true;
        while changed {
            changed = false;
            for id in postorder.iter().rev() {
                if *id == 0 {
                    continue;
                }
                let mut new_idom: Option<usize> = None;
                for predecessor in &self.blocks[*id].predecessors {
                    if idom[*predecessor].is_some() {
                        new_idom = Some(match new_idom {
                            None => *predecessor,
                            Some(current) => intersect(&idom, *predecessor, current),
                        });
                    }
                }
                if new_idom.is_some() && idom[*id] != new_idom {
                    idom[*id] = new_idom;
                    changed = true;
                }
            }
        }
        idom[0] = None;
        idom
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_edges_and_dominators() {
        // if/else diamond: 0: const, 1: jump-if-false 4,
        // 2: const, 3: jump 5, 4: const, 5: store
        let instrs = vec![
            Instr::ConstFloat(0, 1.0),
            Instr::JumpIfFalse(0, 4),
            Instr::ConstFloat(1, 2.0),
            Instr::Jump(5),
            Instr::ConstFloat(1, 3.0),
            Instr::StoreColor(1),
        ];
        let cfg = build_cfg(&instrs);
        assert_eq!(cfg.blocks.len(), 4);
        assert_eq!(cfg.blocks[0].successors, vec![1, 2]);
        assert_eq!(cfg.blocks[3].predecessors, vec![1, 2]);
        assert!(cfg.unreachable_blocks().is_empty());
        let idom = cfg.immediate_dominators();
        assert_eq!(idom[0], None);
        assert_eq!(idom[3], Some(0));
    }

    #[test]
    fn unreachable_block_detected() {
        let instrs = vec![
            Instr::Jump(2),
            Instr::ConstFloat(0, 1.0),
            Instr::StoreColor(0),
        ];
        let cfg = build_cfg(&instrs);
        assert_eq!(cfg.unreachable_blocks(), vec![1]);
    }
}
