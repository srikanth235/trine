#!/bin/bash
# Says the licences of a Go program and of all that is built into it. They have to come with it.
# Usage: packaging/licenses.sh PROGRAM
set -euo pipefail
printf '== Go, which this is built with\n\n'
cat "$(go env GOROOT)/LICENSE"
go version -m "$1" | awk '$1 == "mod" || $1 == "dep" { print $2 "@" $3 }' |
    while read -r module; do
        dir=$(go mod download -json "$module" | sed -n 's/.*"Dir": "\(.*\)",/\1/p')
        printf '\n== %s\n\n' "$module"
        find "$dir" -maxdepth 1 -type f \( -iname 'licen[cs]e*' -o -iname 'copying*' -o -iname 'notice*' \) \
            -exec cat {} +
    done
