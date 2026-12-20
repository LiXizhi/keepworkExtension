#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
exec ./relayctl usb --stop
