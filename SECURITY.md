# Security Policy

## Reporting a vulnerability

Please report security problems privately through GitHub Security Advisories: open the **Security** tab of the
repository and click **Report a vulnerability**. Do not open a public issue for a vulnerability.

A useful report includes the affected version, what you did, what happened, and if possible a minimal reproducer
or the database/connection setup involved.

Examples of areas in scope:

- password storage (the system keychain / Secret Service through the `keyring` crate);
- TLS/SSL connections to the database;
- SSH tunnels;
- SQL generation when editing data (the UPDATE / DELETE / INSERT statements built from cell edits).

## Supported versions

Only the latest release is supported. Please check that the problem still reproduces on the latest version
before reporting it; fixes go into the next release.
