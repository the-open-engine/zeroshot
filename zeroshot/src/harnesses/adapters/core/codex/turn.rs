pub(super) struct CodexTurnProcess {
    pub(super) process: super::process::CodexProcess,
    pub(super) native_redactions: Vec<String>,
}

pub(super) enum CodexTurnProcessOpen {
    Ready(CodexTurnProcess),
    ProviderFailure(String),
}
