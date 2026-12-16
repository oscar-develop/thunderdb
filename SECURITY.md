# Security policy

## Supported versions

Only the latest release gets security fixes. ThunderDB tells you when a new one is out.

## Reporting a vulnerability

Please **don't open a public issue**. Report it privately through GitHub:
[Security › Report a vulnerability](https://github.com/oscar-develop/thunderdb/security/advisories/new).

Say what is affected, how to reproduce it and what an attacker could do. You will get an answer within a week. Once a fix
is released, the advisory is published with credit to you, unless you prefer otherwise.

Things that are in scope, for example: a way to read the passwords ThunderDB stores, a TLS connection that skips
certificate checks it should make, a read-only connection that can still write, or a malicious server or file that can
run code on your computer through ThunderDB.

## Fake downloads

ThunderDB is only distributed from this repository's [Releases](https://github.com/oscar-develop/thunderdb/releases) and
[thundercode.es/thunderdb](https://thundercode.es/thunderdb). If you find it offered anywhere else, or someone asks you to
run a command to install or fix it, please report it the same way.
