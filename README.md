# Asqu

**Version control that nobody has to manage. Ask. See. Undo.**

Asqu keeps a full history of your project by itself, in plain words. It works the
same whether the changes come from you or from any AI tool. You can see what changed,
go back to "Tuesday" or "before the signup change", and try ideas side by side, with
no branches, commits or merges to learn.

## You don't need to be technical

If you build with an AI tool, you only type one Asqu command yourself: `asqu setup`, once in each project, because switching recording on is yours to approve. After that, just ask in plain words:

- "Install Asqu."
- "What changed today?"
- "Undo that last change."
- "Go back to how it was on Tuesday."
- "Try this two different ways and show me which is better."

Your AI runs Asqu for you. Asqu keeps the history, so nothing is ever lost, and anything that needs a real decision, like approving a risky change, is always left to you.

When a Try needs your approval, your AI reviews it first. Asqu opens a window on your computer with the AI’s recommendation, its reasons and what will happen. If the changes and the project’s check both need permission, you’ll see both recommendations together. You don’t need a browser or terminal open.

- **Run check and keep** runs the project’s code on your computer once. Asqu adds the changes only if the check passes. Only allow this for a project you trust.
- **Keep changes** adds the reviewed changes when there’s no check.
- **Leave separate** keeps the work available for later.

To approve, confirm on your device with Touch ID or your Mac password, Windows Hello, or a fingerprint on Linux (requires Zenity and fprintd). If verification is unavailable or you dismiss the window, the work stays separate. The popup can’t give permission for future checks. If the work changes, Asqu needs a new review.

The same device verification is required for approvals in the browser and terminal, including setup, sharing, backups and release. In those interfaces, explicitly trusting a check still gives permission to run that command in the same project later, even when its code changes. On a computer without supported verification, Asqu cannot accept new approvals.

Keep AI tools sandboxed if they can run arbitrary programs. Device verification protects Asqu’s approval routes. A program with unrestricted access to your account could also replace Asqu or change the project or its trust settings directly.

## Install

macOS and Linux:

```sh
curl -fsSL https://asqu.dev/install | sh
```

Windows (PowerShell):

```powershell
irm https://asqu.dev/install.ps1 | iex
```

Then, in a project folder:

```sh
asqu setup      # switch on everything that records this project (asks first)
asqu status     # what changed, and whether Asqu is saving it by itself
asqu log        # see the Timeline
asqu undo       # go back one change (can itself be undone)
asqu open       # the Asqu view in your browser
```

Run `asqu --help` for everything else, or `sh demo.sh` for a 5-minute guided tour.

## What it does

- **Saves by itself.** Every change goes on a Timeline, labelled with the request that caused it.
- **Undo in plain words.** `asqu back "2 hours ago"`, `asqu back "#3"`, `asqu undo 2`.
- **Tries.** Separate attempts (by you or several AIs at once) that you keep or toss. Asqu compares them and suggests a winner; you choose.
- **Says whether it's recording.** The first save, `asqu status` and `asqu brief` say plainly whether Asqu is saving the project by itself, and name the one command that switches on anything that's off.
- **One-step setup.** `asqu setup` (run by you, in a terminal) adds a note to AGENTS.md, switches on hooks in the AI tools it finds (or the ones you name with `--ai`), and adds the project to a background helper that saves other changes from login. One helper serves every project you set up; skip it with `--no-background` and keep `asqu watch` running instead if you prefer. It also saves the project's Git worktrees that Asqu already records as open Tries (a worktree becomes one the first time any Asqu command or AI hook runs in it). Its saves are backed up the next time you run any Asqu command in the project.
  - **Mac:** a LaunchAgent. macOS shows a notice that a background item was added, and lists it in System Settings > General > Login Items & Extensions, where you can switch it off. If a project is in Desktop, Documents or iCloud Drive, the Mac may ask you to allow it (System Settings > Privacy & Security > Files and Folders).
  - **Linux:** a systemd user service (`asqu-watch.service`). See it with `systemctl --user status asqu-watch.service`; stop it for every project with `systemctl --user disable --now asqu-watch.service` (`asqu setup` in a project starts it again). Without systemd user services (some containers, WSL), keep `asqu watch` running instead.
  - **Windows:** a shortcut in your Startup folder (no admin rights), listed in Settings > Apps > Startup.
  - **Stopping it:** `asqu setup --remove` in a project takes that project off (and its notes and hooks out); the helper goes away with the last project. Switching it off in the system's settings pauses it for every project, and `asqu status` says so.
- **Works with any AI tool.** `asqu tools` gives any model Asqu's actions as tool definitions; `asqu serve` gives a local web API.
- **Signed checks.** `asqu check` runs your tests and signs a receipt for the exact files that passed; `asqu release` only releases those files.
- **Your work stays yours.** History lives on your computer and in backup places you choose (a folder, iCloud Drive, Dropbox, a disk, or S3-style storage). Your work is never sent to us unless you choose to share a project on AsquHub.
- **Starts and leaves cleanly.** Nothing has to be set up first: a history starts in a project's folder the first time something is saved there (looking, as with `asqu status`, never starts one, and your home folder is never treated as a project). `asqu remove` takes Asqu out of a folder again: the history is moved aside, not deleted, the background helper stops saving it, your files are untouched, and only you can do it, never an AI.
- **AsquHub (optional).** `asqu link hub` shares a project on [AsquHub](https://asquhub.com), the hosted home for people and AI agents working together. Its saves are sent there, and saves made on other computers are brought into this folder by themselves, each as its own Timeline entry you can undo. If both sides changed the same lines, your version stays and the other is kept as a Try for you to choose. `asqu brief` shows the project's goal, next step and recent notes; `asqu note "…"` adds one; `asqu unlink hub` stops sharing.

## Already using Git?

You don't have to switch, and nothing in your project changes. Asqu works in the same folder, alongside Git:

- **Your `.gitignore` already works.** Asqu skips the same files Git does. Add an `.asquignore` (same format) only if you want Asqu to skip more.
- **Git never sees Asqu.** Asqu's history lives in a `.asqu` folder that it keeps out of `git status` by itself, without touching your `.gitignore`, so nothing changes for teammates.
- **Keep committing and pushing as before**, or stop when you no longer need to. Asqu's Timeline starts from the day you first use it; your earlier Git history stays in Git.
- **A Git worktree is a Try.** A Git worktree is a second working folder of the same project, which AI tools often make to work in. From the first time any Asqu command or AI hook runs in a worktree, Asqu records its work as a Try of the main project by itself, starting the main project's history if there isn't one yet; after that, the background helper saves it too, if the main project uses it. Asqu's hooks in Claude Code, Gemini CLI and Windsurf do this just before an AI tool's first edit in a worktree of the project, and in Claude Code, Codex, Gemini CLI and Factory Droid when a session starts in one, so nothing is missed. With other tools, or with none, nothing in a brand-new worktree is saved until then, so run `asqu save` there once. Projects using Git LFS work the same way. With other Git filters, a worktree whose files changed before Asqu first saw it can't be matched to the main project, so it is recorded on its own, and Asqu says so. `asqu try keep` combines it, with no branch, pull request or merge, and `asqu try update` brings in what changed in the main project meanwhile. Asqu never removes the worktree's folder or touches its Git branch; if the folder is removed, Asqu still has its work as last saved. Undo and going back are run from the main project's folder. A worktree that already had its own Asqu history stays a separate project, as does one that holds only part of the project.

## Updating and removing

Asqu updates itself, at most once a day. `asqu update` updates it now, and `asqu update --off` turns the automatic updates off. Hooks Asqu set in your AI tools are brought up to date by themselves the next time the tool runs them.

To remove Asqu completely:

1. In each project, run `asqu setup --remove` (keeps the history) or `asqu remove` (moves the history aside). The background helper and its login item go when the last project is taken off; the projects it saves are listed in `~/.asqu/background.json`.
2. Delete the program: `~/.local/bin/asqu` on Mac and Linux, or the folder `%LOCALAPPDATA%\Programs\Asqu` on Windows.
3. `~/.asqu` holds your signing key and any histories moved aside. Delete it only if you want those gone too.

## Build from source

Needs [Rust](https://rustup.rs).

```sh
cargo build --release
cargo test
```

## Licence

Asqu is [Fair Source](https://fair.io) under the [Functional Source License 1.1, Apache 2.0 future licence](LICENSE) (FSL-1.1-ALv2).

In plain words: you may use, read, change and share Asqu freely, for personal or work use. You may not sell it, or a product built from it, as a rival to Asqu or AsquHub. Two years after each version is released, that version is also available under the Apache License 2.0, with no such limit.

AsquHub's server is a separate, closed product.

## Questions and contact

- **Found a bug?** [Open an issue](https://github.com/iDevEngineer/asqu/issues).
- **A question or an idea?** Start a [discussion](https://github.com/iDevEngineer/asqu/discussions).
- **Found a security problem?** Please don't post it publicly. Report it privately: see [SECURITY.md](SECURITY.md).
- **No GitHub account, or a business or licence question?** Use [asqu.dev/contact](https://asqu.dev/contact).

Made by Scott Mackey · [scottmackey.uk](https://scottmackey.uk) · [asqu.dev](https://asqu.dev)
