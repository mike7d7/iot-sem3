use embassy_net::{
    Stack,
    dns::DnsQueryType,
    udp::{PacketMetadata, UdpSocket},
};
use embassy_time::with_timeout;

// Time between NTP and Unix Epochs
const NTP_TO_UNIX: u64 = 2_208_988_800;

pub async fn sntp_unix_time(stack: Stack<'static>) -> Option<u64> {
    let addrs = stack
        .dns_query("pool.ntp.org", DnsQueryType::A)
        .await
        .ok()?;
    let server = *addrs.first()?;

    let mut rx_meta = [PacketMetadata::EMPTY; 2];
    let mut rx_buf = [0u8; 128];
    let mut tx_meta = [PacketMetadata::EMPTY; 2];
    let mut tx_buf = [0u8; 128];
    let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx_buf, &mut tx_meta, &mut tx_buf);
    socket.bind(0).ok()?;

    let mut request = [0u8; 48];
    request[0] = 0x23; // leap indicator 0, version 4, mode 3 (client)
    socket.send_to(&request, (server, 123)).await.ok()?;

    let mut response = [0u8; 48];
    let (len, _) = with_timeout(
        embassy_time::Duration::from_secs(5),
        socket.recv_from(&mut response),
    )
    .await
    .ok()?
    .ok()?;

    // Must be a full server-mode reply with a non-zero stratum.
    if len < 48 || response[0] & 0x07 != 4 || response[1] == 0 {
        return None;
    }

    // Transmit timestamp, seconds part (bytes 40..44).
    let ntp_secs =
        u32::from_be_bytes([response[40], response[41], response[42], response[43]]) as u64;
    ntp_secs.checked_sub(NTP_TO_UNIX)
}
