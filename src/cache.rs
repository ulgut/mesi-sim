use crate::common::*;

#[derive(Debug, Clone)]
pub struct CacheLine {
    pub tag: Addr,
    pub state: MesiState,
    pub data: u64,
}

pub struct L1Cache {
    pub core_id: CoreId,
    lines: Vec<CacheLine>,
    num_sets: usize,
}

impl L1Cache {
    pub fn new(core_id: CoreId, num_sets: usize) -> Self {
        let lines = (0..num_sets)
            .map(|_| CacheLine {
                tag: 0,
                state: MesiState::Invalid,
                data: 0,
            })
            .collect();
        L1Cache {
            core_id,
            lines,
            num_sets,
        }
    }

    fn index(&self, addr: Addr) -> usize {
        (addr as usize) % self.num_sets
    }

    pub fn lookup(&self, addr: Addr) -> Option<(MesiState, u64)> {
        let line = &self.lines[self.index(addr)];
        if line.tag == addr && line.state != MesiState::Invalid {
            Some((line.state, line.data))
        } else {
            None
        }
    }

    pub fn insert(&mut self, addr: Addr, data: u64, state: MesiState) {
        let idx = self.index(addr);
        self.lines[idx] = CacheLine {
            tag: addr,
            state,
            data,
        };
    }

    pub fn write_local(&mut self, addr: Addr, data: u64) {
        let idx = self.index(addr);
        let line = &mut self.lines[idx];
        assert_eq!(line.tag, addr);
        assert!(
            line.state == MesiState::Modified || line.state == MesiState::Exclusive,
            "L1 local write requires M or E, got {}",
            line.state
        );
        line.data = data;
        line.state = MesiState::Modified;
    }

    /// Called by L2 when a snoop invalidates this address.
    pub fn invalidate(&mut self, addr: Addr) {
        let idx = self.index(addr);
        let line = &mut self.lines[idx];
        if line.tag == addr && line.state != MesiState::Invalid {
            line.state = MesiState::Invalid;
        }
    }

    /// Called by L2 when a snoop downgrades this address (e.g. E/M -> S).
    pub fn downgrade(&mut self, addr: Addr, new_state: MesiState) {
        let idx = self.index(addr);
        let line = &mut self.lines[idx];
        if line.tag == addr && line.state != MesiState::Invalid {
            line.state = new_state;
            // If L1 was Modified, flush data to the line (L2 handles writeback).
        }
    }

    /// Get all non-invalid lines for display purposes.
    pub fn reset(&mut self) {
        for line in &mut self.lines {
            line.state = MesiState::Invalid;
            line.data = 0;
            line.tag = 0;
        }
    }

    pub fn active_lines(&self) -> Vec<&CacheLine> {
        self.lines
            .iter()
            .filter(|l| l.state != MesiState::Invalid)
            .collect()
    }
}
