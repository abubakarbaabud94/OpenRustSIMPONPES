@echo off
rem Memasang program supaya menyala sendiri bersama PC. Meminta izin administrator.
setlocal DisableDelayedExpansion
title Pasang layanan OpenRustSIMPONPES
if not exist "%~dp0openrustsimponpes.exe" goto missing
sc.exe query openrustsimponpes >nul 2>&1
if not errorlevel 1 goto installed
if "%~1"=="admin" goto install
fltmc.exe >nul 2>&1
if not errorlevel 1 goto install

echo Windows akan meminta izin administrator. Pilih Yes atau Ya.
rem Lewat variabel, supaya tanda baca di nama folder tidak mengganggu.
set "SELF=%~f0"
powershell.exe -NoProfile -Command "$q = [string][char]34; Start-Process -FilePath $env:ComSpec -Verb RunAs -ErrorAction Stop -ArgumentList ('/c ' + $q + $q + $env:SELF + $q + ' admin' + $q)" 2>nul
if errorlevel 1 goto refused
exit /b 0

:install
"%~dp0openrustsimponpes.exe" install-service
if errorlevel 1 goto failed
echo.
echo Selesai. Catat alamat "Dari HP/LAN" di atas untuk membuka program dari HP.
pause
exit /b 0

:installed
echo Layanan sudah terpasang, jadi tidak ada yang perlu dilakukan.
echo Buka http://127.0.0.1:8080/ di browser PC ini.
echo.
pause
exit /b 0

:missing
echo openrustsimponpes.exe tidak ada di folder yang sama dengan file ini.
echo Ekstrak dulu seluruh isi file zip, lalu coba lagi dari folder hasilnya.
echo.
pause
exit /b 1

:refused
echo.
echo Izin administrator tidak diberikan, jadi layanan belum dipasang.
pause
exit /b 1

:failed
echo.
echo Layanan belum terpasang dengan baik. Baca sebabnya di atas.
echo Kalau program sedang terbuka di jendela hitam lain, tutup dulu, lalu coba lagi.
pause
exit /b 1
