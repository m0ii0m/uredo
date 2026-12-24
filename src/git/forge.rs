//! Hosting services: address of the page creating a pull request, from the
//! URL of a remote.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Forge {
    GitHub,
    GitLab,
    Gitea,
    Bitbucket,
}

impl Forge {
    pub const ALL: [Forge; 4] = [Forge::GitHub, Forge::GitLab, Forge::Gitea, Forge::Bitbucket];

    /// Value in the git configuration.
    pub fn key(self) -> &'static str {
        match self {
            Forge::GitHub => "github",
            Forge::GitLab => "gitlab",
            Forge::Gitea => "gitea",
            Forge::Bitbucket => "bitbucket",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Forge::ALL.into_iter().find(|f| f.key() == key)
    }

    pub fn name(self) -> &'static str {
        match self {
            Forge::GitHub => "GitHub",
            Forge::GitLab => "GitLab",
            Forge::Gitea => "Gitea / Forgejo",
            Forge::Bitbucket => "Bitbucket",
        }
    }

    fn guess(host: &str) -> Option<Self> {
        let has = |s: &str| host.contains(s);
        if has("github") {
            Some(Forge::GitHub)
        } else if has("gitlab") {
            Some(Forge::GitLab)
        } else if has("bitbucket") {
            Some(Forge::Bitbucket)
        } else if has("codeberg") || has("gitea") || has("forgejo") {
            Some(Forge::Gitea)
        } else {
            None
        }
    }

    fn public_host(self) -> &'static str {
        match self {
            Forge::GitHub => "github.com",
            Forge::GitLab => "gitlab.com",
            Forge::Gitea => "codeberg.org",
            Forge::Bitbucket => "bitbucket.org",
        }
    }
}

/// Page creating a pull request from `branch` into `base`. `forge` is used
/// when set, else guessed from the host. `None` if the service is unknown or
/// the remote is not on a server.
pub fn pull_request_url(
    remote_url: &str,
    forge: Option<Forge>,
    base: &str,
    branch: &str,
) -> Option<String> {
    let (scheme, host, path) = web_address(remote_url)?;
    let forge = forge.or_else(|| Forge::guess(&host))?;
    let host = match host.as_str() {
        // SSH over the HTTPS port.
        "ssh.github.com" | "altssh.gitlab.com" | "altssh.bitbucket.org" => forge.public_host(),
        // An alias of ~/.ssh/config, such as `github-work`.
        h if !h.contains('.') && Forge::guess(h).is_some() => forge.public_host(),
        h => h,
    };
    let (base, branch) = (encode(base), encode(branch));
    let page = match forge {
        Forge::GitHub => format!("compare/{base}...{branch}?expand=1"),
        Forge::GitLab => format!(
            "-/merge_requests/new?merge_request%5Bsource_branch%5D={branch}\
             &merge_request%5Btarget_branch%5D={base}"
        ),
        Forge::Gitea => format!("compare/{base}...{branch}"),
        Forge::Bitbucket => format!("pull-requests/new?source={branch}&dest={base}"),
    };
    Some(format!("{scheme}://{host}/{path}/{page}"))
}

/// `(scheme, host, path)` of the web site of a remote. Credentials are
/// dropped, and so is the port of an SSH URL.
fn web_address(url: &str) -> Option<(&'static str, String, String)> {
    let (scheme, host, path) = if let Some((scheme, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit('@').next()?;
        match scheme {
            "http" => ("http", host, path),
            "https" => ("https", host, path),
            "ssh" | "git" | "git+ssh" => ("https", host.split(':').next()?, path),
            _ => return None,
        }
    } else {
        // git@host:owner/repo.git, but neither /a:b nor C:\repo.
        let (authority, path) = url.split_once(':')?;
        if authority.contains(['/', '\\']) || authority.len() < 2 {
            return None;
        }
        ("https", authority.rsplit('@').next()?, path)
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    (!host.is_empty() && !path.is_empty()).then(|| (scheme, host.to_lowercase(), path.to_owned()))
}

/// Percent-encodes a branch name, keeping its slashes.
fn encode(name: &str) -> String {
    let mut out = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(remote: &str) -> Option<String> {
        pull_request_url(remote, None, "main", "feat/x")
    }

    #[test]
    fn github_urls() {
        let expected = "https://github.com/me/app/compare/main...feat/x?expand=1";
        for remote in [
            "git@github.com:me/app.git",
            "https://github.com/me/app",
            "https://user:token@github.com/me/app.git",
            "ssh://git@github.com/me/app.git",
            "ssh://git@ssh.github.com:443/me/app.git",
            "git@github-work:me/app.git",
        ] {
            assert_eq!(url(remote).as_deref(), Some(expected), "{remote}");
        }
    }

    #[test]
    fn other_forges() {
        assert_eq!(
            url("git@gitlab.com:group/sub/app.git").unwrap(),
            "https://gitlab.com/group/sub/app/-/merge_requests/new\
             ?merge_request%5Bsource_branch%5D=feat/x&merge_request%5Btarget_branch%5D=main"
        );
        assert_eq!(
            url("https://codeberg.org/me/app.git").unwrap(),
            "https://codeberg.org/me/app/compare/main...feat/x"
        );
        assert_eq!(
            url("git@bitbucket.org:me/app.git").unwrap(),
            "https://bitbucket.org/me/app/pull-requests/new?source=feat/x&dest=main"
        );
        // A self-hosted service must be named, and keeps its HTTPS port.
        let own = "https://git.example.org:8443/me/app.git";
        assert_eq!(url(own), None);
        assert_eq!(
            pull_request_url(own, Some(Forge::Gitea), "main", "x").unwrap(),
            "https://git.example.org:8443/me/app/compare/main...x"
        );
    }

    #[test]
    fn local_remotes_have_no_page() {
        for remote in [
            "/srv/github/app.git",
            "../app.git",
            "C:\\github\\app",
            "file:///srv/a",
        ] {
            assert_eq!(url(remote), None, "{remote}");
        }
    }

    #[test]
    fn branch_names_are_encoded() {
        let page = pull_request_url("git@github.com:me/app", None, "main", "fix/#12&é").unwrap();
        assert!(
            page.ends_with("main...fix/%2312%26%C3%A9?expand=1"),
            "{page}"
        );
    }
}
