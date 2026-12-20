# hottop-rs

Workspace layout
- hottop-proto: wire protocol (pure, unit-tested)  -- VERIFY OFFSETS vs Artisan/pyhottop
- hottop-core:  Roaster trait, safety rules, controller thread, simulator, RoR, serial device
- hottop-cli:   monitor-only CLI (heater is never turned on)
- hottop-ui:    Qt/QML front end (next step, cxx-qt)

## Pop!_OS setup
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
    sudo apt install build-essential pkg-config libudev-dev
    sudo usermod -aG dialout $USER      # log out/in afterwards
    # for the UI step:
    sudo apt install qt6-base-dev qt6-declarative-dev qml6-module-qtquick-controls

## Try it
    cargo test
    cargo run -p hottop-cli -- --sim
    ls /dev/ttyUSB*                      # plug in the roaster first
    cargo run -p hottop-cli -- /dev/ttyUSB0
# hottop
