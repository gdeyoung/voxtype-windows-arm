@echo off
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvarsall.bat" arm64
set RUST_MIN_STACK=33554432
cargo test --release --target aarch64-pc-windows-msvc --bin voxtype-osd-win %*
