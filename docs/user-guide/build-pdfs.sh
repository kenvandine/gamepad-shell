#!/bin/bash
set -euo pipefail

# Builds both PDFs in docs/user-guide/ by calling render-docs twice:
#   - user-guide.pdf: all numbered chapters (01-08), in order
#   - installation-guide.pdf: the standalone installing-from-usb.md chapter
#
# Run with no arguments from anywhere; output lands in this script's
# directory unless overridden. See ./render-docs --help for the options
# each call forwards to.
#
# render-docs sets up its own Python venv (./.venv) on its first
# invocation below if one doesn't already exist, so no separate setup
# step is needed here.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

./render-docs --out user-guide.pdf

./render-docs --out installation-guide.pdf \
    --title "Ubuntu Gamepad — Installation Guide" \
    installing-from-usb.md
