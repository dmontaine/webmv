# WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
# Licensed under CC BY-SA 4.0 (SPDX-License-Identifier: CC-BY-SA-4.0), like WebMV's documentation.
# Chapter 16: the helpers of chapter 14, and two functions that send a token from a file
. ../examples_bp/ch14_lib.sh

# a request with dan's token (file token-dan), and with rita's (file token-rita); each ends the answer with a new line
d() { curl -s --unix-socket wmv.sock -H "Authorization: Bearer $(cat token-dan)" -H 'Content-Type: application/json' "$@"; echo; }
r() { curl -s --unix-socket wmv.sock -H "Authorization: Bearer $(cat token-rita)" -H 'Content-Type: application/json' "$@"; echo; }
