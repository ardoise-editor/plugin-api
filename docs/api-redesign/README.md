# Plugin API redesign — captures

- `avant/`: the interface before (the 8 captures of the brief).
- `apres/`: the interface after, taken from the real editor (dark; `clair-*` are the light theme). Named after the screens of `ECRANS.md` (S = side panel, R = request, P = answer, D = windows).

Needs Ardoise 2.26 and `ardoise-plugin` 0.26 for what this redesign adds to the SDK: `TreeItem.badge` (the method pill at the right of a request), `Tone::Danger` and `Tone::Violet` (DELETE and 5xx in red, PATCH in violet), `Select.tone` (the method in its color), `GridColumn.mono` and `Grid.plain` (the headers and cookies of an answer in a fixed-width font, without a margin of numbers). An older editor still draws the panel, without those colors and pills. The grouped menus, the tabs, the picto buttons and the windows need Ardoise 2.20 or later.

Also new in the plugin: the headers and cookies of an answer are tables (with a filter and a copy menu), the title, the address and the tabs stay in place while the content of a tab scrolls, the address and the body offer the `{{variables}}` of the request (type after `{{`, or Ctrl+Space), the delete window says how many requests go, and a WebSocket shows its `101 Switching Protocols` and the headers of its handshake.

Not drawable with the current SDK: a placeholder in a multi-line editor, the `{{variables}}` highlighted in orange inside the address, the small copy button on the picked cell of a table.
