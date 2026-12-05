//! The target repository as a git working copy that milestokens owns, pushed with this machine's
//! own git setup (its SSH key or credential helper): milestokens never handles a token.
//!
//! Rules:
//! * The target is `owner/repo`, meaning GitHub over SSH (`git@github.com:owner/repo.git`), or any
//!   URL or path git accepts.
//! * The clone lives in `<cache>/repos/<url as a file name>`. Each sync fetches the remote's
//!   default branch, hard-resets onto it and removes untracked files. Before that, the directory
//!   must be the top of a clone whose origin is the target; anything else is an error and is left
//!   alone.
//! * Only the paths the caller names are staged. When nothing staged changed, nothing is committed.
//! * The push is never forced. A rejected push whose branch moved returns `Moved`, so the caller
//!   syncs and merges again; any other failure returns git's message.
//! * git never prompts: stdin is null and `GIT_TERMINAL_PROMPT=0`. Variables that point git at
//!   another repository (`GIT_DIR` and the like) are removed.
//! * Commits carry this machine's git identity (`user.name`, `user.email`).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The folder in the target repository that holds the cards and `data/`.
pub const DIR: &str = "milestokens";

/// Variables that would make git act on some other repository.
const GIT_LOCATION_VARS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
];

#[derive(Debug, thiserror::Error)]
pub enum CheckoutError {
    #[error("cannot run git; install it and make sure it is on PATH")]
    Spawn(#[source] std::io::Error),
    #[error("git {args} failed: {message}")]
    Git { args: String, message: String },
    #[error("{url} has no branches yet; add a first commit (e.g. a README) on GitHub")]
    Empty { url: String },
    #[error(
        "{dir} is not milestokens' clone of {url}; it was left alone, delete it to clone again"
    )]
    Foreign { dir: PathBuf, url: String },
    #[error("cannot prepare {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// What `publish` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pushed {
    /// The folder already held this content: no commit.
    Unchanged,
    /// The branch now points at this new commit.
    Committed(String),
    /// Another commit landed on the branch first; nothing was pushed.
    Moved,
}

/// milestokens' clone of the target repository.
#[derive(Debug, Clone)]
pub struct Checkout {
    url: String,
    dir: PathBuf,
    branch: String,
}

impl Checkout {
    /// `owner/repo` becomes GitHub over SSH; anything else is passed to git as it is.
    pub fn url_for(target: &str) -> String {
        let part = |p: &str| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        };
        match target.split_once('/') {
            Some((owner, repo)) if part(owner) && part(repo) => {
                format!("git@github.com:{owner}/{repo}.git")
            }
            _ => target.to_owned(),
        }
    }

    /// The clone of `target` under `cache` (e.g. `~/.cache/milestokens`); nothing runs yet.
    pub fn new(target: &str, cache: &Path) -> Self {
        let url = Self::url_for(target);
        let name: String = url
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        Self {
            dir: cache.join("repos").join(name),
            url,
            branch: String::new(),
        }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// The default branch, known after `sync`.
    pub fn branch(&self) -> &str {
        &self.branch
    }

    /// The top of the clone.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `<clone>/milestokens`.
    pub fn folder(&self) -> PathBuf {
        self.dir.join(DIR)
    }

    /// Brings the clone to the remote's default branch; returns that commit.
    pub fn sync(&mut self) -> Result<String, CheckoutError> {
        if self.dir.exists() {
            self.check_own()?;
        } else {
            self.clone_fresh()?;
        }
        self.branch = self.default_branch()?;
        let refspec = format!("refs/heads/{}", self.branch);
        self.git(&[
            "fetch",
            "--quiet",
            "--depth",
            "1",
            "--no-tags",
            "origin",
            &refspec,
        ])?;
        self.git(&["reset", "--quiet", "--hard", "FETCH_HEAD"])?;
        self.git(&["clean", "--quiet", "-ffdx"])?;
        self.git(&["rev-parse", "HEAD"])
    }

    /// Commits `paths` (relative to the top of the clone) on top of `base` (from `sync`) and
    /// pushes them.
    pub fn publish(
        &mut self,
        base: &str,
        paths: &[&str],
        message: &str,
    ) -> Result<Pushed, CheckoutError> {
        let mut add = vec!["add", "--all", "--"];
        add.extend_from_slice(paths);
        self.git(&add)?;
        if self.run(&["diff", "--cached", "--quiet"])?.status.success() {
            return Ok(Pushed::Unchanged);
        }
        self.git(&["commit", "--quiet", "--no-verify", "-m", message])
            .map_err(|e| match e {
                CheckoutError::Git { args, message } => CheckoutError::Git {
                    args,
                    message: format!(
                        "{message} (set this machine's identity: git config --global user.name ...; git config --global user.email ...)"
                    ),
                },
                other => other,
            })?;
        let commit = self.git(&["rev-parse", "HEAD"])?;
        let dest = format!("HEAD:refs/heads/{}", self.branch);
        let push = self.run(&["push", "--quiet", "origin", &dest])?;
        if push.status.success() {
            return Ok(Pushed::Committed(commit));
        }
        let remote = self.git(&[
            "ls-remote",
            "origin",
            &format!("refs/heads/{}", self.branch),
        ])?;
        if remote.split_whitespace().next() != Some(base) {
            return Ok(Pushed::Moved);
        }
        Err(failed(&["push", "origin", &dest], &push))
    }

    fn clone_fresh(&self) -> Result<(), CheckoutError> {
        let parent = self.dir.parent().unwrap_or(Path::new("."));
        let io = |source| CheckoutError::Io {
            path: parent.to_owned(),
            source,
        };
        std::fs::create_dir_all(parent).map_err(io)?;
        let tmp = self
            .dir
            .with_extension(format!("{}.tmp", std::process::id()));
        let tmp_str = tmp.to_string_lossy().into_owned();
        let out = git_in(
            parent,
            &[
                "clone",
                "--quiet",
                "--depth",
                "1",
                "--no-tags",
                &self.url,
                &tmp_str,
            ],
        )?;
        if !out.status.success() {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(failed(&["clone", &self.url], &out));
        }
        std::fs::rename(&tmp, &self.dir).map_err(io)
    }

    /// Refuses a directory that is not the top of a clone of the target.
    fn check_own(&self) -> Result<(), CheckoutError> {
        let foreign = || CheckoutError::Foreign {
            dir: self.dir.clone(),
            url: self.url.clone(),
        };
        let top = self.run(&["rev-parse", "--show-toplevel"])?;
        let top = String::from_utf8_lossy(&top.stdout).trim().to_owned();
        let same = match (Path::new(&top).canonicalize(), self.dir.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        if !same || self.git(&["remote", "get-url", "origin"]).ok().as_deref() != Some(&self.url) {
            return Err(foreign());
        }
        Ok(())
    }

    fn default_branch(&self) -> Result<String, CheckoutError> {
        let out = self.git(&["ls-remote", "--symref", "origin", "HEAD"])?;
        out.lines()
            .find_map(|l| {
                l.strip_prefix("ref: refs/heads/")?
                    .split_whitespace()
                    .next()
            })
            .map(str::to_owned)
            .ok_or_else(|| CheckoutError::Empty {
                url: self.url.clone(),
            })
    }

    /// Runs git in the clone; stdout, trimmed, or an error with git's message.
    fn git(&self, args: &[&str]) -> Result<String, CheckoutError> {
        let out = self.run(args)?;
        if !out.status.success() {
            return Err(failed(args, &out));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }

    fn run(&self, args: &[&str]) -> Result<std::process::Output, CheckoutError> {
        git_in(&self.dir, args)
    }
}

fn git_in(dir: &Path, args: &[&str]) -> Result<std::process::Output, CheckoutError> {
    tracing::debug!(?args, dir = %dir.display(), "git");
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    for var in GIT_LOCATION_VARS {
        cmd.env_remove(var);
    }
    cmd.output().map_err(CheckoutError::Spawn)
}

fn failed(args: &[&str], out: &std::process::Output) -> CheckoutError {
    let stderr = String::from_utf8_lossy(&out.stderr);
    let message = stderr.trim();
    CheckoutError::Git {
        args: args.join(" "),
        message: if message.is_empty() {
            format!("exit status {}", out.status)
        } else {
            message.to_owned()
        },
    }
}
