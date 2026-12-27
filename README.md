# Claude usage panel

A small always-on-top panel for Windows 10 and 11 showing your Claude 5-hour and weekly limits and a clock, wherever you use Claude: the web, the desktop app, your phone or Claude Code. If you use Claude Code on this PC, it also shows live token use per session. Native Rust and Direct2D: one exe, about 20 MB of memory.

**Unofficial.** Not made by, endorsed by or linked to Anthropic. Claude is a trademark of Anthropic.

## Install

1. Download `ClaudeUsageSetup.exe` from the [latest release](https://github.com/klikfe/claude-usage-panel/releases/latest) and run it.
2. If Windows says it protected your PC, that is because the file is not signed with a paid certificate. Choose **More info**, then **Run anyway**.
3. The setup installs the panel and opens Anthropic's own sign-in page if you need it. You sign in once.

The panel reads your limits through Anthropic's Claude Code, which runs in the background; you never have to open it. If you don't have it, the setup tells you and downloads it (about 330 MB). Removing the panel leaves Claude Code installed.

You need a paid Claude plan. No admin rights are needed. To remove the panel, use Windows Settings > Apps.

## Use

- **Customize:** click the Claude icon in the taskbar tray, or right-click the panel.
- **Move:** drag the panel; it snaps to the nearest corner of whichever monitor you drop it on.
- **Resize:** drag the panel's inner corner, hold Ctrl and scroll over it, or use the Layout tab.
- **Account:** Usage > **Claude account** shows whether you are connected and lets you sign in.
- **Activity:** Tokens > **Activity from** chooses what the chart follows: tokens on this PC, or how much of your 5-hour limit was used on all devices. Auto uses all devices if Claude Code has not been used on this PC for a week.
- **Minimal style:** Look > Style switches between the full panel and a small one with just the two limits and the time.
- **Updates** install by themselves. To choose when, turn off App > **Auto-update**; the panel then tells you about a new version and App > **Update** installs it.

## Where the numbers come from

- **Percentages** come from Claude Code, whichever copy you have: the terminal, VS Code, Cursor, Windsurf, VSCodium, Antigravity or the desktop app. The panel runs its `/usage` command out of sight, about every two minutes while you are using Claude and every five minutes when idle, and reads the result Claude Code saves in `~/.claude.json`. This uses no tokens. The panel never opens your sign-in or sends it anywhere.
- Between readings the percentages move forward with the tokens used on this PC; each real reading corrects them. Use on other devices appears at the next reading, two to five minutes later.
- Claude itself **rounds percentages up**, so 30.5% shows there as 31%. Usage > Numbers switches between precise and rounded up.
- **Token counts** come from Claude Code's logs on this PC (`~/.claude/projects`). Claude Code writes them as each reply finishes, so numbers step up per reply. Chats on the web, the desktop app or your phone count toward the percentages, but Claude does not share their token counts or a session list, so they share one row, **Web, phone and others**, showing what they added to the 5-hour limit. It counts only while Claude Code is idle on this PC, because the two cannot be told apart when used at the same time.
- Totals are input, cache writes and output since the current 5-hour window began, or since midnight. "Count cache" adds cache reads, which are usually far larger.
- Settings and the last reading are kept in `%APPDATA%\ClaudeUsage`. The only other thing the panel contacts is GitHub, to look for updates.

## Publishing updates

One exe is the setup, the app and the uninstaller. Releases are built by GitHub from `.github/workflows/release.yml`.

- **Once:** create an empty public repository named `claude-usage-panel`, then in this folder run `git init -b main` and `git remote add origin https://github.com/klikfe/claude-usage-panel.git`. For another account or name, change `REPO` in `src/update.rs` first: installed copies look for updates there.
- **Each update:** `.\release.ps1 1.0.1 "What changed"`. It tests and builds, then pushes. GitHub publishes the setup a few minutes later, and installed panels update within about six hours, or at their next start.
- **Longer descriptions:** write `notes/v1.0.1.md` before running the script and it becomes the release page text. Edit and push it later to change the page.
- **Build by hand:** `cargo build --release`, then rename `target/release/ClaudeUsage.exe` to `ClaudeUsageSetup.exe`.
