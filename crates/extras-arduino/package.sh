#!/bin/sh
# Builds the Arduino library into the folder given (default: out/ExtrasCascade). Zip that folder and add it in the
# Arduino IDE with "Sketch > Include Library > Add .ZIP Library".
set -eu
cd "$(dirname "$0")"
out=${1:-out/ExtrasCascade}
target_dir=$(cargo metadata --no-deps --format-version 1 | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')
mkdir -p "$out/src" "$out/examples"
cp include/ExtrasCascade.h "$out/src/"
cp -r examples/Hash "$out/examples/"
cat > "$out/library.properties" <<EOP
name=ExtrasCascade
version=1.0.0
author=washedbucket
maintainer=washedbucket
sentence=SHA-2, BLAKE2b, Keccak, X25519 and Ed25519 written in Rust.
paragraph=Precompiled for Cortex-M0+, Cortex-M4F and ESP32-C3.
category=Data Processing
url=https://github.com/washedbucket/extras
architectures=samd,rp2040,renesas_uno,esp32
precompiled=true
ldflags=-lextras_arduino
EOP
# Rust target, then the folder the Arduino builder looks in for that processor.
for pair in thumbv6m-none-eabi:cortex-m0plus thumbv7em-none-eabihf:cortex-m4/fpv4-sp-d16-hard riscv32imc-unknown-none-elf:esp32c3; do
    target=${pair%%:*} folder=${pair#*:}
    rustup target add "$target" >/dev/null 2>&1 || true
    cargo build --release -p extras-arduino --target "$target"
    mkdir -p "$out/src/$folder"
    cp "$target_dir/$target/release/libextras_arduino.a" "$out/src/$folder/"
done
echo "$out"
