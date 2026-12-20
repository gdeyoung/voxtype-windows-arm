@echo off
rem End-to-end check: run the daemon's output path against a real window.
rem Creates an EDIT control, focuses it, runs the configured output chain
rem with a known string, then reads the text back.
cd /d C:\Users\gregd\AI\voxtype
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvarsall.bat" arm64
cargo build --release --target aarch64-pc-windows-msvc --bin test-output %*
