# Security policy

routinoq is network-facing software (a router firewall, DHCP/DNS, Wi-Fi, VPN and an admin page), so security reports
are very welcome.

## Reporting a vulnerability

Please **do not open a public issue**. Report privately through GitHub: the repository's **Security** tab →
**Report a vulnerability** (private vulnerability reporting). Include what you found, how to reproduce it, and the
impact you expect. You will get an answer from the maintainers; we fix confirmed issues as fast as we can and credit
reporters who want to be named.

## Scope

In scope: the Rust daemons in `crates/`, the admin page, the deploy tool and the systemd units in this repository.
Out of scope: Arduino's own software on the board (report those to Arduino), and setups that do not follow the
documented deployment (for example exposing the admin page to the WAN).

## Supported versions

Only the latest `main` is supported.

## Design notes

The admin page runs unprivileged and only queues changes; root applies them with checks and rollback. Daemons run
sandboxed with minimal capabilities, and secrets are root-only files passed as systemd credentials. See
`docs/OSSC-ROUTER.md` §7 (security model).
