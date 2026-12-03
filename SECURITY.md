<!-- Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0. -->

# Security policy

WebMV - Web Multi-value Database - is built so that a mistake in it is more likely to refuse a request than to give something
away.  If you find a way around that, please tell the owner privately, before anyone else.

## How to report a vulnerability

Report it **privately**, through GitHub's private vulnerability reporting on the repository `dmontaine/webmv`: open the
repository's **Security** tab and choose **Report a vulnerability**.  Only the owner can read what you send.

Please do **not** open a public issue or a pull request for a vulnerability, and do not post it anywhere else, until it is fixed.
There is no email address for reports.

A good report says:
- what you did, step by step, and what you expected;
- what happened instead, and what a person or program could gain from it (read data they should not, change data, make the
  server stop, get past a sign-in or a right);
- the version (`wmv --version`, or the commit) and the profile or settings in use.

Test only on a database and a server of your own.  Use made-up data.  The project's own tests keep their credentials on localhost
and in scratch folders; please do the same.

What to expect: the owner reads each report, says whether it is a vulnerability, and tells you when a fix is committed.  WebMV is a
hobby-scale open source project with one owner, so there is no promised response time, and no money is paid for reports.  Credit
in the fix's notes is given if you want it.

## What "delivered closed" means

WebMV's rule is **security delivered closed - the administrator loosens it**.  A new install:
- listens only on `127.0.0.1` and a Unix socket; certificates and the public face are the web server's job (Caddy);
- keeps every database encrypted, with keys the administrator controls and can rotate;
- gives a person or program no more than the rights they were given - a token reads only unless it is made to write, an AI agent
  can only *ask* to change things and a person decides, and every change goes through a candidate, a check and an approval;
- has every outside door - the AI helper, mail, OAuth, CORS, autonomous work, browser code - **off** until an administrator
  turns it on, and each such step is audited;
- sends the browser a strict content-security policy: no inline script, no `eval`.

Turning something on is a **loosening**, and WebMV says so in one plain sentence and names the tighter choice.  For learning and
hobbies there is a plain, warned way to loosen (the profiles, planned); for regulated data there is a stricter end.  A report that
shows something open in a fresh install, or a loosening that happens without an administrator's act, is a vulnerability.  A report
that an administrator can open something on purpose is not.

The details are in [`docs/security.md`](docs/security.md).

## Supported versions

WebMV has had no numbered release yet.  Until a first release, **only the `main` branch** is supported: fixes go there, and nothing
older is patched.  When a release is made, this page will say which versions are supported.
