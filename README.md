# Rowlark

A macOS database client for PostgreSQL, MySQL, BigQuery, and SQLite. Browse schemas and datasets, inspect tables, and run SQL from a local workspace.

## Run locally

Requires macOS 13 or later on Apple Silicon, a current stable Rust toolchain, and the Xcode Command Line Tools.

```sh
cargo run --locked
cargo test --locked
```

Build and verify a locally signed app and DMG for your Mac.

```sh
APPLE_SIGNING_IDENTITY=- ./scripts/package-macos.sh
```

The installer is written to `target/release/bundle/dmg/`. Open the DMG and drag Rowlark to Applications.

## Upgrade an existing installation

Quit Rowlark before replacing it. The GPUI app uses the existing connection profiles and Keychain entries. On first launch it reads the previous workspace from macOS WebKit storage and writes `workspace-v1.json` in `~/Library/Application Support/dev.rowlark.desktop`. A successful import also writes `workspace-webkit-backup-v1.json` and leaves the original store intact. These files contain your local query drafts and history.

If Rowlark reports an import failure, quit and relaunch after restoring access to the original workspace. To retry an import when a GPUI state file already exists, first quit, then move `workspace-v1.json` aside to retain any GPUI edits. Keep the backup private.

## Connections

Choose **New connection** to get started.

- **PostgreSQL and MySQL.** Enter the host, port, user, and database, or import a connection URI. TLS and custom CA certificates are configurable. For SSH tunnels, add the host to `known_hosts` and provide a key through your SSH agent or by file path. Connect directly to verify the server hostname with TLS.
- **BigQuery.** Set the data project, the execution project if different, and the location. Rowlark uses Application Default Credentials (ADC). When local user credentials are missing or Google requires you to sign in again, Rowlark uses `gcloud auth login --update-adc --force --no-activate` to open the browser. Install the Google Cloud CLI to use this flow. Credentials specified by `GOOGLE_APPLICATION_CREDENTIALS` take priority.
- **SQLite.** Choose **SQLite**, then click **Choose SQLite file** or drag a database from Finder into the file area. **Save connection** stores its path. Every reconnect opens the same file. If you move it, edit the connection and choose its new location.

## Query results

Export the current table page or the rows loaded by a query as CSV or JSON. The SQL editor keeps up to 10,000 rows per run. When running multiple statements together in PostgreSQL or MySQL, Rowlark shows the last available result set.

## Connect an MCP client

1. In the macOS menu bar, click the Rowlark icon and choose **Copy MCP configuration**.
2. Add the copied configuration to your MCP client. Use Streamable HTTP at `http://127.0.0.1:17345/mcp` and the copied `Authorization` header if your client uses a different config format. Keep the token out of shared configuration and version control.

An agent can use a saved connection with the Rowlark window closed.

1. Call `list_connections` to find the connection ID and its `isOpen` status.
2. Call `open_connection` with `connectionId`. Rowlark opens the saved profile or reuses its open session and returns a `leaseId`.
3. Call `execute_query` with `connectionId`, `leaseId`, and `sql`. BigQuery also accepts an optional `location`.
4. Call `close_connection` with the same `connectionId` and `leaseId` when done, including after query errors. The last lease closes the connection if the desktop is also disconnected. Leases stay active until released or Rowlark quits, including when a client exits early.

SQL runs with the connection's database permissions. Production queries prompt for approval in Rowlark. Errors include a category, the database message, and the native code when available.

Closing the window keeps the app, its connections, and the local MCP server running. Use **Open Rowlark** to restore the window or **Quit Rowlark** to stop the server. After restarting Rowlark, call `open_connection` again to obtain a new lease.

The geometric lavender feather icon was generated with ImageGen from the project's visual reference. [View the app icon](assets/rowlark.png)
