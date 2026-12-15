# Courly desktop extensions

Open Settings > Extensions or use the plus in the right panel. Templates is an
optional, offline package for macOS and Windows. Installation enables a reviewed
package already shipped in Courly. Checking for updates uses the signed Courly
updater. Uninstalling revokes assistant access and removes the UI while retaining
the personal library. The calendar can be hidden independently.

## Authoring

Each trusted package declares its stable id, API version, surfaces and permissions
in a manifest. Courly is the host. A new interactive extension needs a reviewed
host adapter, panel registration, state and localized permissions. It ships with a
Courly release. A contributed email design never installs native code or scripts.

The Templates editor and community examples in this directory are MIT licensed.
The Courly application and its Rust host keep their existing license.
The host loads the editor locally in a child view. It receives JSON via
window.receive and posts JSON through window.ipc.postMessage. The editor cannot
send mail. Automatic recovery uses the last unsaved template on this device.
The original is changed only by the explicit save command. Compose works on a
copy and checks that the active draft is still the one that was opened.

## Share a template

1. Open a design, choose Share and export a copy. Inspect links, text and
   images. Remove personal data and replace customer names with {{first_name}}.
2. Submit the exported file as a uniquely named JSON file under
   templates/community via a pull request. Only submit material you may
   redistribute under the MIT license. Never include a mailbox id or template id.
3. Reviewers check the source, preview, variables, images and destinations.
   After approval the next signed release includes the file in Community.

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
