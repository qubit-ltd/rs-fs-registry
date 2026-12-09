# Registry 合约迁移说明

本文面向采用当前 filesystem facade/SPI 合约的应用和 provider 作者：
0.8.3 源码候选中的 filesystem facade/SPI 合约，依赖 `qubit-fs` 0.4、
`qubit-fs-local` 0.12 与 `qubit-spi` 0.14。兼容的历史已发布组合为 registry 0.8.2、
`qubit-fs` 0.3.3 与 `qubit-fs-local` 0.11.2。
本文说明这些已实现合约的可观察行为，补充[中文用户手册](user_guide.zh_CN.md)，
重点说明错误、快照、fallback、canonical URI 与 scheme selection 的兼容边界；
本文不引入新的公开 API，也不改变 selection/fallback 语义。

要安装历史组合，请对各包使用精确版本约束，并保留 local provider 的 `registry` feature：

```bash
cargo add qubit-fs@=0.3.3 qubit-fs-registry@=0.8.2
cargo add qubit-fs-local@=0.11.2 --features registry
```

候选示例使用 sibling 源码工作区。普通源码工作流检查当前 checkout；手动的已发布消费工作流
检查最新发布归档及其中随包提供的 Markdown。

## 1. 凭据来源冲突

同一个 credential slot 不能同时由 URI 中的 embedded credential 和
`CredentialRef` 提供。registry 在调用 provider 之前检查这一不变量，并返回：

```text
FileSystemRegistryError::CredentialSourceConflict
```

`reason_code()` 固定返回 `credential_source_conflict`。它只表达冲突类别，不包含 URI、credential
reference 或 secret；此变体的 `Error::source()` 为 `None`。迁移时应按变体或
reason code 处理，而不要依赖旧版 `InvalidConfiguration.message` 的文字内容。

`CredentialRef` 仍然只是 provider 可识别的外部来源引用，不能保存 token、password、
private key 或其他 secret。

在标准 URI 策略下，只有检查完整且不存在其他敏感成分时，仅用户名的 userinfo 才可与外部引用并存。
显式 URI 策略可以将用户名分类为敏感；检查无效或不完整时，会保守地按包含 secret 处理。

## 2. 安全诊断与错误链

`FileSystemRegistryError` 的 `Display` 和 `Debug` 只生成安全诊断：

- 不递归展开 provider 的 typed `source()`；
- 不把内部 `message` 当作未经处理的普通文本输出，message 按敏感字段交给 redactor；
- 保留有限的 selector、provider identity 和稳定 reason code 上下文；
- 需要程序化处理因果链时，调用方显式使用 `Error::source()`。

registry 格式化每次使用 `qubit_redact::Redactor::standard()` 的不可变内置策略快照。
它不读取，也不跟随之后替换的进程级 application-default redactor。应用不能通过替换
全局默认 redactor 改变 registry error 的 `Display`/`Debug` 行为；需要更严格的展示时，
调用方应在自己的输出边界使用合适的 redactor。

## 3. default resolution 的原子快照

registry clone 共享 provider catalog 和默认 selection。default resolution 会在同一个
catalog read snapshot 中读取 default selection 并复制对应的候选 provider handle，随后
在释放锁后创建 provider。一次 resolution 不会把旧 selection 与新注册表中的候选集合
拼在一起。

因此，注册 provider 或调用 `set_default_selection` 只影响之后取得的快照；已经取得的
同步或异步 snapshot 保留自己的候选集合，即使 registry 被 clone、修改或 drop 也可以
继续完成。若需要观察新注册或新默认值，必须重新调用 resolution 入口。

## 4. provider failure 与 fallback

provider 在创建阶段返回的叶失败按 `ProviderFailureKind` 分类：

| 分类 | 含义 | 默认 `OnAbsence` 是否继续 |
| --- | --- | --- |
| `Unsupported` | provider 不支持当前请求 | 是 |
| `Unavailable` | provider 或运行环境不可用 | 是 |
| `InvalidConfiguration` | provider-specific 配置无效 | 否 |
| `InitializationFailed` | 接受请求后初始化失败 | 否 |

`FallbackPolicy::Never` 在第一个叶失败后停止，`OnAbsence` 只在前两类 absence
失败后继续，`OnAnyError` 在所有叶失败后继续。named selection 只有一个候选，永远
不会 fallback。fallback 终止时，`ProviderCreationError` 按实际调用顺序保留 attempts，
最后一次实际调用是 decisive attempt。

provider 尚未被调用前的 `UnknownProviders`、`NoCandidates` 或 `EmptyRegistry` 属于
selection/resolution error，不属于 provider failure，也不会生成虚假的 provider
attempt。迁移时应根据分类和 selection policy 决定是否重试，不能仅按错误字符串判断。

## 5. canonical URI 的作用域

`FileSystemResolution` 中的 canonical URI 是选中 provider 为本次 resolution 生成的
无凭据安全定位结果。它与作为连接输入的 `ConnectionUri` 具有不同生命周期和用途：

- provider 负责建立 URI 与 decoded `Path` 的 provider-specific 关系；
- 只有标准 URI 策略下的完整检查确认不存在其他敏感成分时，canonical URI 才可保留仅含用户名的
  userinfo；显式策略将用户名分类为敏感时也不能保留。canonical URI 不含 password、credential-like
  query 或其他 secret；
- 构造 canonical URI 时，`Uri::parse` 使用标准敏感度策略；如需应用额外分类，可显式传入
  `Uri::parse_with_policy`，标准策略始终是不可削弱的底线。provider 必须移除只有自身 URI 格式才能识别的敏感字段；
- `FileSystemResolution::try_new` 校验 decoded path 的约束、语义和 limits，并要求 canonical URI scheme
  属于返回 filesystem facade 声明的 schemes；
- authority、path 的规范化以及 capability 语义仍由 provider 定义；
- canonical URI 不是所有 provider 通用的 URI 规范化，也不是跨 provider 的全局 identity。

它可以用于当前 resolution 的安全标识和日志关联，但不能反向恢复原始 connection
文本，也不能单独作为带凭据配置或未来 configured-filesystem cache 的充分 key。

## 6. scheme-derived selection 的语法

`resolve_config` 没有显式 selection 时，读取已经解析的 URI scheme，并将它作为
`ProviderSelection::named` 的输入。selector parser 会先去除首尾空白并将 ASCII
字母转为小写，然后要求：

- 非空；
- 只含 ASCII 字符；
- 首尾是 ASCII 字母或数字；
- 中间字符只允许 ASCII 小写字母、数字、`-`、`_`、`.`、`+`。

因此 `/`、`:`、空白、非 ASCII 字符和其他标点不能作为 selector 语法的一部分。只有
scheme component 参与 selection；authority、userinfo、query 和原始 URI 文本不会被
拼接或重新解析为 selector。输入不符合语法时，错误发生在 provider 创建前。

## 7. 迁移检查表

1. 将 embedded credential 与 `CredentialRef` 冲突改为检查
   `CredentialSourceConflict` 和 `reason_code()`。
2. 处理 registry 变更时使用当前的 `RegistryMutation(RegistryMutationError)`。
   如果代码或文档仍引用 `Registration`/`RegistrationError`，应将其对齐到当前名称；
   通过 `reason_code()`（`registry_sealed` 或 `registration_conflict`）区分 registry
   已封存与 descriptor 冲突，不要匹配显示文本。
3. 将日志和用户界面依赖从错误完整文本迁移到 typed error、稳定 reason code 与
   provider failure 分类。
4. 不要假设替换全局 application-default redactor 会改变 registry error 的
   `Display`/`Debug`；在应用自己的输出边界执行额外 redaction。
5. 若修改默认 selection 或 provider 注册，重新取得 resolution 以获得新的原子快照。
6. 将 scheme-derived selection 限制在上述 selector grammar 内，并避免把 authority、
   userinfo 或 query 当成 selection。
7. 只把 credential-free canonical URI 用作本次 resolution 的安全定位结果，并由
   provider 负责其 URI/path 语义。

## 8. 当前版本与验证

本文描述 registry 0.8 的当前源码候选（0.8.3）：它要求 `qubit-fs ^0.4`、
`qubit-fs-local` 0.12、`qubit-local-files` 0.6.0 和 `qubit-spi` 0.14。当前已发布且
可工作的组合是 registry 0.8.2、`qubit-fs` 0.3.3 与 `qubit-fs-local` 0.11.2。
在标准 URI 策略下，只有检查完整且不存在其他敏感成分时，用户名才可与外部引用共存；显式策略可以
将其分类为敏感。异步方法在返回 future 前完成预检并取得快照；预检错误由 future 返回且不会调用 provider。
只有快照有效时，future 首次轮询才调用 `AsyncServiceProvider::create_configured` 并轮询它创建的 future；
任一操作 panic 都会在该次 poll 传播；
返回身份不符按 InitializationFailed/ProviderContractViolation 分类。空 schemes 不能构造 resolution。
`Uri::parse` 使用标准敏感度策略；额外分类通过 `Uri::parse_with_policy` 显式传入，标准策略始终是底线。
provider 需要先移除自身 URI 格式中特有的敏感字段。

先用 `python3 -m pip install -r requirements.txt` 安装 Python 依赖（Python 3.12+）。
`python3 scripts/check_published_docs.py .` 默认检查当前候选归档和它的 Markdown；
`python3 scripts/check_published_docs.py . --mode published` 则检查 crates.io 最新已发布归档及其自带 Markdown。
当前候选因 crates.io 尚无 `qubit-fs ^0.4` 而无法通过依赖解析。两个 runner 都检查六份文档：中英文 README、
用户指南和异步解析附录。非 `local` 分组中的可执行示例会自动检查，`rust,no_run` 示例只编译、不执行。
标记为 `local` 的示例需要 sibling local-provider 工作区，因此两个 runner 都会跳过，须针对该工作区手工核对。
该版本发布后，还须核验候选依赖图与
local provider 0.12 的兼容性；旧的已发布组合不能证明兼容。候选检查通过后再考虑发布。

历史首发背景：registry 0.8 尚未发布时，local provider 0.11 已依赖
`qubit-fs-registry ^0.8`，而 registry 0.8 的严格检查又要求 local provider 0.11 已发布，
因此当时形成首发闭环。这是历史发布条件；当前候选的阻塞是缺少 `qubit-fs ^0.4` 发布版，
且仍须核验候选 provider 依赖兼容性。该历史背景不改变当前发布要求。

[English](registry_contract_migration.md) · [中文设计](file_system_registry_design.zh_CN.md)
