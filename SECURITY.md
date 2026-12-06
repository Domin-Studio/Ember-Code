# Security Policy

## Reporting a vulnerability
Please **don't** open a public issue. Use GitHub's private vulnerability reporting: **Security → Report a vulnerability** on this repository.

We aim to acknowledge reports within 7 days.

## Scope
Especially relevant areas:
- Plugin sandbox escapes or permission bypasses
- Package signature or integrity check bypasses
- Secret leakage (API keys, tokens) from the keychain or logs
- Workspace-trust bypasses (code running from an untrusted folder)

## Supported versions
Pre-alpha: only the latest `main` is supported.
