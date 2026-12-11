#!/usr/bin/env sh
# File: scripts/check-licences.sh
# Purpose: Keep the published licence declarations on the current choice.
#
# ## The rule this enforces
#
# RFC 0025 made prose CC BY-SA 4.0 and source Apache-2.0. Its own proof said a
# search of six declarations finds only the current choice, but no gate read
# them: `check-docs.sh` resolves paths and says nothing about the text at that
# path. This script is that search, made mechanical.
#
# The six files are named, not discovered. The tree also contains vendor
# documents and RFCs that describe the earlier choice as history, and neither
# is a declaration this project publishes. A name list says what is checked.
#
# ## The historical exception
#
# `LICENSES/README.md` names the commit that changed the earlier choice. A
# line that names `de414291` is a record of what happened; a line that does not
# is a live declaration. The exception is tied to that commit rather than to a
# file, so a new declaration of the old licence cannot borrow it.
#
# Source files stay Apache-2.0 by file type. A per-file prose licence header
# would redraw that boundary without a decision, so the first twenty lines of
# a `.rs` file may not claim a Creative Commons licence.
#
# ## Output
#
# One `path:line: reason` per offence and a count. The exit status is what a
# gate reads.

set -eu

cd "$(dirname "$0")/.."

python3 - <<'PY'
import subprocess
import sys

DECLARATIONS = (
    'README.md',
    'AGENTS.md',
    'CONTRIBUTING.md',
    'MAINTAINERS',
    'NOTICE',
    'LICENSES/README.md',
)
CURRENT = 'CC BY-SA 4.0'
URL = 'https://creativecommons.org/licenses/by-sa/4.0/legalcode'
HISTORIC_COMMIT = 'de414291'
OLD_FORMS = ('CC BY 4.0', 'by/4.0/legalcode')
SOURCE_HEADER = ('CC BY', 'Creative Commons')

offences = 0


def report(path, line, reason):
    global offences
    print(f'{path}:{line}: {reason}', file=sys.stderr)
    offences += 1


for path in DECLARATIONS:
    with open(path, encoding='utf-8', errors='replace') as handle:
        lines = handle.read().splitlines()
    if not any(CURRENT in line for line in lines):
        report(path, 1, f'no declaration of {CURRENT}')
    for number, line in enumerate(lines, 1):
        for old in OLD_FORMS:
            if old in line and HISTORIC_COMMIT not in line:
                report(path, number, f'old licence form {old} outside history')
    if path == 'NOTICE' and not any(URL in line for line in lines):
        report(path, 1, 'the legal-code URL is missing')

raw = subprocess.check_output(
    ['git', 'ls-files', '-z', '--cached', '--others', '--exclude-standard']
)
sources = []
for item in raw.split(b'\0'):
    if not item:
        continue
    path = item.decode('utf-8', 'replace')
    if not path.endswith('.rs'):
        continue
    if path == 'vendor' or path.startswith('vendor/'):
        continue
    if path == 'target' or path.startswith('target/'):
        continue
    sources.append(path)

for path in sorted(sources):
    with open(path, encoding='utf-8', errors='replace') as handle:
        lines = handle.read().splitlines()[:20]
    for number, line in enumerate(lines, 1):
        for form in SOURCE_HEADER:
            if form in line:
                report(path, number, f'a source file claims {form}')

print(f'check-licences: {offences} offence(s) in {len(DECLARATIONS) + len(sources)} file(s)')
sys.exit(1 if offences else 0)
PY
