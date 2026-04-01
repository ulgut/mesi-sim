use crate::cache::L1Cache;
use crate::common::*;
use crate::l2cache::L2Cache;
use std::sync::{Arc, Mutex};

pub struct Core {
    pub id: CoreId,
    pub cluster_id: ClusterId,
    l1: Arc<Mutex<L1Cache>>,
    l2: Arc<Mutex<L2Cache>>,
    bus_tx: tokio::sync::mpsc::Sender<BusRequest>,
    log: Arc<Mutex<Vec<String>>>,
}

impl Core {
    pub fn new(
        id: CoreId,
        cluster_id: ClusterId,
        l1: Arc<Mutex<L1Cache>>,
        l2: Arc<Mutex<L2Cache>>,
        bus_tx: tokio::sync::mpsc::Sender<BusRequest>,
        log: Arc<Mutex<Vec<String>>>,
    ) -> Self {
        Core {
            id,
            cluster_id,
            l1,
            l2,
            bus_tx,
            log,
        }
    }

    fn emit(&self, msg: String) {
        self.log.lock().unwrap().push(msg);
    }

    pub async fn load(&self, addr: Addr) -> u64 {
        {
            let l1 = self.l1.lock().unwrap();
            if let Some((state, data)) = l1.lookup(addr) {
                self.emit(format!(
                    "L1 HIT       Core {} read addr={} → L1 has {} (data={})",
                    self.id, addr, state, data
                ));
                return data;
            }
        }

        {
            let l2 = self.l2.lock().unwrap();
            if let Some((state, data)) = l2.lookup(addr) {
                drop(l2);
                let mut l1 = self.l1.lock().unwrap();
                l1.insert(addr, data, state);
                self.emit(format!(
                    "L2 HIT       Core {} read addr={} → L1 miss, L2 has {} (data={})",
                    self.id, addr, state, data
                ));
                return data;
            }
        }

        self.emit(format!(
            "CACHE MISS   Core {} read addr={} → L1 miss, L2 miss → BusRd",
            self.id, addr
        ));
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.bus_tx
            .send(BusRequest {
                msg: BusMessage::BusRd {
                    addr,
                    source: self.cluster_id,
                },
                reply: tx,
            })
            .await
            .expect("bus channel closed");

        let reply = rx.await.expect("bus reply dropped");

        {
            let mut l2 = self.l2.lock().unwrap();
            l2.insert(addr, reply.data, reply.new_state);
        }
        {
            let mut l1 = self.l1.lock().unwrap();
            l1.insert(addr, reply.data, reply.new_state);
        }
        self.emit(format!(
            "FILL         Core {} addr={} filled as {} (data={})",
            self.id, addr, reply.new_state, reply.data
        ));
        reply.data
    }

    pub async fn store(&self, addr: Addr, data: u64) {
        {
            let mut l1 = self.l1.lock().unwrap();
            if let Some((state, _)) = l1.lookup(addr) {
                match state {
                    MesiState::Modified | MesiState::Exclusive => {
                        self.emit(format!(
                            "WRITE HIT    Core {} write addr={} data={} → silent write (had {})",
                            self.id, addr, data, state
                        ));
                        l1.write_local(addr, data);
                        drop(l1);
                        let mut l2 = self.l2.lock().unwrap();
                        l2.update_data(addr, data);
                        return;
                    }
                    MesiState::Shared => {}
                    MesiState::Invalid => unreachable!(),
                }
            }
        }

        let have_shared = {
            let l1 = self.l1.lock().unwrap();
            if let Some((MesiState::Shared, _)) = l1.lookup(addr) {
                true
            } else {
                drop(l1);
                let l2 = self.l2.lock().unwrap();
                matches!(l2.lookup(addr), Some((MesiState::Shared, _)))
            }
        };

        if have_shared {
            self.emit(format!(
                "UPGRADE      Core {} write addr={} data={} → has S, requesting BusUpgr",
                self.id, addr, data
            ));
            let (tx, rx) = tokio::sync::oneshot::channel();
            self.bus_tx
                .send(BusRequest {
                    msg: BusMessage::BusUpgr {
                        addr,
                        source: self.cluster_id,
                    },
                    reply: tx,
                })
                .await
                .expect("bus channel closed");

            let _reply = rx.await.expect("bus reply dropped");

            let mut l2 = self.l2.lock().unwrap();
            l2.insert(addr, data, MesiState::Modified);
            drop(l2);
            let mut l1 = self.l1.lock().unwrap();
            l1.insert(addr, data, MesiState::Modified);
            self.emit(format!(
                "UPGRADED     Core {} addr={} → now M (data={})",
                self.id, addr, data
            ));
            return;
        }

        self.emit(format!(
            "WRITE MISS   Core {} write addr={} data={} → L1 miss, L2 miss → BusRdX",
            self.id, addr, data
        ));
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.bus_tx
            .send(BusRequest {
                msg: BusMessage::BusRdX {
                    addr,
                    source: self.cluster_id,
                },
                reply: tx,
            })
            .await
            .expect("bus channel closed");

        let _reply = rx.await.expect("bus reply dropped");

        let mut l2 = self.l2.lock().unwrap();
        l2.insert(addr, data, MesiState::Modified);
        drop(l2);
        let mut l1 = self.l1.lock().unwrap();
        l1.insert(addr, data, MesiState::Modified);
        self.emit(format!(
            "FILL         Core {} addr={} filled as M (data={})",
            self.id, addr, data
        ));
    }
}
