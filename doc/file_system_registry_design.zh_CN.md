# Qubit FS Registry 设计

> 状态：该合约已在 registry 0.8.3 源码候选中实现（`qubit-fs ^0.5`、`qubit-spi ^0.15`）。目前已发布且可工作的版本线是 registry 0.8.2 与 `qubit-fs` 0.3.3；候选使用 sibling `qubit-fs` 0.5.0 源码。
> 本文定义 `qubit-fs-registry` 在 filesystem 门面/SPI 重构后的长期边界。

## 1. 定位

`qubit-fs-registry` 负责运行时 provider 注册、selection、完整配置和 URI
resolution。它是应用组装层，不是 filesystem operation 实现层，也不执行
credential value resolution。可选的 `inventory` feature 提供链接期 provider 发现。

```text
FileSystemConfig / ConnectionUri
          │
          ▼
FileSystemRegistry
  ├─ provider selection/fallback
  ├─ credential source conflict validation
  ├─ provider-specific URI decode
  └─ configured filesystem creation
          │
          ▼
FileSystemResolution
  ├─ FileSystem
  ├─ Path
  └─ canonical Uri
```

Registry 只能返回 `FileSystem` / `AsyncFileSystem` 门面，不能把 operation SPI 暴露给
应用。

## 2. 目标与非目标

目标：

1. 支持同步与异步 provider 的注册、选择和创建；
2. 保留 URI 与完整 config 的 provider-specific 解释权；
3. 返回具体门面，确保所有操作经过 `qubit-fs` 公共契约；
4. resolution 同时保留 decoded path 和 credential-free canonical URI；
5. selection、fallback、错误聚合和并发行为确定且可测试；
6. registry clone 共享 catalog，但 provider resolution 使用一致的快照；
7. 与 `qubit-spi` 组合，不重新实现通用 service registry。

非目标：

- 定义 filesystem operation；
- 持有或公开 `FileSystemSpi`；
- 重新校验每个文件操作的 options；
- 在 registry 中实现 provider-native path 算法；
- 把 credential value 存入 canonical `Uri`、`Path`、properties 或普通错误显示；
- 为同步 provider 自动构造异步 wrapper。

## 3. Provider 与 SPI 命名

两个扩展点具有不同职责：

| 类型 | 所属 crate | 职责 |
| --- | --- | --- |
| `FileSystemSpi` | `qubit-fs` | configured filesystem 的操作原语 |
| `FileSystemProvider` | `qubit-fs-registry` | 配置、URI 解码和 filesystem 创建 |

`FileSystemProvider` 名称继续保留给 registry 工厂，进一步说明 operation trait 使用
`Spi` 而不是 `Provider` 的必要性。

Provider 通过 `qubit-spi` 的 `ServiceProvider<FileSystemSpec>` 或异步对应接口接入。
Provider creation 的最终产物必须包含由 `FileSystem::from_spi` 构造的门面。

## 4. Concrete resolution

删除公开泛型 `FileSystemResolution<F: ?Sized>`，改成两个具体类型：

```text
#[derive(Clone)]
pub struct FileSystemResolution {
    file_system: FileSystem,
    path: Path,
    canonical_uri: Uri,
}

#[derive(Clone)]
pub struct AsyncFileSystemResolution {
    file_system: AsyncFileSystem,
    path: Path,
    canonical_uri: Uri,
}
```

公开 API：

```text
impl FileSystemResolution {
    pub fn try_new(
        file_system: FileSystem,
        path: Path,
        canonical_uri: Uri,
    ) -> Result<Self, FsError>;

    pub fn file_system(&self) -> &FileSystem;
    pub fn path(&self) -> &Path;
    pub fn canonical_uri(&self) -> &Uri;
    pub fn into_parts(self) -> (FileSystem, Path, Uri);
}
```

异步 resolution 提供对称 getter 和 `into_parts`，但不构造
`AsyncFileResource`。

Public resolution 不使用泛型，以免再次允许 `Arc<dyn FileSystemSpi>` 或任意 provider
类型穿过 registry 边界。若实现需要共享代码，只能使用私有 generic core。

## 5. Resolution 不变量

Provider 构造 resolution 时必须同时满足：

1. `file_system.properties().info().provider_id()` 与选中的 provider 一致；
2. decoded `Path` 符合 filesystem 的 `PathSemantics`、limits 与
   `PathConstraints`；
3. canonical URI 的 scheme 必须属于返回 filesystem facade 声明的 schemes；
4. canonical URI 不含 credential；
5. URI path 与 decoded path 的 provider-specific 关系由 provider 明确建立；
6. configuration 中的显式 selection 不与外部 selection 冲突；
7. resolution 不保存 transient credential value。

同步和异步 resolution 都使用 `try_new`，不能以 infallible `new` 接受互相矛盾的三个
值。

`try_new` 是同步与异步 resolution 共用的验证边界：两者都必须统一检查 decoded
`Path` 的 `PathSemantics`、路径形式约束（`PathConstraints`）和 limits。该检查只读取
filesystem facade 已声明的 properties，不调用 `stat`，不访问后端，也不保证目标已经
存在；目标存在性和其他资源状态仍由后续 operation 检查。`Uri::parse` 按标准敏感度策略构造 canonical URI；
需要额外分类时显式使用 `Uri::parse_with_policy`，且标准策略始终是底线。provider 必须先移除只有自身格式才能识别的敏感字段。`try_new` 还检查
已声明的 scheme 支持（空 schemes 同样拒绝），但不能仅凭三个值复核 provider
identity 或重新推导所有 provider-specific URI ↔ Path 关系。provider identity 由
registry 的 adapter 在 construction boundary 复核；URI ↔ Path 关系由选中的 provider
建立。registry 还负责保证 resolution 来自该 provider 且没有在之后替换其中任一部分。

Registry 不提供 `resource()` convenience。若调用者只需要 filesystem，可以显式使用
resolution 的 clone getter；需要 URI 定位结果时保留完整 resolution，避免再次引入
一套绑定路径 convenience API。

## 6. 同步 Registry API

`FileSystemRegistry` 继续组织所有同步 registry 能力：

```text
impl FileSystemRegistry {
    pub fn register<P>(&self, provider: P) -> FileSystemRegistryResult<()>;

    pub fn resolve_config(
        &self,
        config: &FileSystemConfig,
    ) -> FileSystemRegistryResult<FileSystemResolution>;
}
```

URI、selected config 和 default config convenience 仍作为 registry 的 inherent
methods 组织，不增加 free function。

Registry 不提供会静默丢弃 resolution path/canonical URI 的 `file_system(config)`
捷径。调用者确实只需要 configured filesystem 时，显式
`registry.resolve_config(config)?.file_system().clone()`，使丢弃定位信息在调用点
可见。

## 7. 异步 Registry API

`AsyncFileSystemRegistry` 使用同名 inherent method，返回标准 `Future`：

```text
pub fn resolve_config(
    &self,
    config: FileSystemConfig,
) -> impl Future<
    Output = FileSystemRegistryResult<AsyncFileSystemResolution>,
> + Send + 'static;

let resolution = registry.resolve_config(config).await?;
let file_system = resolution.file_system().clone();
```

这里不使用自定义 future 实现，也不为了语法统一强行写成借用 `&self` / `&config` 的
`async fn`。方法在返回前同步进行配置预检、取得 provider/catalog snapshot，并把 owned config 移入
future；预检错误由 future 返回且不会调用 provider。因此可以兑现以下契约：

- 拥有完成 resolution 所需的 config 和 provider snapshot；
- 可以安全地比 registry handle 和调用参数活得更久；
- 等待 provider 时不持有 catalog write lock；
- 不把同步 provider 作为隐式 blocking fallback；
- 保持 `Send` 约束与 crate 现有 runtime-neutral 目标一致。

类型名称已经表达异步，不给方法附加 `_async`。其他异步 resolution convenience 采用
相同 owned-input 模式；`ConnectionUri` 在入口被消费，避免 secret-bearing 输入借用
跨越不受控生命周期。

future 被轮询时会调用 `AsyncServiceProvider::create_configured`，并轮询该方法创建的 future。
若方法或返回的 future panic，会在该次 poll 中传播；未轮询的 future 可以直接丢弃，不会创建 provider。

### 可选 Provider 发现

启用 `inventory` 时，provider crate 可通过 `qubit_spi::submit_sync_provider!`
向 `qubit_fs_registry::sync_file_system_providers::Entry`（spec 为
`FileSystemSpec`）提交工厂。`FileSystemRegistry::from_inventory()` 按提交来源的
稳定顺序构建未封存的注册表。同时启用 `async` 与 `inventory` 时，才会开放
`async_file_system_providers::Entry` 和
`AsyncFileSystemRegistry::from_inventory()`。仅启用 `inventory` 不开放异步入口。

发现的 provider 与显式注册一样通过 validating adapter，校验返回门面的
provider ID。重复 ID 或别名使构建返回
`FileSystemRegistryError::InventoryBuild`，保留提交来源及 SPI 注册错误，且不会
暴露部分构建的注册表。注册冲突的 reason code 为
`inventory_registration_conflict`，提交来源歧义为
`inventory_source_ambiguity`。两种错误都会保留 typed inventory source；仅注册冲突带有
typed mutation cause。多个发现条目声明自同一来源时属于歧义错误；它没有 mutation cause，且在
运行任何工厂前报告。注册冲突则表示提交的 provider 违反注册表修改规则，例如 provider ID
或别名重复；错误同时保留提交来源与 typed mutation cause。构建时运行
provider 工厂，因此正常注册阶段的校验与副作用发生在注册表返回前；实际 service 创建仍发生在
resolution 阶段，异步情况下发生于 future 被轮询时。

生成模块中的 `build_registry` 和 `build_registry_with` 返回原始 SPI registry，不执行
filesystem facade 校验。使用 `FileSystemRegistry::from_inventory()`（或异步对应入口）才能将
发现的 provider 接入 filesystem 保证；facade resolution 也会校验直接注册的 provider。公开的
`Entry` 类型仍供 provider submission 使用。

## 8. Selection 与 fallback

| 入口 | 使用的 selection |
| --- | --- |
| `resolve_config` | 配置内嵌的 selection；没有时由 URI scheme 派生 named selection。 |
| `resolve_uri` | 由 URI scheme 派生 named selection。 |
| `resolve_selected_config` | 显式参数；与配置内嵌的 selection 不同则返回 `SelectionConflict`。 |
| `resolve_default_config` | 当前 registry default selection；与配置内嵌的 selection 不同则返回 `SelectionConflict`。 |

显式/default 入口不会覆盖冲突的内嵌 selection。普通 config/URI 入口也不会在找不到
provider 后自动改用 registry default。凭据来源冲突先于 selection 冲突；两种冲突都在
provider creation 前失败。默认 selection 与候选 provider 在同一个原子 catalog 快照中捕获。

从 URI 派生 selection 时只读取 `ConnectionUri` 已解析并校验的 scheme component，
不暴露或重新解析原始 URI 文本，也不把 authority、userinfo 或 query 放入 selection
diagnostics。

URI scheme 作为 named selection 的输入时，会经过 `ProviderSelection::named` 的
selector 校验。输入必须是非空 ASCII token，首尾必须是 ASCII 字母或数字，正文只能
使用 ASCII 小写字母、数字以及 `-`、`_`、`.`、`+`；解析会去掉首尾空白并将 ASCII
字母转为小写。空 scheme、包含 `/`、`:`、空白、非 ASCII 字符或其他分隔符的值不能
形成 scheme-derived selection，并在 provider 创建前返回 selection error。scheme 只
决定 provider selection，不等于对完整 URI 文本重新解析。

Fallback policy 必须区分：

- `Unsupported`：provider 明确不适用于当前请求；
- `Unavailable`：provider 或其运行环境不可用；
- `InvalidConfiguration`：provider 拒绝 provider-specific 配置；
- `InitializationFailed`：provider 接受请求后初始化失败。

`Unsupported` 和 `Unavailable` 构成 absence 类别。`FallbackPolicy::Never` 在任何
叶失败后停止；默认的 `FallbackPolicy::OnAbsence` 只在 absence 后继续；
`FallbackPolicy::OnAnyError` 在所有叶失败后都允许继续。named selection 只有一个
候选且不 fallback。provider 尚未被调用时产生的 unknown/no-candidate/empty-registry
resolution error 不属于 provider failure，也不会伪造 provider attempt。

只有 policy 明确允许的 failure class 才进入下一个 provider。错误聚合保留尝试顺序、
provider identity 和决定停止 fallback 的 decisive failure。

本次重构不改变已有 selection/fallback 业务规则，只改变成功结果中的 filesystem
类型。

## 9. Catalog、缓存与所有权

Registry clone 共享 provider catalog 和 default selection。注册变更对共享 clone
可见。

Provider resolution 使用 point-in-time provider snapshot：

- 解析期间注册表变化不改变当前尝试链；
- async await 期间不持有 registry lock；
- provider 实例的生命周期由 snapshot 保证；
- provider 创建出的 `FileSystem` 可以独立于 registry 存活。

默认入口使用同一个 catalog read snapshot 读取当前 default selection 并解析候选
provider；selection 与候选集合以一个原子结果配对。注册 provider 或替换默认 selection
只能影响之后取得的 snapshot，不能让一次已开始的 default resolution 混入两个版本的
selection/candidate 集合。

若 registry 或 provider 实现 configured filesystem cache，缓存值必须是
`FileSystem` / `AsyncFileSystem` 门面，而不是 operation SPI。克隆门面保留同一 SPI
和 properties snapshot。

本轮重构不新增 configured filesystem cache；每次 resolution 是否复用 provider
内部资源仍由 provider 自己的既有契约决定。以下规则是未来引入 registry/provider
configured filesystem cache 的硬前置条件，而不是本轮顺带增加的新功能。

Cache key 必须包含会影响 configured filesystem identity、authority 或 capabilities
的非敏感配置维度。Credential value 不能出现在可显示的 cache key 中。

凭证隔离是 cache correctness，而不只是日志脱敏：

- authority userinfo、敏感 query 或其他 inline/embedded credential 存在时默认禁止
  configured filesystem cache；
- 使用 `CredentialRef` 时，只有 provider 能提供稳定、非敏感且足以区分 principal /
  scope / credential version 或 refresh epoch 的 cache identity，才允许共享；
- cache key 可以包含 credential reference 的安全 identity/version，不能包含 secret
  value，也不能用低熵 secret 的 hash 伪装成非敏感 key；
- provider 无法证明两个 resolution 可以安全复用同一认证上下文时必须返回
  uncacheable；
- credential rotation、revocation 或 scope change 必须使旧 cache entry 不再用于新
  resolution。

具体 cache 机制可以由 registry 或 provider 实现，但必须先得到 provider 明确的
cache eligibility/key；registry 不能只排除 credential value 后自行猜测其余维度。

## 10. Configuration 与 credential

`FileSystemConfig` 包含：

- `ConnectionUri`；
- 可选 `ProviderSelection`；
- 非敏感 provider options；
- 可选 `CredentialRef`；
- 必要的非敏感 metadata。

`ConnectionUri` 保留解析时捕获的 redaction policy snapshot；credential 检查同时应用该快照与
标准敏感度下限。在标准 URI 策略下，只有检查完整且不存在其他敏感成分时，仅用户名的 userinfo
（例如 `s3://reports-user@bucket/key`）才不算 secret。显式 URI 策略可以将用户名分类为敏感；URI
检查无效或无法完成时，registry 保守地按包含 secret 处理。

`NonSensitiveMetadata` 在添加每个键时按标准敏感度策略校验键。值原样保留，只能通过显式读取
访问；键通过校验不表示值适合写入日志。Provider 必须在返回 canonical URI 前清理 provider
控制的位置数据，确保规范 URI 不带凭据且定位信息干净。

普通 provider options 不得承载 secret。需要 secret 的 provider 必须使用
`ConnectionUri` 的受控输入或 `CredentialRef`；不能把 token/password 塞进任意
字符串 map 后绕过 redaction 与 cache policy。

同一个 credential slot 同时由 embedded URI secret 与 `CredentialRef` 提供时必须在
provider creation 前报 configuration conflict，不能静默选择优先级。当前 registry
不提供 provider-specific 例外；如果未来需要组合不同 credential role，应先定义并
验证显式的 credential policy，再放宽这一不变量。

该冲突使用 `FileSystemRegistryError::CredentialSourceConflict` 表示，并提供稳定的
`reason_code()`。当前 embedded URI secret 与外部 `CredentialRef` 同时存在时，代码为
`credential_source_conflict`。reason code 只用于结构化诊断，不包含 URI、
credential reference 或 secret；该错误没有底层 `source()`。

`CredentialRef` 只描述外部 secret 的引用，不承载 token、password、private key 等
secret value。`ConnectionUri` 可以在受控入口承载 userinfo password 或敏感 query，
但其普通 `Display`/`Debug` 必须委托 `qubit-redact`，且不能实现会静默暴露明文的
`Deref<str>`、`AsRef<str>` 或普通 raw getter。

Provider creation 可以通过名称醒目的受控 API 临时读取原始 URI/secret，并在返回
resolution 前产生 secret-free canonical `Uri`。在此过程中：

- secret 不进入 `FileSystemProperties`；
- secret 不进入 canonical URI；
- secret 不进入 registry error 的普通格式化；
- `FileSystemConfig` clone 保留相同的受保护值，`Display`/`Debug` 遵守 redaction
  规则；
- `FileSystemConfig` 不派生会输出明文 `ConnectionUri` 的普通 serialization；如需
  持久化 secret-bearing 配置，必须使用名称醒目的显式导出边界；
- registry error 的手写 `Display`/`Debug` 不递归展开 provider `source()`，也不把
  `InvalidConfiguration.message` 当作普通明文字段输出；message 通过敏感字段规则
  交给 redactor；
- typed provider source 可以通过显式 `Error::source()` 链访问，但不能因 derive 或
  diagnostics 自动格式化而泄漏 secret。

`ConnectionUri` 不能直接作为 cache key；canonical `Uri` 只有在 provider 移除
credential-like query、password 及其他 secret 后才能进入 resolution 或非敏感 key。

canonical URI 的作用域是一次 provider resolution 的安全定位结果。它由选中的 provider
根据其 URI 与 decoded `Path` 关系生成，不是对所有 provider 通用的 URI 规范化，也不
替代原始 `ConnectionUri` 的连接输入。`FileSystemResolution::try_new` 只要求其 scheme
属于返回 filesystem facade 声明的 schemes；authority、path 的具体规范化及 provider
语义仍由 provider 负责。canonical URI 不得恢复 credential、userinfo 中的 password 或敏感 query。
仅当标准 URI 策略下的完整检查确认没有其他敏感成分时，canonical URI 才能保留仅含用户名的 userinfo；
显式策略将用户名分类为敏感时也不能保留。构造 canonical URI 时，`Uri::parse` 使用标准敏感度策略；
如需应用额外分类，应显式传入 `Uri::parse_with_policy`，且标准策略始终是底线。provider 必须先清理
只有自身 URI 格式才能识别的敏感字段。canonical URI 也不能被当作跨 provider 的全局 identity。

## 11. Error 模型

顶层错误与下层诊断分工如下：

| 顶层变体 | 下层内容 | 转换后的 FsErrorKind |
| --- | --- | --- |
| InvalidConfiguration | 静态配置说明 | InvalidOptions |
| CredentialSourceConflict | 无底层 source | InvalidOptions |
| RegistryMutation | RegistryMutationError（`registry_sealed` 或 `registration_conflict`） | Conflict |
| InventoryBuild | 受 inventory feature 控制的 `ProviderInventoryBuildError`，保留提交来源与注册冲突 | Conflict |
| Selection | ProviderSelectionBuildError | InvalidUri |
| SelectionConflict | requested/configured selection | InvalidOptions |
| Resolution | UnknownProviders、NoCandidates、EmptyRegistry 等 | ProviderUnavailable |
| Creation | 有序 attempts、termination、decisive attempt | 决定性叶错误的 kind |

Unavailable、凭据解析失败、耗尽回退等概念由下层分类表达，并非额外的顶层变体。
创建失败转换为 FsError 时，provider ID 来自决定性 attempt；其他变体没有凭空生成的 provider ID。

错误必须携带：

- selection/config context 的非敏感部分；
- provider id；
- 有序 provider failures；
- decisive failure；
- typed source。

安全文本诊断只输出经过 redaction 的安全上下文，不展开 typed source 的内容，也不
把内部 message 当作未经处理的明文。`FileSystemRegistryError` 的 `Display`/`Debug`
每次使用 `qubit_redact::Redactor::standard()` 的不可变内置策略快照；它不读取也不
跟随进程级 `application_default` redactor 的后续替换。需要结构化错误链时，调用方
仍可通过显式 `Error::source()` 访问 typed source，并自行决定其处理方式。

转换为 `FsError` 时：

- 使用合适的 `FsOperation`；
- 保留 typed registry error 为 source；
- 不把所有错误压成 `Other`；
- 不展开可能含敏感内容的 provider source；
- resolution 已有 path/URI 时只附加安全表示。

Operation SPI 的 `ProviderContractViolation` 不由 registry 改写为 registry failure。

`InventoryBuild` 保留出错 provider 的提交来源和注册冲突；转成 `FsError`
时使用 `Conflict`，并保留原始错误作为 source。

`reason_code()` 将 inventory 注册冲突（`inventory_registration_conflict`）与提交来源
歧义（`inventory_source_ambiguity`）区分开。两者都保留 typed inventory source，但只有注册冲突
带 mutation cause；来源歧义在任何工厂运行前报告。转换到 `FsError` 时，两者均保留 `Conflict`
分类与原始 registry error source，摘要分别说明注册冲突或来源歧义。reason code 只标识失败类别，
详细诊断由 typed source 保留。

## 12. 与 `qubit-spi` 的边界

`qubit-spi` 继续负责：

- provider metadata；
- provider id、aliases、priority；
- registration；
- selection；
- sync/async service provider 生命周期；
- fallback policy 支撑。

`FileSystemSpec` 的 service output 改为 concrete resolution：

```text
impl SyncServiceSpec for FileSystemSpec {
    type Output = FileSystemResolution;
}

impl AsyncServiceSpec for FileSystemSpec {
    type Output = AsyncFileSystemResolution;
}
```

本次设计不要求重构 `qubit-spi` 的通用 catalog 或其他 service 类型。

## 13. Local provider 集成

`qubit-fs-local` 的 `LocalFileSystemProvider`：

1. 校验 `file:` config；
2. 在受控边界读取 `ConnectionUri` 并拒绝 local provider 不支持的 credential；
3. 解码 provider URI path 为 logical `Path`；
4. 调用 `LocalFileSystems::host` 或 `rooted`；
5. 生成 secret-free canonical `Uri`；
6. 返回 `FileSystemResolution`。

Registry 不直接构造 `LocalFileSystemSpi`，也不调用 `qubit-local-files`。

## 14. 模块组织

```text
src/
├── lib.rs
├── credential_ref.rs
├── file_system_config.rs
├── file_system_resolution.rs
├── async_file_system_resolution.rs
├── file_system_registry.rs
├── async_file_system_registry.rs
├── file_system_provider.rs
├── async_file_system_provider.rs
├── file_system_spec.rs
├── file_system_registry_error.rs
└── internal/
    ├── mod.rs
    ├── registry_support.rs
    ├── provider_adapter.rs
    ├── validating_file_system_provider.rs
    └── validating_async_file_system_provider.rs
```

同步与异步公开类型分开；共享 selection、validation 和 error aggregation 可以放入私有
helper 类型。共享无状态验证 helper 保持私有自由函数，不暴露为 public API。

## 15. 验证策略

测试至少覆盖：

- resolution 不接受 filesystem/provider/path/URI 不一致；
- public API 不再出现 `Arc<dyn FileSystem>` 或 operation SPI；
- `file_system` clone 保留同一 properties snapshot；
- resolution 的 `Path` 满足 semantics、limits 与 constraints；
- public API 不再出现 `FileResource` / `AsyncFileResource`；
- `ConnectionUri` 的 `Display` / `Debug` 脱敏；
- `FileSystemConfig` 不通过普通 serialization 泄漏 connection secret；
- embedded secret 与同 slot `CredentialRef` 冲突在 provider creation 前失败；
- canonical `Uri` 无 password、credential-like query 或其他 secret；
- 本轮 registry 不产生 configured filesystem cache；
- 若未来启用 cache，inline credential 默认不可缓存；
- 若未来启用 cache，不同 credential identity/version 不复用 configured filesystem，
  rotation/revocation 使旧 entry 失效或不可选；
- 每种 selection precedence 与冲突；
- 每种 fallback failure class；
- ordered aggregated failures 与 decisive failure；
- registry clone 的共享 catalog 行为；
- provider snapshot 不受并发注册影响；
- async await 不持有 registry lock；
- async future 可以 outlive registry/config 参数；
- sync/async concrete resolution 对称；
- registry error 到 `FsError` 的分类、context 和 source 保留。

## 16. 文档与发布验证

CI Cargo 矩阵对默认、仅 `async`、仅 `inventory` 及 `async` 与 `inventory` 同时启用四种组合分别运行 `check`、`test` 和 `doc`。

示例版本来自 Cargo.toml 的正常依赖和 `package.metadata.documentation.dependencies`，不在测试源码重复维护。
README、指南和异步解析附录中的 Rust 代码块是完整程序；六份受检文档包含双语异步附录。
附录中的完整异步程序以 `<!-- registry-example: async -->` 标记，并在最小异步依赖工程中运行。
Markdown runner 检查六份文档：中英文 README、用户指南和异步解析附录。非 `local` 分组中的可执行示例
会自动检查。标记为 `local` 的示例需要 sibling local-provider 工作区，源码 runner 和发布检查器都会跳过；
请针对该工作区手工核对。指南中的短示例使用 `rust,no_run`：会编译但不执行。未知标记和未闭合围栏
必须报错，每个程序有独立工作目录。

先运行 `python3 -m pip install -r requirements.txt` 安装 Python 依赖。使用 Python 3.12+ 和固定 Rust 工具链时，`python3 scripts/check_published_docs.py .`（默认 `candidate` 模式）会打包当前工作区，并通过 crates.io 依赖检查该归档的 Rustdoc 与 Markdown 示例。`--mode published` 则下载最新已发布 registry 归档，检查归档自带的 Rustdoc 与 Markdown，不验证候选文档。当前候选要求 `qubit-fs ^0.5` 和 `qubit-spi ^0.15`，其中 `qubit-fs` 0.5.0 已发布。已发布的 0.8.2 使用 `qubit-fs` 0.3.3，属于不同的可用版本线。缺少版本或依赖来源不符合要求时都会失败，不会回退；拟发布 ref 的 candidate 检查通过后才能发布。

契约回归通过信号控制创建期间的目录修改与异步 Pending，检查未轮询 future 不触发创建、
注册 descriptor 保持快照、身份失败遵守 fallback，以及路径字节数与语义边界。CI 的覆盖率与
机械风格检查不能替代这些语义断言或逐项 Rustdoc 审查。

[English design](file_system_registry_design.md) · [中文用户手册](user_guide.zh_CN.md) ·
[迁移说明](registry_contract_migration.zh_CN.md)
