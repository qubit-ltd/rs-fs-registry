# Registry Contract Migration

For application and provider authors adopting the current filesystem facade/SPI
contracts in the 0.8.3 source candidate with `qubit-fs` 0.4, `qubit-fs-local`
0.12 and `qubit-spi` 0.14. The compatible historical published combination is
registry 0.8.2, `qubit-fs` 0.3.3 and `qubit-fs-local` 0.11.2. These contracts are already implemented; this guide
clarifies their observable behavior without introducing a new public API or
changing selection/fallback semantics.

[中文](registry_contract_migration.zh_CN.md) · [User guide](user_guide.md)

## 1. Credential Source Conflicts

An embedded URI secret and `CredentialRef` cannot both occupy the credential slot.
The registry rejects this before creating a provider with
`FileSystemRegistryError::CredentialSourceConflict`. Its stable reason code is
`credential_source_conflict`, containing no URI/reference/secret payload; its source
is `None`. Match the variant or code rather than an old InvalidConfiguration message.
Under the standard URI policy, complete inspection permits username-only
userinfo to coexist with a reference only when no other sensitive component is
present. An explicit URI policy may classify usernames as sensitive; invalid or
incomplete inspection is treated conservatively as secret-bearing.

References identify a provider-recognized profile, environment-variable names or
external provider ID; never store tokens, passwords or private keys in them.

## 2. Safe Diagnostics and Typed Sources

Ordinary Display/Debug never recursively expand provider sources, never emit internal
messages as raw text, and retain bounded selector/provider/reason-code context.
Internal messages pass through sensitive-field redaction. Every formatting operation
uses immutable `Redactor::standard()`, not the replaceable application-default redactor.
Apply any stricter application policy at your own presentation boundary.
Use explicit `Error::source()` and downcasts for programmatic causal-chain handling.

## 3. Atomic Default Snapshots

Clones share the catalog and default selection. A default resolution captures the
selection and candidate handles together under one catalog snapshot, then creates
providers outside the lock. Later registration/default changes affect later snapshots.
Existing sync or async resolutions keep their candidates even if the originating
registry is cloned, changed or dropped. Request a new resolution to observe new state.
Async preflight validation and provider snapshotting happen when the method returns
its future. Preflight errors are yielded by that future without calling a provider.
Only a valid snapshot invokes `AsyncServiceProvider::create_configured` when polled,
then polls the future that method creates; a panic from either operation propagates
from that poll.

## 4. Failure Classification and Fallback

| Failure kind | Meaning | OnAbsence continues |
| --- | --- | --- |
| Unsupported | Request is not supported | Yes |
| Unavailable | Provider/environment unavailable | Yes |
| InvalidConfiguration | Provider-specific configuration rejected | No |
| InitializationFailed | Initialization failed after accepting the request | No |

`FallbackPolicy::Never` stops after the first failure; `OnAnyError` may continue
after every leaf failure.
Named selections have one candidate and never fall back. Aggregates preserve actual
attempt order; the last actual attempt is decisive. UnknownProviders, NoCandidates
and EmptyRegistry happen before invocation and do not create fictional attempts.
Use classification and policy when deciding whether to retry, not error strings.
A returned identity mismatch is InitializationFailed/ProviderContractViolation.

## 5. Canonical URI Scope

The canonical URI is the selected provider's safe location for this resolution,
distinct from the connection input. Providers establish URI/path semantics and
remove sensitive fields specific to their own URI format. `Uri::parse` applies
the standard sensitivity policy; applications can pass an explicit stricter
policy to `Uri::parse_with_policy`, with the standard policy remaining a floor.
`try_new` checks decoded path constraints/semantics/limits and requires the
returned facade to advertise the canonical scheme; an empty scheme list fails.
Providers own authority and path normalization and capability semantics.

The canonical URI is not a universal normalization or cross-provider global identity.
Two rooted providers can return the same URI for different files. It can correlate
this resolution safely, but cannot recover original connection text or independently
identify authenticated configurations or future cache entries.

## 6. Scheme-derived Selection Grammar

Without an explicit selection, resolve_config passes only the parsed connection scheme
to `ProviderSelection::named`. Parsing trims surrounding whitespace and lowercases
ASCII. Tokens must be nonempty, have ASCII alphanumeric endpoints, and contain only
ASCII letters/digits or `-`, `_`, `.`, `+` internally. Slash, colon, internal whitespace,
non-ASCII text and other punctuation fail before creation. Authority/userinfo/query
and raw URI text are not concatenated or reinterpreted as selector input.

## 7. Migration Checklist

1. Match CredentialSourceConflict or its stable reason code.
2. Handle registry changes with the current `RegistryMutation(RegistryMutationError)`
   error. If your code or documentation refers to `Registration`/`RegistrationError`,
   align those references with the current names; distinguish a sealed registry from
   a descriptor conflict using `reason_code()` (`registry_sealed` or
   `registration_conflict`), not display text.
3. Replace dependencies on complete display strings with typed errors and failure kinds.
4. Apply stricter redaction at application output boundaries, rather than replacing the
   application-default redactor and expecting registry diagnostics to follow it.
5. Obtain a new resolution after catalog/default changes when new state is required.
6. Use the documented selector grammar; do not route by userinfo, authority or query.
7. Keep the facade with its decoded path and canonical URI; preserve provider-owned semantics.
8. The current source candidate is registry 0.8.3 with `qubit-fs ^0.4`, local
   provider 0.12, `qubit-local-files` 0.6.0, and `qubit-spi` 0.14. The currently
   published working combination is registry 0.8.2, `qubit-fs` 0.3.3, and local
   provider 0.11.2. Install Python dependencies with
   `python3 -m pip install -r requirements.txt` (Python 3.12+), then run
   `python3 scripts/check_published_docs.py .` to check the current candidate's
   archive and Markdown. `python3 scripts/check_published_docs.py . --mode published`
   instead checks the latest published archive and its own Markdown. Candidate
   mode currently fails because crates.io has no `qubit-fs ^0.4` release; after
   one is available, verify `qubit-fs-local` 0.12 compatibility with the candidate
   graph rather than assuming it from the older published combination.

Historical first-release context: before registry 0.8 was published, local
provider 0.11 required `qubit-fs-registry ^0.8`, while the strict registry 0.8
check required local provider 0.11 to be published. That created a bootstrap
cycle at the time. This is a historical release condition; the current
candidate blocker is the missing `qubit-fs ^0.4` release, and its provider
compatibility still needs verification. This history does not change the
current release requirements.

To reproduce the historical published combination, constrain every package
exactly and preserve the local provider feature:

```bash
cargo add qubit-fs@=0.3.3 qubit-fs-registry@=0.8.2
cargo add qubit-fs-local@=0.11.2 --features registry
```

Candidate examples use the sibling source workspace. The ordinary source
workflow checks the checkout; the manual published-consumption workflow checks
the latest published archive and its shipped Markdown. Both runners read six
documents: the two READMEs, two user guides, and two async-resolution appendices.
Executable examples in non-`local` groups are checked automatically; `rust,no_run`
examples compile without execution. Examples tagged `local` are skipped by both
runners because they require the sibling local-provider workspace; review them
manually against that workspace.

[Design](file_system_registry_design.md) · [User guide](user_guide.md)
