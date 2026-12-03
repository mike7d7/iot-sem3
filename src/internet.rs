use embassy_net::{Ipv4Address, Runner, Stack, tcp::TcpSocket};
use embassy_time::Timer;
use esp_hal::{gpio::Output, rtc_cntl::Rtc};
use esp_radio::wifi::{
    AuthenticationMethodConfig, Config, Interface, WifiController, sta::StationConfig,
};
use rust_mqtt::{
    buffer::AllocBuffer,
    client::{
        Client,
        options::{ConnectOptions, PublicationOptions, TopicReference},
    },
    types::{MqttString, TopicName},
};

const WIFI_SSID: &str = "wifi-test2";
const WIFI_PASSWORD: &str = "contra97";

// Your MQTT broker (plain TCP, no TLS).
const MQTT_BROKER_IP: Ipv4Address = Ipv4Address::new(10, 226, 146, 129);
const MQTT_BROKER_PORT: u16 = 1883;
const MQTT_CLIENT_ID: &str = "client-1";
const MQTT_TOPIC: &str = "esp32/sensors";

/// Build the station (client) configuration from the SSID / password constants.
pub fn station_config() -> Option<Config> {
    Some(Config::Station(
        StationConfig::default()
            .with_ssid(WIFI_SSID.try_into().ok()?)
            .with_authentication(AuthenticationMethodConfig::Wpa2Personal(
                WIFI_PASSWORD.try_into().ok()?,
            )),
    ))
}

/// Keeps the station associated with the access point, reconnecting on drops.
#[embassy_executor::task]
pub async fn connection_task(
    mut controller: WifiController<'static>,
    mut wifi_led: Output<'static>,
) {
    loop {
        esp_println::println!("Connecting to '{}'...", WIFI_SSID);
        match controller.connect_async().await {
            Ok(_) => {
                wifi_led.toggle();
                esp_println::println!("Wi-Fi connected");

                // Returns when the link drops.
                let _ = controller.wait_for_disconnect_async().await;
                wifi_led.toggle();
                esp_println::println!("Wi-Fi disconnected");
            }
            Err(e) => esp_println::println!("Wi-Fi connect failed: {:?}", e),
        }
        Timer::after_secs(5).await;
    }
}

/// Drives the embassy-net stack (DHCP, TCP, ...).
#[embassy_executor::task]
pub async fn net_task(mut runner: Runner<'static, Interface>) {
    runner.run().await
}

// Encode {"distance_cm": f32, "pressure": u16} as MessagePack (30 bytes).
fn encode_sensor_msgpack(timestamp: u32, distance_cm: f32, pressure: u16) -> [u8; 45] {
    let mut buf = [0u8; 45];
    let mut i = 0;
    let mut put = |bytes: &[u8]| {
        buf[i..i + bytes.len()].copy_from_slice(bytes);
        i += bytes.len();
    };

    put(&[0x83]);
    put(&[0xA0 | 9]);
    put(b"timestamp");
    put(&[0xCE]); // uint 32
    put(&timestamp.to_be_bytes());
    put(&[0xA0 | 11]);
    put(b"distance_cm");
    put(&[0xCA]);
    put(&distance_cm.to_be_bytes());
    put(&[0xA0 | 8]);
    put(b"pressure");
    put(&[0xCD]);
    put(&pressure.to_be_bytes());

    buf
}

/// One MQTT connection: TCP connect -> MQTT CONNECT -> publish sensor readings
/// once per second. Returns when anything fails so the caller can retry.
pub async fn mqtt_session(
    stack: Stack<'static>,
    rtc: &Rtc<'_>,
    read_sensors: &mut impl FnMut() -> (f32, u16),
    db_led: &mut Output<'static>,
) {
    let mut rx_buffer = [0u8; 1024];
    let mut tx_buffer = [0u8; 1024];
    let mut socket = TcpSocket::new(stack, &mut rx_buffer, &mut tx_buffer);
    socket.set_timeout(Some(embassy_time::Duration::from_secs(10)));

    esp_println::println!("Connecting TCP to broker...");
    if let Err(e) = socket.connect((MQTT_BROKER_IP, MQTT_BROKER_PORT)).await {
        esp_println::println!("TCP connect failed: {:?}", e);
        return;
    }

    // Heap-backed buffer for MQTT packets (we have esp-alloc).
    let mut buffer = AllocBuffer;
    let mut client: Client<'_, '_, TcpSocket<'_>, _, 0, 1, 0, 0, 0, 0, 0> =
        Client::new(&mut buffer);

    let connect_options = ConnectOptions::new().clean_start();
    if let Err(e) = client
        .connect(
            socket,
            &connect_options,
            Some(MqttString::from_str(MQTT_CLIENT_ID).unwrap()),
        )
        .await
    {
        esp_println::println!("MQTT connect failed: {:?}", e);
        return;
    }
    esp_println::println!("MQTT connected");
    db_led.set_high();

    let topic = TopicName::new(MqttString::from_str(MQTT_TOPIC).unwrap()).unwrap();
    let topic_reference = TopicReference::Name(topic.clone());

    loop {
        let (distance_cm, pr_value) = read_sensors();
        let timestamp = (rtc.current_time_us() / 1_000_000) as u32;
        let payload = encode_sensor_msgpack(timestamp, distance_cm, pr_value);

        // QoS 0 (at most once) is the default publication option.
        match client
            .publish(
                &PublicationOptions::new(topic_reference.as_borrowed()),
                payload.as_slice().into(),
            )
            .await
        {
            Ok(_) => esp_println::println!(
                "Published {} bytes to {}: {:.2} cm, pressure {}",
                payload.len(),
                MQTT_TOPIC,
                distance_cm,
                pr_value
            ),
            Err(e) => {
                esp_println::println!("MQTT publish failed: {:?}", e);
                let _ = client.abort().await;
                return;
            }
        }

        Timer::after_secs(20).await;
    }
}
