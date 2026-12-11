# Rowlark

A macOS database client for PostgreSQL, MySQL, and BigQuery. Browse schemas and datasets, inspect tables, and run SQL from a local workspace.

## Run locally

Requires macOS 13 or later, Node.js 22, Rust, and the Xcode Command Line Tools.

```sh
npm ci
npm run tauri dev
```

Build the app and DMG for your Mac:

```sh
npm run tauri build -- --bundles app,dmg
```

## Connections

Choose **New connection** to get started.

- **PostgreSQL and MySQL.** Enter the host, port, user, and database, or import a connection URI. TLS and custom CA certificates are configurable. For SSH tunnels, add the host to `known_hosts` and provide a key through your SSH agent or by file path. Connect directly to verify the server hostname with TLS.
- **BigQuery.** Set the data project, the execution project if different, and the location. Rowlark uses Application Default Credentials (ADC). When local user credentials are missing or Google requires you to sign in again, Rowlark uses `gcloud auth login --update-adc --force --no-activate` to open the browser. Install the Google Cloud CLI to use this flow. Credentials specified by `GOOGLE_APPLICATION_CREDENTIALS` take priority.

## Query results

Export the current table page or the rows loaded by a query as CSV or JSON. The SQL editor keeps up to 10,000 rows per run. When running multiple statements together in PostgreSQL or MySQL, Rowlark shows the last available result set.

The geometric lavender feather icon was generated with ImageGen from the project's visual reference. [View the app icon](src/assets/generated/rowlark-icon.png)
