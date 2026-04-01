use crate::common::Addr;

pub struct Memory {
    data: Vec<u64>,
}

impl Memory {
    pub fn new(size: usize) -> Self {
        Memory {
            data: vec![0u64; size],
        }
    }

    pub fn read(&self, addr: Addr) -> u64 {
        self.data[addr as usize]
    }

    pub fn write(&mut self, addr: Addr, data: u64) {
        self.data[addr as usize] = data;
    }
}
