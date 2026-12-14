//! sACN packets (ANSI E1.31-2018): data packets carrying a full 512-channel DMX frame, and universe discovery
//! packets announcing which universes this source sends.

use lumen_domain::output::DmxFrame;

pub const DATA_LENGTH: usize = 126 + DmxFrame::SIZE;
/// Stream_Terminated: this source stops sending the universe
pub const OPTION_TERMINATED: u8 = 0x40;
/// universes listed on one discovery page
pub const DISCOVERY_PAGE_SIZE: usize = 512;
/// the multicast group of universe 64214, which carries discovery packets
pub const DISCOVERY_ADDRESS: [u8; 4] = [239, 255, 250, 214];

const ACN_PACKET_ID: [u8; 12] = [0x41, 0x53, 0x43, 0x2d, 0x45, 0x31, 0x2e, 0x31, 0x37, 0, 0, 0];
const VECTOR_ROOT_E131_DATA: u32 = 0x04;
const VECTOR_ROOT_E131_EXTENDED: u32 = 0x08;
const VECTOR_E131_DATA_PACKET: u32 = 0x02;
const VECTOR_E131_EXTENDED_DISCOVERY: u32 = 0x02;
const VECTOR_DMP_SET_PROPERTY: u8 = 0x02;
const VECTOR_UNIVERSE_DISCOVERY_UNIVERSE_LIST: u32 = 0x01;
const SOURCE_NAME_LENGTH: usize = 64;

/// `sequence`: 0–255, increased by one per packet of the universe; `options`: 0 or [`OPTION_TERMINATED`].
pub fn data(cid: &[u8; 16], source_name: &str, priority: u8, sequence: u8, options: u8, universe: u16, frame: &DmxFrame) -> Vec<u8> {
    let mut p = Vec::with_capacity(DATA_LENGTH);
    root_layer(&mut p, DATA_LENGTH, VECTOR_ROOT_E131_DATA, cid);
    // framing layer
    flags_and_length(&mut p, DATA_LENGTH - 38);
    p.extend_from_slice(&VECTOR_E131_DATA_PACKET.to_be_bytes());
    p.extend_from_slice(&source_name_bytes(source_name));
    p.push(priority);
    p.extend_from_slice(&0u16.to_be_bytes()); // synchronization address: no synchronization
    p.push(sequence);
    p.push(options);
    p.extend_from_slice(&universe.to_be_bytes());
    // DMP layer
    flags_and_length(&mut p, DATA_LENGTH - 115);
    p.push(VECTOR_DMP_SET_PROPERTY);
    p.push(0xa1); // address type and data type
    p.extend_from_slice(&0u16.to_be_bytes()); // first property address
    p.extend_from_slice(&1u16.to_be_bytes()); // address increment
    p.extend_from_slice(&((DmxFrame::SIZE + 1) as u16).to_be_bytes()); // start code + slots
    p.push(0); // DMX start code
    p.extend_from_slice(frame.bytes());
    p
}

/// One discovery packet per page of up to [`DISCOVERY_PAGE_SIZE`] universes (sorted, as required).
pub fn discovery(cid: &[u8; 16], source_name: &str, universes: &[u16]) -> Vec<Vec<u8>> {
    let mut sorted = universes.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let pages = sorted.len().div_ceil(DISCOVERY_PAGE_SIZE).max(1);
    (0..pages)
        .map(|page| {
            let list = &sorted[(page * DISCOVERY_PAGE_SIZE).min(sorted.len())..((page + 1) * DISCOVERY_PAGE_SIZE).min(sorted.len())];
            let length = 120 + 2 * list.len();
            let mut p = Vec::with_capacity(length);
            root_layer(&mut p, length, VECTOR_ROOT_E131_EXTENDED, cid);
            // framing layer
            flags_and_length(&mut p, length - 38);
            p.extend_from_slice(&VECTOR_E131_EXTENDED_DISCOVERY.to_be_bytes());
            p.extend_from_slice(&source_name_bytes(source_name));
            p.extend_from_slice(&0u32.to_be_bytes()); // reserved
            // universe discovery layer
            flags_and_length(&mut p, length - 112);
            p.extend_from_slice(&VECTOR_UNIVERSE_DISCOVERY_UNIVERSE_LIST.to_be_bytes());
            p.push(page as u8);
            p.push((pages - 1) as u8);
            for universe in list {
                p.extend_from_slice(&universe.to_be_bytes());
            }
            p
        })
        .collect()
}

fn root_layer(p: &mut Vec<u8>, total: usize, vector: u32, cid: &[u8; 16]) {
    p.extend_from_slice(&0x0010u16.to_be_bytes()); // preamble size
    p.extend_from_slice(&0u16.to_be_bytes()); // post-amble size
    p.extend_from_slice(&ACN_PACKET_ID);
    flags_and_length(p, total - 16);
    p.extend_from_slice(&vector.to_be_bytes());
    p.extend_from_slice(cid);
}

/// Flags 0x7 in the high 4 bits, the length of the layer from here to the end in the low 12.
fn flags_and_length(p: &mut Vec<u8>, length: usize) {
    p.extend_from_slice(&(0x7000 | length as u16).to_be_bytes());
}

/// UTF-8, null-terminated, at most 63 bytes without cutting a character.
fn source_name_bytes(name: &str) -> [u8; SOURCE_NAME_LENGTH] {
    let mut length = name.len().min(SOURCE_NAME_LENGTH - 1);
    while !name.is_char_boundary(length) {
        length -= 1;
    }
    let mut bytes = [0u8; SOURCE_NAME_LENGTH];
    bytes[..length].copy_from_slice(&name.as_bytes()[..length]);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_packet_layout() {
        let mut frame = DmxFrame::black();
        frame.set(1, 200);
        let packet = data(&[7; 16], "Lumen", 100, 5, 0, 3, &frame);
        assert_eq!(packet.len(), 638);
        assert_eq!(&packet[16..18], &[0x72, 0x6e]); // root flags and length 622
        assert_eq!(&packet[38..40], &[0x72, 0x58]); // framing 600
        assert_eq!(&packet[44..49], b"Lumen");
        assert_eq!(packet[108], 100);
        assert_eq!(packet[111], 5);
        assert_eq!(&packet[113..115], &[0, 3]);
        assert_eq!(&packet[115..117], &[0x72, 0x0b]); // DMP 523
        assert_eq!(packet[125], 0);
        assert_eq!(packet[126], 200);
    }

    #[test]
    fn source_names_are_cut_at_characters() {
        let name = "ä".repeat(40);
        let bytes = source_name_bytes(&name);
        assert_eq!(bytes[62], 0);
        assert!(std::str::from_utf8(&bytes[..62]).is_ok());
    }

    #[test]
    fn discovery_pages() {
        let universes: Vec<u16> = (1..=600).rev().collect();
        let pages = discovery(&[0; 16], "L", &universes);
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].len(), 120 + 1024);
        assert_eq!(&pages[0][120..122], &[0, 1]);
        assert_eq!((pages[1][118], pages[1][119]), (1, 1));
    }
}
