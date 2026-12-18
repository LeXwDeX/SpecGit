# Repository Guidelines

## 项目事实

SpecGit 2 是 Rust 库和原生 CLI。它管理规格 Issue，汇聚原生 PR/MR，并观察平台状态。
Agent 负责实施和修复。GitHub/GitLab 负责 CI、评审、分支保护、实际合并和常规 Issue 关闭。
Rust 核心、watch 和 hooks 不执行合并、关闭 Issue、删除分支或平台设置管理。

产品版本以 `runtime/Cargo.toml` 为准，并与根 `package.json` 保持一致。
已安装 CLI 的能力以其 `--help` 和 `--schema` 为准。
历史设计文档用于解释设计，不用于证明当前实现或验证结果。

根 Node 工作区是私有工程工具，负责仓库验证。
v1 TypeScript 运行时、Vitest、npm 发布和旧 acceptance controller 已退役。
不要恢复旧命令作为 v2 的开发或交付路径。
当前公开分发渠道仅为 GitHub Releases，提供 Linux x64 与 macOS arm64 两个平台的原生 ZIP、校验清单和签名。
不再发布 Windows 包，CI 也不跑 Windows。源码保留 Windows 兼容代码，但不做 Windows 集成测试。
Windows 用户需自行安装 WSL，在 WSL 内使用 Linux x64 发行包。

## 仓库结构

- `runtime/src/`：类型化库、CLI、Git/平台/宿主适配器。
- `runtime/tests/`：公共接口、架构约束和真实子进程回归测试。
- `runtime/assets/`：随运行时分发的 Skill 和生成指导文本。
- `runtime/schemas/`：声明与报告的 JSON schema。
- `runtime/REFERENCE.md`：原生命令、输入、输出和恢复契约。
- `runtime/distribution/`：原生安装、签名 ZIP 发行及分发验证。
- `runtime/scripts/`：可恢复编译和已安装运行时验证。
- `scripts/`：Node 仓库元数据、文档及工作流安全检查。
- `docs/architecture.md`：模块职责、目标依赖图和修改要求。
- `docs/ci-scope.md`：文档与产品验证范围。

## 二次开发约束

### 模块与接口

- 产品逻辑保持在 Rust 运行时。Node 脚本继续用于工程验证和分发工具。
- 按[架构职责](docs/architecture.md)放置代码。纯规则模块不得依赖文件、网络或进程 I/O。
  Git 交互属于 `project`，平台只读访问属于 `forge_read`，显式原生写入属于 `native_delivery`。
  Issue 与 PR/MR 写入使用各自的能力接口。
- 保持模块依赖无环。修改依赖关系时，同步架构图和 `runtime/tests/architecture.rs`。
  兼容入口优先用别名或 re-export，不复制规则实现。
- `main` 保持为进程入口。业务层传递类型化数据，不解析自己的 JSON 报告。
- 修改 CLI 参数、输入、输出或副作用时，同步命令定义及其生成的帮助和 schema。
  同步受影响的原生参考、schema、分发资产和契约测试。
  普通机器输出保持一份 JSON 文档；hook 和 guard 保持各自协议。
- 不静默破坏公共接口。兼容性变化须在所选 Issue 中说明影响、迁移方式和验收条件。

### 宿主中立

- 新能力先在 CLI 与 Git guard 中实现，零宿主接入即可完整使用。
- 宿主 hooks 只提供提示与上下文，不承载业务规则。
- catalog 是离线能力清单；每个宿主的支持状态与回退以[支持矩阵](docs/supported-tools.md#support-matrix)为唯一维护源。
- 随产品分发的 Skill 与指导文本不出现宿主专属工具名。
- 宿主相关代码只出现在 setup 适配器中。

### 进程、资产与权限

- 外部命令只经 `process::Request` 启动（由 `runtime/tests/architecture.rs` 校验），使用绝对可执行路径、明确工作目录和 argv 参数数组。
  不把远端正文或用户输入拼进 shell 命令。
  保留输入、输出和时间上限；超限、超时或取消后回收所拥有的进程树。
- 本地集成只写所属项目资产和 Git 元数据中的状态。
  刷新、卸载和回滚先核对标记、所有权记录、当前内容及权限；加锁后重新核对。
  使用原子替换和原生事务恢复。刷新覆盖已确认受管的标准正文，保留块外人工编辑、其他 hook 和无关目录；卸载和回滚保留后续编辑。
- 保持读取与写入分离。声明、dry-run、通知和建议不产生写入授权。
  不完整读取、未知能力和过期检查不能作为成功或后续写入的依据。
  事件确认只记录传输收据，不证明用户已读或交付完成。
- 必要的 `unsafe` 限于操作系统进程边界，并说明所有权和安全条件。
  保留 Rust/Clippy 安全 lint，不靠扩大超时或跳过测试掩盖缺陷。

### 回归与指导文本

- 为行为变化补充能复现真实场景的回归测试。平台协议 fixture 不得只复述适配器实现。
  涉及安装、进程或宿主接口时，验证实际入口及相关失败恢复路径。
- 使用锁文件和固定工具链。依赖、版本或发行格式变化须同步受影响的元数据和验证。
- SpecGit 标记块由 init/setup 管理。手工项目约束放在标记块之外。
  修改生成指导时更新对应源码、`runtime/assets/` 和测试，保持生成文本简短。

## 验证要求

SpecGit 对通用项目强烈建议行为变更采用 TDD、PR 后跟进 Actions/CI，不把它们设为通用门禁。
本仓库仍执行以下明确约定的验证和发布检查。

README、Wiki、普通文档和手工项目指导采用[文档短路径](docs/ci-scope.md#documentation-short-path)：
评审相关内容，并运行 `node scripts/ci-metadata-check.mjs`。
仅在缺少依赖时运行 `pnpm install --frozen-lockfile --ignore-scripts`，不需要 Rust 重建。

可执行工作流、随运行时分发的参考、schema、模板和脚本属于产品输入，即使用 Markdown 编写。
未知路径按产品验证处理；不得用忽略规则缩小验证范围。
产品修改使用 `runtime/rust-toolchain.toml` 固定的工具链，并运行：

```sh
pnpm install --frozen-lockfile --ignore-scripts
pnpm test
node scripts/ci-metadata-check.mjs
cd runtime
cargo fmt --all --check
cargo clippy --locked --all-targets --features test-fixtures -- -D warnings
cargo clippy --locked --all-targets --features test-fixtures --target x86_64-pc-windows-msvc -- -D warnings
cargo test --locked --all-targets --features test-fixtures
```

Windows 交叉 clippy 只在本地运行，不链接、不执行，用于保持 Windows 兼容代码可编译。
缺少目标标准库时先运行 `rustup target add x86_64-pc-windows-msvc`。

安装或发行变更还须执行相关原生分发测试。
PR 事件只运行 Linux 矩阵；main push、merge group、手动运行与 release 构建
保留 Linux x64、macOS arm64 两平台的源码和已安装入口验证。
`Required verification` 汇总适用检查；`SpecGit Acceptance` 要求其成功且 PR 已 ready、目标为 main。
本地编译、旧 head 或其他平台的成功不替代当前 head 的适用验证。
所有仓库和 worktree 共用一个用户级 SpecGit CLI，不安装项目内的操作用 CLI。
隔离构建和安装验证产物仅用于测试，不替换共享 PATH 入口。

发布是独立阶段，使用手动触发且仅面向 main 的签名 GitHub Release 流程。
发布验证与开发 CI 各有范围，不能互相替代。
具体要求见[CI 范围](docs/ci-scope.md)和[原生发行流程](runtime/distribution/README.md)。

### PR 的 CI 触发与完成判定

- 打开 PR 和推送新提交不触发 CI；CI 由 `ready_for_review`、main push、merge group 和手动运行触发。
- PR 一律先开草稿。实现与本地验证完成后执行 `gh pr ready <N>`，由 `ready_for_review` 跑一次完整 CI。
- 不用 `workflow_dispatch` 代替：手动运行的结果不计入 PR 的必需检查 `SpecGit Acceptance`，PR 会一直是 `BLOCKED`。
- 已是 ready 的 PR 需要重跑时，先 `gh pr ready <N> --undo`，再 `gh pr ready <N>`。
- 交付完成以 `gh pr view <N> --json mergeStateStatus` 为准：只有 `CLEAN` 才算完成，或者只差人工评审。
  CI 通过或者没收到失败通知，都不算完成。



<!-- specgit:project:v2:start -->
## SpecGit 2

Read project-root `.agents/skills/specgit-native/SKILL.md` before work; if missing, initialize with the shared `specgit init` CLI or restore an existing integration with `specgit setup` ([installation](https://github.com/LeXwDeX/SpecGit/blob/main/docs/agent-install.md)).
<!-- specgit:project:v2:end -->
