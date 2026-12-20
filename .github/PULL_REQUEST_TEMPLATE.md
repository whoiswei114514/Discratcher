## What and why

Closes #

<!-- One problem per pull request. Describe the problem first, then the change. -->

## Scope

- [ ] This is linked to an issue where the change was agreed on (required for new features).
- [ ] The diff is small enough to review in one sitting and does nothing besides what is described above.
- [ ] No unrelated refactors, formatting or dependency changes.

## Project rules

- [ ] `crates/disc-core` has no Tauri types.
- [ ] Nothing writes to a disc except `burn_iso_to_drive`, started by the user pressing the burn button on the process page.
- [ ] New settings show the simple choice first; the rest sits behind `UiAdvanced`. Long jobs run through `useProcess`.
- [ ] UI follows the OpenCard tokens; no native `<select>`, `title` or emoji.
- [ ] Anything adapted from another project is credited in `NOTICE`.

## Tested

<!-- OS, drive and disc used, and what you ran. For burn changes, say whether a disc was actually written. -->

- [ ] `pnpm build`
- [ ] `cargo test -p disc-core --release`
- [ ] `cargo check -p discratcher`
