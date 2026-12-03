# WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
# Licensed under CC BY-SA 4.0 (SPDX-License-Identifier: CC-BY-SA-4.0), like WebMV's documentation.
# Chapter 15: small helpers for the examples (run from the folder ch15, which holds data/ and the file token)

# start the server on the socket wmv.sock and wait until it answers
start() {
  wmv serve --data-dir data --socket wmv.sock 2>serve.out &
  SERVER=$!
  until curl -s --unix-socket wmv.sock http://localhost/health >/dev/null; do sleep 0.2; done
}

# stop the server
stop() { kill -TERM $SERVER; wait $SERVER; }

# one request with the token in the file "token", JSON bodies
a() { curl -s --unix-socket wmv.sock -H "Authorization: Bearer $(cat token)" -H 'Content-Type: application/json' "$@"; echo; }
