#!/usr/bin/env bash
# For GitHub's machines: installs mise, which installs the other tools.
set -euo pipefail
mise=2026.12.18
mise_sha256=a893a2fe6f59886986587b6aaa982cd0d7f978eba68b30a5e0959ad564183438
curl -fsSL -o /tmp/mise "https://github.com/jdx/mise/releases/download/v$mise/mise-v$mise-linux-x64"
echo "$mise_sha256  /tmp/mise" | sha256sum --check
sudo install -m 755 /tmp/mise /usr/local/bin/mise
