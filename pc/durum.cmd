@echo off
chcp 65001 >nul
py -3 "%~dp0beyin_senkron.py" durum %*
pause
