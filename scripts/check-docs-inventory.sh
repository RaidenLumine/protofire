#!/usr/bin/env sh
# File: scripts/check-docs-inventory.sh
# Purpose: Keep the shelf counts in docs/tree.md equal to the manifests.
#
# ## The rule this enforces
#
# `docs/tree.md` is the human map of the tree. Issue 4 found it saying five
# drivers and twelve libs when both shelves held thirteen, and fixing the
# sentence did not make the next drift impossible. This gate reads the table
# gate can read, and this script compares each row with the `Cargo.toml`
# files under that shelf.
#
# A shelf is a directory that groups crates but is not itself a crate. Only
# the shelves whose counts the document states have rows; a single-crate
# directory has no count to keep.
#
# ## Output
#
# One `docs/tree.md:line: reason` per mismatch and a count. The exit status is
# what a gate reads.

set -eu

cd "$(dirname "$0")/.."

python3 - <<'PY'
import re
import sys
from pathlib import Path

DOCUMENT = Path('docs/tree.md')
ROW = re.compile(r'^\|\s*`([^`]+/)`\s*\|\s*([0-9]+)\s*\|\s*$')

try:
    lines = DOCUMENT.read_text(encoding='utf-8').splitlines()
except OSError as error:
    print(f'{DOCUMENT}:1: cannot read: {error}', file=sys.stderr)
    sys.exit(1)

rows = []
for number, line in enumerate(lines, 1):
    match = ROW.match(line)
    if match:
        rows.append((number, match.group(1), int(match.group(2))))

offences = 0

if not rows:
    print(f'{DOCUMENT}:1: no shelf rows to check', file=sys.stderr)
    offences += 1

for number, shelf, stated in rows:
    root = Path(shelf)
    if not root.is_dir():
        print(f'{DOCUMENT}:{number}: {shelf} is not a directory', file=sys.stderr)
        offences += 1
        continue
    actual = 0
    for manifest in root.rglob('Cargo.toml'):
        if 'target' in manifest.parts:
            continue
        actual += 1
    if actual != stated:
        print(
            f'{DOCUMENT}:{number}: {shelf} states {stated} crate(s), has {actual}',
            file=sys.stderr,
        )
        offences += 1

print(f'check-docs-inventory: {offences} offence(s) in {len(rows)} shelf row(s)')
sys.exit(1 if offences else 0)
PY
