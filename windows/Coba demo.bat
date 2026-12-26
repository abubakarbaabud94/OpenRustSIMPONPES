@echo off
rem Membuka mode demo dengan data contoh. Data pondok yang asli tidak disentuh.
setlocal DisableDelayedExpansion
title OpenRustSIMPONPES - mode demo
if not exist "%~dp0openrustsimponpes.exe" goto missing
echo Menyiapkan data contoh. Browser terbuka sendiri sebentar lagi.
echo Biarkan jendela ini terbuka selama mencoba. Untuk berhenti, tutup jendela ini.
echo.
"%~dp0openrustsimponpes.exe" --demo
if errorlevel 1 goto failed
exit /b 0

:missing
echo openrustsimponpes.exe tidak ada di folder yang sama dengan file ini.
echo Ekstrak dulu seluruh isi file zip, lalu coba lagi dari folder hasilnya.
echo.
pause
exit /b 1

:failed
echo.
echo Program berhenti karena masalah di atas.
pause
exit /b 1
