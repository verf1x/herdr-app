#!/bin/sh
# A private executable alias in the Windows engine home. File arguments
# go through wslpath individually. No part of a name is a shell program.
set -eu
if [ "$#" -gt 0 ] && [ "$1" = show ]; then
    shift
    left=$#
    while [ "$left" -gt 0 ]; do
        name=$1
        shift
        case "$name" in
            /*|./*|../*) name=$(wslpath -a -w "$name") || exit 1 ;;
        esac
        set -- "$@" "$name"
        left=$((left - 1))
    done
    set -- show "$@"
fi
exec "$0.exe" "$@"
