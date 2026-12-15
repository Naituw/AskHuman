# Desktop release notes

GitHub and the in-app updater show the same [release body](../../src-tauri/src/update/notes.rs).
Use this checklist for every desktop release, including patch releases and generated notes.

## 1. Check coverage against the previous release

Start from the previous **published desktop release on the same channel** and the exact commit
you intend to tag. Replace the example refs below. Use `candidate=HEAD` only when HEAD is the
release candidate. Repeat the check if more changes land before tagging.

```sh
base=v0.20.1
candidate=v0.21.0
git log --reverse --format='%h %s %(trailers:key=Release-Note,separator=%x20)' "$base..$candidate"
git diff --stat "$base" "$candidate"
git diff "$base" "$candidate" -- src-tauri/src/integrations src-tauri/resources/integrations
```

- Group commits by what users can do. Check the final diff for each group, including fixes,
  removals, changes to defaults and upgrade steps. Review merge changes and `Release-Note`
  footers. A series may have just one entry covering many commits.
- Match each major change to a sentence in the draft. For anything left out, confirm why
  (for example, internal tests, a reverted feature or a separate mobile release). Check the reverse
  direction too. Every claim must be present in the candidate. Exclude unmerged branches
  and features that exist only in a design document.
- Check desktop, CLI, MCP, Agent integrations and connected devices separately. Call out
  companion app requirements. Write mobile-only changes in the separate TestFlight notes.
- For changes to installed rules, hooks, MCP entries or plugins, name the affected Agents
  and tell users to press **Update** in **Settings → Agents** or run
  `AskHuman agents update <agent>`. Upgrading the binary leaves installed files unchanged.

## 2. Verify defaults and prerequisites

Check the candidate's configuration defaults, migration code, tests and visible Settings
labels. Compare a fresh installation, an older configuration missing the key and a user
who already saved a choice. Check parent switches, platform limits and required integrations.
Resolve discrepancies with the wiki before describing a feature as enabled by default.

For example, in [v0.21.0](v0.21.0.md), title history works by default. Automatic naming
has its own switch, off by default. The persistent main window requires Labs. These three
features need different wording even though they all affect the same window.

## 3. Put everyday changes first and experiments last

1. Lead with the most important changes people encounter after upgrading. Explain what
   changed and how to use it. Give major features their own items. Surface removals and
   breaking changes where affected users will see them.
2. For optional features, give the exact setting or setup step. Include fixes and upgrade
   instructions before experiments.
3. **Put all experimental features in the last section**, labeled **Experimental**.
   Include the Labs path and any additional switches. Keep experiments out of the title,
   opening summary and feature highlights. Omit the section when there are none.
4. End with the full changelog link comparing the same two desktop versions. Read the
   first screen once more to check that it reflects the whole release.

## 4. Choose the release body before tagging

The [release workflow](../../.github/workflows/release.yml) uses
`docs/release-notes/v<version>.md` from the tagged commit verbatim. Commit the Markdown
file before tagging when the generated text would miss a feature, obscure an upgrade
step or put experiments among ordinary features.

Without that file, [git-cliff](../../cliff.toml) groups Conventional Commits by type.
A `Release-Note: <text>` footer replaces a commit’s subject in the generated notes.
`Release-Note: skip` omits the entry. These footers do not change a hand-written file.

## 5. Verify what shipped

Open the public release and check the heading order, links and upgrade instructions.
For a hand-written release, compare the published body with the reviewed file on
`main`. Replace the example tag. A match produces no diff.

```sh
tag=v0.21.0
gh release view "$tag" --json body --template '{{.body}}' | tr -d '\r' | diff -u "docs/release-notes/$tag.md" -
```

If the body needs correction after publication, update both the file on `main` and the
GitHub Release text. Verify them again. Keep the tag and release assets unchanged. Published
npm tarballs are immutable, so the in-app updater picks up the corrected entry starting with
the next published release's bundled `release-notes.json`.
