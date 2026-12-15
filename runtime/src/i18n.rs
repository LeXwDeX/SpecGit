//! Presentation changes prose only; machine codes, identifiers and keys are stable.
use crate::{
    declaration::Language,
    diagnostic::{Code, Diagnostic, REQUEST_LIFECYCLE_OPERATION},
    report::Report,
};
pub fn diagnostic(d: &mut Diagnostic, language: Language) {
    if language != Language::Zh {
        return;
    }
    if let Some((recorded, current)) = d.receipt_root_conflict_roots() {
        // Quote exactly as the English message does (JSON), not Rust Debug.
        let quote =
            |root: &str| serde_json::to_string(root).expect("strings are JSON serializable");
        d.message = format!(
            "项目集成收据记录的根目录与当前不一致：记录为 {}，当前为 {}。",
            quote(&recorded),
            quote(&current)
        );
        d.remedy = "未修改任何文件。若当前目录确为所记录项目的完整副本，先运行 `specgit setup --claim-root --dry-run` 预览认领，再用 `specgit setup --claim-root --expect <preview_sha256>` 应用；否则请保留收据和文件。".into();
        return;
    }
    let (message, remedy) = match d.code {
        Code::InvalidInput | Code::InputLimit => (
            "输入不符合命令或配置约束。",
            "检查字段、类型、重复键、模板选择和大小范围，然后重试。",
        ),
        Code::ConfirmationRequired => (
            "需要明确选择可用的处理方式。",
            "查看能力报告，根据现有授权选择手动观察，或配置原生能力后重查。",
        ),
        Code::EvidenceRejected => (
            "当前原生证据尚未满足交付条件。",
            "修复报告中的阻塞项后重新检查。",
        ),
        Code::MigrationRequired => (
            "检测到旧版项目声明，需要明确迁移。",
            "使用旧版 CLI，或执行迁移操作；不要直接覆盖现有配置。",
        ),
        Code::AuthenticationFailed => (
            "所选原生 CLI 会话未通过身份验证。",
            "通过 gh auth login 或 glab auth login 登录所选主机后重试。",
        ),
        Code::PermissionDenied => (
            "当前会话没有读取或修改该资源的权限。",
            "检查原生平台上该操作的权限；不要把缺少证据视为通过。",
        ),
        Code::AmbiguousNotFound => (
            "资源不存在或当前会话无权访问。",
            "先核对项目身份和访问权限，再判断资源是否缺失。",
        ),
        Code::RateLimited => (
            "API 限流使当前读取暂不可用。",
            "等待原生限流窗口恢复后重试。",
        ),
        Code::NetworkFailed | Code::Timeout => (
            "网络连接或请求超时使当前证据不可用。",
            "检查网络连接和原生 CLI 的 TLS 配置，然后重试。",
        ),
        Code::IdentityMismatch | Code::ConcurrentEdit => (
            "项目身份、配置或文件在检查后发生变化。",
            "保留当前内容，重新检查后再明确执行操作。",
        ),
        Code::OwnershipConflict | Code::UnsafePath | Code::RollbackConflict => (
            "无法证明文件归属或安全恢复条件。",
            "保留用户修改和事务备份，检查路径、权限和恢复记录。",
        ),
        Code::LockBusy => ("另一个事务持有文件锁。", "等待当前事务结束后重试。"),
        Code::UnsupportedOperation if d.operation == REQUEST_LIFECYCLE_OPERATION => (
            "原生请求处于短暂过渡状态，尚未确认合并或关闭。",
            "在限定观察期内刷新该请求；状态稳定前不要创建、标记就绪、更新或退役。",
        ),
        Code::MissingExecutable | Code::UnsupportedOperation | Code::UnsupportedProvider => (
            "当前原生命令缺失或不支持所需操作。",
            "检查所选 Git、gh 或 glab 版本，并通过 doctor 重新验证。",
        ),
        Code::MissingProject => (
            "当前目录不是可用的 Git 工作区。",
            "切换到项目工作区；账号探测可使用 account-only。",
        ),
        Code::AmbiguousRemote | Code::AmbiguousRequest => (
            "存在多个候选远端或请求，无法确定唯一关联。",
            "明确选择所需远端或整理请求关联后重试。",
        ),
        Code::Cancelled => ("操作已中断。", "准备好后明确重试。"),
        Code::MalformedResponse | Code::OutputLimit => (
            "原生证据不完整、格式无效或超出读取范围。",
            "检查原生平台响应；缺失和未经检查的证据不能视为通过。",
        ),
        Code::ProcessFailed | Code::IoFailed => (
            "原生命令或本地文件操作失败。",
            "通过原生 CLI 或本地文件权限定位原因；保留现有内容。",
        ),
    };
    d.message = message.into();
    d.remedy = remedy.into();
}
pub fn report(report: &mut Report, language: Language) {
    for d in &mut report.diagnostics {
        diagnostic(d, language);
    }
    if let Some(probes) = report
        .evidence
        .get_mut("probes")
        .and_then(serde_json::Value::as_array_mut)
    {
        for probe in probes {
            if let Some(value) = probe.get_mut("diagnostic")
                && let Ok(mut d) = serde_json::from_value::<Diagnostic>(value.clone())
            {
                diagnostic(&mut d, language);
                if let Ok(v) = serde_json::to_value(d) {
                    *value = v;
                }
            }
        }
    }
    if let Some(checks) = report
        .evidence
        .get_mut("checks")
        .and_then(serde_json::Value::as_array_mut)
    {
        for check in checks {
            let parsed = check
                .get("diagnostic")
                .cloned()
                .and_then(|value| serde_json::from_value::<Diagnostic>(value).ok());
            if let Some(mut d) = parsed {
                diagnostic(&mut d, language);
                if let Ok(value) = serde_json::to_value(&d)
                    && let Some(fields) = check.as_object_mut()
                {
                    fields.insert("diagnostic".into(), value);
                    fields.insert("reason".into(), serde_json::Value::String(d.message));
                    fields.insert("next_step".into(), serde_json::Value::String(d.remedy));
                }
            }
        }
    }
}
