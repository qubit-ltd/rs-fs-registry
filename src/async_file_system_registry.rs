// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Runtime facade for asynchronous filesystem provider factories.

use std::future::Future;
use std::sync::Arc;

use qubit_fs::path::ConnectionUri;
use qubit_spi::AsyncProviderDefinition;
use qubit_spi::AsyncProviderRegistry;
use qubit_spi::AsyncResolvingServiceProvider;
use qubit_spi::ProviderDescriptor;
use qubit_spi::ProviderId;
use qubit_spi::ProviderSelection;

use crate::AsyncFileSystemProvider;
use crate::AsyncFileSystemResolution;
use crate::FileSystemConfig;
use crate::FileSystemRegistryError;
use crate::FileSystemRegistryResult;
use crate::FileSystemSpec;
use crate::internal::ValidatingAsyncFileSystemProvider;
use crate::internal::ensure_selection_matches_config;
use crate::internal::selection_for_config;
use crate::internal::validate_credentials;

/// Shared registry of self-described asynchronous filesystem providers.
///
/// Clones share the same provider catalog and default selection. Each
/// resolution captures a provider snapshot before returning its future.
///
/// The initial default selection is [`ProviderSelection::auto()`], with
/// [`qubit_spi::FallbackPolicy::OnAbsence`]. Only `resolve_default_config`
/// uses this default; config and URI entry points follow their own routing.
/// Provider creation remains lazy until the returned future is polled.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # #[cfg(feature = "async")]
/// # {
/// use qubit_fs::path::ConnectionUri;
/// use qubit_fs_registry::AsyncFileSystemRegistry;
/// use qubit_fs_registry::FileSystemRegistryError;
/// let registry = AsyncFileSystemRegistry::default();
/// assert!(registry.is_empty());
/// let uri = ConnectionUri::parse("missing:///report.csv")?;
/// let future = registry.resolve_uri(uri);
/// drop(registry);
/// let error = futures::executor::block_on(future).expect_err("no provider registered");
/// assert!(matches!(error, FileSystemRegistryError::Resolution(_)));
/// # }
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, Default)]
pub struct AsyncFileSystemRegistry {
    /// Shared SPI registry storing asynchronous providers and default
    /// selection.
    providers: AsyncProviderRegistry<FileSystemSpec>,
}

impl AsyncFileSystemRegistry {
    /// Builds an unsealed registry from linked asynchronous filesystem
    /// providers.
    ///
    /// Submitted factories run in stable source order; creation futures are
    /// not polled during construction. Each provider receives the usual
    /// filesystem identity validator.
    ///
    /// # Returns
    ///
    /// A new unsealed registry containing every linked asynchronous provider.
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
        let providers = crate::async_file_system_providers::build_registry_with(|provider| {
            Arc::new(ValidatingAsyncFileSystemProvider::new(provider))
        })?;
        Ok(Self { providers })
    }

    /// Registers an asynchronous provider factory owned by this registry.
    ///
    /// # Type Parameters
    ///
    /// - `P`: Concrete asynchronous provider definition to register.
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
        P: AsyncProviderDefinition<FileSystemSpec>,
    {
        let provider: Arc<AsyncFileSystemProvider> = Arc::new(provider);
        self.register_shared(provider)
    }
    /// Registers a shared asynchronous provider factory.
    ///
    /// # Parameters
    ///
    /// - `provider`: Shared asynchronous provider definition to register.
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
    pub fn register_shared(&self, provider: Arc<AsyncFileSystemProvider>) -> FileSystemRegistryResult<()> {
        if self.providers.is_sealed() {
            return Err(qubit_spi::error::RegistryMutationError::Sealed.into());
        }
        self.providers
            .register(ValidatingAsyncFileSystemProvider::new(provider))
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
    #[inline]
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
    /// Resolves owned config without borrowing the registry while awaiting
    /// creation.
    ///
    /// Validation and provider snapshotting occur before this method returns;
    /// the resulting future owns both the configuration and snapshot. Errors
    /// from that preflight are yielded by the future without calling a
    /// provider. Only a valid snapshot starts the SPI provider's
    /// `AsyncServiceProvider::create_configured` method and polls the future
    /// that method creates. A panic from either operation propagates from that
    /// poll.
    /// When an external credential reference is present, credential validation
    /// uses the URI policy snapshot captured at parse time and the standard
    /// sensitivity floor. Under the standard URI policy, complete inspection
    /// permits username-only userinfo only when no other sensitive component
    /// is present. An explicit policy may classify usernames as sensitive;
    /// invalid or incomplete inspection is conservatively treated as an
    /// embedded secret.
    ///
    /// # Parameters
    ///
    /// - `config`: Owned provider configuration to resolve.
    ///
    /// # Returns
    ///
    /// A `Send + 'static` future yielding the configured asynchronous
    /// filesystem, decoded path, and canonical URI. Preflight errors are
    /// yielded by the future without calling a provider.
    ///
    /// # Errors
    ///
    /// The returned future yields a structured error when credential sources
    /// conflict, the selection is invalid, no provider route is available, or
    /// provider creation fails. Creation errors retain ordered attempts and
    /// the decisive failure.
    ///
    /// # Panics
    ///
    /// A panic from `AsyncServiceProvider::create_configured` or the future it
    /// creates propagates when the returned future is polled; it does not
    /// trigger fallback.
    /// Inventory submission factories have already run during
    /// `from_inventory`.
    #[inline]
    pub fn resolve_config(
        &self,
        config: FileSystemConfig,
    ) -> impl Future<Output = FileSystemRegistryResult<AsyncFileSystemResolution>> + Send + 'static {
        let snapshot = validate_credentials(&config)
            .and_then(|()| selection_for_config(&config))
            .and_then(|s| self.resolve_selected(&s));
        async move { snapshot?.create_configured(&config).await.map_err(Into::into) }
    }
    /// Resolves an owned URI-only configuration through its scheme-derived
    /// selection.
    ///
    /// # Parameters
    ///
    /// - `uri`: Owned connection URI used to create the configuration.
    ///
    /// # Returns
    ///
    /// A `Send + 'static` resolution future.
    ///
    /// # Errors
    ///
    /// The returned future yields selection errors, an unavailable route, or
    /// provider creation failures. Preflight errors are yielded without calling
    /// a provider; only a valid snapshot starts provider creation when polled.
    /// The creation aggregate identifies attempted
    /// providers and the decisive failure. Because this entry point receives
    /// only a URI, it cannot supply an external credential reference, so
    /// credential-source conflict validation does not apply.
    ///
    /// # Panics
    ///
    /// Panics from `AsyncServiceProvider::create_configured` or the future it
    /// creates propagate when the returned future is polled; they do not
    /// trigger fallback.
    /// Inventory submission factories have already run during
    /// `from_inventory`.
    #[inline]
    pub fn resolve_uri(
        &self,
        uri: ConnectionUri,
    ) -> impl Future<Output = FileSystemRegistryResult<AsyncFileSystemResolution>> + Send + 'static {
        self.resolve_config(FileSystemConfig::new(uri))
    }
    /// Resolves owned config through an explicit selection.
    ///
    /// # Parameters
    ///
    /// - `selection`: Owned provider selection to resolve.
    /// - `config`: Owned provider configuration to resolve.
    ///
    /// # Returns
    ///
    /// A `Send + 'static` resolution future.
    ///
    /// # Errors
    ///
    /// The returned future yields a structured error when credential sources
    /// or selections conflict, the selection is unavailable, or creation
    /// fails. Preflight errors do not call a provider; a valid snapshot starts
    /// provider creation when the future is polled.
    ///
    /// # Panics
    ///
    /// A panic from `AsyncServiceProvider::create_configured` or the future it
    /// creates propagates when the returned future is polled; it does not
    /// trigger fallback to another provider. Inventory submission factories
    /// have already run while `from_inventory` builds the registry.
    #[inline]
    pub fn resolve_selected_config(
        &self,
        selection: ProviderSelection,
        config: FileSystemConfig,
    ) -> impl Future<Output = FileSystemRegistryResult<AsyncFileSystemResolution>> + Send + 'static {
        let snapshot = validate_credentials(&config)
            .and_then(|()| ensure_selection_matches_config(&selection, &config))
            .and_then(|()| self.resolve_selected(&selection));
        async move { snapshot?.create_configured(&config).await.map_err(Into::into) }
    }
    /// Resolves owned config through the current default selection.
    ///
    /// # Parameters
    ///
    /// - `config`: Owned provider configuration to resolve.
    ///
    /// # Returns
    ///
    /// A `Send + 'static` resolution future.
    ///
    /// # Errors
    ///
    /// The returned future yields the same errors as
    /// [`Self::resolve_selected_config`]. Preflight errors do not call a
    /// provider; a valid snapshot starts provider creation when polled.
    ///
    /// # Panics
    ///
    /// A panic from `AsyncServiceProvider::create_configured` or the future it
    /// creates propagates when the returned future is polled; it does not
    /// trigger fallback. Inventory submission factories have already run while
    /// `from_inventory` builds the registry.
    #[inline]
    pub fn resolve_default_config(
        &self,
        config: FileSystemConfig,
    ) -> impl Future<Output = FileSystemRegistryResult<AsyncFileSystemResolution>> + Send + 'static {
        let snapshot = validate_credentials(&config).and_then(|()| {
            let (selection, resolver) = self.providers.resolve_default_snapshot();
            ensure_selection_matches_config(&selection, &config)?;
            resolver.map_err(FileSystemRegistryError::from)
        });
        async move { snapshot?.create_configured(&config).await.map_err(Into::into) }
    }

    /// Resolves a selection to an owned provider snapshot.
    ///
    /// # Parameters
    ///
    /// - `selection`: Provider selection to resolve.
    ///
    /// # Returns
    ///
    /// An owned snapshot of the selected asynchronous provider chain.
    ///
    /// # Errors
    ///
    /// Returns a resolution error when the selection matches no registered
    /// provider.
    #[inline]
    pub(crate) fn resolve_selected(
        &self,
        selection: &ProviderSelection,
    ) -> FileSystemRegistryResult<AsyncResolvingServiceProvider<FileSystemSpec>> {
        self.providers.resolve_selected(selection).map_err(Into::into)
    }
}
