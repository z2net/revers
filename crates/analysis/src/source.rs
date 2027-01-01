use std::sync::Arc;

use contracts::{Address, Memory, MemoryError};
use ghidra_decompiler::{error::{Error, Result}, loadimage::ImageSource};

pub struct SnapshotSource(pub Arc<dyn Memory>);

impl ImageSource for SnapshotSource {
    fn read(&self, address: u64, output: &mut [u8]) -> Result<()> {
        self.0.read(Address::va(address), output).map_err(|e| Error::DataUnavail(e.to_string()))
    }

    fn instruction_prefix(&self, address: u64, output: &mut [u8]) -> Result<usize> {
        let regions = self.0.regions();
        let mut done = 0;
        while done < output.len() {
            let Ok(at) = Address::va(address).advance(done as u64) else { break };
            let index = regions.partition_point(|region| region.start <= at);
            let Some(region) = regions[..index].last().filter(|r| r.execute) else { break };
            let Some(offset) = region.offset(at).filter(|&offset| offset < region.file_size) else { break };
            let count = (region.file_size - offset).min((output.len() - done) as u64) as usize;
            self.read(at.offset, &mut output[done..done + count])?;
            done += count;
        }
        if done == 0 {
            return Err(Error::DataUnavail(MemoryError::Unmapped(Address::va(address)).to_string()));
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use contracts::Region;
    use memory::Map;

    #[test]
    fn lookahead_and_data_observe_distinct_boundaries() {
        let code = Region {
            name: "code".into(), start: Address::va(10), size: 2, file_start: 0, file_size: 1,
            read: true, write: false, execute: true,
        };
        let second = Region { start: Address::va(13), ..code.clone() };
        let map = Map::new(Arc::new(vec![0xc3]), vec![code, second]).unwrap();
        let source = SnapshotSource(Arc::new(map));
        let mut window = [7; 16];
        assert_eq!(source.instruction_prefix(10, &mut window).unwrap(), 1);
        assert_eq!(window[0], 0xc3);
        assert!(source.instruction_prefix(11, &mut window).is_err());
        let mut data = [7; 4];
        assert!(source.read(10, &mut data).is_err());
        assert_eq!(data, [7; 4]);
        source.read(10, &mut data[..2]).unwrap();
        assert_eq!(data, [0xc3, 0, 7, 7]);
    }
}
