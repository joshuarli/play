#!/bin/bash
set -euo pipefail

tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
    --mode='u+rwX,go+rX,go-w,a-s,a-t' -cJf "$2" -C "$1" README bin lib licenses
