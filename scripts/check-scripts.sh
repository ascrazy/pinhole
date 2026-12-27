#!/usr/bin/env bash
# Looks for mistakes in all shell scripts and in the workflows for GitHub.
set -euo pipefail
cd "$(dirname "$0")/.."
git grep -lzE '^#!.*\b(ba)?sh$' -- ':!*.md' | xargs -0 shellcheck
actionlint
