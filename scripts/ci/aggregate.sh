#!/bin/sh
# The one result of a workflow's jobs, for a required check that always reports.
#
#   [SKIPPED_OK=true] aggregate.sh JOB=RESULT...
#
# RESULT is the `needs.JOB.result` of each job the check waits for. A job passes when it succeeded,
# or when it was skipped and the caller says the path filter skipped it (SKIPPED_OK=true, which the
# workflow sets from the filter's own output). Anything else fails: failure, cancelled, a skip the
# filter did not ask for, an empty result, and a list with no jobs at all. A job that an upstream
# failure skipped sits behind that failure, which is listed too and fails the check.
set -eu

[ "$#" -gt 0 ] || { echo "usage: [SKIPPED_OK=true] aggregate.sh JOB=RESULT..." >&2; exit 2; }

status=0
for entry in "$@"; do
  case $entry in
    ?*=*) ;;
    *)
      echo "aggregate.sh: $entry is not JOB=RESULT" >&2
      exit 2
      ;;
  esac
  job=${entry%%=*}
  result=${entry#*=}
  case $result in
    success) echo "ok: $job $result" ;;
    skipped)
      if [ "${SKIPPED_OK:-}" = true ]; then
        echo "ok: $job $result by the filter"
      else
        echo "not ok: $job skipped, but the filter did not skip it" >&2
        status=1
      fi
      ;;
    *)
      echo "not ok: $job ${result:-has no result}" >&2
      status=1
      ;;
  esac
done
exit "$status"
