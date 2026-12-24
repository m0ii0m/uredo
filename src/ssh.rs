//! SSH authentication. git and ssh run without a terminal and ask uredo
//! itself for passphrases and passwords (askpass, see `askpass.rs`); key
//! passphrases can be remembered in the system keyring.

use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// Set in the environment of git: uredo was started as an askpass helper.
pub const ASKPASS_ENV: &str = "UREDO_ASKPASS";
/// Interface language of the askpass window.
pub const LANG_ENV: &str = "UREDO_LANG";
/// Folder private to one git invocation, used to notice that ssh asks
/// again for a passphrase that came from the keyring.
pub const STATE_ENV: &str = "UREDO_ASKPASS_STATE";
/// Answer from the keyring only: never open the askpass window.
pub const QUIET_ENV: &str = "UREDO_ASKPASS_QUIET";

const KEYRING_SERVICE: &str = "uredo";

/// What ssh or git is asking for.
#[derive(Debug, PartialEq, Eq)]
pub enum Prompt {
    /// Passphrase of a private key, with the key path.
    Passphrase { key: String },
    /// Confirmation of an unknown host key: answer `yes` or `no`.
    HostKey,
    /// Something that can be shown while typed (an HTTPS user name).
    Visible,
    /// A password or anything else: hidden while typed.
    Secret,
}

impl Prompt {
    pub fn parse(prompt: &str) -> Self {
        if let Some(key) = key_from_prompt(prompt) {
            Prompt::Passphrase {
                key: key.to_owned(),
            }
        } else if prompt.contains("(yes/no") {
            Prompt::HostKey
        } else if prompt.trim_start().starts_with("Username") {
            Prompt::Visible
        } else {
            Prompt::Secret
        }
    }
}

/// The key in `Enter passphrase for key '/home/me/.ssh/id_ed25519': `.
fn key_from_prompt(prompt: &str) -> Option<&str> {
    const START: &str = "passphrase for key '";
    let rest = &prompt[prompt.find(START)? + START.len()..];
    let key = &rest[..rest.rfind('\'')?];
    (!key.is_empty()).then_some(key)
}

/// `~` and `~/…` are expanded: ssh prints expanded paths in its questions.
pub fn expand_home(path: &str) -> PathBuf {
    let home = || std::env::home_dir().unwrap_or_default();
    if path == "~" {
        home()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home().join(rest)
    } else {
        PathBuf::from(path)
    }
}

/// `GIT_SSH_COMMAND` forcing the given private key. git runs it with a
/// POSIX shell (also on Windows), so the path is single-quoted.
pub fn ssh_command(key: &Path) -> String {
    let key = key.to_string_lossy().replace('\'', r"'\''");
    format!("ssh -i '{key}' -o IdentitiesOnly=yes")
}

fn keyring_entry(key: &str) -> keyring::Result<keyring::Entry> {
    keyring::Entry::new(KEYRING_SERVICE, &format!("ssh-key:{key}"))
}

/// Passphrase of `key` saved in the system keyring.
pub fn saved_passphrase(key: &str) -> Option<String> {
    keyring_entry(key).ok()?.get_password().ok()
}

pub fn save_passphrase(key: &str, passphrase: &str) -> keyring::Result<()> {
    keyring_entry(key)?.set_password(passphrase)
}

pub fn forget_passphrase(key: &str) -> keyring::Result<()> {
    match keyring_entry(key)?.delete_credential() {
        Err(keyring::Error::NoEntry) => Ok(()),
        other => other,
    }
}

/// File marking that the keyring passphrase of `key` was given to the ssh
/// process that started this askpass helper. If ssh asks again, it was
/// refused.
pub fn keyring_marker(key: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os(STATE_ENV)?);
    #[cfg(unix)]
    let ssh_pid = std::os::unix::process::parent_id();
    #[cfg(not(unix))]
    let ssh_pid = 0;
    let mut hasher = std::hash::DefaultHasher::new();
    key.hash(&mut hasher);
    Some(dir.join(format!("{ssh_pid}-{:016x}", hasher.finish())))
}

/// Path of uredo, which ssh and git run as their askpass helper. It must be
/// read when the app starts: once the file has been replaced by an update,
/// Linux reports `/path/to/uredo (deleted)`, which cannot be run.
pub fn askpass_program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| std::env::current_exe().unwrap_or_else(|_| PathBuf::from("uredo")))
}

/// Prepares a git invocation: no controlling terminal, so that ssh can
/// never block on `/dev/tty`, and uredo as the askpass helper of ssh and git.
/// `quiet`: fail rather than ask the user something.
pub fn configure(cmd: &mut Command, ssh_key: Option<&Path>, state_dir: &Path, quiet: bool) {
    let exe = askpass_program();
    cmd.env(ASKPASS_ENV, "1")
        .env(LANG_ENV, &*rust_i18n::locale())
        .env(STATE_ENV, state_dir)
        .env("SSH_ASKPASS", exe)
        // OpenSSH ≥ 8.4: use askpass even without a display.
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env("GIT_ASKPASS", exe);
    if quiet {
        cmd.env(QUIET_ENV, "1");
    }
    if let Some(key) = ssh_key {
        cmd.env("GIT_SSH_COMMAND", ssh_command(key));
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // SAFETY: setsid is async-signal-safe and touches no memory.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_key_passphrase_prompts() {
        assert_eq!(
            Prompt::parse("Enter passphrase for key '/home/me/.ssh/id_ed25519': "),
            Prompt::Passphrase {
                key: "/home/me/.ssh/id_ed25519".into()
            }
        );
        assert_eq!(
            Prompt::parse("Enter passphrase for key '/home/me/my keys/it's mine': "),
            Prompt::Passphrase {
                key: "/home/me/my keys/it's mine".into()
            }
        );
    }

    #[test]
    fn recognizes_other_prompts() {
        let host = "The authenticity of host 'github.com (140.82.121.4)' can't be established.\n\
                    ED25519 key fingerprint is SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU.\n\
                    Are you sure you want to continue connecting (yes/no/[fingerprint])? ";
        assert_eq!(Prompt::parse(host), Prompt::HostKey);
        assert_eq!(
            Prompt::parse("Username for 'https://github.com': "),
            Prompt::Visible
        );
        assert_eq!(
            Prompt::parse("Password for 'https://me@github.com': "),
            Prompt::Secret
        );
        assert_eq!(Prompt::parse("me@host's password: "), Prompt::Secret);
        assert_eq!(
            Prompt::parse("Enter passphrase for key '': "),
            Prompt::Secret
        );
    }

    #[test]
    fn quotes_the_key_in_the_ssh_command() {
        assert_eq!(
            ssh_command(Path::new("/home/me/.ssh/id_ed25519")),
            "ssh -i '/home/me/.ssh/id_ed25519' -o IdentitiesOnly=yes"
        );
        assert_eq!(
            ssh_command(Path::new("/home/me/my keys/id")),
            "ssh -i '/home/me/my keys/id' -o IdentitiesOnly=yes"
        );
        assert_eq!(
            ssh_command(Path::new("/tmp/it's")),
            r"ssh -i '/tmp/it'\''s' -o IdentitiesOnly=yes"
        );
    }

    #[test]
    fn expands_the_home_folder() {
        let home = std::env::home_dir().unwrap();
        assert_eq!(expand_home("~/.ssh/id"), home.join(".ssh/id"));
        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home("/etc/key"), PathBuf::from("/etc/key"));
        assert_eq!(expand_home("~other/key"), PathBuf::from("~other/key"));
    }
}
