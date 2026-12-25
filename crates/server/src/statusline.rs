//! `tendly statusline-capture`: the status line command of the Claude Code
//! sessions Tendly launches with usage capture on (native_config.rs).
//!
//! Claude Code hands it a documented JSON payload on stdin that includes
//! `rate_limits` for a subscription account. It is stored beside the session's
//! configuration, so the account page can show official usage when asked to.
//! It reads no credentials and makes no request. A status line the account
//! already had is run with the same payload and prints as it always did.
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub const COMMAND: &str = "statusline-capture";
/// The account's own status line command, for the capture to run.
pub const DELEGATE: &str = "TENDLY_STATUSLINE_DELEGATE";
const MAX_PAYLOAD: u64 = 256 * 1024;

/// Never fails: a capture that goes wrong must not break the status line.
pub fn run() {
    let mut payload = Vec::new();
    let _ = std::io::stdin().take(MAX_PAYLOAD).read_to_end(&mut payload);
    if let Some(home) = home() {
        let _ = store(&home.join("tendly"), &payload);
    }
    if let Ok(command) = env::var(DELEGATE)
        && !command.trim().is_empty()
    {
        let _ = delegate(&command, payload);
    }
}

fn home() -> Option<PathBuf> {
    crate::native_config::claude_config_home(env::var("CLAUDE_CONFIG_DIR").ok().as_deref())
}

fn store(directory: &Path, payload: &[u8]) -> std::io::Result<()> {
    let Ok(Value::Object(mut payload)) = serde_json::from_slice(payload) else {
        return Ok(());
    };
    payload.insert("captured_at".into(), json!(chrono::Utc::now().timestamp()));
    fs::create_dir_all(directory)?;
    // Under a temporary name first, so a reader never sees part of a file.
    let temporary = directory.join(format!("statusline.{}.tmp", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(&temporary)?
        .write_all(Value::Object(payload).to_string().as_bytes())?;
    fs::rename(temporary, directory.join("statusline.json"))
}

fn delegate(command: &str, payload: Vec<u8>) -> std::io::Result<()> {
    #[cfg(unix)]
    let mut shell = Command::new("/bin/sh");
    #[cfg(unix)]
    shell.args(["-c", command]);
    #[cfg(windows)]
    let mut shell = Command::new("cmd.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        shell.raw_arg(format!("/d /s /c \"{command}\""));
    }
    let mut child = shell.stdin(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    // On a thread: a command that never reads its input must not hold this up.
    if let Some(mut input) = child.stdin.take() {
        std::thread::spawn(move || input.write_all(&payload));
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait()?.is_none() {
        if Instant::now() > deadline {
            child.kill()?;
            child.wait()?;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_capture_is_private_stamped_and_replaces_only_with_a_whole_payload() {
        let directory = env::temp_dir().join(format!("tendly-statusline-{}", uuid::Uuid::new_v4()));
        store(
            &directory,
            br#"{"rate_limits":{"five_hour":{"used_percentage":12}}}"#,
        )
        .unwrap();
        let file = directory.join("statusline.json");
        let stored: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(stored["rate_limits"]["five_hour"]["used_percentage"], 12);
        assert!(stored["captured_at"].as_i64().unwrap() > 1_700_000_000);
        for broken in [&b"not json"[..], b"[1]", b"{\"cut\":"] {
            store(&directory, broken).unwrap();
        }
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        assert!(fs::read_to_string(&file).unwrap().contains("rate_limits"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_accounts_own_status_line_gets_the_same_payload() {
        let file = env::temp_dir().join(format!("tendly-delegate-{}", uuid::Uuid::new_v4()));
        delegate(
            &format!("cat > '{}'", file.display()),
            b"{\"a\":1}".to_vec(),
        )
        .unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"{\"a\":1}");
        fs::remove_file(file).unwrap();
        delegate("exit 3", vec![b' '; 200_000]).unwrap();
    }
}
