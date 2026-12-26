#!/usr/bin/env bash
# Installs or updates the receiver of crash reports as a systemd service that
# listens on 127.0.0.1:8787 only. Run as root on the server; the HTTPS proxy
# is separate (nginx.conf, docs/crash-server.md).
#
# Usage: install.sh PATH_TO/doctor-crash-server
set -euo pipefail

binary=$(realpath -- "${1:?usage: install.sh PATH_TO/doctor-crash-server}")
cd "$(dirname "$0")"
[[ $EUID == 0 ]] || { echo "install.sh: run it as root" >&2; exit 1; }
"$binary" --version

id doctor-crash >/dev/null 2>&1 ||
    useradd --system --user-group --no-create-home --shell /usr/sbin/nologin doctor-crash
install -m 755 "$binary" /usr/local/bin/doctor-crash-server
install -m 644 doctor-crash-server.service /etc/systemd/system/
systemctl daemon-reload
systemctl enable doctor-crash-server.service
systemctl restart doctor-crash-server.service
sleep 1
systemctl is-active doctor-crash-server.service
