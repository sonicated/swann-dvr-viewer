#!/usr/bin/env bash
set -euo pipefail
git config core.hooksPath scripts
echo "hooks enabled (core.hooksPath=scripts)"
