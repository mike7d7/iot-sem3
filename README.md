# Código embebido ESP32
Código que ejecuta la ESP32. Lee datos de los sensores y los envía al server utilizando MQTT. Utiliza el reloj interno (RTC) para enviar un timestamp junto con los datos de los sensores. Para sincronizar el reloj se utiliza NTP.

## Compilación y ejecución
Entrar a la devshell con `nix develop`.

Compilar el código con `cargo build --release`.

Subir el código al ESP32 con el alias `flash-code`.

## Recursos
- https://github.com/leighleighleigh/esp-rs-nix: Utilizado para la devshell con las librerías necesarias para compilar el código para la ESP32.
