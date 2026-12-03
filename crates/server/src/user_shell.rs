//! Running a one-off command the way a terminal in a checkout would.
//!
//! Tendly usually runs as a service (systemd, launchd) whose `PATH` is a short
//! fixed list, and a login shell on many systems resets `PATH` again in
//! `/etc/profile`. Tools the person installed through their own shell config
//! (nvm, pnpm, cargo) are only found once that config has run. So a command is
//! run through the person's shell as a login, interactive shell on Unix, which
//! reads the same profile and rc files their terminal and the worker's shell
//! read. Windows keeps PowerShell (or `cmd.exe` when that is the shell).

use std::path::{Path, PathBuf};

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

/// The package manager a project pins through corepack (`"packageManager":
/// "pnpm@10.1.0"` in its `package.json`), when it is one corepack provides.
#[cfg(unix)]
pub(crate) fn pinned_package_manager(checkout: &Path) -> Option<&'static str> {
    let text = std::fs::read_to_string(checkout.join("package.json")).ok()?;
    let manifest: serde_json::Value = serde_json::from_str(&text).ok()?;
    let pinned = manifest.get("packageManager")?.as_str()?;
    let name = pinned.split('@').next()?.trim();
    ["pnpm", "yarn"].into_iter().find(|known| *known == name)
}

/// A directory holding a `name` that runs `corepack name`, for a project that
/// pins its package manager through corepack on a machine where nobody ran
/// `corepack enable`. The person's agents reach it the same way (`corepack
/// pnpm`); a command written as plain `pnpm` should too.
#[cfg(unix)]
pub(crate) fn corepack_shims(state_dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let dir = state_dir.join("corepack-shims");
    std::fs::create_dir_all(&dir)?;
    let shim = dir.join(name);
    let script =
        format!("#!/bin/sh\nCOREPACK_ENABLE_DOWNLOAD_PROMPT=0 exec corepack {name} \"$@\"\n");
    if std::fs::read_to_string(&shim).ok().as_deref() != Some(script.as_str()) {
        let temporary = dir.join(format!(".{name}.{}", std::process::id()));
        std::fs::write(&temporary, &script)?;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o755))?;
        std::fs::rename(&temporary, &shim)?;
    }
    Ok(dir)
}

/// Shell code that adds `dirs` to the end of `PATH`, run before the command
/// and after the shell's own profile, which may have replaced `PATH`. At the
/// end, so a real install the profile found still comes first.
pub(crate) fn append_path(shell: &str, dirs: &[PathBuf]) -> String {
    if dirs.is_empty() || cfg!(windows) {
        return String::new();
    }
    let quoted: Vec<String> = dirs
        .iter()
        .map(|dir| format!("'{}'", dir.to_string_lossy().replace('\'', r"'\''")))
        .collect();
    if shell_name(shell) == "fish" {
        let quoted: Vec<String> = dirs
            .iter()
            .map(|dir| {
                format!(
                    "'{}'",
                    dir.to_string_lossy()
                        .replace('\\', r"\\")
                        .replace('\'', r"\'")
                )
            })
            .collect();
        return format!("set -gx PATH $PATH {}; ", quoted.join(" "));
    }
    format!(
        "PATH=\"${{PATH:+$PATH:}}\"{}; export PATH; ",
        quoted.join("\":\"")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tendly-shell-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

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

    #[cfg(unix)]
    #[test]
    fn pinned_package_manager_reads_package_json() {
        let dir = scratch();
        assert_eq!(pinned_package_manager(&dir), None);
        std::fs::write(
            dir.join("package.json"),
            r#"{"packageManager":"pnpm@10.30.3"}"#,
        )
        .unwrap();
        assert_eq!(pinned_package_manager(&dir), Some("pnpm"));
        std::fs::write(
            dir.join("package.json"),
            r#"{"packageManager":"npm@10.0.0"}"#,
        )
        .unwrap();
        assert_eq!(pinned_package_manager(&dir), None);
    }

    #[cfg(unix)]
    #[test]
    fn appended_dirs_reach_the_command_after_a_profile_resets_path() {
        let dir = scratch();
        let shims = corepack_shims(&dir, "pnpm").unwrap();
        assert!(shims.join("pnpm").is_file());
        let prelude = append_path("/bin/sh", std::slice::from_ref(&shims));
        let output = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                &format!("PATH=/usr/bin:/bin; {prelude}command -v pnpm"),
            ])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            shims.join("pnpm").to_string_lossy()
        );
    }
}
