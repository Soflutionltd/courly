# Courly desktop extensions

Open Settings > Extensions or use the plus in the right panel. The catalog
comes from the [signed GitHub channel](https://github.com/Soflutionltd/courly/tree/courly-extensions).
Browsing downloads metadata. Install fetches an individual package. The
desktop client verifies its signature, digest, identity, host API and grants
before activation, and verifies the local file again before opening it.

Courly provides native Iced components. The signed Templates package selects
the workspace and carries its localized blocks, illustrations, and example
documents. The editor state is created on demand and released on exit. A previous opt-in
migrates on the first successful download. New profiles start with no
extensions. Disabling Templates stops its scheduled mailbox work and
assistant access. Removing it also deletes its installed program versions
and revokes the assistant grant. User models and favorites remain available
for a future installation. The calendar remains independent.

With automatic updates enabled, Courly checks enabled packages on startup
and at six-hour intervals while running. The check button runs a manual
check and repairs a missing or damaged current package when available.
A new version takes effect on the next launch of that extension.
If it fails verification or startup, Courly can revert to the previous
signed package and skip the failed version. An offline device keeps its
installed editor and the last verified catalog.

## Adding an extension

Submit a reviewed source directory under `extensions/<name>/` with
`studio.json`, `LICENSE` and `manifest.json`. Use a unique reverse-domain
id, a three-part numeric version and the same metadata keys as Templates.
The public API 1 workspace profile requires `host: "workspace"`,
`surfaces: ["workspace"]`, empty `permissions` and empty `optional` arrays.
The native workspace accepts a data-only description. For example,

    {"component":"workspace-v1","screens":[{"title":"Notes","text":"Local notes"}]}

Each screen is rendered as text by Iced. No scripts, remote navigation or
access to messages, drafts, files or assistants are exposed. New component
types require a host release. The privileged studio-azur-v1 component is
reserved for Templates. Its HTML is email content only. Template insertion
always targets a draft and cannot send mail. The package is MIT licensed.
The Courly application and its Rust host keep their existing license.

## Channel maintenance

Review every package and bump its manifest version for any content change.
Run the package checks on the signing Mac. The legacy browser tests are historical regression fixtures only. Run the native tests and invisible Iced example before signing.
The signing script requires the local Courly updater key, the cached Tauri
signer and minisign. Run from the repository root with a strictly increasing
catalog version and a new output directory. For example, for catalog 1.0.1.

```sh
python3 scripts/extension-catalog.py 1.0.1 target/channel-review
cargo run --locked -p app --example templates_smoke -- --channel target/channel-review
```

After approval, use the same command with a fresh directory and
`--publish`. The script signs the catalog and packages separately and
fast-forwards only the dedicated distribution branch. Keep old content
addresses for clients with a cached catalog. Verify the public download
using the invisible `templates_smoke` example with `--github`. No application
release, build runner or server-side signing key is needed.

## Share a template

1. Open a design, choose Share and export a copy. Inspect links, text and
   images. Remove personal data and replace customer names with {{first_name}}.
2. Submit the exported file as a uniquely named JSON file under
   templates/community via a pull request. Only submit material you may
   redistribute under the MIT license. Never include a mailbox id or template id.
3. Reviewers check the source, preview, variables, images and destinations.
   After approval the next signed Templates update includes the file in Community.

Use inline CSS and a body fragment. Visual editing supports email layout
tables and inline formatting, not arbitrary web pages. External images do
not load in the editor. Embed local images when a full offline preview matters.
Use the HTML mode for custom markup. Editing text can retain the original
source. Structural changes and conversion to plain text may normalize markup.

## Assistant tools

Explicitly enable assistant access in Extensions as well as the desired
mailbox permissions. list_templates and preview_template use the read grant.
save_template uses the draft grant and requires an account_id. To update,
also supply a template_id owned by that account. There is no send action.

## Ratings

[Rate Templates on GitHub](https://github.com/Soflutionltd/courly/discussions/15).
Voting requires a GitHub account. Courly only opens the discussion when
you ask to vote. The extension catalog contains five aggregate counts per
extension, never voter identities. Scores reflect the last signed catalog,
so a new vote is not immediately visible in Courly.

For each new extension, create a public poll in this repository with
options `1 star`, `2 stars`, `3 stars`, `4 stars`, `5 stars` in order. Map
the extension ID to its discussion number in `scripts/extension-catalog.py`.
Catalog generation requires authenticated GitHub CLI access and stops on
missing or invalid poll data. Increment the catalog version for a new
snapshot. A rating change does not require an extension update.
