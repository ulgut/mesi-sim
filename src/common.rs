pub type Addr = u64;
pub type CoreId = usize;
pub type ClusterId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MesiState {
    Modified,
    Exclusive,
    Shared,
    Invalid,
}

impl std::fmt::Display for MesiState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MesiState::Modified => write!(f, "M"),
            MesiState::Exclusive => write!(f, "E"),
            MesiState::Shared => write!(f, "S"),
            MesiState::Invalid => write!(f, "I"),
        }
    }
}

/// Message placed on the bus by a core's cache.
#[derive(Debug, Clone)]
pub enum BusMessage {
    /// Core wants to read; doesn't have a valid copy.
    BusRd { addr: Addr, source: CoreId },
    /// Core wants exclusive ownership (write miss, or write to Invalid).
    BusRdX { addr: Addr, source: CoreId },
    /// Core has Shared copy, wants to upgrade to Modified.
    BusUpgr { addr: Addr, source: CoreId },
}

/// Snoop response: what state does the snooped cache hold for this address?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnoopResponse {
    DontHave,
    HaveShared,
    HaveExclusive,
    HaveModified { data: u64 },
}

/// Request sent over the bus channel, with a oneshot for the reply.
pub struct BusRequest {
    pub msg: BusMessage,
    pub reply: tokio::sync::oneshot::Sender<BusReply>,
}

/// Result sent back to the requesting core.
#[derive(Debug, Clone)]
pub struct BusReply {
    pub data: u64,
    pub new_state: MesiState,
}
