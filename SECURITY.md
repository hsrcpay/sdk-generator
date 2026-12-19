# Security policy

## Reporting a vulnerability

Please do not open a public issue. Report it privately:

- on GitHub: **Security → Report a vulnerability** in this repository, or
- by email: info@phineup.com

Include what you found, how to reproduce it and the sdkgen version (`sdkgen --version`). We confirm that we got
your report and keep you updated until it is fixed. We credit reporters in the release notes unless you ask us not
to.

## Supported versions

The latest release receives security fixes. Before 1.0, only the newest `0.x` release is supported.

## Scope

Both sdkgen itself and the code it generates are in scope, including the generated SDKs' handling of API keys,
retries, idempotency keys and webhook signatures.
