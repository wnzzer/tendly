//! Running a one-off command the way a terminal in a checkout would.
//!
//! Tendly usually runs as a service (systemd, launchd) whose `PATH` is a short
//! fixed list, and a login shell on many systems resets `PATH` again in
//! `/etc/profile`. Tools the person installed through their own shell config
//! (nvm, pnpm, cargo) are only found once that config has run. So a command is
//! run through the person's shell as a login, interactive shell on Unix, which
//! reads the same profile and rc files their terminal and the worker's shell
//! read. Windows keeps PowerShell (or `cmd.exe` when that is the shell).

use std::path::Path;

/// The shell Tendly runs commands and terminals with.
pub(crate) fn shell() -> String {
    std::env::var("TENDLY_SHELL")
        .ok()
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(tendly_runtime::default_shell)
}

fn shell_name(shell: &str) -> String {
    Path::new(shell)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A process running `command` through `shell`. Only the arguments are set;
/// the caller sets the directory, environment and streams.
pub(crate) fn command(shell: &str, command: &str) -> std::process::Command {
    let mut process = std::process::Command::new(shell);
    process.args(args(shell, command));
    process
}

fn args(shell: &str, command: &str) -> Vec<String> {
    let name = shell_name(shell);
    if cfg!(windows) {
        let name = name.to_ascii_lowercase();
        if name == "cmd.exe" || name == "cmd" {
            return vec!["/C".into(), command.into()];
        }
        return vec!["-Command".into(), command.into()];
    }
    if matches!(name.as_str(), "zsh" | "bash" | "fish") {
        vec!["-l".into(), "-i".into(), "-c".into(), command.into()]
    } else {
        vec!["-c".into(), command.into()]
    }
}

/// Lines an interactive shell prints when it has no terminal to control. They
/// say nothing about the command, so they are left out of what it printed.
pub(crate) fn is_job_control_notice(line: &str) -> bool {
    let line = line.trim();
    let Some((_, rest)) = line.split_once(": ") else {
        return false;
    };
    rest.starts_with("cannot set terminal process group")
        || rest == "no job control in this shell"
        || rest.starts_with("can't access tty; job control turned off")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn unix_shells_run_as_login_interactive_shells() {
        assert_eq!(args("/bin/bash", "true"), ["-l", "-i", "-c", "true"]);
        assert_eq!(args("/usr/bin/zsh", "true"), ["-l", "-i", "-c", "true"]);
        assert_eq!(args("/bin/sh", "true"), ["-c", "true"]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_keeps_powershell_and_cmd() {
        assert_eq!(args("pwsh.exe", "x"), ["-Command", "x"]);
        assert_eq!(args(r"C:\Windows\System32\cmd.exe", "x"), ["/C", "x"]);
    }

    #[test]
    fn job_control_notices_are_recognized() {
        assert!(is_job_control_notice(
            "bash: cannot set terminal process group (-1): Inappropriate ioctl for device"
        ));
        assert!(is_job_control_notice("bash: no job control in this shell"));
        assert!(!is_job_control_notice(
            "error: no job control in this shell?"
        ));
        assert!(!is_job_control_notice("pnpm: command not found"));
    }
}
