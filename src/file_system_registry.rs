// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Runtime facade for synchronous filesystem provider factories.

use std::sync::Arc;

use qubit_fs::path::ConnectionUri;
use qubit_spi::ProviderDefinition;
use qubit_spi::ProviderDescriptor;
use qubit_spi::ProviderId;
use qubit_spi::ProviderRegistry;
use qubit_spi::ProviderSelection;
use qubit_spi::ResolvingServiceProvider;

use crate::FileSystemConfig;
use crate::FileSystemProvider;
use crate::FileSystemRegistryError;
use crate::FileSystemRegistryResult;
use crate::FileSystemResolution;
use crate::FileSystemSpec;
use crate::internal::ValidatingFileSystemProvider;
use crate::internal::ensure_selection_matches_config;
use crate::internal::selection_for_config;
use crate::internal::validate_credentials;

/// Shared registry of self-described synchronous filesystem providers.
///
/// Clones share the same provider catalog and default selection. Each
/// resolution captures a provider snapshot before creation begins.
///
/// The initial default selection is [`ProviderSelection::auto()`], with
/// [`qubit_spi::FallbackPolicy::OnAbsence`]. Only `resolve_default_config`
/// uses this default; config and URI entry points follow their own routing.
///
/// # Examples
///
/// ```
/// use qubit_fs::path::ConnectionUri;
/// use qubit_fs_registry::FileSystemRegistry;
/// use qubit_fs_registry::FileSystemRegistryError;
/// let registry = FileSystemRegistry::default();
/// assert!(registry.is_empty());
/// let uri = ConnectionUri::parse("missing:///report.csv")?;
/// let error = registry.resolve_uri(&uri).expect_err("no provider registered");
/// assert!(matches!(error, FileSystemRegistryError::Resolution(_)));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, Default)]
pub struct FileSystemRegistry {
    /// Shared SPI registry storing synchronous providers and default
    /// selection.
    providers: ProviderRegistry<FileSystemSpec>,
}

impl FileSystemRegistry {
    /// Builds an unsealed registry from linked synchronous filesystem
    /// providers.
    ///
    /// Submitted factories run in stable source order. Each provider is wrapped
    /// with the same filesystem identity validator used by explicit
    /// registration.
    ///
    /// # Returns
    ///
    /// A new unsealed registry containing every linked synchronous provider.
    ///
    /// # Errors
    ///
    /// Returns [`FileSystemRegistryError::InventoryBuild`] when discovered
    /// providers have ambiguous submission sources or descriptors conflict on
    /// a selector.
    /// Source ambiguity is checked before invoking provider factories or
    /// transforming providers. The error retains the submission source.
    /// [`FileSystemRegistryError::reason_code`] distinguishes
    /// `inventory_source_ambiguity` from `inventory_registration_conflict`.
    ///
    /// # Panics
    ///
    /// Propagates a panic from a submitted inventory factory or descriptor
    /// callback. These run while this method builds the registry; provider
    /// service creation remains deferred until resolution.
    #[cfg(feature = "inventory")]
    pub fn from_inventory() -> FileSystemRegistryResult<Self> {
        let providers = crate::sync_file_system_providers::build_registry_with(|provider| {
            Arc::new(ValidatingFileSystemProvider::new(provider))
        })?;
        Ok(Self { providers })
    }

    /// Registers a provider factory owned by this registry.
    ///
    /// # Type Parameters
    ///
    /// - `P`: Concrete synchronous provider definition to register.
    ///
    /// # Parameters
    ///
    /// - `provider`: Provider definition whose ownership moves into the
    ///   registry.
    ///
    /// # Returns
    ///
    /// `Ok(())` when registration succeeds.
    ///
    /// # Errors
    ///
    /// Returns [`FileSystemRegistryError::RegistryMutation`](crate::FileSystemRegistryError::RegistryMutation)
    /// when the registry is sealed or its descriptor conflicts with an
    /// existing provider.
    ///
    /// # Panics
    ///
    /// Propagates a panic raised while obtaining the provider descriptor.
    #[inline]
    pub fn register<P>(&self, provider: P) -> FileSystemRegistryResult<()>
    where
        P: ProviderDefinition<FileSystemSpec>,
    {
        let provider: Arc<FileSystemProvider> = Arc::new(provider);
        self.register_shared(provider)
    }
    /// Registers a shared provider factory.
    ///
    /// # Parameters
    ///
    /// - `provider`: Shared provider definition to register.
    ///
    /// # Returns
    ///
    /// `Ok(())` when registration succeeds.
    ///
    /// # Errors
    ///
    /// Returns [`FileSystemRegistryError::RegistryMutation`](crate::FileSystemRegistryError::RegistryMutation)
    /// when the registry is sealed or its descriptor conflicts with an
    /// existing provider.
    ///
    /// # Panics
    ///
    /// Propagates a panic raised while obtaining the provider descriptor.
    #[inline]
    pub fn register_shared(&self, provider: Arc<FileSystemProvider>) -> FileSystemRegistryResult<()> {
        if self.providers.is_sealed() {
            return Err(qubit_spi::error::RegistryMutationError::Sealed.into());
        }
        self.providers
            .register(ValidatingFileSystemProvider::new(provider))
            .map_err(Into::into)
    }
    /// Returns the current default selection.
    ///
    /// # Returns
    ///
    /// A snapshot of the current default provider selection.
    #[inline]
    #[must_use]
    pub fn default_selection(&self) -> ProviderSelection {
        self.providers.default_selection()
    }
    /// Replaces the selection used by [`Self::resolve_default_config`].
    ///
    /// # Parameters
    ///
    /// - `selection`: Provider selection to install as the default.
    ///
    /// # Returns
    ///
    /// `Ok(())` when the default selection is updated.
    ///
    /// # Errors
    ///
    /// Returns [`FileSystemRegistryError::RegistryMutation`](crate::FileSystemRegistryError::RegistryMutation)
    /// when the registry is sealed.
    #[inline]
    pub fn set_default_selection(&self, selection: ProviderSelection) -> FileSystemRegistryResult<()> {
        self.providers.set_default_selection(selection).map_err(Into::into)
    }

    /// Seals this registry against further mutation.
    ///
    /// Subsequent registration or default-selection updates fail with
    /// [`FileSystemRegistryError::RegistryMutation`](crate::FileSystemRegistryError::RegistryMutation).
    pub fn seal(&self) {
        self.providers.seal();
    }

    /// Returns whether this registry is sealed.
    ///
    /// # Returns
    ///
    /// `true` when [`Self::seal`] has been called and mutation is rejected.
    #[must_use]
    pub fn is_sealed(&self) -> bool {
        self.providers.is_sealed()
    }
    /// Returns descriptors in registration order.
    ///
    /// # Returns
    ///
    /// Snapshots of all registered descriptors in registration order.
    #[inline]
    #[must_use]
    pub fn descriptors(&self) -> Vec<ProviderDescriptor> {
        self.providers.descriptors()
    }
    /// Returns canonical provider IDs in registration order.
    ///
    /// # Returns
    ///
    /// Owned canonical IDs in registration order.
    #[inline]
    #[must_use]
    pub fn provider_ids(&self) -> Vec<ProviderId> {
        self.providers.provider_ids()
    }
    /// Returns the registered provider count.
    ///
    /// # Returns
    ///
    /// The number of registered providers.
    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.providers.len()
    }
    /// Returns whether no provider is registered.
    ///
    /// # Returns
    ///
    /// `true` when the registry contains no providers.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.providers.is_empty()
    }
    /// Resolves `config`, preferring its explicit selection over its URI
    /// scheme.
    ///
    /// This method never falls back to the registry default selection.
    /// Before provider creation, it checks for both an embedded URI secret and
    /// an external [`crate::CredentialRef`]. URI inspection uses the policy
    /// snapshot captured at parse time plus the standard sensitivity floor;
    /// incomplete or invalid inspection is conservatively treated as a secret.
    ///
    /// # Parameters
    ///
    /// - `config`: Complete provider configuration to resolve.
    ///
    /// # Returns
    ///
    /// The configured filesystem, decoded path, and canonical URI.
    ///
    /// # Errors
    ///
    /// Returns a structured error for credential-source or selection errors,
    /// an unavailable route, or a provider creation failure. The creation
    /// aggregate identifies attempted providers and the decisive failure.
    ///
    /// # Panics
    ///
    /// Propagates a panic from the selected provider's `create_configured`
    /// call. A panic does not trigger fallback to another provider.
    #[inline]
    pub fn resolve_config(&self, config: &FileSystemConfig) -> FileSystemRegistryResult<FileSystemResolution> {
        validate_credentials(config)?;
        let selection = selection_for_config(config)?;
        self.resolve_selected(&selection)?
            .create_configured(config)
            .map_err(Into::into)
    }
    /// Resolves a URI-only configuration through its scheme-derived selection.
    ///
    /// # Parameters
    ///
    /// - `uri`: Connection URI used to create the configuration.
    ///
    /// # Returns
    ///
    /// The configured filesystem, decoded path, and canonical URI.
    ///
    /// # Errors
    ///
    /// Returns selection errors, an unavailable route, or a provider creation
    /// failure. The creation aggregate identifies attempted providers and the
    /// decisive failure. Since this entry point receives only a URI, it
    /// cannot supply an external credential reference.
    ///
    /// # Panics
    ///
    /// Propagates a panic from the selected provider's `create_configured`
    /// call. Inventory submission factories have already run during
    /// `from_inventory`; resolution panics do not trigger fallback.
    #[inline]
    pub fn resolve_uri(&self, uri: &ConnectionUri) -> FileSystemRegistryResult<FileSystemResolution> {
        self.resolve_config(&FileSystemConfig::new(uri.clone()))
    }
    /// Resolves `config` through `selection`, rejecting a conflicting embedded
    /// selection.
    ///
    /// # Parameters
    ///
    /// - `selection`: Explicit provider selection to resolve.
    /// - `config`: Complete provider configuration to resolve.
    ///
    /// # Returns
    ///
    /// The configured filesystem, decoded path, and canonical URI.
    ///
    /// # Errors
    ///
    /// Returns a structured error when credential sources or selections
    /// conflict, the selection is unavailable, or provider creation fails.
    ///
    /// # Panics
    ///
    /// Propagates a panic from the selected synchronous service provider's
    /// `create_configured` call. Inventory submission factories run while
    /// [`Self::from_inventory`] assembles the registry. A panic does not
    /// trigger fallback to another provider.
    #[inline]
    pub fn resolve_selected_config(
        &self,
        selection: &ProviderSelection,
        config: &FileSystemConfig,
    ) -> FileSystemRegistryResult<FileSystemResolution> {
        validate_credentials(config)?;
        ensure_selection_matches_config(selection, config)?;
        self.resolve_selected(selection)?
            .create_configured(config)
            .map_err(Into::into)
    }
    /// Resolves `config` through the current default selection.
    ///
    /// # Parameters
    ///
    /// - `config`: Complete provider configuration to resolve.
    ///
    /// # Returns
    ///
    /// The configured filesystem, decoded path, and canonical URI.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::resolve_selected_config`].
    ///
    /// # Panics
    ///
    /// Propagates a panic from the selected synchronous service provider's
    /// `create_configured` call. Inventory submission factories run while
    /// [`Self::from_inventory`] assembles the registry. A panic does not
    /// trigger fallback to another provider.
    #[inline]
    pub fn resolve_default_config(&self, config: &FileSystemConfig) -> FileSystemRegistryResult<FileSystemResolution> {
        validate_credentials(config)?;
        let (selection, resolver) = self.providers.resolve_default_snapshot();
        ensure_selection_matches_config(&selection, config)?;
        resolver
            .map_err(FileSystemRegistryError::from)?
            .create_configured(config)
            .map_err(Into::into)
    }

    /// Resolves a provider selection without creating it.
    ///
    /// # Parameters
    ///
    /// - `selection`: Provider selection to resolve.
    ///
    /// # Returns
    ///
    /// An owned snapshot of the selected provider chain.
    ///
    /// # Errors
    ///
    /// Returns a resolution error when the selection matches no registered
    /// provider.
    #[inline]
    pub(crate) fn resolve_selected(
        &self,
        selection: &ProviderSelection,
    ) -> FileSystemRegistryResult<ResolvingServiceProvider<FileSystemSpec>> {
        self.providers.resolve_selected(selection).map_err(Into::into)
    }
}
