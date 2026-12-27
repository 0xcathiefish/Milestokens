<div align="center">

# milestokens

**简体中文** · [English](README.en.md)

**把你在 AI 编程工具上用掉的 token，变成 GitHub 主页上的像素风动画卡片。**

[![Claude Code](https://img.shields.io/badge/Claude%20Code-supported-D97757?logo=claude&logoColor=white)](https://claude.com/claude-code)
[![Codex](https://img.shields.io/badge/Codex-supported-0F8A73?logo=openai&logoColor=white)](https://github.com/openai/codex)
[![Rust 1.88+](https://img.shields.io/badge/Rust-1.88%2B-000000?logo=rust&logoColor=white)](https://www.rust-lang.org/)
![platform: Linux](https://img.shields.io/badge/platform-Linux-FCC624?logo=linux&logoColor=black)
![runtime: git only](https://img.shields.io/badge/runtime-git%20only-F05032?logo=git&logoColor=white)
[![prices: LiteLLM](https://img.shields.io/badge/prices-LiteLLM-6f42c1)](https://github.com/BerriAI/litellm)
[![License: Apache 2.0](https://img.shields.io/badge/license-Apache%202.0-blue)](LICENSE)

<img src="assets/sample/stats.svg" alt="总量卡片：蒸汽机器人、累计 token 和等价 API 价值">
<img src="assets/sample/daily.svg" alt="每日用量图：最近 60 个 UTC 日的像素方块">

<sub>示例数据渲染的两张卡片，跟随系统的浅色/深色模式切换。</sub>

</div>

> 我们相信，未来 AI Token 的燃烧日志，会和 GitHub 的 commit 数量一样，成为开发者重要的个人名片！Milestokens 是 Dev 开发时燃烧 Token 的里程碑。

## 快速开始

```bash
# 1. 下载 Linux x86_64 版本，校验 sha256 后装到 ~/.local/bin
release=https://github.com/0xcathiefish/Milestokens/releases/latest/download
cd "$(mktemp -d)"
curl -fsSL -O "$release/milestokens-linux-x86_64" -O "$release/milestokens-linux-x86_64.sha256"
sha256sum -c milestokens-linux-x86_64.sha256
install -Dm755 milestokens-linux-x86_64 ~/.local/bin/milestokens

# 2. 写进 ~/.bashrc：卡片推到哪个仓库，本机叫什么
export MILESTOKENS_TARGET_REPO=yourname/yourname
export MILESTOKENS_CURR_DEVICE=desk

# 3. 上报
milestokens report
```

目标仓库里还要加一次画卡片的 workflow：把 `milestokens workflow` 的输出存成 `.github/workflows/milestokens.yml`。之后在主页 README 里引用：

```markdown
![AI coding usage](milestokens/stats.svg)
![daily tokens](milestokens/daily.svg)
```

## 使用

```bash
milestokens report                  # 本机用量并入目标仓库里本机的账本，只推送这一个文件
milestokens daily                   # 本机每日用量表，日期按 UTC+0 划分
milestokens daily --json            # 同上，输出 JSON
milestokens render --data milestokens/data --out milestokens  # 用所有设备的账本画两张卡片（workflow 里运行的就是它）
milestokens render --sample --out cards                       # 用示例数据画卡片
milestokens workflow                # 打印画卡片的 GitHub Actions workflow
```

## 功能

- 📊 **精确统计**：按天、按模型统计 Claude Code 和 Codex 的 input、output、cache read 和 cache write，去重规则与 ccusage 一致；Claude 的 advisor 调用单独计入，Codex 的 fork 会话不重复计算复制来的历史
- 🌐 **UTC+0 日界**：所有设备用同一个日界，各设备的用量直接相加
- 📒 **历史账本**：每台设备一个 `<设备名>.jsonl`，每行一个 UTC 日；日志被清理、机器重装后历史仍在
- 💰 **价值锁定**：用 LiteLLM 价格表逐条请求计价，某天的数字没变，价值就不再改动
- 🔑 **不碰 token**：用本机已有的 git 认证推送（SSH key 或 credential helper），只提交自己的账本
- 🤖 **GitHub Actions 画卡片**：每次有账本推送时重画，每天 UTC 00:07 再画一次，没人上报的日子也会往前走
- 🦀 **单个可执行文件**：Rust 编写，不需要 Node，运行时只依赖 git

## 配置

| 环境变量 | 用途 | 示例 |
|---|---|---|
| `MILESTOKENS_TARGET_REPO` | 推送的仓库：`owner/repo` 走 SSH，也可以写完整的 git 地址 | `yourname/yourname` |
| `MILESTOKENS_CURR_DEVICE` | 本机设备名，也是账本文件名；只能用字母、数字、`-` 和 `_` | `desk` |
| `CLAUDE_CONFIG_DIR` | 可选：Claude Code 配置目录，逗号分隔多个 | `/home/me/.claude` |
| `CODEX_HOME` | 可选：Codex 目录，逗号分隔多个 | `/home/me/.codex` |

- 设备名会成为公开仓库里的文件名，别用带真名的主机名。每台设备的名字都要不同，同一台设备也别改名，否则同样的日子会被算两次。
- 目标仓库至少要有一个提交。变量写在 shell 配置里，例如 `~/.bashrc`。

<details>
<summary>项目结构</summary>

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

## 致谢

日志解析规则参考了 [ccusage](https://github.com/ccusage/ccusage)（MIT 许可），价格数据来自 [LiteLLM](https://github.com/BerriAI/litellm)。

## 许可证

[Apache License 2.0](LICENSE)
