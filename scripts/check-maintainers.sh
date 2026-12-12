#!/usr/bin/env sh
# File: scripts/check-maintainers.sh
# Purpose: Check that MAINTAINERS entries name a person and a real path.
#
# ## The rule this enforces
#
# RFC 0028 settles the fourth gate proposed by Issue 5 after RFC 0024 fixed
# what a MAINTAINERS entry means. An entry with no maintainer in AUTHORS or
# no path in the tree reads as coverage and answers nothing. This script
# checks those two facts and leaves review routing to people.
#
# ## Output
#
# One `MAINTAINERS:entry: reason` per offence and a count. The exit status is
# what a gate reads.

set -eu

cd "$(dirname "$0")/.."

python3 - <<'PY'
import re
import subprocess
import sys
from pathlib import Path

MAINTAINERS = Path('MAINTAINERS')
AUTHORS = Path('AUTHORS')
TAG = re.compile(r'^([A-Z]):\s*(.*)$')


def read_lines(path):
    try:
        return path.read_text(encoding='utf-8').splitlines()
    except OSError as error:
        print(f'{path}:1: cannot read: {error}', file=sys.stderr)
        sys.exit(1)


authors = {
    line.strip()
    for line in read_lines(AUTHORS)
    if line.strip() and not line.lstrip().startswith('#')
}

try:
    result = subprocess.run(
        ['git', 'ls-files', '-z'],
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
except OSError as error:
    print(f'check-maintainers: cannot run git: {error}', file=sys.stderr)
    sys.exit(1)

tracked = [
    item.decode('utf-8') for item in result.stdout.split(b'\0') if item
]

lines = read_lines(MAINTAINERS)
entries = []
current = []
start = 1
for number, line in enumerate(lines, 1):
    if not line.strip():
        if any(not item.lstrip().startswith('#') for item in current):
            entries.append((start, current))
        current = []
        start = number + 1
    else:
        current.append(line)
if any(not item.lstrip().startswith('#') for item in current):
    entries.append((start, current))


def matches(field, path):
    if field == '*':
        return True
    value = field.rstrip('/')
    return path == value or path.startswith(value + '/')


offences = 0
for start, body in entries:
    name = body[0].strip() or 'entry'
    people = []
    fields = []
    for line in body:
        tag = TAG.match(line)
        if not tag:
            continue
        if tag.group(1) == 'M':
            people.append(tag.group(2).strip())
        elif tag.group(1) == 'F':
            fields.append(tag.group(2).strip())

    if not people:
        print(
            f'{MAINTAINERS}:{start}: {name} names no maintainer',
            file=sys.stderr,
        )
        offences += 1
    for person in people:
        if person not in authors:
            print(
                f'{MAINTAINERS}:{start}: {name} names {person!r} absent from AUTHORS',
                file=sys.stderr,
            )
            offences += 1

    if not fields:
        print(
            f'{MAINTAINERS}:{start}: {name} names no path',
            file=sys.stderr,
        )
        offences += 1
    for field in fields:
        if not any(matches(field, path) for path in tracked):
            print(
                f'{MAINTAINERS}:{start}: {name} path {field!r} names no '
                'tracked path',
                file=sys.stderr,
            )
            offences += 1

print(f'check-maintainers: {offences} offence(s) in {len(entries)} entry(s)')
sys.exit(1 if offences else 0)
PY
