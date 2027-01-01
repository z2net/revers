pub const FIRST: usize = 0x100;
pub const SECOND: usize = 0x300;
pub const IMAGE_SIZE: usize = 0xa0;
pub const CODE: usize = 0x80;
pub const VA: u64 = 0x1000;
pub const CPU: u32 = 0x0100_0007;

pub fn fat(wide: bool) -> Vec<u8> {
    let mut bytes = vec![0; SECOND + IMAGE_SIZE + 12];
    let magic: u32 = if wide { 0xcafe_babf } else { 0xcafe_babe };
    bytes[..4].copy_from_slice(&magic.to_be_bytes());
    bytes[4..8].copy_from_slice(&2_u32.to_be_bytes());
    for (index, offset) in [FIRST, SECOND].into_iter().enumerate() {
        let entry = 8 + index * if wide { 32 } else { 20 };
        bytes[entry..entry + 4].copy_from_slice(&CPU.to_be_bytes());
        bytes[entry + 4..entry + 8].copy_from_slice(&3_u32.to_be_bytes());
        if wide {
            bytes[entry + 8..entry + 16].copy_from_slice(&(offset as u64).to_be_bytes());
            bytes[entry + 16..entry + 24].copy_from_slice(&(IMAGE_SIZE as u64).to_be_bytes());
            bytes[entry + 24..entry + 28].copy_from_slice(&8_u32.to_be_bytes());
        } else {
            bytes[entry + 8..entry + 12].copy_from_slice(&(offset as u32).to_be_bytes());
            bytes[entry + 12..entry + 16].copy_from_slice(&(IMAGE_SIZE as u32).to_be_bytes());
            bytes[entry + 16..entry + 20].copy_from_slice(&8_u32.to_be_bytes());
        }
        let (code, text): (&[u8], &[u8]) = if index == 0 { (b"\x90\xc3", b"alpha slice") }
            else { (b"\x31\xc0\xc3", b"beta slice") };
        bytes[offset..offset + IMAGE_SIZE].copy_from_slice(&thin(code, text));
    }
    bytes
}

fn thin(code: &[u8], text: &[u8]) -> [u8; IMAGE_SIZE] {
    let mut bytes = [0; IMAGE_SIZE];
    for (offset, value) in [(0, 0xfeed_facf_u32), (4, CPU), (8, 3), (12, 2), (16, 1),
        (20, 72), (32, 0x19), (36, 72), (88, 5), (92, 5)]
    {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes[40..46].copy_from_slice(b"__TEXT");
    for (offset, value) in [(56, VA), (64, 0x40), (72, CODE as u64), (80, (IMAGE_SIZE - CODE) as u64)] {
        bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
    bytes[CODE..CODE + code.len()].copy_from_slice(code);
    bytes[CODE + 4..CODE + 4 + text.len()].copy_from_slice(text);
    bytes
}
