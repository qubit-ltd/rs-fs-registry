// =============================================================================
//    Copyright (c) 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Error model for filesystem provider registry operations.

use std::error::Error;
use std::fmt;

use qubit_fs::FsError;
use qubit_fs::error::FsErrorKind;
use qubit_fs::error::FsOperation;
use qubit_redact::DebugDisplay;
use qubit_redact::RedactionTextOutput;
use qubit_redact::Redactor;
use qubit_redact::Sensitivity;
use qubit_spi::ProviderSelection;
use qubit_spi::error::ProviderCreationError;
#[cfg(feature = "inventory")]
use qubit_spi::error::ProviderInventoryBuildError;
use qubit_spi::error::ProviderResolutionError;
use qubit_spi::error::ProviderSelectionBuildError;
use qubit_spi::error::RegistryMutationError;

/// Result returned by filesystem registry operations.
///
/// Failures retain the typed registration, inventory, selection, creation, or
/// configuration boundary through [`FileSystemRegistryError`]. Successful
/// resolution returns [`crate::FileSystemResolution`] (or
/// `AsyncFileSystemResolution` with the `async` feature).
///
/// # Type Parameters
///
/// - `T`: Successful registry operation output.
pub type FileSystemRegistryResult<T> = Result<T, FileSystemRegistryError>;

/// Error returned by filesystem-provider registration, selection, and creation.
///
/// # Examples
///
/// ```
/// use qubit_fs_registry::FileSystemRegistryError;
/// let error = FileSystemRegistryError::CredentialSourceConflict;
/// assert_eq!(error.reason_code(), "credential_source_conflict");
/// let filesystem_error: qubit_fs::FsError = error.into();
/// assert_eq!(filesystem_error.kind(), qubit_fs::error::FsErrorKind::InvalidOptions);
/// assert!(std::error::Error::source(&filesystem_error).is_some());
/// ```
#[must_use]
#[non_exhaustive]
pub enum FileSystemRegistryError {
    /// Configuration violates a registry-level safety invariant.
    InvalidConfiguration {
        /// Safe description that never contains connection or credential data.
        message: &'static str,
    },
    /// Configuration contains more than one credential source.
    ///
    /// The registry detects embedded URI secrets using the policy snapshot
    /// captured when the URI was parsed and the standard sensitivity floor.
    /// Under the standard URI policy, complete inspection permits username-only
    /// userinfo only when no other sensitive component is present. An explicit
    /// policy may classify usernames as sensitive. If inspection is invalid or
    /// cannot complete, the registry conservatively treats the URI as
    /// secret-bearing.
    /// This error is returned before a provider factory is called.
    ///
    /// [`Self::reason_code`] always returns `credential_source_conflict` for
    /// this variant.
    CredentialSourceConflict,
    /// A registry mutation was rejected because the registry is sealed or a
    /// provider descriptor conflicts with an existing provider.
    RegistryMutation(
        /// Typed SPI error describing the rejected registration or mutation.
        RegistryMutationError,
    ),
    /// Inventory providers could not be assembled into a filesystem registry.
    ///
    /// This retains the typed inventory submission source for both
    /// `inventory_registration_conflict` and `inventory_source_ambiguity`.
    /// A registration conflict also retains its typed mutation cause; source
    /// ambiguity has no mutation cause and is reported before any factory runs.
    #[cfg(feature = "inventory")]
    InventoryBuild(
        /// Typed SPI error retaining the submission source and registration
        /// conflict.
        ProviderInventoryBuildError,
    ),
    /// A provider selection could not be constructed from configuration.
    Selection(
        /// Typed SPI selection-construction failure.
        ProviderSelectionBuildError,
    ),
    /// A caller-supplied selection conflicts with the configuration selection.
    SelectionConflict {
        /// Selection requested by the caller or registry default.
        requested: ProviderSelection,
        /// Different selection embedded in the configuration.
        configured: ProviderSelection,
    },
    /// A selection did not resolve to registered providers.
    Resolution(
        /// Typed SPI provider-resolution failure.
        ProviderResolutionError,
    ),
    /// Provider creation terminated without producing a filesystem.
    Creation(
        /// Typed aggregate preserving provider creation attempts and failures.
        ProviderCreationError<FsError>,
    ),
}

impl FileSystemRegistryError {
    /// Returns the stable reason code for this registry error.
    ///
    /// The code is safe to record in structured diagnostics and does not
    /// include configuration, credential, or provider payloads.
    ///
    /// # Returns
    ///
    /// A static identifier such as `credential_source_conflict`,
    /// `inventory_registration_conflict`, `inventory_source_ambiguity`, or
    /// `provider_creation_failed`.
    #[must_use]
    pub const fn reason_code(&self) -> &'static str {
        match self {
            Self::InvalidConfiguration { .. } => "invalid_configuration",
            Self::CredentialSourceConflict => "credential_source_conflict",
            Self::RegistryMutation(error) => {
                if error.is_sealed() {
                    "registry_sealed"
                } else {
                    "registration_conflict"
                }
            }
            #[cfg(feature = "inventory")]
            Self::InventoryBuild(error) => match error.registration_error() {
                Some(_) => "inventory_registration_conflict",
                None => "inventory_source_ambiguity",
            },
            Self::Selection(_) => "invalid_selection",
            Self::SelectionConflict { .. } => "selection_conflict",
            Self::Resolution(error) => match error {
                ProviderResolutionError::UnknownProviders { .. } => "unknown_providers",
                ProviderResolutionError::NoCandidates { .. } => "no_candidates",
                ProviderResolutionError::EmptyRegistry => "empty_registry",
                _ => "resolution_failed",
            },
            Self::Creation(_) => "provider_creation_failed",
        }
    }

    /// Builds one bounded diagnostic event with an explicit redactor snapshot.
    ///
    /// # Parameters
    ///
    /// - `redactor`: Redaction policy applied to every formatted field.
    ///
    /// # Returns
    ///
    /// One text output whose byte length respects the redactor limits.
    fn redacted_output(&self, redactor: &Redactor) -> RedactionTextOutput {
        let composer = redactor
            .text_composer()
            .literal("filesystem registry error: code=")
            .field("reason_code", self.reason_code());
        let composer = match self {
            Self::InvalidConfiguration { message } => {
                composer
                    .literal(", detail=")
                    .field_at_least(Sensitivity::Secret, "detail", message)
            }
            Self::CredentialSourceConflict => composer,
            Self::RegistryMutation(error) => composer
                .literal(", selector=")
                .field("selector", error.selector().unwrap_or("<sealed>"))
                .literal(", existing_provider=")
                .field("provider_id", error.existing_provider().unwrap_or("<sealed>"))
                .literal(", provider=")
                .field("provider_id", error.provider().unwrap_or("<sealed>")),
            #[cfg(feature = "inventory")]
            Self::InventoryBuild(error) => composer
                .literal(", source=")
                .field("provider_source", &DebugDisplay::new(&error.source_location()))
                .literal(", selector=")
                .field(
                    "selector",
                    error
                        .registration_error()
                        .and_then(|cause| cause.selector())
                        .unwrap_or("<unknown>"),
                ),
            Self::Selection(_error) => composer,
            Self::SelectionConflict { requested, configured } => composer
                .literal(", requested=")
                .field("selection", &DebugDisplay::new(requested))
                .literal(", configured=")
                .field("selection", &DebugDisplay::new(configured)),
            Self::Resolution(error) => {
                let mut composer = composer;
                if let Some(selectors) = error.selectors() {
                    composer = composer
                        .literal(", selector_count=")
                        .field("selector_count", &selectors.len());
                    for selector in selectors.iter().take(8) {
                        composer = composer.literal(", selector=").field("selector", selector.as_str());
                    }
                }
                composer
            }
            Self::Creation(error) => {
                let decisive = error.decisive_attempt();
                composer
                    .literal(", attempt_count=")
                    .field("attempt_count", &error.attempts().len())
                    .literal(", termination=")
                    .field("termination", &DebugDisplay::new(&error.termination()))
                    .literal(", provider=")
                    .field("provider_id", decisive.provider_id().as_str())
                    .literal(", failure_kind=")
                    .field("failure_kind", &DebugDisplay::new(&decisive.failure().kind()))
                    .literal(", fs_error_kind=")
                    .field("fs_error_kind", &DebugDisplay::new(&decisive.failure().error().kind()))
            }
        };
        composer.finish()
    }
}

impl fmt::Display for FileSystemRegistryError {
    /// Formats the registry failure with its preserved SPI context.
    ///
    /// # Parameters
    ///
    /// - `formatter`: Destination formatter.
    ///
    /// # Returns
    ///
    /// The formatter result.
    #[inline]
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let redactor = Redactor::standard();
        let output = self.redacted_output(&redactor);
        formatter.write_str(output.text().as_str())
    }
}

impl fmt::Debug for FileSystemRegistryError {
    /// Formats the policy-redacted diagnostic with a type label.
    ///
    /// # Parameters
    ///
    /// - `formatter`: Destination formatter.
    ///
    /// # Returns
    ///
    /// The formatter result.
    #[inline]
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "FileSystemRegistryError({self})")
    }
}

impl Error for FileSystemRegistryError {
    /// Returns the underlying SPI error when one exists.
    ///
    /// # Returns
    ///
    /// `Some` with the underlying registration, inventory, selection,
    /// resolution, or creation error; `None` for configuration and
    /// selection-conflict errors. With `inventory`, the inventory source is
    /// available as a typed SPI error.
    #[cfg_attr(
        feature = "inventory",
        doc = " [`qubit_spi::error::ProviderInventoryBuildError`]."
    )]
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidConfiguration { .. } => None,
            Self::CredentialSourceConflict => None,
            Self::RegistryMutation(error) => Some(error),
            #[cfg(feature = "inventory")]
            Self::InventoryBuild(error) => Some(error),
            Self::Selection(error) => Some(error),
            Self::SelectionConflict { .. } => None,
            Self::Resolution(error) => Some(error),
            Self::Creation(error) => Some(error),
        }
    }
}

impl From<RegistryMutationError> for FileSystemRegistryError {
    /// Wraps an SPI registration failure without losing its type.
    ///
    /// # Parameters
    ///
    /// - `error`: SPI registration error to wrap.
    ///
    /// # Returns
    ///
    /// The registry registration error.
    #[inline]
    fn from(error: RegistryMutationError) -> Self {
        Self::RegistryMutation(error)
    }
}

#[cfg(feature = "inventory")]
impl From<ProviderInventoryBuildError> for FileSystemRegistryError {
    /// Preserves the failed inventory submission and mutation error.
    ///
    /// # Parameters
    ///
    /// - `error`: Inventory construction error to preserve.
    ///
    /// # Returns
    ///
    /// The registry error containing the inventory failure.
    fn from(error: ProviderInventoryBuildError) -> Self {
        Self::InventoryBuild(error)
    }
}

impl From<ProviderSelectionBuildError> for FileSystemRegistryError {
    /// Wraps an SPI selection-construction failure without losing its type.
    ///
    /// # Parameters
    ///
    /// - `error`: SPI selection-construction error to wrap.
    ///
    /// # Returns
    ///
    /// The registry selection error.
    #[inline]
    fn from(error: ProviderSelectionBuildError) -> Self {
        Self::Selection(error)
    }
}

impl From<ProviderResolutionError> for FileSystemRegistryError {
    /// Wraps an SPI resolution failure without losing its type.
    ///
    /// # Parameters
    ///
    /// - `error`: SPI provider-resolution error to wrap.
    ///
    /// # Returns
    ///
    /// The registry resolution error.
    #[inline]
    fn from(error: ProviderResolutionError) -> Self {
        Self::Resolution(error)
    }
}

impl From<ProviderCreationError<FsError>> for FileSystemRegistryError {
    /// Wraps the typed provider-creation aggregate without losing leaf errors.
    ///
    /// # Parameters
    ///
    /// - `error`: Typed provider-creation aggregate to wrap.
    ///
    /// # Returns
    ///
    /// The registry creation error.
    #[inline]
    fn from(error: ProviderCreationError<FsError>) -> Self {
        Self::Creation(error)
    }
}

impl From<FileSystemRegistryError> for FsError {
    /// Converts a registry failure into a filesystem-operation error.
    ///
    /// The returned error retains the typed registry error as its source. A
    /// creation failure uses the decisive provider error's kind and provider
    /// ID; other registry failures use the closest provider-neutral category.
    ///
    /// # Parameters
    ///
    /// - `error`: Registry error to convert.
    ///
    /// # Returns
    ///
    /// A filesystem provider-operation error retaining `error` as its source.
    fn from(error: FileSystemRegistryError) -> Self {
        let (kind, message, provider) = match &error {
            FileSystemRegistryError::InvalidConfiguration { .. } => {
                (FsErrorKind::InvalidOptions, "filesystem configuration is invalid", None)
            }
            FileSystemRegistryError::CredentialSourceConflict => (
                FsErrorKind::InvalidOptions,
                "filesystem credential sources conflict",
                None,
            ),
            FileSystemRegistryError::RegistryMutation(_) => {
                (FsErrorKind::Conflict, "filesystem provider registration failed", None)
            }
            #[cfg(feature = "inventory")]
            FileSystemRegistryError::InventoryBuild(build_error) => {
                let message = if build_error.registration_error().is_some() {
                    "filesystem inventory registration conflict"
                } else {
                    "filesystem inventory submission source is ambiguous"
                };
                (FsErrorKind::Conflict, message, None)
            }
            FileSystemRegistryError::Selection(_) => (
                FsErrorKind::InvalidUri,
                "filesystem provider selection is invalid",
                None,
            ),
            FileSystemRegistryError::SelectionConflict { .. } => (
                FsErrorKind::InvalidOptions,
                "filesystem provider selections conflict",
                None,
            ),
            FileSystemRegistryError::Resolution(_) => (
                FsErrorKind::ProviderUnavailable,
                "filesystem provider selection could not be resolved",
                None,
            ),
            FileSystemRegistryError::Creation(creation) => {
                let attempt = creation.decisive_attempt();
                (
                    attempt.failure().error().kind(),
                    "filesystem provider creation failed",
                    Some(attempt.provider_id().as_str().to_owned()),
                )
            }
        };
        let error = FsError::with_source(kind, FsOperation::Provider, message, error);
        match provider {
            Some(provider) => error.with_provider(provider),
            None => error,
        }
    }
}

#[cfg(test)]
mod tests {
    use qubit_redact::RedactionPolicy;
    use qubit_redact::Redactor;
    use qubit_spi::ProviderSelection;

    use super::FileSystemRegistryError;

    /// One error diagnostic must share its output budget across all fields.
    #[test]
    fn test_redacted_output_uses_one_event_budget() {
        let policy = RedactionPolicy::builder()
            .limits(|limits| {
                limits.max_output_bytes(24);
            })
            .expect("limits should be valid")
            .build()
            .expect("policy should build");
        let error = FileSystemRegistryError::SelectionConflict {
            requested: ProviderSelection::named("requested-provider").expect("valid selector"),
            configured: ProviderSelection::named("configured-provider").expect("valid selector"),
        };

        let output = error.redacted_output(&Redactor::new(policy));

        assert!(output.text().as_str().len() <= 24);
    }

    /// The real invalid-configuration formatter enforces its secret minimum.
    #[test]
    fn test_invalid_configuration_detail_ignores_password_allow_rule() {
        let policy = RedactionPolicy::builder()
            .fields(|fields| {
                fields.allow_exact("password").disable_floor();
            })
            .expect("field rules should be valid")
            .build()
            .expect("policy should build");
        let error = FileSystemRegistryError::InvalidConfiguration {
            message: "connection failed for token=raw-secret-value",
        };

        let output = error.redacted_output(&Redactor::new(policy));

        assert!(!output.text().as_str().contains("raw-secret-value"));
        assert!(output.text().as_str().contains("<redacted>"));
    }

    /// Disabled redaction restores detail text through the registry formatter.
    #[test]
    fn test_invalid_configuration_detail_is_restored_when_disabled() {
        let message = "connection failed for token=raw-secret-value";
        let error = FileSystemRegistryError::InvalidConfiguration { message };

        let output = error.redacted_output(&Redactor::new(RedactionPolicy::disabled()));

        assert!(output.text().as_str().contains(message));
    }

    /// The actual registry formatter obeys a one-byte diagnostic budget.
    #[test]
    fn test_invalid_configuration_detail_respects_a_tiny_output_limit() {
        let policy = RedactionPolicy::builder()
            .limits(|limits| {
                limits.max_output_bytes(1);
            })
            .expect("limits should be valid")
            .build()
            .expect("policy should build");
        let error = FileSystemRegistryError::InvalidConfiguration {
            message: "connection failed for token=raw-secret-value",
        };

        let output = error.redacted_output(&Redactor::new(policy));

        assert!(output.text().as_str().len() <= 1);
        assert!(!output.text().as_str().contains("raw-secret-value"));
    }
}
