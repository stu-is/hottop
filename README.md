# hottop-rs

Workspace layout
- hottop-proto: wire protocol (pure; unit tests + real captured packets)
- hottop-core:  Roaster trait, safety rules, controller thread, simulator, RoR, serial device
- hottop-cli:   monitor-only CLI (heater is never turned on)
- hottop-ui:    Qt/QML front end (cxx-qt 0.10); not in default-members, build with -p hottop-ui

## CLI modes
    cargo run -p hottop-cli -- --sim                         # monitor the simulator
    cargo run -p hottop-cli -- /dev/ttyUSB0                  # monitor, heater never on
    cargo run -p hottop-cli -- --probe --raw /dev/ttyUSB0    # one control at a time
    cargo run -p hottop-cli -- --control --sim               # try control mode safely first
    cargo run -p hottop-cli -- --control /dev/ttyUSB0        # interactive, heater enabled
    cargo run -p hottop-cli -- --control --plain --sim       # simple scrolling output instead of split screen
In control mode `cool on` runs the cooling agitator and sets fan 10 (the fan also runs the cooling fan); lower it afterwards with `fan N`.
Control options: --max-heater N (default 50), --max-temp N (default 250),
--heater-timeout S (default 120). Type `help` inside control mode.

## Docs
- docs/PROTOCOL.md: verified packet layout, what is still unknown, how to capture and test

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

## Qt UI (Pop!_OS)
    sudo apt install qt6-base-dev qt6-declarative-dev libgl1-mesa-dev \
        qml6-module-qtquick qml6-module-qtquick-controls qml6-module-qtquick-layouts \
        qml6-module-qtquick-window qml6-module-qtquick-templates
    qmake6 -query QT_VERSION             # must be a Qt 6 release
    export QMAKE=$(which qmake6)         # cxx-qt looks for "qmake"; Ubuntu names it qmake6
    cargo run -p hottop-ui

First try it with the "Simulator" button (no hardware). Then Connect to /dev/ttyUSB0
with the drum empty. The window close button and Disconnect both send the safe state.
