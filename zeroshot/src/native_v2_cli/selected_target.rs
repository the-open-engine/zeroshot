/// Read target selection from the installed CLI's parser, including option values and `--`.
pub fn selected_target(command: &super::NativeV2CliCommand) -> Option<&str> {
    use super::{
        NativeV2CliCommand as Command, RunCheckpointsCommand, RunHistoryCommand, RunLogsCommand,
        RunResumeCommand, RunVectorsCommand, RunWatchCommand,
    };
    match command {
        Command::Run(run) => run.target.as_deref(),
        Command::List { target, .. }
        | Command::Ui { target, .. }
        | Command::InboxList { target, .. }
        | Command::ResumeDue { target, .. } => target.as_deref(),
        Command::Status(run)
        | Command::ForceStop(run)
        | Command::Suspend(run)
        | Command::DiscardWorkspace(run)
        | Command::InboxShow(run, _)
        | Command::Attach { run, .. }
        | Command::Steer { run, .. }
        | Command::Answer { run, .. }
        | Command::Vector { run, .. }
        | Command::History(RunHistoryCommand { run, .. })
        | Command::Watch(RunWatchCommand { run, .. })
        | Command::Logs(RunLogsCommand { run, .. })
        | Command::Vectors(RunVectorsCommand { run, .. })
        | Command::Checkpoints(RunCheckpointsCommand { run, .. })
        | Command::Resume(RunResumeCommand { run, .. }) => run.target.as_deref(),
        _ => selected_resource_target(command),
    }
}

fn selected_resource_target(command: &super::NativeV2CliCommand) -> Option<&str> {
    use super::NativeV2CliCommand as Command;
    match command {
        Command::File(command) => command.target.as_deref(),
        Command::ConnectionList(route) | Command::ConnectionDelete { route, .. } => {
            route.target.as_deref()
        }
        Command::ConnectionSet(command) => command.route.target.as_deref(),
        Command::ProfileList(route)
        | Command::ProfileShow { route, .. }
        | Command::ProfileRemove { route, .. }
        | Command::ProfileDefault { route, .. } => route.target.as_deref(),
        Command::ProfileSet(command) => command.route.target.as_deref(),
        _ => selected_stack_target(command),
    }
}

fn selected_stack_target(command: &super::NativeV2CliCommand) -> Option<&str> {
    use super::NativeV2CliCommand as Command;
    match command {
        Command::StackSubmit(command) => Some(&command.target),
        Command::StackStatus(command)
        | Command::StackWatch(command)
        | Command::StackForceStop(command) => Some(&command.target),
        Command::ExportWorkspace(command) => Some(&command.target),
        Command::TargetSizes { name, .. } => Some(name),
        _ => None,
    }
}
