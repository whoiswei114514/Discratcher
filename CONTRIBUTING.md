# Contributing to Discratcher

Thanks for helping. This page says what is accepted, so that nobody spends time on a change that cannot be merged.

## Principles

- **Simplicity first.** The main path is: pick a disc, pick an image, burn. A change that makes this path shorter is welcome. A change that adds features, settings or clicks to it needs a strong reason.
- **Simple settings first.** Every feature shows its simple choices first. Everything else sits behind `UiAdvanced`.
- **Small pull requests.** One problem per pull request, reviewable in one sitting. Large or mixed changes are closed unreviewed and need to be split.
- **Discuss before building.** For anything beyond a bug fix, open an issue and wait for agreement before writing code. A pull request for a feature that was never discussed may be closed without review, however much work it took.

## Not accepted into this repository

- Anything that writes to a disc other than `burn_iso_to_drive`. A burn starts only when the user presses the burn button on the process page. No script, plugin, network interface or automation may start one.
- Network services that listen on the machine, and plugin or extension systems that run downloaded programs.
- Integrations with a specific third-party application (modeling tools, games and similar). Maintain these in your own repository.
- Code, comments or constants copied from other projects. Take ideas only, and credit them in `NOTICE`. Discratcher is GPL-3.0-or-later; contributions are licensed the same way.

## Setting up

Requires Rust, Node.js and pnpm.

```sh
pnpm install
pnpm tauri dev      # run the app
pnpm build          # type-check and build the frontend
cargo test -p disc-core --release
cargo check -p discratcher
```

CI runs the last three commands. They must pass.

Some oracle tests read a local checkout of `discprobe-macos` and skip when it is absent.

## Code rules

- `crates/disc-core` must stay free of Tauri types.
- Every long job runs through `useProcess`.
- UI follows the OpenCard design system: `--oc-*` tokens, 13px text, 28px controls, one violet accent, `@mdi/js` icons, no emoji. Use `UiSelect` and `data-tooltip`, never a native `<select>` or `title`.
- Light and dark themes share one structure. Differences are tokens only.
- Interface and error text is formal and concise.
- Do not use the middle dot character anywhere, in the UI, comments or separators.

## Pull requests

1. Fork, branch from `main`, and keep the branch up to date with it.
2. Fill in the pull request template, including the OS, drive and disc you tested on. A burn change that was never run on a real disc must say so.
3. Do not mix formatting, refactors or dependency updates into a functional change.
4. Reviews may ask for a smaller scope. Splitting a change is normal and expected.

## Reporting problems

Use the issue templates. Reports without version, system and drive details are hard to trace. Calibration and rating issues are created by the app itself; submit them as they are.
