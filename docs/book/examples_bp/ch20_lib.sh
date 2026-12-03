# WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
# Licensed under CC BY-SA 4.0 (SPDX-License-Identifier: CC-BY-SA-4.0), like WebMV's documentation.
# Chapter 20: small helpers for the examples (run from the folder ch20, which holds data/ and the files token and token-read)
WMV_SRC=${WMV_SRC:-$(cd "$(dirname "$(command -v wmv)")/../../.." && pwd)}

# start the server on the socket wmv.sock and wait until it answers
start() {
  wmv serve --data-dir data --socket wmv.sock 2>serve.out &
  SERVER=$!
  until curl -s --unix-socket wmv.sock http://localhost/health >/dev/null; do sleep 0.2; done
}

# stop the server
stop() { kill -TERM $SERVER; wait $SERVER; }

# one request with the token in the file "token", JSON bodies; it ends the answer with a new line
api() { curl -s --unix-socket wmv.sock -H "Authorization: Bearer $(cat token)" -H 'Content-Type: application/json' "$@"; echo; }

# keep the lines of an answer (made with -i) that are the same on every run: the status line, some headers and the body.
# The request id and the ETag differ every time, so each is written as ...
brief() { grep -E '^(HTTP|Content-Type|WWW|ETag|Link|\{)' | sed -E 's/req_[0-9a-f]{16}/req_.../g; s/[0-9a-f]{32}/.../g'; }
