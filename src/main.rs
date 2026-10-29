#![no_std]
#![no_main]

use embassy_futures::block_on;
use esp_backtrace as _;
use esp_hal::{
    analog::adc::{Adc, AdcConfig, Attenuation},
    gpio::{Input, InputConfig, Level, Output, OutputConfig},
    main, ram,
    time::{Duration, Instant},
    timer::timg::TimerGroup,
};
use esp_radio::wifi::{AuthenticationMethodConfig, Config, WifiController, sta::StationConfig};

const WIFI_SSID: &str = "wifi-test1";
const WIFI_PASSWORD: &str = "contra97";

/// Build the station (client) configuration from the SSID / password constants.
/// Returns None if the SSID or password is too long / invalid.
fn station_config() -> Option<Config> {
    Some(Config::Station(
        StationConfig::default()
            .with_ssid(WIFI_SSID.try_into().ok()?)
            .with_authentication(AuthenticationMethodConfig::Wpa2Personal(
                WIFI_PASSWORD.try_into().ok()?,
            )),
    ))
}

#[main]
fn main() -> ! {
    esp_bootloader_esp_idf::esp_app_desc!();

    let peripherals = esp_hal::init(esp_hal::Config::default());
    esp_alloc::heap_allocator!(#[ram(reclaimed)] size: 64 * 1024);

    // Blue LED on GPIO4 as on/off indicator
    let mut led = Output::new(peripherals.GPIO4, Level::Low, OutputConfig::default());
    led.toggle();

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

    // Create the Wi-Fi controller. It must stay alive for as long as you want
    // Wi-Fi running: dropping it deinitializes Wi-Fi.
    let mut wifi_controller = match WifiController::new(peripherals.WIFI, Default::default()) {
        Ok(c) => {
            esp_println::println!("Wi-Fi controller initialized");
            c
        }
        Err(e) => {
            esp_println::println!("Wi-Fi initialization failed: {:?}", e);
            loop {}
        }
    };

    // Configure station mode (this also starts the controller).
    match station_config() {
        Some(cfg) => {
            if let Err(e) = wifi_controller.set_config(&cfg) {
                esp_println::println!("Failed to set Wi-Fi config: {:?}", e);
            } else {
                // connect_async is the only connect method in this esp-radio version,
                // so block on it from our synchronous main.
                esp_println::println!("Connecting to '{}'...", WIFI_SSID);
                match block_on(wifi_controller.connect_async()) {
                    Ok(_) => esp_println::println!("Wi-Fi connected!"),
                    Err(e) => esp_println::println!("Failed to connect to Wi-Fi: {:?}", e),
                }
            }
        }
        None => esp_println::println!("Invalid Wi-Fi SSID or password"),
    }

    loop {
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
        esp_println::println!("Distance: {:.2} cm", distance_cm);

        let pr_value: u16 = loop {
            match pr_adc.read_oneshot(&mut pr_pin) {
                Ok(pr_value) => break pr_value,
                Err(_) => continue,
            }
        };
        esp_println::println!("Pressure sensor: {}", pr_value);

        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(1000) {}
    }
}
