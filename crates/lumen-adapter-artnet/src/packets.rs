//! Art-Net packets: ArtDmx (OpCode 0x5000), ArtPoll (0x2000) and ArtPollReply (0x2100).

use lumen_domain::output::DmxFrame;
use lumen_domain::project::ArtNetNode;
use lumen_domain::time::Instant;

pub const OP_DMX: u16 = 0x5000;
pub const OP_POLL: u16 = 0x2000;
pub const OP_POLL_REPLY: u16 = 0x2100;
pub const PROTOCOL_VERSION: u8 = 14;
pub const DMX_LENGTH: usize = 18 + DmxFrame::SIZE;
/// Art-Net 3 replies are at least 207 bytes; Art-Net 4 adds fields up to 239 bytes.
pub const MIN_REPLY_LENGTH: usize = 207;
const ID: &[u8; 8] = b"Art-Net\0";
const MAX_PORTS: usize = 4;

/// An ArtDmx packet with a full 512-channel frame; `sequence` 1–255 lets receivers reorder packets, 0 disables it.
pub fn dmx(sequence: u8, port_address: u16, frame: &DmxFrame) -> Vec<u8> {
    let mut packet = Vec::with_capacity(DMX_LENGTH);
    packet.extend_from_slice(ID);
    packet.extend_from_slice(&OP_DMX.to_le_bytes());
    packet.extend_from_slice(&u16::from(PROTOCOL_VERSION).to_be_bytes());
    packet.push(sequence);
    packet.push(0); // physical input port, informational only
    packet.push((port_address & 0xFF) as u8); // SubUni: subnet (high nibble) + universe (low nibble)
    packet.push((port_address >> 8) as u8); // Net
    packet.extend_from_slice(&(DmxFrame::SIZE as u16).to_be_bytes());
    packet.extend_from_slice(frame.bytes());
    packet
}

pub fn poll() -> [u8; 14] {
    let mut packet = [0u8; 14];
    packet[..8].copy_from_slice(ID);
    packet[8..10].copy_from_slice(&OP_POLL.to_le_bytes());
    packet[11] = PROTOCOL_VERSION;
    packet[12] = 0x02; // flags: send ArtPollReply whenever the node's state changes
    packet
}

pub fn op_code(data: &[u8]) -> Option<u16> {
    if data.len() < 10 || &data[..8] != ID {
        return None;
    }
    Some(u16::from_le_bytes([data[8], data[9]]))
}

/// `sender`: address the packet came from, used if the reply does not contain an IP address.
pub fn parse_reply(data: &[u8], sender: &str, now: Instant) -> Option<ArtNetNode> {
    if op_code(data)? != OP_POLL_REPLY || data.len() < MIN_REPLY_LENGTH {
        return None;
    }
    let mut ip = format!("{}.{}.{}.{}", data[10], data[11], data[12], data[13]);
    if ip == "0.0.0.0" {
        ip = sender.to_string();
    }
    let net = u16::from(data[18] & 0x7F);
    let subnet = u16::from(data[19] & 0x0F);
    let ports = usize::from(u16::from_be_bytes([data[172], data[173]])).min(MAX_PORTS);
    let port_addresses = (0..ports)
        .filter(|i| data[174 + i] & 0x80 != 0)
        .map(|i| net << 8 | subnet << 4 | u16::from(data[190 + i] & 0x0F))
        .collect();
    let mac = data[201..207].iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":");
    let bind_index = if data.len() > 211 { u32::from(data[211]) } else { 0 };
    Some(ArtNetNode {
        ip_address: ip,
        bind_index,
        short_name: text(&data[26..44]),
        long_name: text(&data[44..108]),
        mac_address: mac,
        port_addresses,
        node_report: text(&data[108..172]),
        last_seen: now,
    })
}

/// Null-terminated ASCII text of a fixed-size field.
fn text(field: &[u8]) -> String {
    let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).trim().to_string()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An ArtPollReply like the ESP8266 dimmer sends: one DMX output on universe 0:0:1.
    pub fn esp_reply(ip: [u8; 4]) -> Vec<u8> {
        let mut data = vec![0u8; 239];
        data[..8].copy_from_slice(ID);
        data[8..10].copy_from_slice(&OP_POLL_REPLY.to_le_bytes());
        data[10..14].copy_from_slice(&ip);
        data[26..37].copy_from_slice(b"ESP dimmer\0");
        data[44..60].copy_from_slice(b"ESP8266 Art-Net\0");
        data[173] = 1;
        data[174] = 0x80;
        data[190] = 1;
        data[201..207].copy_from_slice(&[0xde, 0xad, 0xbe, 0xef, 0, 1]);
        data[211] = 1;
        data
    }

    #[test]
    fn encodes_art_dmx() {
        let mut frame = DmxFrame::black();
        frame.set(1, 255);
        let packet = dmx(7, 0x0123, &frame);
        assert_eq!(packet.len(), 530);
        assert_eq!(&packet[..8], b"Art-Net\0");
        assert_eq!(&packet[8..18], &[0x00, 0x50, 0, 14, 7, 0, 0x23, 0x01, 0x02, 0x00]);
        assert_eq!(packet[18], 255);
    }

    #[test]
    fn parses_a_reply() {
        let node = parse_reply(&esp_reply([192, 168, 0, 150]), "10.0.0.1", Instant::from_millis(5)).unwrap();
        assert_eq!(node.ip_address, "192.168.0.150");
        assert_eq!(node.short_name, "ESP dimmer");
        assert_eq!(node.port_addresses, vec![1]);
        assert_eq!(node.mac_address, "de:ad:be:ef:00:01");
        assert_eq!(node.bind_index, 1);
        assert!(parse_reply(&poll(), "x", Instant::EPOCH).is_none());
    }
}
