# WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
# Licensed under CC BY-SA 4.0 (SPDX-License-Identifier: CC-BY-SA-4.0), like WebMV's documentation.
# Chapters 14 and 16: small helpers for the examples. Run from a chapter's folder that holds data/ (and the one-time password
# ShopPass-4711-xx for every person). The examples need `jq`.

# start the server on the socket wmv.sock and wait until it answers
start() {
  wmv serve --data-dir data --socket wmv.sock 2>serve.out &
  SERVER=$!
  until curl -s --unix-socket wmv.sock http://localhost/health >/dev/null; do sleep 0.2; done
}

# stop the server
stop() { kill -TERM $SERVER; wait $SERVER; }

# sign a person in; the cookie goes to the file JAR:  signin NAME JAR
signin() {
  curl -s --unix-socket wmv.sock -c "$2" -H 'Content-Type: application/json' \
    -d "{\"name\":\"$1\",\"password\":\"ShopPass-4711-xx\"}" http://localhost/api/v1/system/session >/dev/null
}

# a request as a signed-in person: it carries the session's CSRF token:  person JAR curl-arguments
person() {
  jar=$1; shift
  curl -s --unix-socket wmv.sock -b "$jar" -H "X-CSRF-Token: $(curl -s --unix-socket wmv.sock -b "$jar" http://localhost/api/v1/system/session | jq -r .csrf)" \
    -H 'Content-Type: application/json' "$@"
  echo
}

# a request with the token in the file "token":  api curl-arguments
api() { curl -s --unix-socket wmv.sock -H "Authorization: Bearer $(cat token)" -H 'Content-Type: application/json' "$@"; echo; }

# keep the lines of an answer (made with -i) that are the same on every run: the status line, some headers and the body.
# The request id and the ETag differ every time, so each is written as ...
brief() { grep -E '^(HTTP|Content-Type|WWW|ETag|Link|\{)' | sed -E 's/req_[0-9a-f]{16}/req_.../g; s/[0-9a-f]{32}/.../g'; }

# the code the authenticator app shows now (the secret is in the file "secret")
code() { python3 -I ../examples_bp/ch14_totp.py "$(cat secret)"; }

# an administration request, in admin mode:  adm METHOD PATH [BODY]
adm() { person a.jar -X "$1" ${3:+-d "$3"} "http://localhost/api/v1$2"; }

# what an administrator does to enter admin mode (chapter 16.7 shows each step): alice signs in and, the first time, sets up
# her authenticator and her admin password; then she gives a code and, a code later, the admin password. The cookie is a.jar.
admin_enter() {
  signin alice a.jar
  if [ ! -s secret ]; then
    person a.jar -X POST -d '{}' http://localhost/api/v1/system/session/totp | jq -r .secret > secret
    person a.jar -X POST -d "{\"code\":\"$(code)\"}" http://localhost/api/v1/system/session/totp >/dev/null
    person a.jar -X POST -d '{"password":"ShopPass-4711-xx","admin_password":"AdminPass-9922-yy"}' http://localhost/api/v1/system/session/admin-password >/dev/null
  else
    sleep 31   # a code works once: do not meet the step of the last one
    person a.jar -X POST -d "{\"code\":\"$(code)\"}" http://localhost/api/v1/system/session/totp >/dev/null
  fi
  sleep 31
  person a.jar -X POST -d "{\"admin_password\":\"AdminPass-9922-yy\",\"code\":\"$(code)\"}" http://localhost/api/v1/system/session/elevate >/dev/null
}

# an MCP request as an agent with the token in the file "agent-token":  mcp METHOD BODY [TOOL]
META='"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},"io.modelcontextprotocol/clientInfo":{"name":"book-client","version":"1"}}'
mcp() {
  curl -s --unix-socket wmv.sock -X POST -H "Authorization: Bearer $(cat agent-token)" -H 'Content-Type: application/json' \
    -H 'MCP-Protocol-Version: 2026-07-28' -H "Mcp-Method: $1" ${3:+-H "Mcp-Name: $3"} -d "$2" http://localhost/mcp | sed -E 's/req_[0-9a-f]{16}/req_.../g'   # the request id differs every time
  echo
}
