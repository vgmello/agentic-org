//! Pure-Rust synchronous RFC 1035 split-DNS responder for `agentic-org.internal` and named
//! `<name>.agentic-org.internal` zones (ADR-0046 / TASK-381).
//!
//! Runs on a single `std::thread` bound to `127.0.0.<slot>:<15350+slot>` (or the next free port).
//! Zero external DNS crates, zero `tokio`, bounded stack buffer per datagram.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::{LOCAL_DOMAIN, LOOPBACK_IP};

const HEADER_LEN: usize = 12;
const MAX_PACKET_BYTES: usize = 1232;
const MAX_LABELS: usize = 128;
const MAX_NAME_WIRE_LEN: usize = 255;
const RECORD_TTL_SECS: u32 = 60;

const QTYPE_A: u16 = 1;
const QCLASS_IN: u16 = 1;
const QCLASS_ANY: u16 = 255;

const FLAG_QR: u16 = 0x8000;
const FLAG_OPCODE_MASK: u16 = 0x7800;
const FLAG_AA: u16 = 0x0400;
const FLAG_RD: u16 = 0x0100;
const RCODE_NOERROR: u16 = 0;
const RCODE_NXDOMAIN: u16 = 3;

const POLL_TIMEOUT: Duration = Duration::from_millis(100);

/// Handle to a running split-DNS responder thread. Dropping it stops and joins the thread cleanly.
pub struct DnsServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl DnsServer {
    /// Starts the RFC 1035 UDP responder bound to `addr` for the default zone
    /// (`agentic-org.internal` -> `127.0.0.2`).
    pub fn start(addr: SocketAddr) -> io::Result<Self> {
        Self::start_for_zone(addr, LOCAL_DOMAIN.to_owned(), LOOPBACK_IP)
    }

    /// Starts the RFC 1035 UDP responder bound to `addr` answering `answer_ip` for `zone_domain`
    /// and any descendant (including `*.apps.<zone_domain>`), `NOERROR` empty for `AAAA`, and
    /// `NXDOMAIN` for external names.
    pub fn start_for_zone(
        addr: SocketAddr,
        zone_domain: String,
        answer_ip: Ipv4Addr,
    ) -> io::Result<Self> {
        let socket = UdpSocket::bind(addr)?;
        Self::start_with_socket(socket, zone_domain, answer_ip)
    }

    /// Starts the RFC 1035 UDP responder using an already-bound (e.g. PID 1 socket-activated)
    /// [`UdpSocket`], avoiding packet drops across router restarts (ADR-0047).
    pub fn start_with_socket(
        socket: UdpSocket,
        zone_domain: String,
        answer_ip: Ipv4Addr,
    ) -> io::Result<Self> {
        let bound_addr = socket.local_addr()?;
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(POLL_TIMEOUT))?;
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = thread::Builder::new()
            .name("local-ingress-dns".to_owned())
            .spawn(move || serve_loop(socket, thread_stop, zone_domain, answer_ip))?;
        Ok(Self {
            addr: bound_addr,
            stop,
            thread: Some(handle),
        })
    }

    /// Returns the actual bound UDP socket address.
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Signals the responder thread to exit and waits for it to join.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Send a 1-byte malformed wake datagram so a blocking `recv_from` wakes immediately.
        if let Ok(wake) = UdpSocket::bind("127.0.0.1:0") {
            let _ = wake.send_to(&[0u8; 1], self.addr);
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for DnsServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn serve_loop(socket: UdpSocket, stop: Arc<AtomicBool>, zone_domain: String, answer_ip: Ipv4Addr) {
    let mut buf = [0u8; MAX_PACKET_BYTES + 1];
    while !stop.load(Ordering::Acquire) {
        match socket.recv_from(&mut buf) {
            Ok((len, peer)) => {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                if len <= MAX_PACKET_BYTES {
                    if let Some(reply) = handle_query_for_zone(&buf[..len], &zone_domain, answer_ip)
                    {
                        let _ = socket.send_to(&reply, peer);
                    }
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(_) => {
                if stop.load(Ordering::Acquire) {
                    break;
                }
            }
        }
    }
}

/// Processes one raw RFC 1035 UDP DNS query packet for the default zone (`agentic-org.internal`
/// -> `127.0.0.2`).
pub fn handle_query(packet: &[u8]) -> Option<Vec<u8>> {
    handle_query_for_zone(packet, LOCAL_DOMAIN, LOOPBACK_IP)
}

/// Processes one raw RFC 1035 UDP DNS query packet for `zone_domain`, answering `answer_ip` for
/// `zone_domain` and its descendants.
///
/// Returns `None` for malformed, truncated, oversized, or non-query packets so the responder
/// drops them safely without panicking or allocating unbounded memory.
pub fn handle_query_for_zone(
    packet: &[u8],
    zone_domain: &str,
    answer_ip: Ipv4Addr,
) -> Option<Vec<u8>> {
    if packet.len() < HEADER_LEN || packet.len() > MAX_PACKET_BYTES {
        return None;
    }
    let id = u16::from_be_bytes([packet[0], packet[1]]);
    let flags = u16::from_be_bytes([packet[2], packet[3]]);
    // Ignore responses (QR == 1) and non-standard opcodes.
    if (flags & FLAG_QR) != 0 || (flags & FLAG_OPCODE_MASK) != 0 {
        return None;
    }
    let qdcount = u16::from_be_bytes([packet[4], packet[5]]);
    if qdcount != 1 {
        return None;
    }

    let (labels, qname_end) = parse_qname(packet, HEADER_LEN)?;
    let question_end = qname_end.checked_add(4)?;
    if question_end > packet.len() {
        return None;
    }
    let qtype = u16::from_be_bytes([packet[qname_end], packet[qname_end + 1]]);
    let qclass = u16::from_be_bytes([packet[qname_end + 2], packet[qname_end + 3]]);

    let in_zone = is_in_zone(&labels, zone_domain);
    let rd = flags & FLAG_RD;
    let (rcode, emit_a_answer) = if in_zone {
        let wants_a = qtype == QTYPE_A && (qclass == QCLASS_IN || qclass == QCLASS_ANY);
        (RCODE_NOERROR, wants_a)
    } else {
        (RCODE_NXDOMAIN, false)
    };

    let ancount: u16 = if emit_a_answer { 1 } else { 0 };
    let resp_flags = FLAG_QR | FLAG_AA | rd | rcode;
    let question_slice = &packet[HEADER_LEN..question_end];

    let mut out =
        Vec::with_capacity(HEADER_LEN + question_slice.len() + if emit_a_answer { 16 } else { 0 });
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&resp_flags.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT
    out.extend_from_slice(&ancount.to_be_bytes()); // ANCOUNT
    out.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
    out.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT
    out.extend_from_slice(question_slice);

    if emit_a_answer {
        // Pointer to QNAME at offset 12 (0xC00C).
        out.extend_from_slice(&[0xC0, 0x0C]);
        out.extend_from_slice(&QTYPE_A.to_be_bytes());
        out.extend_from_slice(&QCLASS_IN.to_be_bytes());
        out.extend_from_slice(&RECORD_TTL_SECS.to_be_bytes());
        out.extend_from_slice(&4u16.to_be_bytes());
        out.extend_from_slice(&answer_ip.octets());
    }

    Some(out)
}

fn parse_qname(packet: &[u8], start: usize) -> Option<(Vec<&[u8]>, usize)> {
    let mut labels = Vec::new();
    let mut pos = start;
    let mut wire_len = 0usize;

    loop {
        if pos >= packet.len() || labels.len() >= MAX_LABELS {
            return None;
        }
        let len = packet[pos];
        wire_len = wire_len.checked_add(1)?;
        if wire_len > MAX_NAME_WIRE_LEN {
            return None;
        }
        // Reject compression pointers (top two bits set) inside a single-question QNAME.
        if (len & 0xC0) != 0 {
            return None;
        }
        pos += 1;
        if len == 0 {
            return Some((labels, pos));
        }
        let label_len = usize::from(len);
        wire_len = wire_len.checked_add(label_len)?;
        if wire_len > MAX_NAME_WIRE_LEN {
            return None;
        }
        let end = pos.checked_add(label_len)?;
        if end > packet.len() {
            return None;
        }
        labels.push(&packet[pos..end]);
        pos = end;
    }
}

fn is_in_zone(labels: &[&[u8]], zone_domain: &str) -> bool {
    let zone_labels: Vec<&[u8]> = zone_domain
        .split('.')
        .filter(|part| !part.is_empty())
        .map(str::as_bytes)
        .collect();
    let n = labels.len();
    let z = zone_labels.len();
    if z == 0 || n < z {
        return false;
    }
    labels[n - z..]
        .iter()
        .zip(zone_labels.iter())
        .all(|(a, b)| a.eq_ignore_ascii_case(b))
        && labels.iter().all(|label| !label.is_empty())
}

/// Sends a single RFC 1035 `A` query for `domain` to `server` and returns the resolved IPv4
/// address when the responder answers `NOERROR` with an `IN A` record.
pub fn probe_a_record(
    server: SocketAddr,
    domain: &str,
    timeout: Duration,
) -> Result<std::net::Ipv4Addr, String> {
    let txid: u16 = 0x5A35;
    let query = build_a_query(txid, domain)?;

    let sock = UdpSocket::bind("127.0.0.1:0").map_err(|e| format!("bind UDP probe socket: {e}"))?;
    sock.set_read_timeout(Some(timeout))
        .map_err(|e| format!("set UDP read timeout: {e}"))?;
    sock.set_write_timeout(Some(timeout))
        .map_err(|e| format!("set UDP write timeout: {e}"))?;
    sock.send_to(&query, server)
        .map_err(|e| format!("send DNS probe to {server}: {e}"))?;

    let mut resp = [0u8; MAX_PACKET_BYTES];
    let (n, _) = sock
        .recv_from(&mut resp)
        .map_err(|e| format!("no DNS response from {server}: {e}"))?;
    parse_a_response(&resp[..n], txid)
}

fn build_a_query(txid: u16, domain: &str) -> Result<Vec<u8>, String> {
    let mut query = Vec::with_capacity(64);
    query.extend_from_slice(&txid.to_be_bytes());
    query.extend_from_slice(&FLAG_RD.to_be_bytes());
    query.extend_from_slice(&1u16.to_be_bytes());
    query.extend_from_slice(&0u16.to_be_bytes());
    query.extend_from_slice(&0u16.to_be_bytes());
    query.extend_from_slice(&0u16.to_be_bytes());
    for label in domain.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(format!("invalid DNS label in `{domain}`"));
        }
        query.push(label.len() as u8);
        query.extend_from_slice(label.as_bytes());
    }
    query.push(0);
    query.extend_from_slice(&QTYPE_A.to_be_bytes());
    query.extend_from_slice(&QCLASS_IN.to_be_bytes());
    Ok(query)
}

fn parse_a_response(pkt: &[u8], txid: u16) -> Result<std::net::Ipv4Addr, String> {
    let ancount = validate_response_header(pkt, txid)?;
    let (_, qname_end) =
        parse_qname(pkt, HEADER_LEN).ok_or_else(|| "malformed QNAME in response".to_owned())?;
    let mut off = qname_end + 4;
    for _ in 0..ancount {
        let (addr, next_off) = parse_answer_rr(pkt, off)?;
        if let Some(ip) = addr {
            return Ok(ip);
        }
        off = next_off;
    }
    Err("DNS response contained no IN A record".to_owned())
}

fn validate_response_header(pkt: &[u8], txid: u16) -> Result<u16, String> {
    if pkt.len() < HEADER_LEN {
        return Err("truncated DNS response header".to_owned());
    }
    let resp_id = u16::from_be_bytes([pkt[0], pkt[1]]);
    if resp_id != txid {
        return Err(format!("mismatched DNS transaction id: {resp_id:#06x}"));
    }
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    if (flags & FLAG_QR) == 0 {
        return Err("DNS packet did not have QR=1".to_owned());
    }
    let rcode = flags & 0x000F;
    if rcode != RCODE_NOERROR {
        return Err(format!("DNS responder returned RCODE={rcode}"));
    }
    let ancount = u16::from_be_bytes([pkt[6], pkt[7]]);
    if ancount == 0 {
        return Err("DNS responder returned 0 answer records".to_owned());
    }
    Ok(ancount)
}

fn parse_answer_rr(pkt: &[u8], off: usize) -> Result<(Option<std::net::Ipv4Addr>, usize), String> {
    let name_end =
        skip_response_name(pkt, off).ok_or_else(|| "malformed answer NAME".to_owned())?;
    if name_end + 10 > pkt.len() {
        return Err("truncated answer RR header".to_owned());
    }
    let rtype = u16::from_be_bytes([pkt[name_end], pkt[name_end + 1]]);
    let rclass = u16::from_be_bytes([pkt[name_end + 2], pkt[name_end + 3]]);
    let rdlen = u16::from_be_bytes([pkt[name_end + 8], pkt[name_end + 9]]) as usize;
    let rdata_start = name_end + 10;
    let rdata_end = rdata_start + rdlen;
    if rdata_end > pkt.len() {
        return Err("truncated answer RDATA".to_owned());
    }
    let addr = (rtype == QTYPE_A && rclass == QCLASS_IN && rdlen == 4).then(|| {
        std::net::Ipv4Addr::new(
            pkt[rdata_start],
            pkt[rdata_start + 1],
            pkt[rdata_start + 2],
            pkt[rdata_start + 3],
        )
    });
    Ok((addr, rdata_end))
}

/// Skips an RFC 1035 domain name in a response section, allowing standard `0xC0` compression
/// pointers without following them (bounded, loop-free).
fn skip_response_name(pkt: &[u8], start: usize) -> Option<usize> {
    let mut off = start;
    let mut steps = 0usize;
    while off < pkt.len() && steps < MAX_NAME_WIRE_LEN {
        let len = pkt[off];
        if len == 0 {
            return Some(off + 1);
        }
        if (len & 0xC0) == 0xC0 {
            return (off + 2 <= pkt.len()).then_some(off + 2);
        }
        if (len & 0xC0) != 0 {
            return None;
        }
        off += 1 + (len as usize);
        steps += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_query(id: u16, name: &str, qtype: u16, qclass: u16, with_edns: bool) -> Vec<u8> {
        let mut pkt = Vec::new();
        pkt.extend_from_slice(&id.to_be_bytes());
        pkt.extend_from_slice(&FLAG_RD.to_be_bytes()); // standard query, RD=1
        pkt.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT=1
        pkt.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT
        pkt.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
        pkt.extend_from_slice(&(if with_edns { 1u16 } else { 0u16 }).to_be_bytes());
        for label in name.split('.') {
            if !label.is_empty() {
                pkt.push(label.len() as u8);
                pkt.extend_from_slice(label.as_bytes());
            }
        }
        pkt.push(0);
        pkt.extend_from_slice(&qtype.to_be_bytes());
        pkt.extend_from_slice(&qclass.to_be_bytes());
        if with_edns {
            // Minimal EDNS0 OPT RR (root name 0, type 41, UDP payload 1232, ext RCODE 0, RDLEN 0).
            pkt.extend_from_slice(&[
                0x00, 0x00, 0x29, 0x04, 0xD0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            ]);
        }
        pkt
    }

    #[test]
    fn resolves_apex_and_subdomains_case_insensitively_to_127_0_0_2() {
        for name in [
            "agentic-org.internal",
            "AGENTIC-ORG.INTERNAL",
            "app.agentic-org.internal",
            "Foo.Apps.Agentic-Org.Internal",
        ] {
            let query = build_query(0x1234, name, QTYPE_A, QCLASS_IN, false);
            let resp = handle_query(&query).expect("response");
            assert_eq!(u16::from_be_bytes([resp[0], resp[1]]), 0x1234);
            let flags = u16::from_be_bytes([resp[2], resp[3]]);
            assert_ne!(flags & FLAG_QR, 0);
            assert_ne!(flags & FLAG_AA, 0);
            assert_ne!(flags & FLAG_RD, 0);
            assert_eq!(flags & 0x000F, RCODE_NOERROR);
            assert_eq!(u16::from_be_bytes([resp[6], resp[7]]), 1); // ANCOUNT=1
            assert_eq!(&resp[resp.len() - 4..], &[127, 0, 0, 2]);
            let ttl_start = resp.len() - 10;
            let ttl = u32::from_be_bytes(resp[ttl_start..ttl_start + 4].try_into().unwrap());
            assert_eq!(ttl, RECORD_TTL_SECS);
        }
    }

    #[test]
    fn accepts_edns0_opt_queries_from_systemd_resolved() {
        let query = build_query(0xBEEF, "agentic-org.internal", QTYPE_A, QCLASS_IN, true);
        let resp = handle_query(&query).expect("response");
        let flags = u16::from_be_bytes([resp[2], resp[3]]);
        assert_eq!(flags & 0x000F, RCODE_NOERROR);
        assert_eq!(u16::from_be_bytes([resp[6], resp[7]]), 1);
        assert_eq!(u16::from_be_bytes([resp[10], resp[11]]), 0);
        assert_eq!(&resp[resp.len() - 4..], &[127, 0, 0, 2]);
    }

    #[test]
    fn returns_noerror_nodata_for_aaaa_and_other_types_in_zone() {
        for qtype in [28u16, 16u16, 5u16, 65u16] {
            let query = build_query(0x0042, "agentic-org.internal", qtype, QCLASS_IN, false);
            let resp = handle_query(&query).expect("response");
            let flags = u16::from_be_bytes([resp[2], resp[3]]);
            assert_ne!(flags & FLAG_AA, 0);
            assert_eq!(flags & 0x000F, RCODE_NOERROR);
            assert_eq!(u16::from_be_bytes([resp[6], resp[7]]), 0); // 0 answers
        }
    }

    #[test]
    fn returns_nxdomain_for_names_outside_zone() {
        for name in [
            "example.com",
            "internal",
            "evil-agentic-org.internal",
            "agentic-org.internal.evil.com",
        ] {
            let query = build_query(0x9999, name, QTYPE_A, QCLASS_IN, false);
            let resp = handle_query(&query).expect("response");
            let flags = u16::from_be_bytes([resp[2], resp[3]]);
            assert_ne!(flags & FLAG_AA, 0);
            assert_eq!(flags & 0x000F, RCODE_NXDOMAIN);
            assert_eq!(u16::from_be_bytes([resp[6], resp[7]]), 0);
        }
    }

    #[test]
    fn ignores_malformed_truncated_and_adversarial_packets_without_panicking() {
        assert!(handle_query(&[]).is_none());
        assert!(handle_query(&[0u8; 11]).is_none());
        assert!(handle_query(&[0u8; MAX_PACKET_BYTES + 1]).is_none());

        // QR=1 (response packet)
        let mut qr_resp = build_query(1, "agentic-org.internal", QTYPE_A, QCLASS_IN, false);
        qr_resp[2] |= 0x80;
        assert!(handle_query(&qr_resp).is_none());

        // QDCOUNT=0
        let mut qd0 = build_query(1, "agentic-org.internal", QTYPE_A, QCLASS_IN, false);
        qd0[5] = 0;
        assert!(handle_query(&qd0).is_none());

        // Truncated QNAME label length past end
        let mut trunc = vec![0u8; 14];
        trunc[5] = 1;
        trunc[12] = 40;
        assert!(handle_query(&trunc).is_none());

        // Compression pointer loop in QNAME
        let mut ptr = vec![0u8; 18];
        ptr[5] = 1;
        ptr[12] = 0xC0;
        ptr[13] = 0x0C;
        assert!(handle_query(&ptr).is_none());
    }

    #[test]
    fn udp_server_round_trips_and_stops_cleanly() {
        let server = DnsServer::start("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = server.local_addr();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();

        let query = build_query(0x7777, "agentic-org.internal", QTYPE_A, QCLASS_IN, false);
        client.send_to(&query, addr).unwrap();
        let mut reply = [0u8; 512];
        let (n, _) = client.recv_from(&mut reply).unwrap();
        assert_eq!(u16::from_be_bytes([reply[0], reply[1]]), 0x7777);
        assert_eq!(&reply[n - 4..n], &[127, 0, 0, 2]);

        let resolved = probe_a_record(addr, "agentic-org.internal", Duration::from_secs(2))
            .expect("probe_a_record succeeds");
        assert_eq!(resolved, std::net::Ipv4Addr::new(127, 0, 0, 2));
        assert!(probe_a_record(addr, "example.com", Duration::from_secs(2)).is_err());

        server.stop();
    }
}
