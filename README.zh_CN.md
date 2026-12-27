# qubit-fs-registry

[![Rust CI](https://github.com/qubit-ltd/rs-fs-registry/actions/workflows/ci.yml/badge.svg)](https://github.com/qubit-ltd/rs-fs-registry/actions/workflows/ci.yml)
[![Coverage](https://img.shields.io/endpoint?url=https://qubit-ltd.github.io/rs-fs-registry/coverage-badge.json)](https://qubit-ltd.github.io/rs-fs-registry/coverage/)
[![Crates.io](https://img.shields.io/crates/v/qubit-fs-registry.svg?color=blue)](https://crates.io/crates/qubit-fs-registry)
[![Rust](https://img.shields.io/badge/rust-1.100.1+-blue.svg?logo=rust)](https://www.rust-lang.org)
[![License](https://img.shields.io/badge/license-Apache%202.0-blue.svg)](LICENSE)
[![English Document](https://img.shields.io/badge/Document-English-blue.svg)](README.md)

`qubit-fs-registry` 将应用配置交给运行时注册的文件系统提供者。在启动阶段注册提供者后，
应用即可将连接配置解析为文件系统门面、已解码路径和不含凭据的规范 URI，
业务代码直接使用解析结果，无需了解提供者的创建过程。

## 安装

```bash
cargo add qubit-fs@0.4 qubit-fs-registry@0.8
cargo add qubit-fs-local@0.12 --features registry
```

这些命令描述当前 0.8.3 源码候选。由于 `qubit-fs ^0.4` 尚未发布，暂时无法从
crates.io 解析；本工作区中的 local provider 示例需要 sibling 源码工作区。目前已发布且可用的
组合是 registry 0.8.2、`qubit-fs` 0.3.3 和 `qubit-fs-local` 0.11.2。使用精确版本约束
安装这一历史组合，并保留 provider 的 `registry` feature：

```bash
cargo add qubit-fs@=0.3.3 qubit-fs-registry@=0.8.2
cargo add qubit-fs-local@=0.11.2 --features registry
```

候选源码组合使用 sibling 版本：`qubit-fs` 0.4.0、`qubit-fs-local` 0.12、
`qubit-local-files` 0.6.0 和 `qubit-operation` 0.3.1。待 `qubit-fs ^0.4` 发布后，
还需针对该依赖图核验 local provider 兼容性；旧版已发布组合不能证明候选兼容。

默认仅启用同步接口。接入异步提供者时，需要开启 `qubit-fs-registry/async`。
使用 SPI 选择类型时，直接添加 `qubit-spi@0.14`；本 crate 不重新导出这些类型。

## 快速开始

在一个新建的空工作目录中运行下面的完整程序。程序写入 `report.csv`，注册以该目录为根的
提供者，解析文件 URI，再查询并核对报表大小。预期输出为 `file:///report.csv: 22 bytes`。

<!-- registry-example: local -->
```rust
use std::time::Duration;

use qubit_fs::metadata::FileSystemId;
use qubit_fs::path::ConnectionUri;
use qubit_fs_local::LocalCopyResourceLimits;
use qubit_fs_local::LocalDeleteResourceLimits;
use qubit_fs_local::LocalFileSystemProvider;
use qubit_fs_local::LocalListResourceLimits;
use qubit_fs_local::LocalResourcePolicy;
use qubit_fs_registry::FileSystemConfig;
use qubit_fs_registry::FileSystemRegistry;

fn bounded_policy() -> Result<LocalResourcePolicy, Box<dyn std::error::Error>> {
    Ok(LocalResourcePolicy::bounded(
        LocalListResourceLimits::new(16, 10_000, 8_388_608, 32, Duration::from_secs(30))?,
        LocalCopyResourceLimits::new(
            16,
            10_000,
            1_073_741_824,
            32,
            Duration::from_secs(30),
        )?,
        LocalDeleteResourceLimits::new(16, 10_000, 8_388_608, Duration::from_secs(30)),
    ))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::current_dir()?;
    std::fs::write(root.join("report.csv"), b"name,total\nexample,42\n")?;
    let registry = FileSystemRegistry::default();
    registry.register(LocalFileSystemProvider::rooted(
        FileSystemId::new("reports")?, &root, bounded_policy()?,
    )?)?;
    let config = FileSystemConfig::new(ConnectionUri::parse("file:///report.csv")?);
    let resolution = registry.resolve_config(&config)?;
    let metadata = resolution.file_system().stat(resolution.path())?;
    assert_eq!(metadata.len(), Some(22));
    assert_eq!(resolution.canonical_uri().as_str(), "file:///report.csv");
    println!("{}: {} bytes", resolution.canonical_uri(), metadata.len().unwrap());
    Ok(())
}
```

## 为什么需要这个项目

应用通常用连接 URI 配置文件访问，并在不同部署环境中选用不同后端。若业务代码直接调用
某个具体提供者的工厂，就会与后端的注册方式和 URI 规则紧耦合。`qubit-fs-registry`
承担装配边界：启动阶段注册提供者，之后传入 `FileSystemConfig` 或 `ConnectionUri`，
即可得到经过校验的文件系统、已解码路径和不含凭据的规范 URI。选择与回退复用
`qubit-spi`，不必重复实现服务目录。

本 crate 不实现存储操作，也不解析凭据秘密。可选的 `inventory` feature 在启动时发现
已经链接的 provider 工厂；默认 feature 仍使用显式注册。

## 提供的能力

- 同步与异步注册表；克隆共享目录，每次解析持有自己的候选快照。
- 完整配置：连接 URI、选择规则、非敏感选项与元数据，以及外部凭据引用。
- 经过校验的文件系统、路径和规范 URI，以及可按类型处理的选择与创建错误。

`resolve_config` 使用配置中的选择规则，缺省时使用 URI 协议；只有 `resolve_default_config`
使用注册表默认值。选择规则冲突，或内嵌秘密与外部凭据引用并存时，会在创建提供者之前报错。
`CredentialRef` 仅标识凭据来源，不能存放秘密值。

凭据检测使用 `ConnectionUri` 解析时捕获的脱敏策略快照，并始终应用标准敏感度下限。
在标准 URI 策略下，只有检查完整且不存在其他敏感成分时，仅用户名的 userinfo
（例如 `s3://reports-user@bucket/key`）才可与外部引用并存。显式 URI 策略可以将用户名分类为敏感；
检测无效或无法完成时，会保守地按包含秘密处理。metadata 键按标准敏感度策略校验，值仍会保留且只能通过显式读取访问。
Provider 必须在返回规范 URI 前移除 provider 自身策略识别出的敏感字段；registry 不会替它推断这些字段。
构造规范 URI 时，`Uri::parse` 使用标准 URI 策略；如需更严格的分类，可将策略显式传给
`Uri::parse_with_policy`。`ConnectionUri` 也可通过 `ConnectionUri::parse_with_policy` 捕获显式策略。
标准敏感度策略始终是不可削弱的底线。

解析会校验已声明的 path 属性，并检查规范 URI 的 scheme 是否由返回的 filesystem facade 声明；
它不会证明目标文件存在，也不会重新推导 provider 特有的 URI 与 path 对应关系。URI 解码和存储操作由
provider 负责。规范 URI 的含义取决于返回的文件系统，不能单独作为跨 provider 身份或缓存键。

错误的 `Display`/`Debug` 使用不可变的 `Redactor::standard()` 策略，不递归格式化提供者错误源。
程序应使用 `reason_code()` 和类型化错误进行判断；替换应用默认脱敏器不会改变这里的策略。

## 延伸阅读

- [中文用户手册](doc/user_guide.zh_CN.md) · [English user guide](doc/user_guide.md)
- [中文设计](doc/file_system_registry_design.zh_CN.md) · [Design](doc/file_system_registry_design.md)
- [中文迁移说明](doc/registry_contract_migration.zh_CN.md) · [Migration](doc/registry_contract_migration.md)
- [API 文档](https://docs.rs/qubit-fs-registry) · [English README](README.md)

## 测试

CI 检查四种 feature 组合：默认组合、仅 `async`、仅 `inventory`，以及 `async` 与 `inventory` 同时启用。

```bash
# 使用默认 feature 集运行测试
cargo test

# 使用项目声明的全部 feature 运行测试
cargo test --all-features

# 运行项目 CI 检查
./.infra/bin/ci-check.sh

# 检查代码覆盖率
./.infra/bin/coverage.sh

# 发布前验证文档使用已发布的依赖
python3 -m pip install -r requirements.txt
python3 scripts/check_published_docs.py .

# 检查最新已发布 registry 归档及其随包 Markdown
python3 scripts/check_published_docs.py . --mode published
```

检查器要求 Python 3.12+、`requirements.txt` 中的 Python 包，以及
`rust-toolchain.toml` 指定的 Rust 工具链。默认 `candidate` 模式会打包当前工作区，
在归档上运行默认和全部 feature 的 Rustdoc 测试，并执行随包 Markdown 中非 `local` 分组的可执行示例，
包括两份异步解析附录中的示例。应针对准备发布的同一源码状态运行。`published` 模式则从 crates.io
下载最新 registry 归档并检查该归档自带的 Rustdoc 与 Markdown，不会验证当前候选的 Markdown。
Markdown runner 检查六份随包文档：中英文 README、用户手册和异步解析附录。非 `local` 的可执行示例会自动检查；
`rust,no_run` 示例只编译、不执行；`local` 示例会被跳过，须手工核对。两种模式都只从 crates.io
解析依赖，缺少发布版本时不会回退到本地源码。

标记为 `local` 的 Markdown 示例依赖 sibling local-provider 工作区，因此源码示例 runner
和发布检查器都会跳过这些示例。请针对该工作区手工核对；自动检查覆盖其余非 `local` 分组。

已发布的 0.8.2 可与 `qubit-fs` 0.3.3 和 `qubit-fs-local` 0.11.2 配合使用。当前
0.8.3 源码候选改为要求 `qubit-fs ^0.4`，但 crates.io 尚无匹配版本，因此 candidate
模式目前会在依赖解析阶段失败。兼容的 `qubit-fs` 0.4 发布且候选依赖图就绪后，还须核验
`qubit-fs-local` 0.12 与该候选依赖图的兼容性；不能从旧版已发布组合推定兼容。发布前必须
解决并验证这一缺失前置条件。

只有在兼容的 `qubit-fs ^0.4` 和候选 provider 依赖关系均已核验后，才对准备发布的源码运行
candidate 检查。要检查最新已发布 registry 消费情况，使用
`python3 scripts/check_published_docs.py . --mode published`。该模式验证已发布归档及归档
自带的示例，不替代发布候选检查。完整流程见
[中文用户手册的“发布文档检查”章节](doc/user_guide.zh_CN.md#发布文档检查)。

## 许可证

Copyright (c) 2025 - 2026. Haixing Hu. All rights reserved.

本项目基于 Apache License 2.0 授权。完整许可证文本请参阅
[LICENSE](LICENSE)。

## 贡献

欢迎贡献。请遵循 Rust API 指南，及时更新公共 API 文档与测试，并在提交
Pull Request 前运行 `./.infra/bin/align-ci.sh`格式化代码，运行`./.infra/bin/ci-check.sh`对齐CI要求。

## 作者

**Haixing Hu** - *Qubit Co. Ltd.*

仓库地址：[https://github.com/qubit-ltd/rs-fs-registry](https://github.com/qubit-ltd/rs-fs-registry)
