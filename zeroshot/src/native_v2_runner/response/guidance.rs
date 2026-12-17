use super::NodeResponseContract;

const WORKSPACE_GUIDANCE: &str = "Runtime-owned workspace guidance:\n\
    Other nodes may run concurrently. Check for compatible tools, dependencies, build outputs, \
    and images before downloading, installing, or rebuilding. Reuse them when they match the \
    current inputs.\n\n\
    When available, use `$ZEROSHOT_TOOLS` for reusable files outside the workspace, including \
    standalone libraries, SDKs, downloaded assets, and build caches. Put standalone executables \
    in `$ZEROSHOT_TOOLS/bin`. Otherwise, use an executable user path such as `$HOME/.local/bin`. \
    Avoid installing executables in `/tmp`, which may be `noexec`.\n\n\
    Use separate paths for different tool versions. Share writable caches only when the tool \
    supports concurrent access. Keep reviewed material in the workspace. Store generated files \
    needed after checkpoint restore in the workspace too, using verified Git-ignored paths in \
    Git checkouts.\n\n\
    Check resource usage before heavy work and limit parallelism. If resources run low, remove \
    your own obsolete, reproducible outputs and retry with lower resource settings. Preserve \
    files and services other nodes need.\n";

pub(super) fn runtime_guidance(response: &NodeResponseContract) -> String {
    let role = match response {
        NodeResponseContract::Verifier { .. } => {
            "Runtime-owned verifier guidance:\n\
             Follow the authored instructions for scope and verdict. When setup is missing or \
             broken, fix it and run the checks. Install prerequisites, rebuild artifacts, or \
             start test services as needed. Use separate paths or service instances when a fix \
             could interfere with another node. Keep reviewed material intact.\n"
        }
        NodeResponseContract::Worker { .. } => {
            "Runtime-owned worker guidance:\n\
             Follow the repository's documented setup using its manifests and lockfiles. Confirm \
             setup succeeds and leave dependencies where the repository expects them. Prepare \
             the builds and other prerequisites downstream nodes need. Provide their paths, \
             relevant settings, and source state.\n"
        }
    };
    format!("{WORKSPACE_GUIDANCE}{role}")
}
