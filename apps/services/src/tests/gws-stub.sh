#!/bin/sh
# Stands in for the gws program in the tests (gws.rs beside this file). A test
# reaches it through a link in a directory of its own, which also has what it
# is to do: `exports` for `gws auth`, and `does` for any other command. It
# notes each of those in `ran`, and its environment in `environment`.
#
# It is a file of the repository, and not one a test writes, because a program
# that was just written can be busy on Linux.
here=${0%/*}
if [ "$1" = auth ]; then
  . "$here/exports"
else
  {
    printf '<%s>' "$@"
    echo
  } >>"$here/ran"
  env >"$here/environment"
  . "$here/does"
fi
