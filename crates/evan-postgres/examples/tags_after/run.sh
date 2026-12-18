#!/bin/bash
# PROTOTYPE for aonyx-ai/evan#101, never merged: runs the cases of each state
# and writes one summary for each state into `sum/`. Four states with a fresh
# copy for each case run at a time. A state after a vacuum runs in one copy.
# The forms `step-sql` and `merge-kind` run only in st2, st3, md2, and md3,
# because they read the same pages as `step` and `merge` in most cases.
#
#   ./run.sh main && ./run.sh free && ./run.sh window && ./run.sh seek
#
# `free` adds the cases of `merge-free` to the output of each state, and
# `window` adds the cases of `window`, and `seek` adds the cases of
# `window-seek`. They come last, so that the numbers of
# the other cases stay.
set -uo pipefail
mkdir -p sum
few() { grep -L -e '| step-sql$' -e '| merge-kind$' cases/"$1"*.sql | tr '\n' ' '; }
one() { st=$1; prefix=$2; shift 2; env "$@" ./drive.sh "$st" "$prefix" > "sum/$st.txt" 2>&1 & }
if [ "${1:-main}" = main ]; then
  one st1 c CASES="$(few c)"; one st2 c; one st4 c CASES="$(few c)"; one st5 c CASES="$(few c)"; one st3 c ONE_COPY=1; wait
  one mg1 c CASES="$(few c)"; one mg2 c CASES="$(few c)"; one md2 m; one md4 m CASES="$(few m)"; one mg3 c CASES="$(few c)" ONE_COPY=1; one md3 m ONE_COPY=1; wait
else
  case "$1" in free) a=x b=y;; window) a=w b=v;; *) a=s b=u;; esac
  one st1 $a APPEND=1; one st2 $a APPEND=1; one st4 $a APPEND=1; one st5 $a APPEND=1; one st3 $a APPEND=1 ONE_COPY=1; wait
  one mg1 $a APPEND=1; one mg2 $a APPEND=1; one md2 $b APPEND=1; one md4 $b APPEND=1; one mg3 $a APPEND=1 ONE_COPY=1; one md3 $b APPEND=1 ONE_COPY=1; wait
fi
