@echo off
call "C:\Program Files\Microsoft Visual Studio\2022\Enterprise\VC\Auxiliary\Build\vcvarsall.bat" arm64
set CC=cl.exe
set CXX=cl.exe
cargo build --release --target aarch64-pc-windows-msvc
