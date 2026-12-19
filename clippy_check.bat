@echo off
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvarsall.bat" arm64
cd /d C:\Users\gregd\AI\voxtype
cargo clippy --target aarch64-pc-windows-msvc --lib 2>&1
