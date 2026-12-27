<div align="center">

# milestokens

[简体中文](README.md) · **English**

**Turn the tokens you burn in AI coding tools into pixel-art animated cards for your GitHub profile.**

[![Claude Code](https://img.shields.io/badge/Claude%20Code-supported-D97757?logo=claude&logoColor=white)](https://claude.com/claude-code)
[![Codex](https://img.shields.io/badge/Codex-supported-0F8A73?logo=openai&logoColor=white)](https://github.com/openai/codex)
[![Rust 1.88+](https://img.shields.io/badge/Rust-1.88%2B-000000?logo=rust&logoColor=white)](https://www.rust-lang.org/)
![platform: Linux](https://img.shields.io/badge/platform-Linux-FCC624?logo=linux&logoColor=black)
![runtime: git only](https://img.shields.io/badge/runtime-git%20only-F05032?logo=git&logoColor=white)
[![prices: LiteLLM](https://img.shields.io/badge/prices-LiteLLM-6f42c1)](https://github.com/BerriAI/litellm)
[![License: Apache 2.0](https://img.shields.io/badge/license-Apache%202.0-blue)](LICENSE)

<img src="assets/sample/stats.svg" alt="Totals card: a steam robot, all-time tokens and their API-price value">
<img src="assets/sample/daily.svg" alt="Daily card: pixel blocks for the last 60 UTC days">

<sub>Both cards drawn from sample data. They follow the system's light or dark mode.</sub>

</div>

> We believe your AI token burn log will one day be as much a part of your developer profile as your GitHub commit count! Milestokens marks the milestones of the tokens you burn while you build.

## Quick Start

```bash
# 1. Download the Linux x86_64 build, check its sha256, install it to ~/.local/bin
release=https://github.com/0xcathiefish/Milestokens/releases/latest/download
cd "$(mktemp -d)"
curl -fsSL -O "$release/milestokens-linux-x86_64" -O "$release/milestokens-linux-x86_64.sha256"
sha256sum -c milestokens-linux-x86_64.sha256
install -Dm755 milestokens-linux-x86_64 ~/.local/bin/milestokens

# 2. Add to ~/.bashrc: the repo that gets the cards, and this machine's name
export MILESTOKENS_TARGET_REPO=yourname/yourname
export MILESTOKENS_CURR_DEVICE=desk

# 3. Report
milestokens report
```

The target repo also needs the workflow that draws the cards, once: save the output of `milestokens workflow` as `.github/workflows/milestokens.yml`. Then show the cards in your profile README:

```markdown
![AI coding usage](milestokens/stats.svg)
![daily tokens](milestokens/daily.svg)
```

## Usage

```bash
milestokens report                  # fold this machine's usage into its ledger in the target repo; push only that file
milestokens daily                   # this machine's usage per day, days in UTC+0
milestokens daily --json            # the same, as JSON
milestokens render --data milestokens/data --out milestokens  # draw both cards from every device's ledger (what the workflow runs)
milestokens render --sample --out cards                       # draw the cards from sample data
milestokens workflow                # print the GitHub Actions workflow that draws the cards
```

## Features

- 📊 **Exact counts**: Claude Code and Codex input, output, cache read and cache write tokens per day and per model, deduplicated by ccusage's rules; Claude advisor calls count under their own model, and Codex forks don't count the history they copy
- 🌐 **UTC+0 days**: every device cuts days at the same moment, so their usage adds up directly
- 📒 **History ledger**: one `<device>.jsonl` per device, one UTC day per line; the history survives log cleanup and reinstalls
- 💰 **Locked value**: each request is priced with the LiteLLM price table, and a day's value stays fixed once its counts stop changing
- 🔑 **No tokens to manage**: pushes with the git access the machine already has (SSH key or credential helper), and commits only its own ledger
- 🤖 **Cards drawn by GitHub Actions**: redrawn after every ledger push and daily at 00:07 UTC, so the daily card moves on even when nobody reports
- 🦀 **One binary**: written in Rust, no Node; git is the only runtime dependency

## Configuration

| Environment variable | Purpose | Example |
|---|---|---|
| `MILESTOKENS_TARGET_REPO` | The repo to push to: `owner/repo` goes over SSH, or give any git URL | `yourname/yourname` |
| `MILESTOKENS_CURR_DEVICE` | This machine's name, which is also its ledger's file name; letters, digits, `-` and `_` only | `desk` |
| `CLAUDE_CONFIG_DIR` | Optional: Claude Code config directories, comma-separated | `/home/me/.claude` |
| `CODEX_HOME` | Optional: Codex directories, comma-separated | `/home/me/.codex` |

- The device name becomes a file name in a public repo, so don't use a hostname with your real name in it. Give every device a different name, and don't rename a device, or the same days get counted twice.
- The target repo needs at least one commit. Set the variables in your shell config, such as `~/.bashrc`.

<details>
<summary>Project layout</summary>

```
src/
├── main.rs
├── lib.rs
├── structs.rs
├── claude.rs
├── codex.rs
├── report.rs
├── pricing.rs
├── ledger.rs
├── checkout.rs
├── update.rs
├── stats_card.rs
├── daily_card.rs
├── theme.rs
├── font.rs
├── canvas.rs
└── numfmt.rs
assets/
├── robot/
├── sample/
└── workflow/
    └── milestokens.yml
examples/
└── daily.rs
tests/
```

</details>

## Acknowledgements

The log parsing rules follow [ccusage](https://github.com/ccusage/ccusage) (MIT). Prices come from [LiteLLM](https://github.com/BerriAI/litellm).

## License

[Apache License 2.0](LICENSE)
