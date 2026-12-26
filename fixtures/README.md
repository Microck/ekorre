# Shared fixtures

Both Rust (`crates/ekorre-core/tests`) and TypeScript (`extension/`) test against these JSON fixtures so their parsers, templates, and wire codecs never drift apart. Author expected outputs directly from `docs/ARCHITECTURE.md` rather than copying output from either implementation.

| File | Coverage |
| --- | --- |
| `import-cases.json` | Proxy list inputs and expected parsed, ambiguous, or invalid rows (section 4.2) |
| `template-cases.json` | Valid, unresolvable, and invalid provider templates (section 4.3) |
| `line-cases.json` | Pasted usernames and the ones that ask for a country, or `null` for a login that stays as it is (section 4.3) |
| `ipc-messages.json` | Every IPC request, response, and event between clients and `ekorred` (section 5) |
| `native-messages.json` | Valid native messaging frames and malformed/forbidden frames the host must reject (section 7) |

In `import-cases.json`, a `parsed` row includes `credentials` (with password) or `null` when unauthenticated. The IPC `ImportRow` replaces that with `username` and `has_password`; an empty password maps to `has_password: false`.

In `template-cases.json`, `token` supplies the `{session}` value, and `error` holds the snake-case error reason. `expected` has the same `credentials` as a `parsed` row, and `null` means that the proxy gets no login.
