//! 共享进程沙箱 helper 的宿主兼容层；实现位于 `agent_infra::sandbox`，供脚本、终端与 hook 复用。

pub(crate) use agent_infra::sandbox::{
    apply_environment, environment, sandbox_profile, ProcessGroupGuard, RunDirectory, SANDBOX_EXEC,
};
