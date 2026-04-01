use crate::common::*;
use crate::l2cache::L2Cache;
use crate::memory::Memory;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

pub struct Bus {
    l2_caches: Vec<Arc<Mutex<L2Cache>>>,
    memory: Arc<Mutex<Memory>>,
    rx: mpsc::Receiver<BusRequest>,
    log: Arc<Mutex<Vec<String>>>,
}

impl Bus {
    pub fn new(
        l2_caches: Vec<Arc<Mutex<L2Cache>>>,
        memory: Arc<Mutex<Memory>>,
        rx: mpsc::Receiver<BusRequest>,
        log: Arc<Mutex<Vec<String>>>,
    ) -> Self {
        Bus {
            l2_caches,
            memory,
            rx,
            log,
        }
    }

    fn emit(&self, msg: String) {
        self.log.lock().unwrap().push(msg);
    }

    pub async fn run(mut self) {
        while let Some(req) = self.rx.recv().await {
            let reply = self.process(req.msg);
            let _ = req.reply.send(reply);
        }
        self.emit("BUS SHUTDOWN".into());
    }

    fn process(&mut self, msg: BusMessage) -> BusReply {
        let (addr, source_cluster) = match &msg {
            BusMessage::BusRd { addr, source } => (*addr, *source),
            BusMessage::BusRdX { addr, source } => (*addr, *source),
            BusMessage::BusUpgr { addr, source } => (*addr, *source),
        };

        let msg_name = match &msg {
            BusMessage::BusRd { .. } => "BusRd",
            BusMessage::BusRdX { .. } => "BusRdX",
            BusMessage::BusUpgr { .. } => "BusUpgr",
        };
        self.emit(format!(
            "BUS TX       {} addr={} from cluster {}",
            msg_name, addr, source_cluster
        ));

        // Collect snoop responses from all L2 caches except the source cluster.
        let mut responses: Vec<(ClusterId, SnoopResponse)> = Vec::new();
        for l2 in &self.l2_caches {
            let mut l2 = l2.lock().unwrap();
            if l2.cluster_id == source_cluster {
                continue;
            }
            let resp = l2.snoop(&msg);
            responses.push((l2.cluster_id, resp));
        }

        self.assert_invariants(&responses, addr);

        let modified_resp = responses
            .iter()
            .find(|(_, r)| matches!(r, SnoopResponse::HaveModified { .. }));
        let any_sharers = responses
            .iter()
            .any(|(_, r)| matches!(r, SnoopResponse::HaveShared | SnoopResponse::HaveExclusive));

        let mut mem = self.memory.lock().unwrap();

        match &msg {
            BusMessage::BusRd { .. } => {
                let data = if let Some((_, SnoopResponse::HaveModified { data })) = modified_resp {
                    mem.write(addr, *data);
                    *data
                } else {
                    mem.read(addr)
                };

                let new_state = if any_sharers || modified_resp.is_some() {
                    MesiState::Shared
                } else {
                    MesiState::Exclusive
                };

                self.emit(format!(
                    "BUS REPLY    cluster {} gets {} for addr={} (data={})",
                    source_cluster, new_state, addr, data
                ));
                BusReply { data, new_state }
            }
            BusMessage::BusRdX { .. } => {
                let data = if let Some((_, SnoopResponse::HaveModified { data })) = modified_resp {
                    mem.write(addr, *data);
                    *data
                } else {
                    mem.read(addr)
                };

                self.emit(format!(
                    "BUS REPLY    cluster {} gets M for addr={} (data={})",
                    source_cluster, addr, data
                ));
                BusReply {
                    data,
                    new_state: MesiState::Modified,
                }
            }
            BusMessage::BusUpgr { .. } => {
                self.emit(format!(
                    "BUS REPLY    cluster {} upgraded to M for addr={}",
                    source_cluster, addr
                ));
                BusReply {
                    data: 0,
                    new_state: MesiState::Modified,
                }
            }
        }
    }

    fn assert_invariants(&self, responses: &[(ClusterId, SnoopResponse)], addr: Addr) {
        let modified_count = responses
            .iter()
            .filter(|(_, r)| matches!(r, SnoopResponse::HaveModified { .. }))
            .count();
        let exclusive_count = responses
            .iter()
            .filter(|(_, r)| matches!(r, SnoopResponse::HaveExclusive))
            .count();
        let shared_count = responses
            .iter()
            .filter(|(_, r)| matches!(r, SnoopResponse::HaveShared))
            .count();

        assert!(
            modified_count <= 1,
            "invariant: {} L2s have Modified for addr={}",
            modified_count,
            addr
        );
        assert!(
            exclusive_count <= 1,
            "invariant: {} L2s have Exclusive for addr={}",
            exclusive_count,
            addr
        );
        assert!(
            !(modified_count > 0 && exclusive_count > 0),
            "invariant: both Modified and Exclusive for addr={}",
            addr
        );
        assert!(
            !(modified_count > 0 && shared_count > 0),
            "invariant: both Modified and Shared for addr={}",
            addr
        );
        assert!(
            !(exclusive_count > 0 && shared_count > 0),
            "invariant: both Exclusive and Shared for addr={}",
            addr
        );
    }
}
