#![no_std]
#![no_main]

extern crate alloc;

use embassy_executor::Spawner;
use embassy_net::{Ipv4Address, Runner, Stack, StackResources, tcp::TcpSocket};
use embassy_time::Timer;
use esp_backtrace as _;
use esp_hal::{
    analog::adc::{Adc, AdcConfig, Attenuation},
    gpio::{Input, InputConfig, Level, Output, OutputConfig},
    ram,
    rng::Rng,
    time::{Duration, Instant},
    timer::timg::TimerGroup,
};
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
// Harmless if MqttString::from_str turns out to be an inherent method.
#[allow(unused_imports)]
use core::str::FromStr;

esp_bootloader_esp_idf::esp_app_desc!();

const WIFI_SSID: &str = "wifi-test1";
const WIFI_PASSWORD: &str = "contra97";

// Your MQTT broker (plain TCP, no TLS).
const MQTT_BROKER_IP: Ipv4Address = Ipv4Address::new(192, 168, 1, 100);
const MQTT_BROKER_PORT: u16 = 1883;
const MQTT_CLIENT_ID: &str = "esp32-sensors";
const MQTT_TOPIC: &str = "esp32/sensors";

/// Allocate a `'static` value (used for the network stack resources).
macro_rules! mk_static {
    ($t:ty, $val:expr) => {{
        static STATIC_CELL: static_cell::StaticCell<$t> = static_cell::StaticCell::new();
        STATIC_CELL.uninit().write($val)
    }};
}

/// Build the station (client) configuration from the SSID / password constants.
fn station_config() -> Option<Config> {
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
async fn connection_task(mut controller: WifiController<'static>, mut wifi_led: Output<'static>) {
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
async fn net_task(mut runner: Runner<'static, Interface>) {
    runner.run().await
}

// Encode {"distance_cm": f32, "pressure": u16} as MessagePack (30 bytes).
fn encode_sensor_msgpack(distance_cm: f32, pressure: u16) -> [u8; 30] {
    let mut buf = [0u8; 30];
    let mut i = 0;
    let mut put = |bytes: &[u8]| {
        buf[i..i + bytes.len()].copy_from_slice(bytes);
        i += bytes.len();
    };

    put(&[0x82]);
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
async fn mqtt_session(stack: Stack<'static>, read_sensors: &mut impl FnMut() -> (f32, u16)) {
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

    let topic = TopicName::new(MqttString::from_str(MQTT_TOPIC).unwrap()).unwrap();
    let topic_reference = TopicReference::Name(topic.clone());

    loop {
        let (distance_cm, pr_value) = read_sensors();
        let payload = encode_sensor_msgpack(distance_cm, pr_value);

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

        Timer::after_secs(1).await;
    }
}

#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    esp_alloc::heap_allocator!(#[ram(reclaimed)] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 36 * 1024);

    // Green LED on GPIO4 as on/off indicator
    let mut is_on_led = Output::new(peripherals.GPIO4, Level::Low, OutputConfig::default());
    is_on_led.toggle();

    // Blue LED on GPIO16 as wifi connection indicator
    let wifi_led = Output::new(peripherals.GPIO16, Level::Low, OutputConfig::default());

    // Ultrasound sensor setup
    let mut trig = Output::new(peripherals.GPIO32, Level::Low, OutputConfig::default());
    let echo = Input::new(peripherals.GPIO33, InputConfig::default());

    // Pressure sensor / ADC setup for GPIO34
    let mut adc_config = AdcConfig::new();
    let mut pr_pin = adc_config.enable_pin(peripherals.GPIO34, Attenuation::_11dB);
    let mut pr_adc = Adc::new(peripherals.ADC1, adc_config);

    // Start RTOS scheduler before initializing Wi-Fi.
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    // Wi-Fi controller: configure station mode (this also starts it).
    let mut controller = match WifiController::new(peripherals.WIFI, Default::default()) {
        Ok(c) => c,
        Err(e) => panic!("Wi-Fi initialization failed: {:?}", e),
    };
    let sta_config = station_config().expect("invalid Wi-Fi SSID or password");
    controller
        .set_config(&sta_config)
        .expect("failed to set Wi-Fi config");

    // Network stack with DHCP on top of the station interface.
    let interface = Interface::station();
    let rng = Rng::new();
    let seed = ((rng.random() as u64) << 32) | rng.random() as u64;
    let resources = mk_static!(StackResources<5>, StackResources::<5>::new());
    let (stack, runner) = embassy_net::new(
        interface,
        embassy_net::Config::dhcpv4(Default::default()),
        resources,
        seed,
    );

    spawner.spawn(connection_task(controller, wifi_led).unwrap());
    spawner.spawn(net_task(runner).unwrap());

    // Reads both sensors once. The ultrasound measurement busy-waits for up to a
    // few tens of ms, which is fine at one reading per second.
    let mut read_sensors = || -> (f32, u16) {
        // Send 10µs pulse to TRIG pin
        trig.set_high();
        let pulse_start = Instant::now();
        while pulse_start.elapsed() < Duration::from_micros(10) {}
        trig.set_low();

        // Wait for ECHO pin to go HIGH
        let timeout = Instant::now();
        while echo.is_low() {
            if timeout.elapsed() > Duration::from_millis(100) {
                esp_println::println!("Timeout waiting for echo");
                break;
            }
        }

        // Measure pulse duration
        let pulse_start = Instant::now();
        while echo.is_high() {
            if pulse_start.elapsed() > Duration::from_millis(100) {
                esp_println::println!("Timeout measuring echo");
                break;
            }
        }
        let pulse_duration = pulse_start.elapsed();

        // Calculate distance in cm
        let distance_cm = pulse_duration.as_micros() as f32 / 58.0;

        let pr_value: u16 = loop {
            match pr_adc.read_oneshot(&mut pr_pin) {
                Ok(v) => break v,
                Err(_) => continue,
            }
        };

        (distance_cm, pr_value)
    };

    loop {
        // Wait for Wi-Fi + DHCP, then run one MQTT session.
        stack.wait_link_up().await;
        stack.wait_config_up().await;
        if let Some(cfg) = stack.config_v4() {
            esp_println::println!("Got IP: {}", cfg.address);
        }

        mqtt_session(stack, &mut read_sensors).await;

        esp_println::println!("MQTT session ended, retrying in 5 s");
        Timer::after_secs(5).await;
    }
}
