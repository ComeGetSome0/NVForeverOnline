@echo off
chcp 65001 >nul
title NVForever crew
cd /d "%~dp0"
python crew.py crew.toml
pause
