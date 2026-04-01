mod bus;
mod cache;
mod common;
mod core;
mod l2cache;
mod memory;
mod ui;

use crate::bus::Bus;
use crate::cache::L1Cache;
use crate::common::*;
use crate::core::Core;
use crate::l2cache::L2Cache;
use crate::memory::Memory;
use crate::ui::{AppState, CacheView, ClusterView, WireState};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
struct Op {
    desc: String,
    core_id: CoreId,
    cluster_id: ClusterId,
    action: OpAction,
}

#[derive(Clone)]
enum OpAction {
    Read { addr: Addr },
    Write { addr: Addr, data: u64 },
}

struct Config {
    n_cores: usize,
    m_l2s: usize,
    tui: bool,
    ops: Vec<Op>,
}

fn parse_args() -> Config {
    let args: Vec<String> = std::env::args().collect();
    let mut n_cores = 4;
    let mut m_l2s = 2;
    let mut tui = false;
    let mut file_path: Option<String> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--n" => {
                i += 1;
                n_cores = args[i].parse().expect("--n requires a number");
            }
            "--m" => {
                i += 1;
                m_l2s = args[i].parse().expect("--m requires a number");
            }
            "--file" => {
                i += 1;
                file_path = Some(args[i].clone());
            }
            "--tui" => {
                tui = true;
            }
            other => {
                eprintln!("unknown arg: {}", other);
                std::process::exit(1);
            }
        }
        i += 1;
    }

    let ops = if let Some(path) = file_path {
        let (file_n, file_m, ops) = parse_file(&path);
        n_cores = file_n;
        m_l2s = file_m;
        ops
    } else {
        default_ops(n_cores, m_l2s)
    };

    assert!(
        n_cores % m_l2s == 0,
        "n_cores ({}) must be divisible by m_l2s ({})",
        n_cores,
        m_l2s
    );
    assert!(n_cores > 0 && m_l2s > 0);

    Config {
        n_cores,
        m_l2s,
        tui,
        ops,
    }
}

fn parse_file(path: &str) -> (usize, usize, Vec<Op>) {
    let content =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("cannot read {}: {}", path, e));
    let mut lines = content.lines();

    let header = lines.next().expect("file must have a header line: <N> <M>");
    let parts: Vec<&str> = header.split_whitespace().collect();
    assert!(parts.len() == 2, "header must be: <N> <M>");
    let n: usize = parts[0].parse().expect("N must be a number");
    let m: usize = parts[1].parse().expect("M must be a number");
    let cores_per_l2 = n / m;

    let mut ops = Vec::new();
    for line in lines {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        // Format: C<id> <R|W> <addr> [value]
        let core_str = parts[0];
        assert!(
            core_str.starts_with('C'),
            "expected C<id>, got: {}",
            core_str
        );
        let core_id: usize = core_str[1..].parse().expect("invalid core id");
        assert!(core_id < n, "core id {} out of range (n={})", core_id, n);

        let cluster_id = core_id / cores_per_l2;
        let op_type = parts[1];
        let addr: Addr = parts[2].parse().expect("invalid addr");

        let (action, desc) = match op_type {
            "R" => (
                OpAction::Read { addr },
                format!("Core {} reads addr {}", core_id, addr),
            ),
            "W" => {
                let data: u64 = parts
                    .get(3)
                    .expect("W requires a value")
                    .parse()
                    .expect("invalid value");
                assert!(data <= 255, "value must be 0-255 (1 byte)");
                (
                    OpAction::Write { addr, data },
                    format!("Core {} writes {} to addr {}", core_id, data, addr),
                )
            }
            other => panic!("unknown op: {} (expected R or W)", other),
        };

        ops.push(Op {
            desc,
            core_id,
            cluster_id,
            action,
        });
    }

    (n, m, ops)
}

fn default_ops(n_cores: usize, m_l2s: usize) -> Vec<Op> {
    let cores_per_l2 = n_cores / m_l2s;
    let mut ops = Vec::new();

    // Core 0 reads addr 0
    ops.push(Op {
        desc: "Core 0 reads addr 0".into(),
        core_id: 0,
        cluster_id: 0,
        action: OpAction::Read { addr: 0 },
    });

    // If we have at least 2 clusters, do a cross-cluster read
    if m_l2s >= 2 {
        let other_core = cores_per_l2; // first core of cluster 1
        ops.push(Op {
            desc: format!("Core {} reads addr 0 (cross-cluster)", other_core),
            core_id: other_core,
            cluster_id: 1,
            action: OpAction::Read { addr: 0 },
        });
    }

    // If cluster 0 has more than 1 core, do an intra-cluster read (L2 hit)
    if cores_per_l2 >= 2 {
        ops.push(Op {
            desc: "Core 1 reads addr 0 (L2 hit)".into(),
            core_id: 1,
            cluster_id: 0,
            action: OpAction::Read { addr: 0 },
        });
    }

    // Core 0 writes
    ops.push(Op {
        desc: "Core 0 writes 42 to addr 0".into(),
        core_id: 0,
        cluster_id: 0,
        action: OpAction::Write { addr: 0, data: 42 },
    });

    // Cross-cluster read of dirty data
    if m_l2s >= 2 {
        let other_core = cores_per_l2;
        ops.push(Op {
            desc: format!("Core {} reads addr 0 (gets dirty data)", other_core),
            core_id: other_core,
            cluster_id: 1,
            action: OpAction::Read { addr: 0 },
        });
    }

    // Write from another cluster
    if m_l2s >= 2 {
        let last_core = n_cores - 1;
        let last_cluster = m_l2s - 1;
        ops.push(Op {
            desc: format!("Core {} writes 99 to addr 1", last_core),
            core_id: last_core,
            cluster_id: last_cluster,
            action: OpAction::Write { addr: 1, data: 99 },
        });

        ops.push(Op {
            desc: "Core 0 writes 77 to addr 1 (cross-cluster write)".into(),
            core_id: 0,
            cluster_id: 0,
            action: OpAction::Write { addr: 1, data: 77 },
        });
    }

    ops
}

fn main() {
    let config = parse_args();
    let n_cores = config.n_cores;
    let m_l2s = config.m_l2s;
    let cores_per_l2 = n_cores / m_l2s;

    let rt = tokio::runtime::Runtime::new().unwrap();
    let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mem = Arc::new(Mutex::new(Memory::new(256)));

    // Pre-load memory.
    {
        let mut m = mem.lock().unwrap();
        m.write(0, 100);
        m.write(1, 200);
    }

    // Build L1 caches.
    let l1s: Vec<Arc<Mutex<L1Cache>>> = (0..n_cores)
        .map(|id| Arc::new(Mutex::new(L1Cache::new(id, 16))))
        .collect();

    // Build L2 caches, each owning its slice of L1s.
    let l2s: Vec<Arc<Mutex<L2Cache>>> = (0..m_l2s)
        .map(|cluster_id| {
            let start = cluster_id * cores_per_l2;
            let end = start + cores_per_l2;
            let child_l1s: Vec<Arc<Mutex<L1Cache>>> = l1s[start..end].to_vec();
            Arc::new(Mutex::new(L2Cache::new(
                cluster_id,
                32,
                child_l1s,
                log.clone(),
            )))
        })
        .collect();

    let (bus_tx, bus_rx) = tokio::sync::mpsc::channel(32);

    let bus = Bus::new(l2s.clone(), mem.clone(), bus_rx, log.clone());
    let bus_handle = rt.spawn(bus.run());

    // Build cores.
    let cores: Vec<Arc<Core>> = (0..n_cores)
        .map(|id| {
            let cluster_id = id / cores_per_l2;
            Arc::new(Core::new(
                id,
                cluster_id,
                l1s[id].clone(),
                l2s[cluster_id].clone(),
                bus_tx.clone(),
                log.clone(),
            ))
        })
        .collect();

    let ops = config.ops;
    let all_cluster_ids: Vec<ClusterId> = (0..m_l2s).collect();

    let execute_op = |op: &Op,
                      cores: &[Arc<Core>],
                      rt: &tokio::runtime::Runtime,
                      log: &Arc<Mutex<Vec<String>>>,
                      all_cluster_ids: &[ClusterId]|
     -> WireState {
        log.lock().unwrap().push(format!("--- {} ---", op.desc));

        let snooped: Vec<ClusterId> = all_cluster_ids
            .iter()
            .copied()
            .filter(|&cid| cid != op.cluster_id)
            .collect();

        let log_before = log.lock().unwrap().len();

        let core = Arc::clone(&cores[op.core_id]);
        match &op.action {
            OpAction::Read { addr } => {
                let addr = *addr;
                rt.block_on(async move {
                    core.load(addr).await;
                });
            }
            OpAction::Write { addr, data } => {
                let addr = *addr;
                let data = *data;
                rt.block_on(async move {
                    core.store(addr, data).await;
                });
            }
        }

        let log_entries = log.lock().unwrap();
        let bus_used = log_entries[log_before..].iter().any(|s| s.contains("BUS"));
        let snooped_clusters = if bus_used { snooped } else { vec![] };

        WireState {
            active_core: Some(op.core_id),
            requesting_cluster: if bus_used { Some(op.cluster_id) } else { None },
            snooped_clusters,
        }
    };

    if config.tui {
        // Build cluster views.
        let cluster_views: Vec<ClusterView> = (0..m_l2s)
            .map(|cluster_id| {
                let start = cluster_id * cores_per_l2;
                let end = start + cores_per_l2;
                let l1_views: Vec<CacheView> = (start..end)
                    .map(|core_id| CacheView {
                        label: format!("L1 Core {}", core_id),
                        core_id,
                        cache: l1s[core_id].clone(),
                    })
                    .collect();
                ClusterView {
                    label: format!("L2 Cluster {}", cluster_id),
                    cluster_id,
                    l1s: l1_views,
                    l2: l2s[cluster_id].clone(),
                }
            })
            .collect();

        let mut state = AppState {
            clusters: cluster_views,
            log: log.clone(),
            step: 0,
            total_steps: ops.len(),
            playing: false,
            tick_ms: 1000,
            finished: false,
            wires: WireState::default(),
        };

        let ops_ref = ops.clone();
        let cores_ref = cores.clone();
        let log_ref = log.clone();
        let all_cids = all_cluster_ids.clone();

        let l1s_reset = l1s.clone();
        let l2s_reset = l2s.clone();
        let mem_reset = mem.clone();

        ui::run_tui(
            &mut state,
            move |step| execute_op(&ops_ref[step], &cores_ref, &rt, &log_ref, &all_cids),
            move || {
                for l1 in &l1s_reset {
                    l1.lock().unwrap().reset();
                }
                for l2 in &l2s_reset {
                    l2.lock().unwrap().reset();
                }
                let mut m = mem_reset.lock().unwrap();
                m.write(0, 100);
                m.write(1, 200);
            },
        )
        .expect("TUI error");
    } else {
        for op in ops.iter() {
            let _wire_state = execute_op(op, &cores, &rt, &log, &all_cluster_ids);

            let entries = log.lock().unwrap();
            for entry in entries.iter() {
                println!("{}", entry);
            }
            drop(entries);
            log.lock().unwrap().clear();
            println!();
        }

        println!("=== All steps completed ===");

        drop(bus_tx);
        drop(cores);
        rt.block_on(bus_handle).unwrap();
    }
}
