# API — an Ardoise Editor plugin

A light Postman in [Ardoise Editor](https://github.com/ardoise-editor/ardoise):

- **Requests** in tabs: params, headers, JSON / text / form / multipart / file / GraphQL bodies; Bearer, Basic, Digest, API key, JWT, AWS SigV4 and OAuth 2.0 (client credentials, authorization code + PKCE, password, refresh; tokens in the keychain); time limit, redirects, TLS; SSE streams and WebSocket.
- **Organise**: collections and folders that pass their variables, headers, sign-in and scripts down to their requests; environments with `{{variables}}` (secret values in the keychain); history; a cookie manager; a local mock server that answers with the examples kept in a collection.
- **Test**: full JSONPath, `in` / type / regex / JSON Schema checks, values kept from one request to the next, pre-request and post-response scripts ([Rhai](https://rhai.rs)), the answer's timing (DNS, connect, first byte, download) and redirect chain, diff with the previous answer or an example.
- **Run** a collection, a folder or a request — once or for each row of a CSV / JSON file, with a pause and stop-on-failure — and export JUnit or JSON reports.
- **Share**: the request as code (cURL, HTTPie, Python, JavaScript, Node.js, Go, PHP, Ruby, Rust, Java, C#, PowerShell); imports of Postman, OpenAPI 3 / Swagger 2, cURL, HAR, Insomnia and Bruno; exports to Postman, OpenAPI and HAR; an OpenAPI collection can be updated from a new version of its description without losing local edits.

Its settings (Preferences › Plugins) say which certificates to trust, the proxy to go through and whether the cookies are kept between two runs.

The big forms (cURL import, environments, cookies, inherited settings, run, export) open in a window over the editor.

The grouped menus, the tabs and the colored method of the side panel need Ardoise 2.20 or later: an older editor ignores those fields (no separators, no tabs, no color). The red and violet tones, the colored method select, the fixed-width tables and the method pills of the tree need Ardoise 2.26 (SDK 0.26); the request of the tab shown is lit in the list from Ardoise 2.27.

## Without the editor

```sh
api run collection.json --env dev --var token=abc --junit report.xml
api run openapi.yaml --folder Users --data users.csv --delay 200 --bail
```

`<collection>` is a file (Postman, OpenAPI, HAR, Insomnia, `.bru`), a folder of Bruno or — with `--data-dir` — the name of a collection of the plugin. Options: `--env NAME|FILE`, `--var k=v`, `--data FILE`, `--delay MS`, `--bail`, `--folder NAME`, `--request NAME`, `--junit FILE`, `--json FILE`, `--data-dir DIR`, `--insecure`. Exit code: 0 all passed, 1 a request or a test failed, 2 wrong command.

## Build

```sh
cargo test
cargo build --release && mkdir -p bin && cp target/release/api bin/
```

## License

MIT
