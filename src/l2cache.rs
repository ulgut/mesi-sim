use crate::cache::{CacheLine, L1Cache};
use crate::common::*;
use std::sync::{Arc, Mutex};

pub struct L2Cache {
    pub cluster_id: ClusterId,
    lines: Vec<CacheLine>,
    num_sets: usize,
    l1s: Vec<Arc<Mutex<L1Cache>>>,
    pub log: Arc<Mutex<Vec<String>>>,
}

impl L2Cache {
    pub fn new(
        cluster_id: ClusterId,
        num_sets: usize,
        l1s: Vec<Arc<Mutex<L1Cache>>>,
        log: Arc<Mutex<Vec<String>>>,
    ) -> Self {
        let lines = (0..num_sets)
            .map(|_| CacheLine {
                tag: 0,
                state: MesiState::Invalid,
                data: 0,
            })
            .collect();
        L2Cache {
            cluster_id,
            lines,
            num_sets,
            l1s,
            log,
        }
    }

    fn index(&self, addr: Addr) -> usize {
        (addr as usize) % self.num_sets
    }

    fn emit(&self, msg: String) {
        self.log.lock().unwrap().push(msg);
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

    /// Update L2 data when an L1 writes locally (M or E hit).
    /// Maintains inclusion: L2 must reflect the latest data.
    pub fn update_data(&mut self, addr: Addr, data: u64) {
        let idx = self.index(addr);
        let line = &mut self.lines[idx];
        if line.tag == addr {
            line.data = data;
            line.state = MesiState::Modified;
        }
    }

    /// Propagate invalidation to all child L1s for an address.
    fn invalidate_l1s(&self, addr: Addr) {
        for l1 in &self.l1s {
            l1.lock().unwrap().invalidate(addr);
        }
    }

    /// Propagate downgrade to all child L1s for an address.
    fn downgrade_l1s(&self, addr: Addr, new_state: MesiState) {
        for l1 in &self.l1s {
            l1.lock().unwrap().downgrade(addr, new_state);
        }
    }

    /// Respond to a snooped bus message. Transitions L2 state and propagates to L1s.
    pub fn snoop(&mut self, msg: &BusMessage) -> SnoopResponse {
        let (addr, _source) = match msg {
            BusMessage::BusRd { addr, source } => (*addr, *source),
            BusMessage::BusRdX { addr, source } => (*addr, *source),
            BusMessage::BusUpgr { addr, source } => (*addr, *source),
        };

        let idx = self.index(addr);
        let line = &mut self.lines[idx];

        if line.tag != addr || line.state == MesiState::Invalid {
            return SnoopResponse::DontHave;
        }

        let old_state = line.state;

        match (old_state, msg) {
            // --- Snooped BusRd: someone else wants to read ---
            (MesiState::Modified, BusMessage::BusRd { .. }) => {
                let data = line.data;
                line.state = MesiState::Shared;
                self.downgrade_l1s(addr, MesiState::Shared);
                self.emit(format!(
                    "SNOOP        L2 cluster {} addr={}: M → S (flush data={})",
                    self.cluster_id, addr, data
                ));
                SnoopResponse::HaveModified { data }
            }
            (MesiState::Exclusive, BusMessage::BusRd { .. }) => {
                line.state = MesiState::Shared;
                self.downgrade_l1s(addr, MesiState::Shared);
                self.emit(format!(
                    "SNOOP        L2 cluster {} addr={}: E → S",
                    self.cluster_id, addr
                ));
                SnoopResponse::HaveExclusive
            }
            (MesiState::Shared, BusMessage::BusRd { .. }) => SnoopResponse::HaveShared,

            // --- Snooped BusRdX: someone else wants to write ---
            (MesiState::Modified, BusMessage::BusRdX { .. }) => {
                let data = line.data;
                line.state = MesiState::Invalid;
                self.invalidate_l1s(addr);
                self.emit(format!(
                    "SNOOP        L2 cluster {} addr={}: M → I (flush data={})",
                    self.cluster_id, addr, data
                ));
                SnoopResponse::HaveModified { data }
            }
            (MesiState::Exclusive, BusMessage::BusRdX { .. }) => {
                line.state = MesiState::Invalid;
                self.invalidate_l1s(addr);
                self.emit(format!(
                    "SNOOP        L2 cluster {} addr={}: E → I",
                    self.cluster_id, addr
                ));
                SnoopResponse::HaveExclusive
            }
            (MesiState::Shared, BusMessage::BusRdX { .. }) => {
                line.state = MesiState::Invalid;
                self.invalidate_l1s(addr);
                self.emit(format!(
                    "SNOOP        L2 cluster {} addr={}: S → I",
                    self.cluster_id, addr
                ));
                SnoopResponse::HaveShared
            }

            // --- Snooped BusUpgr ---
            (MesiState::Shared, BusMessage::BusUpgr { .. }) => {
                line.state = MesiState::Invalid;
                self.invalidate_l1s(addr);
                self.emit(format!(
                    "SNOOP        L2 cluster {} addr={}: S → I (BusUpgr)",
                    self.cluster_id, addr
                ));
                SnoopResponse::HaveShared
            }

            (state, BusMessage::BusUpgr { .. }) => {
                panic!(
                    "protocol violation: L2 cluster {} snooped BusUpgr in state {} for addr={}",
                    self.cluster_id, state, addr
                );
            }

            (MesiState::Invalid, _) => unreachable!(),
        }
    }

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
