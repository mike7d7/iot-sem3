#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{
    analog::adc::{Adc, AdcConfig, Attenuation},
    gpio::{Input, InputConfig, Level, Output, OutputConfig},
    main,
    time::{Duration, Instant},
};

#[main]
fn main() -> ! {
    esp_bootloader_esp_idf::esp_app_desc!();

    let peripherals = esp_hal::init(esp_hal::Config::default());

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

// #![no_std]
// #![no_main]
//
// use esp_backtrace as _;
// use esp_hal::{
//     analog::adc::{Adc, AdcConfig, Attenuation},
//     gpio::{Level, Output, OutputConfig},
//     main,
//     time::{Duration, Instant},
// };
//
// #[main]
// fn main() -> ! {
//     esp_bootloader_esp_idf::esp_app_desc!();
//
//     let peripherals = esp_hal::init(esp_hal::Config::default());
//
//     // Configure GPIO2 as an output, initially off.
//     let mut led = Output::new(peripherals.GPIO2, Level::Low, OutputConfig::default());
//
//     // Water level stuff, variables with WS_
//     const WS_EMPTY: u16 = 500;
//     const WS_FULL: u16 = 3000;
//     let mut adc_config = AdcConfig::new();
//     let mut ws_pin = adc_config.enable_pin(peripherals.GPIO36, Attenuation::_11dB);
//     let mut ws_adc = Adc::new(peripherals.ADC1, adc_config);
//
//     loop {
//         let ws_value: u16 = loop {
//             match ws_adc.read_oneshot(&mut ws_pin) {
//                 Ok(ws_value) => break ws_value,
//                 Err(_) => continue,
//             }
//         };
//         esp_println::println!("Water level: {}", ws_value);
//
//         led.toggle();
//
//         let start = Instant::now();
//         while start.elapsed() < Duration::from_millis(1000) {}
//     }
// }
