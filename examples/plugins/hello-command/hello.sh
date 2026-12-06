#!/bin/sh
if [ "${1:-}" = "--help" ]; then
  printf '%s\n' "hello-command: print a greeting"
  exit 0
fi
printf '%s\n' "hello from hello-command"
exit 0
